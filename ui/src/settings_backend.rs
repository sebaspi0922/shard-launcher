//! Settings against the core and the system (replaces `api/settings.rs`, `api/java.rs`,
//! `api/ui_prefs.rs` and the Flutter plugins `launch_at_startup` and `file_selector`).
//! Each action is a tokio task that delivers its result with `settings::post`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::backend::{Backend, Saving, both_cases};
use crate::errors::Failure;
use crate::i18n::Lang;
use crate::prefs::BACKGROUNDS_DIR;
use crate::settings::{self, Fields, Java, SettingsActions, Values};

/// Supported background extensions and maximum size (like the bridge).
const BACKGROUND_EXTENSIONS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];
const MAX_BACKGROUND_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone)]
pub struct CoreSettings {
    pub backend: Backend,
    pub lang: Lang,
    /// Saves one at a time, always with the latest values: this way an old write cannot finish
    /// after a new one. Reads also wait for their turn.
    writer: Arc<tokio::sync::Mutex<()>>,
    pending: Arc<Mutex<Option<(u64, Values, Fields)>>>,
}

impl CoreSettings {
    pub fn new(backend: Backend, lang: impl Into<Lang>) -> Self {
        Self {
            backend,
            lang: lang.into(),
            writer: Arc::default(),
            pending: Arc::default(),
        }
    }
}

/// `Error::Io` with the path that failed.
fn io(path: &Path) -> impl FnOnce(std::io::Error) -> lcore::Error {
    let path = path.to_owned();
    move |source| lcore::Error::Io { path, source }
}

/// Did [`copy_background`] make this file (`fondo-<ms>.<ext>`, `fondo-<ms>-<n>.<ext>` or their
/// `.tmp`)? `fondo-1.png` is someone's photo: the milliseconds have 13 digits.
fn is_background_copy(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    let stem = match ext {
        "tmp" => stem.strip_prefix(".fondo-"),
        _ if BACKGROUND_EXTENSIONS.contains(&ext) => stem.strip_prefix("fondo-"),
        _ => None,
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    stem.is_some_and(|s| {
        let (ms, n) = s.split_once('-').unwrap_or((s, "0"));
        ms.len() >= 13 && digits(ms) && digits(n)
    })
}

fn check_size(src: &Path) -> lcore::Result<()> {
    let meta = fs::metadata(src).map_err(io(src))?;
    if !meta.is_file() || meta.len() > MAX_BACKGROUND_BYTES {
        return Err(lcore::Error::InvalidInput(format!(
            "invalid or too large image: {}",
            src.display()
        )));
    }
    Ok(())
}

/// Copies a chosen image to `<datos>/backgrounds/` (deletes its older copies there) and
/// returns the path of the copy (`copy_background` of the bridge). Invalid format or size
/// give `InvalidInput`; disk failures give `Io`.
pub fn copy_background(src: &Path, dir: &Path) -> lcore::Result<PathBuf> {
    let ext = src
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|e| BACKGROUND_EXTENSIONS.contains(&e.as_str()))
        .ok_or_else(|| {
            lcore::Error::InvalidInput(format!("unsupported image format: {}", src.display()))
        })?;
    check_size(src)?;
    fs::create_dir_all(dir).map_err(io(dir))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    // New name even if the clock has not advanced (Windows goes in jumps of ~15 ms): this way
    // the path changes and the UI reads the image again.
    let (mut n, mut dest) = (0u32, dir.join(format!("fondo-{stamp}.{ext}")));
    while dest.exists() {
        n += 1;
        dest = dir.join(format!("fondo-{stamp}-{n}.{ext}"));
    }
    let tmp = dir.join(format!(".fondo-{stamp}-{n}.tmp"));
    // Open before creating the copy: this way each error carries its path.
    let mut from = fs::File::open(src).map_err(io(src))?;
    let mut to = fs::File::create(&tmp).map_err(io(&tmp))?;
    let copied = std::io::copy(&mut from, &mut to).map_err(io(&tmp));
    drop(to);
    copied
        .and_then(|_| fs::rename(&tmp, &dest).map_err(io(&dest)))
        .inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })?;
    // The person's own photos stay. So does the background that `ui.json` names: the new path is
    // saved later, and if Shard dies before that, it is still the one in use.
    let in_use = dir
        .parent()
        .and_then(|root| crate::prefs::load(root, || false).background_path);
    let keep = [Some(dest.as_path()), in_use.as_deref()].map(|p| p.and_then(Path::file_name));
    if let Ok(entries) = fs::read_dir(dir) {
        for e in entries.flatten() {
            let (name, p) = (e.file_name(), e.path());
            let own = name.to_str().is_some_and(is_background_copy);
            if own && !keep.contains(&Some(name.as_os_str())) && p.is_file() {
                let _ = fs::remove_file(&p);
            }
        }
    }
    Ok(dest)
}

