//! Long-lived responses: one of each that holds a graceful shutdown open, and
//! one of each that ends on the stop signal.

pub struct Revocations {
    hub: Hub,
    stop: tokio::sync::watch::Receiver<bool>,
}

#[tonic::async_trait]
impl RevocationService for Revocations {
    type WatchStream = Pin<Box<dyn Stream<Item = Result<Event, Status>> + Send>>;

    /// The defect: clients hold this open for as long as they run, and
    /// nothing in it ever looks at the stop signal.
    async fn watch(&self, _r: Request<WatchRequest>) -> Result<Response<Self::WatchStream>, Status> {
        let rx = self.hub.listen();
        Ok(Response::new(Box::pin(BroadcastStream::new(rx))))
    }

    type FollowStream = Pin<Box<dyn Stream<Item = Result<Event, Status>> + Send>>;

    /// The repair: the stream ends when the process stops.
    async fn follow(&self, _r: Request<WatchRequest>) -> Result<Response<Self::FollowStream>, Status> {
        let rx = self.hub.listen();
        let mut stop = self.stop.clone();
        let ends = async move { stop.changed().await.ok(); };
        Ok(Response::new(Box::pin(BroadcastStream::new(rx).take_until(ends))))
    }

    /// Unary: returns once, holds nothing open.
    async fn status(&self, _r: Request<StatusRequest>) -> Result<Response<Status>, Status> {
        Ok(Response::new(Status::default()))
    }
}

/// An SSE feed that never ends.
pub async fn events(State(s): State<AppState>) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    let rx = s.tx.listen();
    Sse::new(BroadcastStream::new(rx).map(to_event))
}

/// A WebSocket whose pump watches the stop signal: quiet.
pub async fn ws(up: WebSocketUpgrade, State(s): State<AppState>) -> Response {
    up.on_upgrade(move |sock| pump(sock, s))
}

async fn pump(mut sock: WebSocket, s: AppState) {
    loop {
        tokio::select! {
            _ = s.shutdown.cancelled() => break,
            m = sock.recv() => if m.is_none() { break },
        }
    }
}

type EventStream = Pin<Box<dyn Stream<Item = Result<Event, Status>> + Send>>;

pub struct Feed {
    app: Shared,
}

#[tonic::async_trait]
impl FeedService for Feed {
    /// The Moothall shape: the stream type is an alias, not tonic's
    /// associated `…Stream`, and the loop that feeds it is in a spawned helper.
    async fn subscribe(&self, _r: Request<SubscribeRequest>) -> Result<Response<EventStream>, Status> {
        let (tx, rx) = mpsc::channel(64);
        let app = self.app.clone();
        tokio::spawn(async move {
            feed_pump(app, tx).await;
        });
        Ok(Response::new(Box::pin(ReceiverStream::new(rx))))
    }

    /// One reply and done: a stream that holds nothing open.
    async fn reply(&self, _r: Request<ReplyRequest>) -> Result<Response<Self::ReplyStream>, Status> {
        let text = compose().await;
        let stream = async_stream::try_stream! {
            yield ReplyResponse { text };
        };
        Ok(Response::new(Box::pin(stream)))
    }
}

async fn feed_pump(app: Shared, tx: mpsc::Sender<Result<Event, Status>>) {
    loop {
        let event = app.next_event().await;
        if tx.send(Ok(event)).await.is_err() {
            return;
        }
    }
}
