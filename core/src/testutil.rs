//! Common harness for the lcore unit tests (only compiled in test).
//!
//! Here live the helpers that used to be copied into each module: a `Core` without a
//! network or real keychain, a vanilla instance to hang tests on, the SHA-1 in
//! hexadecimal, an in-memory zip and a version JSON from the fixtures. The variants
//! that differ in something meaningful (own data folder, retry policy, advanced clock)
//! stay in their module.

use crate::instance::{GameVersion, LoaderKind, NewInstance};
use crate::launcher::{Core, Options};
use crate::meta::VersionInfo;
use crate::net::RetryPolicy;
use crate::secrets::MemoryStore;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// An offline `Core`, with the data in `dir` and the keychain in memory.
pub(crate) async fn core(dir: &Path) -> Core {
    Core::open(Options {
        data_dir: Some(dir.to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        offline: true,
        ..Options::default()
    })
    .await
    .unwrap()
}

/// Creates a vanilla 1.21 instance with that name and returns its id.
pub(crate) async fn instance(core: &Core, name: &str) -> String {
    core.create_instance(NewInstance {
        name: name.into(),
        game: GameVersion {
            mc: "1.21".into(),
            loader: LoaderKind::Vanilla,
            loader_version: None,
            extra: Default::default(),
        },
    })
    .await
    .unwrap()
    .id
}

/// Like [`core`], but with the data in `dir/datos`, the network according to `offline`
/// and a single attempt per request (the download tests fail without waiting).
pub(crate) async fn core_un_intento(dir: &Path, offline: bool) -> Core {
    Core::open(Options {
        data_dir: Some(dir.join("datos")),
        offline,
        secrets: Some(Arc::new(MemoryStore::default())),
        retry: Some(RetryPolicy {
            max_attempts: 1,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(5),
        }),
        ..Options::default()
    })
    .await
    .unwrap()
}

/// Pauses the clock of tokio: until the returned value is dropped it only moves with
/// `tokio::time::advance`, also while a process is waited for.
#[cfg(unix)]
#[must_use]
pub(crate) fn clock_by_hand() -> std::sync::mpsc::Sender<()> {
    tokio::time::pause();
    // With a blocking task alive, tokio does not move it by itself.
    let (alive, end) = std::sync::mpsc::channel();
    tokio::task::spawn_blocking(move || end.recv());
    alive
}

/// The SHA-1 of `data` in lowercase hexadecimal.
pub(crate) fn sha1_hex(data: &[u8]) -> String {
    hex::encode(<sha1::Sha1 as sha1::Digest>::digest(data))
}

/// An in-memory zip with those entries (name, content), without permissions.
pub(crate) fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buf);
        // Fixed date: with the current one, two calls in different seconds give different
        // bytes (and hashes).
        let options =
            zip::write::SimpleFileOptions::default().last_modified_time(zip::DateTime::default());
        for (name, data) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }
    buf.into_inner()
}