/// Copies the image that the person chose, if Shard can show it: a HEIC photo renamed to .jpg would
/// take the place of the background and nothing would be seen.
pub fn import_background(src: &Path, dir: &Path) -> lcore::Result<PathBuf> {
    use image::ImageError;
    // Before decoding it, which reads the whole file.
    check_size(src)?;
    match crate::backdrop::open_photo(src) {
        // The copy says it better if it is the disk that fails. A file that is cut is not that.
        Err(ImageError::IoError(e)) if e.kind() != std::io::ErrorKind::UnexpectedEof => {}
        Err(e) => {
            return Err(lcore::Error::InvalidInput(format!(
                "unreadable image {}: {e}",
                src.display()
            )));
        }
        Ok(_) => {}
    }
    copy_background(src, dir)
}

/// Executable as it goes in the Windows registry value: a path with spaces
/// (`C:\Program Files\…`) in quotes; otherwise it would split in two.
pub fn registry_exe(exe: &str) -> String {
    if exe.contains(' ') {
        format!("\"{exe}\"")
    } else {
        exe.to_owned()
    }
}

/// The same for an argument: a `\` at its end, as in `\\server\my share\`, goes twice, or it would
/// make the quote part of the argument.
pub fn registry_arg(arg: &str) -> String {
    let end = arg.len() - arg.trim_end_matches('\\').len();
    if arg.contains(' ') {
        format!("\"{arg}{}\"", "\\".repeat(end))
    } else {
        arg.to_owned()
    }
}

/// `root` for the autostart (without a separator at the end), if it is not the folder that Shard
/// opens on its own: one from `--data-dir` or from a variable that the session may not have.
fn own_data_dir(root: &Path) -> Option<PathBuf> {
    let usual = lcore::paths::host_data_dir().map(|d| d.join(lcore::paths::APP_ID));
    (Some(root) != usual.as_deref()).then(|| root.components().collect())
}

/// Autostart with the session on Windows (registry) and macOS (LaunchAgent), with
/// `--background`. On Linux `autostart_linux` handles it (XDG directory, escaped `Exec` and
/// `Icon=`).
#[cfg(not(target_os = "linux"))]
fn autostart(data_dir: Option<&Path>) -> Result<auto_launch::AutoLaunch, String> {
    autostart_for(
        &std::env::current_exe()
            .map_err(|e| e.to_string())?
            .display()
            .to_string(),
        data_dir.map(|d| d.display().to_string()).as_deref(),
    )
}

/// The autostart of `exe` with its data folder, if it is not the usual one (`build()` touches
/// neither the registry nor the LaunchAgent).
/// Separate from `autostart` so it can be tested with any path.
#[cfg(not(target_os = "linux"))]
pub fn autostart_for(exe: &str, data_dir: Option<&str>) -> Result<auto_launch::AutoLaunch, String> {
    // On macOS the path goes as is (the LaunchAgent stores it separately).
    let path = if cfg!(windows) {
        registry_exe(exe)
    } else {
        exe.to_owned()
    };
    let mut args = Vec::new();
    if let Some(dir) = data_dir {
        args.push("--data-dir".to_owned());
        args.push(if cfg!(windows) {
            registry_arg(dir)
        } else {
            // `auto-launch` writes it into the XML of the LaunchAgent as is.
            dir.replace('&', "&amp;").replace('<', "&lt;")
        });
    }
    args.push("--background".to_owned());
    auto_launch::AutoLaunchBuilder::new()
        .set_app_name("Shard")
        .set_app_path(&path)
        .set_args(&args)
        .build()
        .map_err(|e| e.to_string())
}

