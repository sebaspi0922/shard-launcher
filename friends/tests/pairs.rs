//! Two and three Shards that behave, in one process.

mod common;

use std::sync::atomic::Ordering;
use std::time::Duration;

use common::*;
use shard_friends::*;

#[tokio::test]
async fn with_a_link_both_have_to_accept() {
    let lab = Lab::new();
    let mut ana = lab.open(1, "Ana").await;
    let mut beto = lab.open(2, "Beto").await;
    beto.node.add(ana.link().await).await.unwrap();

    assert_eq!(
        ana.event().await,
        Event::Asked {
            name: "Beto".into()
        }
    );
    let s = ana.until("Beto asks", |s| s.asking.len() == 1).await;
    assert!(s.friends.is_empty(), "asking is not enough");
    assert!(s.share.is_none(), "the code was for one person");
    let s = beto
        .until("Ana's name", |s| {
            s.asked.first().is_some_and(|a| a.name == "Ana")
        })
        .await;
    assert!(s.friends.is_empty());

    ana.node.answer(s.asked[0].id, true).await.unwrap_err();
    ana.node.answer(beto.node.id(), true).await.unwrap();
    assert_eq!(
        ana.event().await,
        Event::Added {
            name: "Beto".into()
        }
    );
    assert_eq!(beto.event().await, Event::Added { name: "Ana".into() });
    ana.sees("Beto").await;
    let s = beto.sees("Ana").await;
    assert!(s.asked.is_empty());
}

#[tokio::test]
async fn with_a_code_typed_by_hand() {
    let lab = Lab::new();
    let ana = lab.open(1, "Ana").await;
    let beto = lab.open(2, "Beto").await;
    ana.node.share().await.unwrap();
    let code = ana.now().share.unwrap().code;
    assert_eq!(code.len(), 11);
    let typed: Address = code.to_lowercase().replace('-', " ").parse().unwrap();
    assert!(matches!(ana.node.add(typed.clone()).await, Err(Error::Own)));
    beto.node.add(typed.clone()).await.unwrap();
    ana.until("Beto asks", |s| s.asking.len() == 1).await;
    ana.node.answer(beto.node.id(), true).await.unwrap();
    ana.sees("Beto").await;
    beto.sees("Ana").await;

    // The code died with the first person that used it.
    let carla = lab.open(3, "Carla").await;
    assert!(matches!(carla.node.add(typed).await, Err(Error::NoAnswer)));
    assert!(ana.now().asking.is_empty());
}

#[tokio::test]
async fn a_request_waits_until_the_other_opens_shard() {
    let lab = Lab::new();
    let ana = lab.open(1, "Ana").await;
    let link = ana.link().await;
    ana.node.keep_link().await;
    ana.node.close().await;
    drop(ana);

    let beto = lab.open(2, "Beto").await;
    beto.node.add(link).await.unwrap();
    assert_eq!(beto.now().asked.len(), 1);
    // Beto closes and opens Shard too: the request is not lost.
    beto.node.close().await;
    drop(beto);
    let beto = lab.open_at(2, NOW + 3600).await;

    let ana = lab.open_at(1, NOW + 2 * 86_400).await;
    ana.until("Beto asks", |s| s.asking.len() == 1).await;
    ana.node.answer(beto.node.id(), true).await.unwrap();
    beto.sees("Ana").await;
}

#[tokio::test]
async fn a_link_that_was_not_copied_ends_with_its_code() {
    let mut lab = Lab::new();
    lab.timing.code = Duration::from_millis(300);
    let ana = lab.open(1, "Ana").await;
    let link = ana.link().await;
    ana.until("the code ends", |s| s.share.is_none()).await;
    let beto = lab.open(2, "Beto").await;
    beto.node.add(link).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(ana.now().asking.is_empty());
}

#[tokio::test]
async fn each_one_uses_the_link_of_the_other() {
    let lab = Lab::new();
    let ana = lab.open(1, "Ana").await;
    let beto = lab.open(2, "Beto").await;
    let (a, b) = (ana.link().await, beto.link().await);
    let (x, y) = tokio::join!(ana.node.add(b), beto.node.add(a));
    x.unwrap();
    y.unwrap();
    // Nobody has to answer anything if both asked.
    let sees = |p: &Snapshot, n: &str| online(p, n);
    let both = async {
        ana.until("Beto", |s| sees(s, "Beto") || !s.asking.is_empty())
            .await;
        for id in ana.now().asking.iter().map(|p| p.id) {
            ana.node.answer(id, true).await.unwrap();
        }
        ana.sees("Beto").await;
        beto.sees("Ana").await;
    };
    both.await;
}

