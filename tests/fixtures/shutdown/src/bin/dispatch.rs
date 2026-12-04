//! The server is reached through a `match` arm: `=> serve_http()`.

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("serve") => serve_http(),
        _ => {}
    }
}

fn serve_http() {
    let listener = std::net::TcpListener::bind("0.0.0.0:8083").unwrap();
    for stream in listener.incoming() {
        handle(stream);
    }
}