/// Program of a value that [`autostart_for`] left in the Windows registry.
pub fn registry_program(value: &str) -> &str {
    match value.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next(),
        None => value.split(" --").next(),
    }
    .unwrap_or_default()
}

/// Programs that open at login, for the system and for the person.
#[cfg(windows)]
fn autostart_programs() -> Vec<PathBuf> {
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
    };
    use windows_sys::w;
    [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER]
        .into_iter()
        .filter_map(|root| {
            let mut value = vec![0u16; 4096];
            let mut bytes = (value.len() * 2) as u32;
            // SAFETY: the names end in zero and `bytes` is the size of `value`.
            let code = unsafe {
                RegGetValueW(
                    root,
                    w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run"),
                    w!("Shard"),
                    RRF_RT_REG_SZ,
                    std::ptr::null_mut(),
                    value.as_mut_ptr().cast(),
                    &mut bytes,
                )
            };
            let end = value.iter().position(|c| *c == 0)?;
            (code == 0).then(|| registry_program(&String::from_utf16_lossy(&value[..end])).into())
        })
        .collect()
}

/// Program of the LaunchAgent that `auto-launch` writes.
#[cfg(target_os = "macos")]
fn autostart_programs() -> Vec<PathBuf> {
    let program = || {
        let file = std::env::home_dir()?.join("Library/LaunchAgents/Shard.plist");
        let text = fs::read_to_string(file).ok()?;
        let (_, args) = text.split_once("<key>ProgramArguments</key>")?;
        let (_, first) = args.split_once("<string>")?;
        Some(first.split_once("</string>")?.0.into())
    };
    program().into_iter().collect()
}

/// Is autostart enabled? Not if the Shard it would open is gone (one that was in another folder).
#[cfg(not(target_os = "linux"))]
fn autostart_is_enabled() -> Result<bool, String> {
    let on = autostart(None)?.is_enabled().map_err(|e| e.to_string())?;
    let programs = autostart_programs();
    Ok(on && (programs.is_empty() || programs.iter().any(|p| p.exists())))
}

#[cfg(not(target_os = "linux"))]
fn autostart_set(on: bool, data_dir: Option<&Path>) -> lcore::Result<bool> {
    let set = || -> Result<bool, String> {
        let a = autostart(data_dir)?;
        if on { a.enable() } else { a.disable() }.map_err(|e| e.to_string())?;
        a.is_enabled().map_err(|e| e.to_string())
    };
    set().map_err(|e| lcore::Error::InvalidInput(format!("autoarranque: {e}")))
}

#[cfg(target_os = "linux")]
use crate::autostart_linux::{is_enabled as autostart_is_enabled, set as autostart_set};

impl SettingsActions for CoreSettings {
    fn load(&self, req: u64) {
        let (core, writer) = (self.backend.core.clone(), self.writer.clone());
        self.backend.rt.spawn(async move {
            // In the same turn as the saves: a read requested after a save does not read the disk
            // before it is written.
            let _turn = writer.lock().await;
            let v = Values::from_core(&core.settings().await);
            settings::post(move |s| s.loaded(req, Ok(v)));
        });
    }

    fn save(&self, values: &Values, fields: Fields, seq: u64) {
        {
            // A new save replaces the one not yet written: the UI already considered that one sent
            // and does not resend it, so its fields go with this one.
            let mut pending = self.pending.lock().expect("ajustes pendientes");
            let fields = pending.as_ref().map_or(fields, |(_, _, f)| f.union(fields));
            *pending = Some((seq, values.clone(), fields));
        }
        let (backend, lang, writer, pending) = (
            self.backend.clone(),
            self.lang.clone(),
            self.writer.clone(),
            self.pending.clone(),
        );
        let saving = Saving::start();
        self.backend.rt.spawn(async move {
            let _saving = saving;
            let _turn = writer.lock().await;
            let Some((seq, v, fields)) = pending.lock().expect("ajustes pendientes").take() else {
                return;
            };
            let r = backend
                .core
                .update_settings(|s| v.apply(s, fields))
                .await
                .map(|s| Values::from_core(&s))
                .map_err(|e| Failure::new(&lang.get(), &e));
            // Another channel offers other versions: what was offered may no longer apply.
            let recheck = r.is_ok() && fields.has(Fields::UPDATE_CHANNEL);
            settings::post(move |s| s.saved(seq, r));
            if recheck {
                backend.forget_update();
                check_update_now(backend);
            }
        });
    }