#[tokio::test]
async fn seeing_the_world_inviting_and_accepting() {
    let lab = Lab::new();
    lab.befriend(&[(1, "Ana"), (2, "Beto")]);
    let mut ana = lab.open_at(1, NOW).await;
    let mut beto = lab.open_at(2, NOW).await;
    ana.sees("Beto").await;
    assert!(matches!(
        ana.node.invite(beto.node.id()).await,
        Err(Error::NoWorld)
    ));

    ana.node.host(Some(hosting())).await;
    let s = beto
        .until("the open world", |s| world_of(s, "Ana").is_some())
        .await;
    assert_eq!(world_of(&s, "Ana"), Some(world()));
    assert!(
        !format!("{s:?}").contains("e4mc.link"),
        "the address is not shown to friends"
    );

    ana.node.invite(beto.node.id()).await.unwrap();
    assert_eq!(
        beto.event().await,
        Event::Invited {
            from: ana.node.id(),
            name: "Ana".into()
        }
    );
    let s = beto.until("the invitation", |s| s.invites.len() == 1).await;
    assert!(
        !format!("{s:?}").contains("e4mc.link"),
        "nor to who has not accepted"
    );
    assert_eq!(
        friend(&ana.now(), "Beto").unwrap().invited,
        Some(InviteState::Waiting)
    );

    let got = beto.node.join(ana.node.id()).await.unwrap();
    assert_eq!(got, hosting());
    assert_eq!(
        ana.event().await,
        Event::Coming {
            name: "Beto".into()
        }
    );
    ana.until("Beto comes", |s| {
        friend(s, "Beto").unwrap().invited == Some(InviteState::Coming)
    })
    .await;
    // It was good once.
    assert!(beto.now().invites.is_empty());
    assert!(matches!(
        beto.node.join(ana.node.id()).await,
        Err(Error::Gone)
    ));

    // Closing the world: friends stop seeing it.
    ana.node.host(None).await;
    beto.until("the world closed", |s| world_of(s, "Ana").is_none())
        .await;
    assert_eq!(friend(&ana.now(), "Beto").unwrap().invited, None);
}

#[tokio::test]
async fn saying_no_expiring_and_closing_the_world() {
    let mut lab = Lab::new();
    lab.timing.invite = Duration::from_secs(1);
    lab.befriend(&[(1, "Ana"), (2, "Beto")]);
    let ana = lab.open_at(1, NOW).await;
    let beto = lab.open_at(2, NOW).await;
    ana.sees("Beto").await;
    ana.node.host(Some(hosting())).await;
    let state = |s: &Snapshot| friend(s, "Beto").unwrap().invited;

    ana.node.invite(beto.node.id()).await.unwrap();
    beto.until("the invitation", |s| s.invites.len() == 1).await;
    beto.node.decline(ana.node.id()).await;
    ana.until("no", |s| state(s) == Some(InviteState::Declined))
        .await;
    assert!(beto.now().invites.is_empty());

    ana.node.invite(beto.node.id()).await.unwrap();
    beto.until("the second", |s| s.invites.len() == 1).await;
    ana.until("it expires", |s| state(s) == Some(InviteState::Expired))
        .await;
    beto.until("on both sides", |s| s.invites.is_empty()).await;
    assert!(matches!(
        beto.node.join(ana.node.id()).await,
        Err(Error::Gone)
    ));

    ana.node.invite(beto.node.id()).await.unwrap();
    beto.until("the third", |s| s.invites.len() == 1).await;
    ana.node.host(None).await;
    beto.within(Duration::from_millis(900), "it ends with the world", |s| {
        s.invites.is_empty()
    })
    .await;
}

#[tokio::test]
async fn with_three_only_the_invited_one_knows() {
    let lab = Lab::new();
    lab.befriend(&[(1, "Ana"), (2, "Beto"), (3, "Carla")]);
    let ana = lab.open_at(1, NOW).await;
    let beto = lab.open_at(2, NOW).await;
    let mut carla = lab.open_at(3, NOW).await;
    for p in [&ana, &beto, &carla] {
        p.until("the other two", |s| {
            s.friends.iter().all(|f| online(s, &f.name))
        })
        .await;
    }
    ana.node.host(Some(hosting())).await;
    carla
        .until("Ana's world", |s| world_of(s, "Ana").is_some())
        .await;
    ana.node.invite(beto.node.id()).await.unwrap();
    beto.until("the invitation", |s| s.invites.len() == 1).await;
    assert_eq!(beto.node.join(ana.node.id()).await.unwrap().domain, DOMAIN);

    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(carla.events.try_recv().is_err());
    assert!(carla.now().invites.is_empty());
    assert!(matches!(
        carla.node.join(ana.node.id()).await,
        Err(Error::Gone)
    ));
    assert_eq!(friend(&ana.now(), "Carla").unwrap().invited, None);
}

