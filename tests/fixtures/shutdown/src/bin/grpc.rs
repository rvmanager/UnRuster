//! Handles SIGTERM, then waits forever for `watch`.

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let addr = "0.0.0.0:50051".parse()?;
    tonic::transport::Server::builder()
        .add_service(RevocationServiceServer::new(revocations()))
        .serve_with_shutdown(addr, on_terminate())
        .await?;
    Ok(())
}

async fn on_terminate() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("SIGTERM handler");
    tokio::select! {
        _ = term.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}
