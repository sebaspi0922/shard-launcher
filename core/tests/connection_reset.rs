//! A connection cut by the network (TCP RST) raises SIGPIPE when the TLS says goodbye on it:
//! `shard` ignores the signal, so that it is a network error like any other and it is retried.
#![cfg(target_os = "linux")]

use std::net::TcpListener;
use std::process::{Command, Stdio};

const SIGPIPE: u32 = 13;

#[test]
fn a_command_that_uses_the_network_ignores_sigpipe() {
    let dir = tempfile::tempdir().unwrap();
    // A proxy that accepts and never answers: the command stays in the middle of its request.
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_shard"))
        .args(["--json", "--data-dir"])
        .arg(dir.path())
        .args(["version", "list"])
        .env(
            "HTTPS_PROXY",
            format!("http://{}", proxy.local_addr().unwrap()),
        )
        .env_remove("https_proxy")
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _connection = proxy.accept().unwrap();
    let status = std::fs::read_to_string(format!("/proc/{}/status", child.id())).unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    let ignored = status.lines().find_map(|l| l.strip_prefix("SigIgn:"));
    let ignored = u64::from_str_radix(ignored.unwrap().trim(), 16).unwrap();
    assert_ne!(ignored & (1 << (SIGPIPE - 1)), 0, "SigIgn: {ignored:x}");
}