    fn list_java(&self) {
        let (core, lang) = (self.backend.core.clone(), self.lang.clone());
        self.backend.rt.spawn(async move {
            let r = core
                .list_java()
                .await
                .map(|l| l.into_iter().map(Java::from).collect())
                .map_err(|e| Failure::new(&lang.get(), &e));
            settings::post(move |s| s.java_listed(r));
        });
    }

    fn install_java(&self, major: u32, task_id: u64) {
        let (core, lang) = (self.backend.core.clone(), self.lang.clone());
        self.backend.rt.spawn(async move {
            let r = core
                .install_java_task(major, task_id)
                .await
                .map(Java::from)
                .map_err(|e| Failure::new(&lang.get(), &e));
            settings::post(move |s| s.java_installed(major, r));
        });
    }

    fn autostart_supported(&self) -> bool {
        #[cfg(target_os = "linux")]
        return true;
        #[cfg(not(target_os = "linux"))]
        auto_launch::AutoLaunch::is_support()
    }

    fn load_autostart(&self) {
        self.backend.rt.spawn_blocking(|| {
            let on = autostart_is_enabled().unwrap_or_else(|e| {
                tracing::warn!(error = %e, "no se pudo leer el autoarranque");
                false
            });
            settings::post(move |s| s.autostart_loaded(on));
        });
    }

    fn set_autostart(&self, on: bool) {
        let lang = self.lang.clone();
        let data_dir = own_data_dir(self.backend.core.paths().root());
        self.backend.rt.spawn_blocking(move || {
            let r =
                autostart_set(on, data_dir.as_deref()).map_err(|e| Failure::new(&lang.get(), &e));
            settings::post(move |s| s.autostart_set(r));
        });
    }

    fn save_prefs(&self, prefs: &crate::prefs::UiPrefs) {
        self.backend.save_ui_prefs(prefs);
    }

    fn pick_background(&self) {
        let dir = self.backend.core.paths().root().join(BACKGROUNDS_DIR);
        let lang = self.lang.clone();
        let label = crate::i18n::text(&lang.get(), "appearanceImages");
        self.backend.rt.spawn(async move {
            let picked = rfd::AsyncFileDialog::new()
                .add_filter(label, &both_cases(&BACKGROUND_EXTENSIONS))
                .pick_file()
                .await;
            let Some(file) = picked else {
                settings::post(|s| s.background_imported(Ok(None)));
                return;
            };
            let src = file.path().to_owned();
            let r = tokio::task::spawn_blocking(move || import_background(&src, &dir))
                .await
                .unwrap_or_else(|e| Err(lcore::Error::InvalidInput(e.to_string())))
                .map(Some)
                .map_err(|e| Failure::new(&lang.get(), &e));
            settings::post(move |s| s.background_imported(r));
        });
    }

    fn image_accent(&self, path: &Path) {
        self.backend.image_accent(path.to_owned());
    }

    fn copy_text(&self, text: &str) -> bool {
        crate::clipboard::copy_text(text)
    }

    fn check_update(&self) {
        check_update_now(self.backend.clone());
    }
}

