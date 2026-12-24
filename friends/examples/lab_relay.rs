//! A relay for the lab: `cargo run -p shard-friends --example lab_relay -- 3340`, and then
//! `SHARD_FRIENDS_RELAY=http://127.0.0.1:3340` in each Shard. Without TLS: only for one computer.

use std::net::Ipv4Addr;

use iroh_relay::server::{RelayConfig, Server, ServerConfig};

#[tokio::main]
async fn main() {
    let port = std::env::args()
        .nth(1)
        .map_or(3340, |p| p.parse().expect("a port"));
    let mut config = ServerConfig::default();
    config.relay = Some(RelayConfig::new((Ipv4Addr::LOCALHOST, port)));
    let server = Server::spawn(config).await.expect("the relay");
    println!("http://{}", server.http_addr().expect("an address"));
    let _ = tokio::signal::ctrl_c().await;
}
