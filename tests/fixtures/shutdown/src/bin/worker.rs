//! A worker binary: no server, but loops that outlive the stop signal.

#[tokio::main]
async fn main() {
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).unwrap();
        term.recv().await;
        let _ = stop_tx.send(true);
    });
    tokio::task::spawn_blocking(move || loop {
        poll_device();
    });
    tokio::task::spawn_blocking(move || loop {
        if poll_device() {
            break;
        }
    });
    tokio::join!(rounds(stop_rx.clone()), careful_rounds(stop_rx));
}

/// Holds a stop signal and never looks at it.
async fn rounds(stop: tokio::sync::watch::Receiver<bool>) {
    loop {
        one_round().await;
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    }
}

/// Looks at it every round.
async fn careful_rounds(mut stop: tokio::sync::watch::Receiver<bool>) {
    loop {
        tokio::select! {
            _ = stop.changed() => break,
            _ = one_round() => {}
        }
    }
}

/// Retries until it connects — an exit, just not on stop.
async fn connect_until_up(stop: tokio::sync::watch::Receiver<bool>) -> Conn {
    loop {
        match connect().await {
            Ok(c) => break c,
            Err(_) => tokio::time::sleep(std::time::Duration::from_secs(1)).await,
        }
    }
}

/// Holds `stop`, but the loop runs in a spawned task: the runtime cancels it
/// when `main` returns, so it cannot make a stop wait.
async fn accept_in_background(listener: TcpListener, stop: tokio::sync::watch::Receiver<bool>) {
    tokio::spawn(async move {
        loop {
            let _ = listener.accept().await;
        }
    });
    wait_for(stop).await;
}

/// A batch drain: its name is a stop word, but it holds no stop signal.
async fn drain(pool: &PgPool) {
    loop {
        if pass(pool).await.is_empty() {
            return;
        }
    }
}