/// «Buscar» ("Check"): in Installing or Ready it is not queried, the result would be
/// discarded.
fn check_update_now(b: crate::backend::Backend) {
    crate::backend::post(move |c| {
        if c.update_checking() {
            let rt = b.rt.clone();
            rt.spawn(async move { b.check_update(true).await });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_of_the_windows_registry_is_the_one_that_was_written() {
        for exe in [
            r"C:\Shard\shard-ui.exe",
            r"C:\Program Files\Shard\shard-ui.exe",
        ] {
            let value = format!("{} --background", registry_exe(exe));
            assert_eq!(registry_program(&value), exe);
        }
        // Earlier versions wrote it without quotes.
        let old = r"C:\Program Files\Shard\shard-ui.exe";
        assert_eq!(registry_program(&format!("{old} --background")), old);
    }

    #[test]
    fn copia_el_fondo_y_borra_el_anterior() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("foto.PNG");
        fs::write(&src, b"x").unwrap();
        let out = dir.path().join("backgrounds");
        let first = copy_background(&src, &out).unwrap();
        let second = copy_background(&src, &out).unwrap();
        assert_ne!(first, second, "cada fondo tiene una ruta nueva");
        assert!(
            second.exists() && !first.exists(),
            "solo queda el último fondo"
        );
        assert_eq!(second.extension().unwrap(), "png");
        assert_eq!(
            copy_background(&dir.path().join("a.gif"), &out)
                .unwrap_err()
                .kind(),
            "invalid_input"
        );
    }

    /// Cut between copying the photo and saving its path, `ui.json` still names the old one.
    #[test]
    fn the_background_that_ui_json_names_outlives_the_copy_of_the_next_one() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("beach.png");
        fs::write(&src, b"x").unwrap();
        let out = dir.path().join("backgrounds");
        let save = |path: &Path| {
            let p = crate::prefs::UiPrefs {
                background_path: Some(path.to_owned()),
                ..Default::default()
            };
            crate::prefs::save(dir.path(), &p).unwrap();
        };
        let first = copy_background(&src, &out).unwrap();
        save(&first);
        let second = copy_background(&src, &out).unwrap();
        assert!(first.exists(), "the background in use is gone");
        // Once the new one is saved, the next copy takes the old one away.
        save(&second);
        copy_background(&src, &out).unwrap();
        assert_eq!((first.exists(), second.exists()), (false, true));
    }

    /// Half a photo on a full disk takes the space that was left, and one more on each try.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_background_that_cannot_be_copied_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        // It opens like any file, and reading it fails: the copy breaks once it has started.
        let src = dir.path().join("beach.png");
        std::os::unix::fs::symlink("/proc/self/mem", &src).unwrap();
        let out = dir.path().join("backgrounds");
        assert_eq!(copy_background(&src, &out).unwrap_err().kind(), "io");
        let left: Vec<_> = fs::read_dir(&out)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    /// A camera names its photos IMG_2041.JPG, and on Linux the chooser tells it from .jpg.
    #[test]
    fn the_chooser_shows_the_photos_in_capitals() {
        let shown = both_cases(&BACKGROUND_EXTENSIONS);
        for ext in ["png", "PNG", "jpg", "JPG", "jpeg", "JPEG", "webp", "WEBP"] {
            assert!(shown.iter().any(|e| e == ext), "{ext} is not in {shown:?}");
        }
    }

    /// Someone may keep their photos in that folder: only the copies are Shard's to delete.
    #[test]
    fn choosing_a_background_leaves_the_photos_of_the_person() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("backgrounds");
        fs::create_dir(&out).unwrap();
        let photos = [
            "wedding.jpg",
            "trip.png",
            "fondo-1.png",
            "fondo-2024-05.jpg",
        ];
        let leftovers = ["fondo-1798054889029-2.webp", ".fondo-1798054889029-0.tmp"];
        for f in photos.iter().chain(&leftovers) {
            fs::write(out.join(f), f).unwrap();
        }
        copy_background(&out.join("wedding.jpg"), &out).unwrap();
        assert_eq!(photos.map(|f| out.join(f).exists()), [true; 4]);
        assert_eq!(leftovers.map(|f| out.join(f).exists()), [false; 2]);
    }

    /// A damaged photo, or a HEIC one with the name of a JPEG: there is nothing to show.
    #[test]
    fn a_file_that_is_not_an_image_is_not_a_background() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("backgrounds");
        let src = dir.path().join("phone.png");
        let kind = || import_background(&src, &out).map_err(|e| e.kind());
        assert_eq!(kind(), Err("io"), "it is not there");
        image::RgbImage::new(64, 64).save(&src).unwrap();
        let png = fs::read(&src).unwrap();
        let bad: [&[u8]; 3] = [
            b"\0\0\0\x18ftypheic\0\0\0\0mif1heic",
            &png[..png.len() / 2],
            b"",
        ];
        for bytes in bad {
            fs::write(&src, bytes).unwrap();
            assert_eq!(kind(), Err("invalid_input"), "{} bytes", bytes.len());
            let copies = fs::read_dir(&out).map_or(0, |d| d.count());
            assert_eq!(copies, 0, "no copy is left");
        }
        // Too big: it is said before reading it whole.
        fs::write(&src, b"not a photo").unwrap();
        let big = fs::File::options().write(true).open(&src).unwrap();
        big.set_len(MAX_BACKGROUND_BYTES + 1).unwrap();
        let said = import_background(&src, &out).unwrap_err().to_string();
        assert!(said.contains("too large"), "{said}");
        fs::write(&src, &png).unwrap();
        let copy = import_background(&src, &out).unwrap();
        assert_eq!(fs::read(copy).unwrap(), png);
    }

    #[test]
    fn un_fallo_de_disco_al_copiar_el_fondo_es_de_e_s() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("foto.png");
        fs::write(&src, b"x").unwrap();
        // The destination folder is a file: creating it fails.
        let out = dir.path().join("backgrounds");
        fs::write(&out, b"").unwrap();
        let e = copy_background(&src, &out).unwrap_err();
        assert_eq!(e.kind(), "io", "{e}");
        assert!(e.to_string().contains("backgrounds"), "{e}");
        // A source that does not exist: it is also an I/O error, with its path.
        let e = copy_background(&dir.path().join("no.png"), &dir.path().join("b2")).unwrap_err();
        assert_eq!(e.kind(), "io", "{e}");
        assert!(e.to_string().contains("no.png"), "{e}");
    }

    struct SinAcciones;

    impl crate::controller::Actions for SinAcciones {
        fn play(&self, _: &str) {}
    }

    /// Runs the event loop until `cond` holds or `ms` pass; returns whether it held.
    fn correr(ms: u64, cond: impl Fn() -> bool + 'static) -> bool {
        use std::cell::Cell;
        use std::rc::Rc;
        use std::time::{Duration, Instant};
        let fin = Instant::now() + Duration::from_millis(ms);
        let (ok, hecho) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
        let (ok2, hecho2) = (ok.clone(), hecho.clone());
        let timer = slint::Timer::default();
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(5),
            move || {
                // A single `quit` per wait (the timer may fire again).
                if hecho2.get() {
                    return;
                }
                ok2.set(cond());
                if ok2.get() || Instant::now() > fin {
                    hecho2.set(true);
                    let _ = slint::quit_event_loop();
                }
            },
        );
        while !hecho.get() {
            slint::run_event_loop().unwrap();
        }
        ok.get()
    }

    /// It has a window, and the Slint platform is single-threaded: the fixed case and the property
    /// run one after the other here.
    #[test]
    fn la_lectura_espera_a_los_guardados_en_curso() {
        la_lectura_espera_a_los_guardados_en_curso_fijo();
        lecturas_y_guardados_en_cualquier_orden_convergen_al_ultimo_guardado();
    }

    /// Slint test platform, temporary folder and a real core without network, in a
    /// single-threaded runtime: tasks start in the order they are launched.
    fn entorno() -> (tempfile::TempDir, tokio::runtime::Runtime, lcore::Core) {
        let _ =
            slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
                i_slint_backend_testing::TestingBackendOptions {
                    mock_time: false,
                    threading: true,
                    renderer_name: Some("software".into()),
                },
            )));
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let core = rt
            .block_on(lcore::Core::open(lcore::Options {
                data_dir: Some(dir.path().join("datos")),
                offline: true,
                secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
                ..Default::default()
            }))
            .unwrap();
        (dir, rt, core)
    }

    /// A read requested after a save waits for it to be written: with the write turn taken
    /// nothing is published, and when it is released the first read that reaches the screen
    /// already carries what was saved.
    fn la_lectura_espera_a_los_guardados_en_curso_fijo() {
        use std::cell::Cell;
        use std::rc::Rc;

        use slint::ComponentHandle;

        use crate::controller::Controller;
        use crate::settings::Settings;
        use crate::{LoadState, MainWindow, SettingsState};

        let (_dir, rt, core) = entorno();
        let acciones = CoreSettings::new(Backend::new(core.clone(), rt.handle().clone()), "es");
        let ui = MainWindow::new().unwrap();
        let ctl = Controller::new(&ui, "es", Box::new(|| 0), Box::new(SinAcciones));
        let settings = Settings::new(&ui, ctl, Box::new(acciones.clone()), 16384, "", "0.1.0");
        let antes = Values::from_core(&rt.block_on(core.settings()));
        let mut nuevo = antes.clone();
        nuevo.memory_mb = antes.memory_mb + 1024;

        let turno = acciones.writer.clone().try_lock_owned().unwrap();
        acciones.save(&nuevo, Fields::MEMORY, 1);
        settings.open();
        // Memory that the screen showed with the first published read.
        let primera = Rc::new(Cell::new(None));
        let (w, p) = (ui.as_weak(), primera.clone());
        let leido = Rc::new(move || {
            let ui = w.unwrap();
            let st = ui.global::<SettingsState>();
            if st.get_state() == LoadState::Loading {
                return false;
            }
            if p.get().is_none() {
                p.set(Some(st.get_memory_mb() as u32));
            }
            true
        });
        let l = leido.clone();
        let con_turno = correr(300, move || l());
        drop(turno);
        assert!(correr(10_000, move || leido()), "la lectura no llegó");
        assert_eq!(
            (con_turno, primera.get()),
            (false, Some(nuevo.memory_mb)),
            "la lectura no espera al guardado (antes había {} MB)",
            antes.memory_mb
        );
    }

    /// What the person does in Settings without waiting for anything.
    #[derive(Debug, Clone, Copy)]
    enum Paso {
        /// Enters (or re-enters) Settings: requests a read.
        Abrir,
        /// Saves another memory value.
        Memoria,
        /// Saves the automatic updates checkbox inverted.
        Actualizaciones,
    }

    /// Only what the person sees of the settings that the steps change.
    type Visto = (u32, bool);

    /// Settings `Acciones` that only passes to the core what changes the disk (without looking
    /// for Java or reading the system autostart).
    struct SoloDisco(CoreSettings);

    impl SettingsActions for SoloDisco {
        fn load(&self, req: u64) {
            self.0.load(req);
        }
        fn save(&self, values: &Values, fields: Fields, seq: u64) {
            self.0.save(values, fields, seq);
        }
        fn list_java(&self) {}
        fn install_java(&self, _: u32, _: u64) {}
        fn load_autostart(&self) {}
        fn set_autostart(&self, _: bool) {}
        fn save_prefs(&self, _: &crate::prefs::UiPrefs) {}
        fn pick_background(&self) {}
        fn image_accent(&self, _: &Path) {}
        fn copy_text(&self, _: &str) -> bool {
            true
        }
        fn check_update(&self) {}
    }

    fn visto(ui: &crate::MainWindow) -> Visto {
        use slint::ComponentHandle;
        let st = ui.global::<crate::SettingsState>();
        (st.get_memory_mb() as u32, st.get_auto_updates())
    }

    /// One case: the steps are launched back to back with the write turn held and then it is
    /// released. What is seen ends up being what applying the saves in order gives, and a read
    /// requested after a save is not published while the save waits for its turn.
    fn caso(
        rt: &tokio::runtime::Runtime,
        core: &lcore::Core,
        acciones: &CoreSettings,
        reposo: usize,
        pasos: &[Paso],
    ) -> Result<(), proptest::test_runner::TestCaseError> {
        use std::sync::atomic::{AtomicBool, Ordering};

        use proptest::{prop_assert, prop_assert_eq};
        use slint::ComponentHandle;

        use crate::controller::Controller;
        use crate::settings::Settings;
        use crate::{LoadState, MainWindow, SettingsState};

        let ui = MainWindow::new().unwrap();
        let ctl = Controller::new(&ui, "es", Box::new(|| 0), Box::new(SinAcciones));
        let settings = Settings::new(
            &ui,
            ctl,
            Box::new(SoloDisco(acciones.clone())),
            16384,
            "",
            "0.1.0",
        );
        let en_disco = |core: &lcore::Core| {
            let v = Values::from_core(&rt.block_on(core.settings()));
            (v.memory_mb, v.check_updates)
        };
        // What the screen (and then the disk) would have applying the steps in series, with the
        // full values as Settings sends them.
        let mut actual = Values::from_core(&rt.block_on(core.settings()));
        let inicial = (actual.memory_mb, actual.check_updates);

        let turno = acciones.writer.clone().try_lock_owned().unwrap();
        let (mut guardados, mut abierto_tras_guardar, mut abierto) = (0u64, false, false);
        for paso in pasos {
            match paso {
                Paso::Abrir => {
                    settings.open();
                    abierto = true;
                    abierto_tras_guardar |= guardados > 0;
                }
                Paso::Memoria => {
                    guardados += 1;
                    actual.memory_mb = if actual.memory_mb == 4096 { 6144 } else { 4096 };
                    acciones.save(&actual, Fields::MEMORY, guardados);
                }
                Paso::Actualizaciones => {
                    guardados += 1;
                    actual.check_updates = !actual.check_updates;
                    acciones.save(&actual, Fields::CHECK_UPDATES, guardados);
                }
            }
        }
        let final_esperado = (actual.memory_mb, actual.check_updates);

        // With the turn taken the save has not been written: a read requested after it cannot
        // publish anything (it would be the previous value).
        let w = ui.as_weak();
        let publicado = correr(40, move || {
            w.unwrap().global::<SettingsState>().get_state() != LoadState::Loading
        });
        if abierto_tras_guardar {
            prop_assert!(
                !publicado,
                "lectura publicada con el turno tomado tras {:?} (el disco tenía {:?})",
                pasos,
                inicial
            );
        }

        drop(turno);
        // All tasks finished and everything they published, delivered.
        let limite = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while rt.metrics().num_alive_tasks() > reposo {
            assert!(std::time::Instant::now() < limite, "el runtime no termina");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let hecho = Arc::new(AtomicBool::new(false));
        let h = hecho.clone();
        settings::post(move |_| h.store(true, Ordering::SeqCst));
        assert!(
            correr(10_000, move || hecho.load(Ordering::SeqCst)),
            "no se entregó lo publicado"
        );

        prop_assert_eq!(en_disco(core), final_esperado, "disco tras {:?}", pasos);
        if abierto {
            let listo = ui.global::<SettingsState>().get_state() == LoadState::Ready;
            prop_assert_eq!(
                (listo, visto(&ui)),
                (true, final_esperado),
                "pantalla tras {:?}",
                pasos
            );
        }
        Ok(())
    }

    /// For any mix of saves and reads launched without waiting, what is published on screen
    /// converges to the last save: a read requested after a save waits for its turn and never
    /// publishes the previous value, and what is written to disk is what applying them in
    /// series gives.
    fn lecturas_y_guardados_en_cualquier_orden_convergen_al_ultimo_guardado() {
        use proptest::prelude::*;
        use proptest::test_runner::{Config, RngSeed, TestError, TestRunner};

        let (_dir, rt, core) = entorno();
        let acciones = CoreSettings::new(Backend::new(core.clone(), rt.handle().clone()), "es");
        let reposo = rt.metrics().num_alive_tasks();
        let paso = prop_oneof![3 => Just(Paso::Abrir), 2 => Just(Paso::Memoria), 2 => Just(Paso::Actualizaciones)];
        // Fixed seed and no persistence: deterministic CI.
        let config = Config {
            cases: 24,
            rng_seed: RngSeed::Fixed(0x53_4841_5244),
            failure_persistence: None,
            ..Config::default()
        };
        let r = TestRunner::new(config).run(&prop::collection::vec(paso, 1..10), |pasos| {
            caso(&rt, &core, &acciones, reposo, &pasos)
        });
        match r {
            Ok(()) => {}
            Err(TestError::Fail(why, entrada)) => panic!("{why}\nentrada mínima: {entrada:?}"),
            Err(e) => panic!("{e}"),
        }
    }
}