#[tokio::test]
async fn someone_who_disappears_and_comes_back() {
    let lab = Lab::new();
    lab.befriend(&[(1, "Ana"), (2, "Beto")]);
    let ana = lab.open_at(1, NOW).await;
    let beto = lab.open_at(2, NOW).await;
    beto.sees("Ana").await;
    ana.sees("Beto").await;
    // Without saying goodbye, like a computer that loses its power.
    drop(ana);
    beto.within(Duration::from_secs(8), "Ana is gone", |s| !online(s, "Ana"))
        .await;
    let ana = lab.open_at(1, NOW).await;
    ana.sees("Beto").await;
    beto.sees("Ana").await;
    // Saying goodbye it shows at once.
    ana.node.close().await;
    beto.within(Duration::from_secs(1), "Ana closed Shard", |s| {
        !online(s, "Ana")
    })
    .await;
}

#[tokio::test]
async fn accepting_when_the_host_is_already_gone_ends_with_an_error() {
    let mut lab = Lab::new();
    lab.timing.answer = Duration::from_secs(1);
    lab.befriend(&[(1, "Ana"), (2, "Beto")]);
    let ana = lab.open_at(1, NOW).await;
    let beto = lab.open_at(2, NOW).await;
    ana.sees("Beto").await;
    ana.node.host(Some(hosting())).await;
    ana.node.invite(beto.node.id()).await.unwrap();
    beto.until("the invitation", |s| s.invites.len() == 1).await;
    let from = ana.node.id();
    drop(ana);
    let joined = tokio::time::timeout(Duration::from_secs(3), beto.node.join(from)).await;
    assert!(matches!(joined, Ok(Err(Error::Gone))));
}

#[tokio::test]
async fn clocks_ten_years_apart() {
    let lab = Lab::new();
    let years = 5 * 365 * 86_400;
    let ana = lab.open_at(1, NOW + years).await;
    let beto = lab.open_at(2, NOW - years).await;
    ana.node.set_name("Ana").await.unwrap();
    beto.node.set_name("Beto").await.unwrap();
    beto.node.add(ana.link().await).await.unwrap();
    ana.until("Beto asks", |s| s.asking.len() == 1).await;
    ana.node.answer(beto.node.id(), true).await.unwrap();
    ana.sees("Beto").await;
    ana.node.host(Some(hosting())).await;
    ana.node.invite(beto.node.id()).await.unwrap();
    beto.until("the invitation", |s| s.invites.len() == 1).await;
    // The clock jumps with the invitation on screen: it lasts what it had left.
    beto.clock.store(NOW + 40 * years, Ordering::Relaxed);
    ana.clock.store(0, Ordering::Relaxed);
    assert_eq!(beto.node.join(ana.node.id()).await.unwrap().domain, DOMAIN);
}

#[tokio::test]
async fn an_old_link_is_no_good() {
    let lab = Lab::new();
    let ana = lab.open(1, "Ana").await;
    let link = ana.link().await;
    ana.node.keep_link().await;
    ana.clock.store(NOW + 8 * 86_400, Ordering::Relaxed);
    let beto = lab.open(2, "Beto").await;
    beto.node.add(link).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(ana.now().asking.is_empty());
}

#[tokio::test]
async fn saying_no_to_a_request() {
    let lab = Lab::new();
    let ana = lab.open(1, "Ana").await;
    let beto = lab.open(2, "Beto").await;
    beto.node.add(ana.link().await).await.unwrap();
    ana.until("Beto asks", |s| s.asking.len() == 1).await;
    ana.node.answer(beto.node.id(), false).await.unwrap();
    // Beto goes on trying with the same link: it does not ask twice.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(ana.now().asking.is_empty());
    assert_eq!(beto.now().asked.len(), 1, "it is not told");
    beto.node.remove(ana.node.id()).await.unwrap();
    assert!(beto.now().asked.is_empty());
}

