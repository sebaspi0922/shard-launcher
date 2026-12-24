//! A computer that does not follow the rules, made by hand with raw connections.

mod common;

use std::time::Duration;

use common::*;
use iroh::endpoint::{Connection, ConnectionError, RecvStream, SendStream, presets};
use iroh::{Endpoint, EndpointAddr, RelayMode};
use shard_friends::wire::{self, ALPN, Frame};
use shard_friends::*;

const ID: &str = "0123456789abcdef0123456789abcdef";

/// The attacker: speaks bytes.
struct Raw {
    _endpoint: Endpoint,
    conn: Connection,
    send: SendStream,
    recv: RecvStream,
}

async fn endpoint(n: u8) -> Endpoint {
    Endpoint::builder(presets::Minimal)
        .secret_key(key(n))
        .relay_mode(RelayMode::Disabled)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .bind()
        .await
        .unwrap()
}

fn hello(name: &str) -> String {
    format!(r#"{{"t":"hello","proto":1,"name":"{name}","boot":7}}"#)
}

impl Raw {
    async fn connect(lab: &Lab, n: u8, to: &Peer) -> Self {
        let endpoint = endpoint(n).await;
        let addr = lab
            .net
            .lookup
            .as_ref()
            .unwrap()
            .get_endpoint_info(to.node.id())
            .unwrap();
        let addr: EndpointAddr = addr.into();
        let conn = endpoint.connect(addr, ALPN).await.unwrap();
        let (send, recv) = conn.open_bi().await.unwrap();
        Self {
            _endpoint: endpoint,
            conn,
            send,
            recv,
        }
    }

    /// As the friend `n`, after the greetings.
    async fn friend(lab: &Lab, n: u8, to: &Peer) -> Self {
        let mut raw = Self::connect(lab, n, to).await;
        raw.say(&hello("Malo")).await;
        raw.say(r#"{"t":"friend"}"#).await;
        assert!(matches!(raw.hear().await, Some(Frame::Hello { .. })));
        assert!(matches!(raw.hear().await, Some(Frame::Friend { .. })));
        raw
    }

    async fn say(&mut self, json: &str) {
        let mut b = (json.len() as u16).to_be_bytes().to_vec();
        b.extend(json.as_bytes());
        let _ = self.send.write_all(&b).await;
    }

    async fn hear(&mut self) -> Option<Frame> {
        tokio::time::timeout(Duration::from_secs(5), wire::receive(&mut self.recv))
            .await
            .ok()?
            .ok()
    }

    /// Waits for an invitation and gives its id.
    async fn invited(&mut self) -> String {
        loop {
            match self.hear().await {
                Some(Frame::Invite { id, .. }) => return id,
                Some(_) => {}
                None => panic!("no invitation"),
            }
        }
    }

    /// The code the connection was closed with.
    async fn thrown_out(&self) -> u64 {
        match tokio::time::timeout(Duration::from_secs(12), self.conn.closed()).await {
            Ok(ConnectionError::ApplicationClosed(c)) => c.error_code.into_inner(),
            other => panic!("still connected: {other:?}"),
        }
    }
}

/// Ana with two friends: Malo (8), who is the attacker, and Beto (2), who behaves.
async fn ana_and_beto(lab: &Lab) -> (Peer, Peer) {
    lab.befriend(&[(1, "Ana"), (2, "Beto"), (8, "Malo")]);
    let ana = lab.open_at(1, NOW).await;
    let beto = lab.open_at(2, NOW).await;
    ana.sees("Beto").await;
    beto.sees("Ana").await;
    (ana, beto)
}

#[tokio::test]
async fn a_stranger_is_not_heard() {
    let lab = Lab::new();
    let ana = lab.open(1, "Ana").await;
    // Without a link out there, not even a greeting.
    let mut raw = Raw::connect(&lab, 8, &ana).await;
    raw.say(&hello("Malo")).await;
    assert_eq!(raw.thrown_out().await, 1);
    // With one, only its token.
    ana.link().await;
    let mut raw = Raw::connect(&lab, 8, &ana).await;
    raw.say(&hello("Malo")).await;
    assert_eq!(raw.thrown_out().await, 1);
    for guess in 0..20 {
        let mut raw = Raw::connect(&lab, 20 + guess, &ana).await;
        let ask = format!(r#"{{"t":"hello","proto":1,"name":"Malo","ask":"{guess:032x}"}}"#);
        raw.say(&ask).await;
        assert_eq!(raw.thrown_out().await, 1);
    }
    let s = ana.now();
    assert!(s.asking.is_empty() && s.friends.is_empty());
    assert!(s.share.is_some(), "the good link is still good");
}

#[tokio::test]
async fn invalid_messages_end_the_connection_and_nothing_else() {
    let lab = Lab::new();
    lab.befriend(&[
        (1, "Ana"),
        (2, "Beto"),
        (8, "Malo"),
        (9, "Peor"),
        (10, "Otro"),
        (11, "Mas"),
        (12, "Fin"),
    ]);
    let ana = lab.open_at(1, NOW).await;
    let beto = lab.open_at(2, NOW).await;
    let bad = [
        // A length with nothing like it behind, and more than allowed.
        (8, vec![0xFF, 0xFF, b'{']),
        // Not JSON.
        (9, [&[0, 4][..], b"\x00\xFF\xFE!"].concat()),
        // A second greeting.
        (
            10,
            [&[0, hello("Ana").len() as u8][..], hello("Ana").as_bytes()].concat(),
        ),
        // An address that is not from e4mc.
        (11, {
            let come = format!(r#"{{"t":"come","id":"{ID}","domain":"evil.example"}}"#);
            [&[0, come.len() as u8][..], come.as_bytes()].concat()
        }),
        // A version that is a path.
        (12, {
            let f = r#"{"t":"friend","world":{"mc":"../../x","loader":"fabric"}}"#;
            [&[0, f.len() as u8][..], f.as_bytes()].concat()
        }),
    ];
    for (n, bytes) in bad {
        let mut raw = Raw::friend(&lab, n, &ana).await;
        raw.send.write_all(&bytes).await.unwrap();
        assert_eq!(raw.thrown_out().await, 3, "{n}");
        // And it is not heard again for a while.
        let raw = Raw::connect(&lab, n, &ana).await;
        assert_eq!(raw.thrown_out().await, 1, "{n}");
    }
    ana.sees("Beto").await;
    beto.sees("Ana").await;
    assert!(
        ana.now()
            .friends
            .iter()
            .filter(|f| f.name != "Beto")
            .all(|f| f.presence == Presence::Offline)
    );
}

#[tokio::test]
async fn a_flood_is_cut() {
    let lab = Lab::new();
    let (mut ana, _beto) = ana_and_beto(&lab).await;
    let mut raw = Raw::friend(&lab, 8, &ana).await;
    for _ in 0..200 {
        raw.say(r#"{"t":"wave"}"#).await;
    }
    assert_eq!(raw.thrown_out().await, 3);
    assert!(ana.events.try_recv().is_err());
    ana.sees("Beto").await;
}

#[tokio::test]
async fn many_invitations_are_few_notices() {
    let lab = Lab::new();
    let (mut ana, _beto) = ana_and_beto(&lab).await;
    let mut raw = Raw::friend(&lab, 8, &ana).await;
    for i in 0..15 {
        raw.say(&format!(
            r#"{{"t":"invite","id":"{i:032x}","secs":4000000000,"world":{{"mc":"26.3","loader":"fabric"}}}}"#
        ))
        .await;
    }
    ana.until("an invitation", |s| s.invites.len() == 1).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut notices = 0;
    while ana.events.try_recv().is_ok() {
        notices += 1;
    }
    assert_eq!(notices, 4);
    let s = ana.now();
    assert_eq!(s.invites.len(), 1, "one per friend");
    // It asked for 126 years.
    assert!(s.invites[0].until <= std::time::Instant::now() + Timing::default().invite);
}

#[tokio::test]
async fn a_repeated_invitation_does_not_come_back() {
    let lab = Lab::new();
    let (mut ana, _beto) = ana_and_beto(&lab).await;
    let mut raw = Raw::friend(&lab, 8, &ana).await;
    let invite = format!(
        r#"{{"t":"invite","id":"{ID}","secs":60,"world":{{"mc":"26.3","loader":"fabric"}}}}"#
    );
    raw.say(&invite).await;
    assert!(matches!(ana.event().await, Event::Invited { .. }));
    ana.node.decline(key(8).public()).await;
    assert_eq!(raw.hear().await, Some(Frame::Decline { id: ID.into() }));
    raw.say(&invite).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(ana.now().invites.is_empty());
    // Nor with a new connection.
    let mut raw = Raw::friend(&lab, 8, &ana).await;
    raw.say(&invite).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(ana.now().invites.is_empty());
    assert!(ana.events.try_recv().is_err());
}

#[tokio::test]
async fn an_address_nobody_accepted_is_ignored() {
    let lab = Lab::new();
    let (mut ana, _beto) = ana_and_beto(&lab).await;
    let mut raw = Raw::friend(&lab, 8, &ana).await;
    let come =
        |id: &str| format!(r#"{{"t":"come","id":"{id}","domain":"other-place.cl.e4mc.link"}}"#);
    raw.say(&come(ID)).await;
    raw.say(&format!(
        r#"{{"t":"invite","id":"{ID}","secs":60,"world":{{"mc":"26.3","loader":"fabric"}}}}"#
    ))
    .await;
    ana.event().await;
    // Before the person says yes.
    raw.say(&come(ID)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let s = ana.now();
    assert_eq!((s.invites.len(), s.invites[0].joining), (1, false));
    // After saying yes, only the answer to that one counts.
    let node = ana.node.clone();
    let join = tokio::spawn(async move { node.join(key(8).public()).await });
    assert_eq!(raw.hear().await, Some(Frame::Join { id: ID.into() }));
    raw.say(&come("ffffffffffffffffffffffffffffffff")).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!join.is_finished());
    raw.say(&come(ID)).await;
    assert_eq!(
        join.await.unwrap().unwrap().domain,
        "other-place.cl.e4mc.link"
    );
}

#[tokio::test]
async fn the_address_is_only_for_who_was_invited_and_once() {
    let lab = Lab::new();
    let (mut ana, beto) = ana_and_beto(&lab).await;
    ana.node.host(Some(hosting())).await;
    let mut raw = Raw::friend(&lab, 8, &ana).await;
    let gone = |id: &str| Some(Frame::Gone { id: id.into() });
    // An invented invitation.
    raw.say(&format!(r#"{{"t":"join","id":"{ID}"}}"#)).await;
    assert_eq!(raw.hear().await, gone(ID));

    ana.node.invite(beto.node.id()).await.unwrap();
    ana.node.invite(key(8).public()).await.unwrap();
    let Some(Frame::Invite { id, .. }) = raw.hear().await else {
        panic!("an invitation")
    };
    raw.say(&format!(r#"{{"t":"join","id":"{id}"}}"#)).await;
    assert!(matches!(raw.hear().await, Some(Frame::Come { .. })));
    assert_eq!(
        ana.event().await,
        Event::Coming {
            name: "Malo".into()
        }
    );
    // The same one again.
    raw.say(&format!(r#"{{"t":"join","id":"{id}"}}"#)).await;
    assert_eq!(raw.hear().await, gone(&id));
    // Beto's is still Beto's.
    assert_eq!(
        friend(&ana.now(), "Beto").unwrap().invited,
        Some(InviteState::Waiting)
    );
    assert_eq!(beto.node.join(ana.node.id()).await.unwrap().domain, DOMAIN);
}

#[tokio::test]
async fn someone_asking_cannot_act_like_a_friend() {
    let lab = Lab::new();
    let mut ana = lab.open(1, "Ana").await;
    ana.node.host(Some(hosting())).await;
    let Address::Link(link) = ana.link().await else {
        panic!()
    };
    let token: String = link.token.iter().map(|b| format!("{b:02x}")).collect();
    let mut raw = Raw::connect(&lab, 8, &ana).await;
    raw.say(&format!(
        r#"{{"t":"hello","proto":1,"name":"Malo","ask":"{token}"}}"#
    ))
    .await;
    raw.say(r#"{"t":"friend","world":{"mc":"26.3","loader":"fabric"}}"#)
        .await;
    raw.say(&format!(
        r#"{{"t":"invite","id":"{ID}","secs":60,"world":{{"mc":"26.3","loader":"fabric"}}}}"#
    ))
    .await;
    raw.say(&format!(r#"{{"t":"join","id":"{ID}"}}"#)).await;
    assert_eq!(
        ana.event().await,
        Event::Asked {
            name: "Malo".into()
        }
    );
    assert!(matches!(raw.hear().await, Some(Frame::Hello { .. })));
    // Nothing about the open world until Ana accepts.
    let quiet =
        tokio::time::timeout(Duration::from_millis(500), wire::receive(&mut raw.recv)).await;
    assert!(quiet.is_err(), "{quiet:?}");
    let s = ana.now();
    assert_eq!(
        (s.asking.len(), s.friends.len(), s.invites.len()),
        (1, 0, 0)
    );
    assert!(ana.events.try_recv().is_err());
}

#[tokio::test]
async fn another_version_says_so() {
    let lab = Lab::new();
    lab.befriend(&[(1, "Ana"), (8, "Futuro")]);
    let ana = lab.open_at(1, NOW).await;
    let mut raw = Raw::connect(&lab, 8, &ana).await;
    raw.say(r#"{"t":"hello","proto":2,"who":{"new":"shape"}}"#)
        .await;
    assert_eq!(raw.thrown_out().await, 2);
    ana.until("an outdated friend", |s| {
        s.friends[0].presence == Presence::Outdated
    })
    .await;
}

#[tokio::test]
async fn who_connects_and_says_nothing_does_not_block_the_rest() {
    let mut lab = Lab::new();
    lab.timing.idle = Duration::from_secs(20);
    lab.befriend(&[(1, "Ana"), (2, "Beto"), (8, "Malo")]);
    let ana = lab.open_at(1, NOW).await;
    ana.link().await;
    let mut silent = Vec::new();
    for n in 0..6 {
        silent.push(Raw::connect(&lab, 40 + n, &ana).await);
    }
    let mut half = Raw::connect(&lab, 8, &ana).await;
    half.send.write_all(&[0, 200, b'{']).await.unwrap();
    let beto = lab.open_at(2, NOW).await;
    beto.within(Duration::from_secs(4), "Ana anyway", |s| online(s, "Ana"))
        .await;
    half.thrown_out().await;
}

#[tokio::test]
async fn an_invitation_declined_expired_or_from_another_world_gives_no_address() {
    let mut lab = Lab::new();
    let (ana, _beto) = ana_and_beto(&lab).await;
    ana.node.host(Some(hosting())).await;
    let mut raw = Raw::friend(&lab, 8, &ana).await;
    let join = |id: &str| format!(r#"{{"t":"join","id":"{id}"}}"#);
    let gone = |id: &str| Some(Frame::Gone { id: id.into() });
    let me = key(8).public();

    // Said no, and then yes.
    ana.node.invite(me).await.unwrap();
    let id = raw.invited().await;
    raw.say(&format!(r#"{{"t":"decline","id":"{id}"}}"#)).await;
    raw.say(&join(&id)).await;
    assert_eq!(raw.hear().await, gone(&id));

    // Ana changed to another world: the invitation to the first one does not open the second.
    ana.node.invite(me).await.unwrap();
    let id = raw.invited().await;
    let mut other = hosting();
    other.domain = "other-place.cl.e4mc.link".into();
    ana.node.host(Some(other)).await;
    raw.say(&join(&id)).await;
    let mut heard = Vec::new();
    while let Some(f) = raw.hear().await {
        heard.push(f);
    }
    assert!(heard.contains(&gone(&id).unwrap()), "{heard:?}");
    let address = |f: &Frame| matches!(f, Frame::Come { .. });
    assert!(!heard.iter().any(address), "{heard:?}");

    // Expired.
    lab.timing.invite = Duration::from_secs(1);
    lab.befriend(&[(3, "Eva"), (8, "Malo")]);
    let eva = lab.open_at(3, NOW).await;
    eva.node.host(Some(hosting())).await;
    let mut raw = Raw::friend(&lab, 8, &eva).await;
    eva.node.invite(me).await.unwrap();
    let id = raw.invited().await;
    eva.until("it expires", |s| {
        friend(s, "Malo").unwrap().invited == Some(InviteState::Expired)
    })
    .await;
    raw.say(&join(&id)).await;
    assert_eq!(raw.hear().await, gone(&id));
}

#[tokio::test]
async fn a_friend_cannot_take_the_name_of_another() {
    let lab = Lab::new();
    let (ana, _beto) = ana_and_beto(&lab).await;
    let mut raw = Raw::connect(&lab, 8, &ana).await;
    raw.say(&hello("Beto")).await;
    raw.say(r#"{"t":"friend"}"#).await;
    let s = ana.sees("Malo").await;
    assert_eq!(s.friends.iter().filter(|f| f.name == "Beto").count(), 1);
}

#[tokio::test]
async fn blocking_takes_the_invitation_away() {
    let lab = Lab::new();
    let (ana, _beto) = ana_and_beto(&lab).await;
    let mut raw = Raw::friend(&lab, 8, &ana).await;
    raw.say(&format!(
        r#"{{"t":"invite","id":"{ID}","secs":60,"world":{{"mc":"26.3","loader":"fabric"}}}}"#
    ))
    .await;
    ana.until("the invitation", |s| s.invites.len() == 1).await;
    ana.node.block(key(8).public()).await.unwrap();
    assert!(ana.now().invites.is_empty());
}

#[tokio::test]
async fn who_comes_back_all_the_time_is_told_to_wait() {
    let lab = Lab::new();
    let (ana, _beto) = ana_and_beto(&lab).await;
    let mut refused = 0;
    for _ in 0..15 {
        let mut raw = Raw::connect(&lab, 8, &ana).await;
        raw.say(&hello("Malo")).await;
        if raw.hear().await.is_none() {
            refused += 1;
        }
    }
    assert!(refused > 0);
    ana.sees("Beto").await;
}

/// The address of a friend is only for the relay unless someone decides otherwise.
#[test]
fn nobody_connects_directly_by_default() {
    assert!(!Net::default().direct);
}