/// Reads a version JSON from `core/tests/fixtures/<path>`.
pub(crate) fn load(path: &str) -> VersionInfo {
    let text = std::fs::read_to_string(format!(
        "{}/tests/fixtures/{path}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    serde_json::from_str(&text).unwrap()
}

/// Bus contract: every `task_id` that emitted `Progress` ends with exactly one
/// `TaskFinished`, and with `ok == esperado_ok`. Returns the `task_id`s with progress;
/// the `Err` says which task was badly closed.
pub(crate) fn tareas_bien_cerradas(
    eventos: &[crate::events::Event],
    esperado_ok: bool,
) -> Result<Vec<u64>, String> {
    use crate::events::Event;
    let mut con_progreso = Vec::new();
    for e in eventos {
        if let Event::Progress { task_id, .. } = e
            && !con_progreso.contains(task_id)
        {
            con_progreso.push(*task_id);
        }
    }
    for id in &con_progreso {
        let cierres: Vec<bool> = eventos
            .iter()
            .filter_map(|e| match e {
                Event::TaskFinished { task_id, ok, .. } if task_id == id => Some(*ok),
                _ => None,
            })
            .collect();
        if cierres != [esperado_ok] {
            return Err(format!(
                "tarea {id}: cierres {cierres:?}, se esperaba uno solo con ok={esperado_ok}"
            ));
        }
    }
    Ok(con_progreso)
}

/// Drops `op` at its first `Progress` (the interface cancels) and returns every event up to the
/// close of the task: what was already on a blocking thread goes on.
pub(crate) async fn drop_at_first_progress<T>(
    core: &Core,
    op: impl std::future::Future<Output = T>,
) -> Vec<crate::events::Event> {
    use crate::events::Event;
    let mut rx = core.subscribe();
    let mut watch = core.subscribe();
    tokio::select! {
        biased;
        () = async { while !matches!(watch.recv().await, Ok(Event::Progress { .. })) {} } => {}
        _ = op => panic!("it was not cut"),
    }
    let mut events = Vec::new();
    let closed = async {
        while !matches!(events.last(), Some(Event::TaskFinished { .. })) {
            events.push(rx.recv().await.unwrap());
        }
    };
    tokio::time::timeout(Duration::from_secs(30), closed)
        .await
        .expect("the task never closes");
    events.extend(vaciar(&mut rx));
    // No `Progress` after the close.
    assert!(matches!(events.last(), Some(Event::TaskFinished { .. })));
    events
}

/// `ok` and `message` of each `TaskFinished` in `events`, in order.
pub(crate) fn closes(events: &[crate::events::Event]) -> Vec<(bool, Option<String>)> {
    events
        .iter()
        .filter_map(|e| match e {
            crate::events::Event::TaskFinished { ok, message, .. } => Some((*ok, message.clone())),
            _ => None,
        })
        .collect()
}

/// Whatever is in the receiver right now.
pub(crate) fn vaciar(
    rx: &mut tokio::sync::broadcast::Receiver<crate::events::Event>,
) -> Vec<crate::events::Event> {
    let mut v = Vec::new();
    while let Ok(e) = rx.try_recv() {
        v.push(e);
    }
    v
}

/// A process that is being started and has not begun its own program: until then it has a copy of
/// every file that this process had open.
#[cfg(unix)]
pub(crate) struct Starting {
    go: std::io::PipeWriter,
    thread: std::thread::JoinHandle<std::io::Result<std::process::ExitStatus>>,
}

#[cfg(unix)]
impl Starting {
    pub(crate) fn new() -> Self {
        use std::io::{Read, Write};
        use std::os::unix::process::CommandExt;
        let (mut started, tell) = std::io::pipe().unwrap();
        let (wait, go) = std::io::pipe().unwrap();
        let mut command = std::process::Command::new("true");
        // SAFETY: between `fork` and `exec` it only reads and writes one byte.
        unsafe {
            command.pre_exec(move || {
                (&tell).write_all(b"x")?;
                (&wait).read_exact(&mut [0])
            });
        }
        let thread = std::thread::spawn(move || command.status());
        started.read_exact(&mut [0]).unwrap();
        Self { go, thread }
    }

    /// Lets it begin. To call before any assertion: until then it waits.
    pub(crate) fn finish(mut self) {
        std::io::Write::write_all(&mut self.go, b"x").unwrap();
        assert!(self.thread.join().unwrap().unwrap().success());
    }
}

/// Drops `fut` at the `k`-th poll if it has not finished yet (the interface that
/// cancels). `None` if it was dropped, `Some` with its result if it finished earlier.
pub(crate) async fn hasta_k_consultas<F: std::future::Future>(
    fut: F,
    k: usize,
) -> Option<F::Output> {
    let mut fut = Box::pin(fut);
    let mut quedan = k;
    std::future::poll_fn(move |cx| {
        if quedan == 0 {
            return std::task::Poll::Ready(None);
        }
        quedan -= 1;
        fut.as_mut().poll(cx).map(Some)
    })
    .await
}

#[test]
fn los_zips_de_prueba_no_dependen_de_la_hora() {
    let bytes = zip_bytes(&[("a.txt", b"hola")]);
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    assert_eq!(
        zip.by_index(0).unwrap().last_modified(),
        Some(zip::DateTime::default())
    );
}

/// Runs `fut` until it ends or `stop`, asked after each poll that leaves it waiting, drops it.
/// There is a single blocking thread and it is busy during each poll, so what `fut` was waiting
/// for from it only starts after the drop. Returns once that work has ended too.
pub(crate) fn drop_before_the_pool_starts<T>(
    fut: impl Future<Output = T>,
    mut stop: impl FnMut() -> bool,
) -> Option<T> {
    use std::task::Poll;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    rt.block_on(async {
        let mut fut = Some(Box::pin(fut));
        let output = std::future::poll_fn(|cx| {
            // The thread is let go when `_busy` is dropped, at the end of this poll.
            let (_busy, wait) = std::sync::mpsc::channel::<()>();
            tokio::task::spawn_blocking(move || wait.recv());
            match fut.as_mut().unwrap().as_mut().poll(cx) {
                Poll::Ready(output) => Poll::Ready(Some(output)),
                Poll::Pending if stop() => {
                    fut = None;
                    Poll::Ready(None)
                }
                Poll::Pending => Poll::Pending,
            }
        })
        .await;
        // It runs in order: this is the last one.
        tokio::task::spawn_blocking(|| ()).await.unwrap();
        output
    })
}

/// A `rename` that a test wants to stop halfway: where it goes, whom to tell that it began and
/// until when it waits.
type RenamePause = (
    PathBuf,
    tokio::sync::oneshot::Sender<()>,
    std::sync::mpsc::Receiver<()>,
);
static RENAME_PAUSES: Mutex<Vec<RenamePause>> = Mutex::new(Vec::new());

/// `rename_guarded` calls it on its thread, right before renaming to `to`.
pub(crate) fn pause_rename(to: &Path) {
    let pause = {
        let mut pauses = RENAME_PAUSES.lock().unwrap();
        let i = pauses.iter().position(|(path, ..)| path == to);
        i.map(|i| pauses.remove(i))
    };
    if let Some((_, began, go_on)) = pause {
        let _ = began.send(());
        let _ = go_on.recv();
    }
}

/// Drops `fut` with a thread halfway through its `rename` to `to`, which goes on a moment later,
/// and returns what `look` sees right after the drop.
pub(crate) fn drop_during_its_rename<T: std::fmt::Debug, R>(
    fut: impl Future<Output = T>,
    to: &Path,
    look: impl FnOnce() -> R,
) -> R {
    let (began, has_begun) = tokio::sync::oneshot::channel();
    let (go_on, wait) = std::sync::mpsc::channel::<()>();
    RENAME_PAUSES
        .lock()
        .unwrap()
        .push((to.to_path_buf(), began, wait));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let mut fut = Box::pin(fut);
        tokio::select! {
            output = &mut fut => panic!("it ended without the pause: {output:?}"),
            began = has_begun => began.unwrap(),
        }
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(go_on);
        });
        drop(fut);
        look()
    })
}