#[tokio::test]
async fn removing_and_blocking() {
    let mut lab = Lab::new();
    // Longer than the test: what ends a connection here is being removed, not the silence.
    lab.timing.idle = Duration::from_secs(60);
    lab.befriend(&[(1, "Ana"), (2, "Beto")]);
    let ana = lab.open_at(1, NOW).await;
    let beto = lab.open_at(2, NOW).await;
    ana.sees("Beto").await;
    beto.sees("Ana").await;

    ana.node.remove(beto.node.id()).await.unwrap();
    assert!(ana.now().friends.is_empty());
    beto.until("Ana is gone for Beto", |s| !online(s, "Ana"))
        .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!online(&beto.now(), "Ana"), "and stays so");

    // With a new link they can be friends again. Nobody told Beto, who still has Ana in the list.
    beto.node.add(ana.link().await).await.unwrap();
    ana.until("Beto asks again", |s| s.asking.len() == 1).await;
    ana.node.answer(beto.node.id(), true).await.unwrap();
    ana.sees("Beto").await;

    ana.node.block(beto.node.id()).await.unwrap();
    let s = ana.now();
    assert_eq!((s.friends.len(), s.blocked[0].name.as_str()), (0, "Beto"));
    beto.within(Duration::from_secs(5), "Ana is gone again", |s| {
        !online(s, "Ana")
    })
    .await;
    beto.node.remove(ana.node.id()).await.unwrap();
    beto.node.add(ana.link().await).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(
        ana.now().asking.is_empty(),
        "a good link does not get past a block"
    );
    ana.node.unblock(beto.node.id()).await.unwrap();
    assert!(ana.now().blocked.is_empty());
}

#[tokio::test]
async fn a_friend_whose_shard_was_cut_off_can_be_invited_again() {
    let mut lab = Lab::new();
    // The Shard that was cut off does not come back by itself.
    lab.timing.retry_max = Duration::from_secs(3600);
    lab.befriend(&[(1, "Ana"), (2, "Beto")]);
    let ana = lab.open_at(1, NOW).await;
    let beto = lab.open_at(2, NOW).await;
    ana.sees("Beto").await;
    ana.node.host(Some(hosting())).await;
    ana.node.invite(beto.node.id()).await.unwrap();
    beto.until("the invitation", |s| s.invites.len() == 1).await;

    // Another Shard of Beto's while the first one has not said goodbye: as after a crash.
    let again = lab.open_at(2, NOW).await;
    again.sees("Ana").await;
    let invited = friend(&ana.sees("Beto").await, "Beto").unwrap().invited;
    assert_eq!(invited, None, "the invitation went with the one before");
    ana.node.invite(again.node.id()).await.unwrap();
    again
        .until("the invitation", |s| s.invites.len() == 1)
        .await;
}

#[tokio::test]
async fn a_code_that_was_on_screen_ends_when_shard_closes() {
    let lab = Lab::new();
    let ana = lab.open(1, "Ana").await;
    let beto = lab.open(2, "Beto").await;
    let link = ana.link().await;
    ana.node.close().await;
    let ana = lab.open_at(1, NOW + 60).await;
    beto.node.add(link).await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(ana.now().asking.is_empty());
}

#[tokio::test]
async fn a_name_is_needed_and_checked() {
    let lab = Lab::new();
    let ana = lab.open_at(1, NOW).await;
    assert!(matches!(ana.node.share().await, Err(Error::Name)));
    assert!(matches!(
        ana.node.set_name("A\u{200b}na").await,
        Err(Error::Name)
    ));
    ana.node.set_name(" Ana ").await.unwrap();
    assert_eq!(ana.now().name, "Ana");
    ana.node.share().await.unwrap();
}

#[tokio::test]
async fn using_the_code_of_someone_who_asked_is_a_yes() {
    let lab = Lab::new();
    let (ana, beto) = (lab.open(1, "Ana").await, lab.open(2, "Beto").await);
    let sent = beto.node.add(ana.link().await).await.unwrap();
    assert_eq!(sent, Outcome::Sent);
    ana.until("Beto asks", |s| s.asking.len() == 1).await;
    let made = ana.node.add(beto.link().await).await.unwrap();
    assert_eq!(made, Outcome::Friends);
    beto.sees("Ana").await;
}

/// Using a link of a friend who is not there: the friendship stays, whatever becomes of the link.
#[tokio::test]
async fn a_link_of_a_friend_who_is_away_does_not_end_the_friendship() {
    const MONTH: i64 = 30 * 86_400;
    let lab = Lab::new();
    lab.befriend(&[(1, "Ana"), (2, "Beto")]);
    let ana = lab.open_at(1, NOW).await;
    let link = ana.link().await;
    ana.node.keep_link().await;
    ana.node.close().await;

    let beto = lab.open_at(2, NOW).await;
    beto.node.add(link).await.unwrap();
    let s = beto.now();
    assert_eq!((s.friends.len(), s.asked.len()), (1, 0));
    assert_eq!(s.friends[0].name, "Ana");
    beto.node.close().await;

    // A month later the link is worth nothing, and they are still friends.
    let ana = lab.open_at(1, NOW + MONTH).await;
    let beto = lab.open_at(2, NOW + MONTH).await;
    beto.sees("Ana").await;
    ana.sees("Beto").await;
    assert!(ana.now().asking.is_empty());
}
