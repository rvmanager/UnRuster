//! actix-web's HttpServer handles SIGTERM itself: quiet.

#[actix_web::main]
async fn main() -> std::io::Result<()> {
    HttpServer::new(|| App::new()).bind(("0.0.0.0", 8082))?.run().await
}
