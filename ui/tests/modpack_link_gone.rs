//! A modpack link that is no longer there (404, 410) or that the site does not allow (403): the
//! server answered, so what «Importar modpack» shows cannot say that there is no connection.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;

use lcore::{Core, Options};
use shard_ui::{errors::Failure, i18n};

/// A site that answers `status` to everything.
fn site(status: &'static str) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            let (mut req, mut buf) = (Vec::new(), [0u8; 1024]);
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                match s.read(&mut buf) {
                    Ok(n) if n > 0 => req.extend_from_slice(&buf[..n]),
                    _ => break,
                }
            }
            let _ = write!(
                s,
                "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
        }
    });
    base
}

#[test]
fn a_modpack_link_that_is_gone_is_not_a_lost_connection() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut wrong = Vec::new();
    for status in ["404 Not Found", "410 Gone", "403 Forbidden"] {
        let url = format!("{}/files/pack.mrpack", site(status));
        let e = rt.block_on(async {
            let core = Core::open(Options {
                data_dir: Some(dir.path().to_path_buf()),
                secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
                ..Default::default()
            })
            .await
            .unwrap();
            // What the button of «Importar modpack» › URL calls.
            core.install_modpack_sha1(&url, None, None)
                .await
                .expect_err("there is no pack")
        });
        for lang in ["en", "es"] {
            let f = Failure::new(lang, &e);
            assert!(f.detail.contains(&status[..3]), "{}", f.detail);
            if f.message == i18n::text(lang, "errNetwork") {
                wrong.push(format!("{status}: {}", f.message));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "the server answered:\n{}",
        wrong.join("\n")
    );
}
