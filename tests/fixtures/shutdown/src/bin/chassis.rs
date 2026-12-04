//! SIGTERM is handled behind an associated fn, `Shutdown::on_signal()`.

mod stopping {
    pub struct Shutdown;

    impl Shutdown {
        pub fn on_signal() -> Self {
            tokio::spawn(async {
                let mut term = signal(SignalKind::terminate()).unwrap();
                term.recv().await;
            });
            Shutdown
        }
    }
}

#[tokio::main]
async fn main() {
    let shutdown = stopping::Shutdown::on_signal();
    let listener = tokio::net::TcpListener::bind("0.0.0.0:8084").await.unwrap();
    axum::serve(listener, router())
        .with_graceful_shutdown(shutdown.stopped())
        .await
        .unwrap();
}
