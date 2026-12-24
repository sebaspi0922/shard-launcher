//! Two Shard processes (the app and the CLI) that change `accounts.json` at the same time.

use crate::testutil::core;

#[tokio::test]
async fn accounts_changed_at_once_are_all_kept() {
    let dir = tempfile::tempdir().unwrap();
    let (app, cli) = (core(dir.path()).await, core(dir.path()).await);
    let mut expected = Vec::new();
    for n in 0..5 {
        let (stays, goes) = (format!("Stays{n}"), format!("Goes{n}"));
        let (a, b) = tokio::join!(
            app.add_offline_account(&stays),
            cli.add_offline_account(&goes),
        );
        let (a, b) = (a.unwrap(), b.unwrap());
        let listed = app.accounts().await.unwrap().accounts;
        assert_eq!(listed.len(), n + 2, "both added, round {n}");
        let (removed, active) =
            tokio::join!(app.remove_account(&b.id), cli.set_active_account(&a.id));
        removed.unwrap();
        active.unwrap();

        expected.push(stays);
        let file = app.accounts().await.unwrap();
        let names: Vec<_> = file.accounts.iter().map(|a| a.name.clone()).collect();
        assert_eq!(
            (names, file.active),
            (expected.clone(), Some(a.id)),
            "round {n}"
        );
    }
}
