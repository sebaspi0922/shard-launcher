//! What a dead Shard left is cleaned up on NFS too. There, an exclusive lock needs the file to be
//! open for writing (`nfs4_proc_lock` in Linux, `flock(2)`); here, the `flock` of this executable
//! does the same.
#![cfg(target_os = "linux")]

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use lcore::secrets::MemoryStore;
use lcore::{Core, Options};

/// Takes the place of the one in libc for the whole process.
#[unsafe(no_mangle)]
extern "C" fn flock(fd: libc::c_int, operation: libc::c_int) -> libc::c_int {
    // SAFETY: only system calls on a descriptor that the caller has open.
    unsafe {
        let read_only = libc::fcntl(fd, libc::F_GETFL) & libc::O_ACCMODE == libc::O_RDONLY;
        if operation & libc::LOCK_EX != 0 && read_only {
            *libc::__errno_location() = libc::EBADF;
            return -1;
        }
        libc::syscall(libc::SYS_flock, fd, operation) as libc::c_int
    }
}

fn put(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

async fn open(dir: &Path) {
    Core::open(Options {
        data_dir: Some(dir.to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        offline: true,
        ..Options::default()
    })
    .await
    .unwrap();
}

fn now() -> u64 {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    now.unwrap().as_secs()
}

/// An Undo killed a minute ago between its renames.
#[tokio::test]
async fn a_cut_undo_goes_back_at_once() {
    let tmp = tempfile::tempdir().unwrap();
    let instance = tmp.path().join("instances/one");
    let cut = now() - 60;
    put(&instance.join("game/saves/w/level.dat"), "world");
    put(&instance.join(format!("game.old-{cut}/mods/a.jar")), "mine");
    put(&instance.join(format!("game.new-{cut}/mods/a.jar")), "old");
    put(&instance.join(format!(".restoring-{cut}")), "");
    open(tmp.path()).await;
    let back = std::fs::read_to_string(instance.join("game/mods/a.jar"));
    assert_eq!(back.ok().as_deref(), Some("mine"));
}

/// An import killed days ago.
#[tokio::test]
async fn the_folder_of_a_cut_import_is_deleted() {
    let tmp = tempfile::tempdir().unwrap();
    let days = 3 * 24 * 3600;
    let name = format!("instances/.importando-{}-99999-0", now() - days);
    let staging = tmp.path().join(name);
    put(&staging.join("game/mods/a.jar"), "half");
    put(&staging.join(".in-use"), "");
    let lock = std::fs::File::options()
        .write(true)
        .open(staging.join(".in-use"))
        .unwrap();
    lock.set_modified(SystemTime::now() - Duration::from_secs(days))
        .unwrap();
    drop(lock);
    open(tmp.path()).await;
    assert!(!staging.exists());
}
