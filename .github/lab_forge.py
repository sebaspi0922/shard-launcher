p='core/src/loader/forge.rs'; s=open(p).read()
mark='    #[tokio::test]\n    #[ignore = "red: instala NeoForge de verdad'
assert s.count(mark)==1
t='''    #[tokio::test]
    #[ignore = "lab"]
    async fn lab_real_installers() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            secrets: Some(Arc::new(MemoryStore::default())),
            ..Options::default()
        })
        .await
        .unwrap();
        let mut bad = Vec::new();
        for (flavor, list) in [
            (Flavor::Forge, &["1.6.4", "1.7.10", "1.12.2", "1.13.2", "1.14.4", "1.15.2", "1.16.5", "1.17.1", "1.18.2", "1.19.2", "1.19.4", "1.20.1", "1.20.4", "1.20.6", "1.21.1", "1.21.8", "1.21.11"][..]),
            (Flavor::NeoForge, &["1.20.1", "1.20.2", "1.20.4", "1.20.6", "1.21.1", "1.21.8", "1.21.11"][..]),
        ] {
            for mc in list {
                let r = async {
                    let (version, _) = latest_stable(&core, flavor, mc).await?;
                    let id = install(&core, flavor, mc, &version, Path::new("java")).await?;
                    let info = missing_generated(&core, &id).await?;
                    let again = install(&core, flavor, mc, &version, Path::new("/no/existe/java")).await?;
                    Ok::<_, crate::error::Error>(format!("{version} -> {id}, missing {info:?}, again same {}", again == id))
                }
                .await;
                eprintln!("LAB {flavor:?} {mc}: {r:?}");
                if r.is_err() { bad.push(format!("{flavor:?} {mc}")); }
            }
        }
        assert!(bad.is_empty(), "{bad:?}");
    }

'''
open(p,'w').write(s.replace(mark,t+mark))
