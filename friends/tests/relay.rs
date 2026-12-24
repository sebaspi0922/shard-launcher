//! Through a relay, which is how two computers find each other outside the tests.

mod common;

use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use common::*;
use iroh_relay::server::{RelayConfig, Server, ServerConfig};
use shard_friends::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};

async fn relay(port: u16) -> (Server, SocketAddr) {
    let mut config = ServerConfig::default();
    config.relay = Some(RelayConfig::new((Ipv4Addr::LOCALHOST, port)));
    let server = Server::spawn(config).await.unwrap();
    let addr = server.http_addr().unwrap();
    (server, addr)
}

/// The same relay, seen from far away.
async fn far(to: SocketAddr) -> SocketAddr {
    let door = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = door.local_addr().unwrap();
    let slow = |mut from: OwnedReadHalf, mut to: OwnedWriteHalf| async move {
        let mut buf = vec![0; 64 * 1024];
        while let Ok(n @ 1..) = from.read(&mut buf).await {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if to.write_all(&buf[..n]).await.is_err() {
                break;
            }
        }
    };
    tokio::spawn(async move {
        while let Ok((near, _)) = door.accept().await {
            let Ok(there) = TcpStream::connect(to).await else {
                continue;
            };
            let (a, b) = near.into_split();
            let (c, d) = there.into_split();
            tokio::spawn(slow(a, d));
            tokio::spawn(slow(c, b));
        }
    });
    addr
}

fn through(relays: &[SocketAddr]) -> Net {
    Net {
        relays: Relays::Custom(relays.iter().map(|a| format!("http://{a}")).collect()),
        direct: false,
        lookup: None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_through_the_relay_from_the_code_to_the_address() {
    let (_relay, addr) = relay(0).await;
    let mut lab = Lab::new();
    lab.net = through(&[addr]);
    let ana = lab.open(1, "Ana").await;
    let beto = lab.open(2, "Beto").await;
    ana.until("the relay", |s| s.service == Service::Ready)
        .await;
    beto.until("the relay", |s| s.service == Service::Ready)
        .await;

    ana.node.share().await.unwrap();
    let s = ana.until("the code", |s| s.share.is_some()).await;
    let code: Address = s.share.unwrap().code.parse().unwrap();
    beto.node.add(code).await.unwrap();
    ana.until("Beto asks", |s| s.asking.len() == 1).await;
    ana.node.answer(beto.node.id(), true).await.unwrap();
    ana.sees("Beto").await;
    beto.sees("Ana").await;

    ana.node.host(Some(hosting())).await;
    ana.node.invite(beto.node.id()).await.unwrap();
    beto.until("the invitation", |s| s.invites.len() == 1).await;
    let got = beto.node.join(ana.node.id()).await.unwrap();
    assert_eq!(got, hosting());
    // Nobody gave their address to the other.
    for (me, other) in [(&ana, &beto), (&beto, &ana)] {
        let route = me.node.route(other.node.id()).await.expect("a route");
        assert!(!route.direct);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_relay_it_says_so_and_comes_back_with_it() {
    let (server, addr) = relay(0).await;
    let mut lab = Lab::new();
    lab.net = through(&[addr]);
    lab.befriend(&[(1, "Ana"), (2, "Beto")]);
    let ana = lab.open_at(1, NOW).await;
    let _beto = lab.open_at(2, NOW).await;
    ana.sees("Beto").await;

    server.shutdown().await.unwrap();
    let minute = Duration::from_secs(60);
    let s = ana
        .within(minute, "the relay is down", |s| {
            s.service == Service::Unreachable && !online(s, "Beto")
        })
        .await;
    assert_eq!(s.friends.len(), 1, "a friend is not lost with the relay");

    let (_relay, _) = relay(addr.port()).await;
    ana.within(minute, "Beto again", |s| {
        s.service == Service::Ready && online(s, "Beto")
    })
    .await;
}

/// Each one is on the relay nearest to them, and there is no address book that says which.
#[tokio::test(flavor = "multi_thread")]
async fn two_friends_on_different_relays() {
    let ((_one, one), (_two, two)) = (relay(0).await, relay(0).await);
    let mut lab = Lab::new();
    lab.befriend(&[(1, "Ana"), (2, "Beto")]);
    lab.net = through(&[one, far(two).await]);
    let ana = lab.open_at(1, NOW).await;
    lab.net = through(&[far(one).await, two]);
    let beto = lab.open_at(2, NOW).await;
    let minute = Duration::from_secs(60);
    ana.within(minute, "Beto", |s| online(s, "Beto")).await;
    beto.within(minute, "Ana", |s| online(s, "Ana")).await;
}
