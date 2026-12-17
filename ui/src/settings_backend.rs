//! Ajustes contra el núcleo y el sistema (sustituye a `api/settings.rs`,
//! `api/java.rs`, `api/ui_prefs.rs` y a los plugins `launch_at_startup` y
//! `file_selector` de Flutter). Cada acción es una tarea de tokio que entrega
//! su resultado con `settings::post`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::backend::Backend;
use crate::errors::Failure;
use crate::settings::{self, Fields, Java, SettingsActions, Values};

/// Extensiones de fondo admitidas y tamaño máximo (como el bridge).
const BACKGROUND_EXTENSIONS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];
const MAX_BACKGROUND_BYTES: u64 = 64 * 1024 * 1024;
const BACKGROUNDS_DIR: &str = "backgrounds";

#[derive(Clone)]
pub struct CoreSettings {
    pub backend: Backend,
    pub lang: String,
    /// Guardados de uno en uno, siempre con los últimos valores: así una
    /// escritura vieja no puede terminar después de una nueva. Las lecturas
    /// también esperan su turno.
    writer: Arc<tokio::sync::Mutex<()>>,
    pending: Arc<Mutex<Option<(u64, Values, Fields)>>>,
}

impl CoreSettings {
    pub fn new(backend: Backend, lang: &str) -> Self {
        Self {
            backend,
            lang: lang.to_owned(),
            writer: Arc::default(),
            pending: Arc::default(),
        }
    }
}

/// `Error::Io` con la ruta que falló.
fn io(path: &Path) -> impl FnOnce(std::io::Error) -> lcore::Error {
    let path = path.to_owned();
    move |source| lcore::Error::Io { path, source }
}

/// Copia una imagen elegida a `<datos>/backgrounds/` (borra el fondo
/// anterior) y devuelve la ruta de la copia (`copy_background` del bridge).
/// Formato o tamaño no válidos dan `InvalidInput`; los fallos de disco, `Io`.
pub fn copy_background(src: &Path, dir: &Path) -> lcore::Result<PathBuf> {
    let ext = src
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|e| BACKGROUND_EXTENSIONS.contains(&e.as_str()))
        .ok_or_else(|| {
            lcore::Error::InvalidInput(format!("formato de imagen no admitido: {}", src.display()))
        })?;
    let meta = fs::metadata(src).map_err(io(src))?;
    if !meta.is_file() || meta.len() > MAX_BACKGROUND_BYTES {
        return Err(lcore::Error::InvalidInput(format!(
            "imagen no válida o demasiado grande: {}",
            src.display()
        )));
    }
    fs::create_dir_all(dir).map_err(io(dir))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    // Nombre nuevo aunque el reloj no haya avanzado (Windows va a saltos de
    // ~15 ms): así la ruta cambia y la UI vuelve a leer la imagen.
    let (mut n, mut dest) = (0u32, dir.join(format!("fondo-{stamp}.{ext}")));
    while dest.exists() {
        n += 1;
        dest = dir.join(format!("fondo-{stamp}-{n}.{ext}"));
    }
    let tmp = dir.join(format!(".fondo-{stamp}-{n}.tmp"));
    // Abrir antes de crear la copia: así cada error lleva su ruta.
    let mut from = fs::File::open(src).map_err(io(src))?;
    let mut to = fs::File::create(&tmp).map_err(io(&tmp))?;
    std::io::copy(&mut from, &mut to).map_err(io(&tmp))?;
    drop(to);
    fs::rename(&tmp, &dest).map_err(io(&dest))?;
    // Solo se conserva el fondo actual.
    if let Ok(entries) = fs::read_dir(dir) {
        for p in entries.flatten().map(|e| e.path()) {
            if p != dest && p.is_file() {
                let _ = fs::remove_file(&p);
            }
        }
    }
    Ok(dest)
}

/// Ejecutable como va en el valor del registro de Windows: una ruta con
/// espacios (`C:\Program Files\…`) entre comillas; si no, partiría en dos.
pub fn registry_exe(exe: &str) -> String {
    if exe.contains(' ') {
        format!("\"{exe}\"")
    } else {
        exe.to_owned()
    }
}

/// Autoarranque con la sesión en Windows (registro) y macOS (LaunchAgent), con
/// `--background`. En Linux lo lleva `autostart_linux` (directorio XDG,
/// `Exec` escapado e `Icon=`).
#[cfg(not(target_os = "linux"))]
fn autostart() -> Result<auto_launch::AutoLaunch, String> {
    autostart_for(
        &std::env::current_exe()
            .map_err(|e| e.to_string())?
            .display()
            .to_string(),
    )
}

/// El autoarranque de `exe` (`build()` no toca el registro ni el LaunchAgent).
/// Separado de `autostart` para poder probarlo con una ruta cualquiera.
#[cfg(not(target_os = "linux"))]
pub fn autostart_for(exe: &str) -> Result<auto_launch::AutoLaunch, String> {
    // En macOS la ruta va tal cual (el LaunchAgent la guarda aparte).
    let path = if cfg!(windows) {
        registry_exe(exe)
    } else {
        exe.to_owned()
    };
    auto_launch::AutoLaunchBuilder::new()
        .set_app_name("Shard")
        .set_app_path(&path)
        .set_args(&["--background"])
        .build()
        .map_err(|e| e.to_string())
}

#[cfg(not(target_os = "linux"))]
fn autostart_is_enabled() -> Result<bool, String> {
    autostart()?.is_enabled().map_err(|e| e.to_string())
}

#[cfg(not(target_os = "linux"))]
fn autostart_set(on: bool) -> lcore::Result<bool> {
    let set = || -> Result<bool, String> {
        let a = autostart()?;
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
            // En el mismo turno que los guardados: una lectura pedida después
            // de un guardado no lee el disco antes de que se escriba.
            let _turn = writer.lock().await;
            let v = Values::from_core(&core.settings().await);
            settings::post(move |s| s.loaded(req, Ok(v)));
        });
    }

    fn save(&self, values: &Values, fields: Fields, seq: u64) {
        {
            // Un guardado nuevo reemplaza al que aún no se escribió: la UI ya
            // dio aquel por enviado y no lo reenvía, así que sus campos van
            // con este.
            let mut pending = self.pending.lock().expect("ajustes pendientes");
            let fields = pending.as_ref().map_or(fields, |(_, _, f)| f.union(fields));
            *pending = Some((seq, values.clone(), fields));
        }
        let (core, lang, writer, pending) = (
            self.backend.core.clone(),
            self.lang.clone(),
            self.writer.clone(),
            self.pending.clone(),
        );
        self.backend.rt.spawn(async move {
            let _turn = writer.lock().await;
            let Some((seq, v, fields)) = pending.lock().expect("ajustes pendientes").take() else {
                return;
            };
            let r = core
                .update_settings(|s| v.apply(s, fields))
                .await
                .map(|s| Values::from_core(&s))
                .map_err(|e| Failure::new(&lang, &e));
            settings::post(move |s| s.saved(seq, r));
        });
    }

    fn list_java(&self) {
        let (core, lang) = (self.backend.core.clone(), self.lang.clone());
        self.backend.rt.spawn(async move {
            let r = core
                .list_java()
                .await
                .map(|l| l.into_iter().map(Java::from).collect())
                .map_err(|e| Failure::new(&lang, &e));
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
                .map_err(|e| Failure::new(&lang, &e));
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
        self.backend.rt.spawn_blocking(move || {
            let r = autostart_set(on).map_err(|e| Failure::new(&lang, &e));
            settings::post(move |s| s.autostart_set(r));
        });
    }

    fn save_prefs(&self, prefs: &crate::prefs::UiPrefs) {
        // En el hilo de la UI: es un archivo pequeño y así las escrituras no
        // se cruzan ni llegan en desorden.
        if let Err(e) = crate::prefs::save(self.backend.core.paths().root(), prefs) {
            tracing::warn!(error = %e, "no se pudo guardar ui.json");
        }
    }

    fn pick_background(&self) {
        let dir = self.backend.core.paths().root().join(BACKGROUNDS_DIR);
        let lang = self.lang.clone();
        let label = crate::i18n::text(&lang, "appearanceImages");
        self.backend.rt.spawn(async move {
            let picked = rfd::AsyncFileDialog::new()
                .add_filter(label, &BACKGROUND_EXTENSIONS)
                .pick_file()
                .await;
            let Some(file) = picked else {
                settings::post(|s| s.background_imported(Ok(None)));
                return;
            };
            let src = file.path().to_owned();
            let r = tokio::task::spawn_blocking(move || copy_background(&src, &dir))
                .await
                .unwrap_or_else(|e| Err(lcore::Error::InvalidInput(e.to_string())))
                .map(Some)
                .map_err(|e| Failure::new(&lang, &e));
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
        let b = self.backend.clone();
        // En Instalando o Listo no se consulta: el resultado se descartaría.
        crate::backend::post(move |c| {
            if c.update_checking() {
                let rt = b.rt.clone();
                rt.spawn(async move { b.check_update(true).await });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn un_fallo_de_disco_al_copiar_el_fondo_es_de_e_s() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("foto.png");
        fs::write(&src, b"x").unwrap();
        // La carpeta de destino es un archivo: falla al crearla.
        let out = dir.path().join("backgrounds");
        fs::write(&out, b"").unwrap();
        let e = copy_background(&src, &out).unwrap_err();
        assert_eq!(e.kind(), "io", "{e}");
        assert!(e.to_string().contains("backgrounds"), "{e}");
        // Origen que no existe: también es de E/S, con su ruta.
        let e = copy_background(&dir.path().join("no.png"), &dir.path().join("b2")).unwrap_err();
        assert_eq!(e.kind(), "io", "{e}");
        assert!(e.to_string().contains("no.png"), "{e}");
    }

    struct SinAcciones;

    impl crate::controller::Actions for SinAcciones {
        fn play(&self, _: &str) {}
    }

    /// Corre el bucle de eventos hasta que `cond` se cumpla o pasen `ms`;
    /// devuelve si se cumplió.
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
                // Un solo `quit` por espera (el timer puede saltar otra vez).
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

    /// El único test de la biblioteca con ventana: la plataforma de Slint es de
    /// un solo hilo, así que el caso fijo y la propiedad van seguidos aquí.
    #[test]
    fn la_lectura_espera_a_los_guardados_en_curso() {
        la_lectura_espera_a_los_guardados_en_curso_fijo();
        lecturas_y_guardados_en_cualquier_orden_convergen_al_ultimo_guardado();
    }

    /// Plataforma de pruebas de Slint, carpeta temporal y un núcleo real sin
    /// red, en un runtime de un solo hilo: las tareas empiezan en el orden en
    /// que se lanzan.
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

    /// Una lectura pedida después de un guardado espera a que se escriba:
    /// con el turno de escritura tomado no se publica nada, y al soltarlo la
    /// primera lectura que llega a la pantalla ya trae lo guardado.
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
        // Memoria que mostró la pantalla con la primera lectura publicada.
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

    /// Lo que la persona hace a Ajustes sin esperar a nada.
    #[derive(Debug, Clone, Copy)]
    enum Paso {
        /// Entra (o reentra) en Ajustes: pide una lectura.
        Abrir,
        /// Guarda otra memoria.
        Memoria,
        /// Guarda la casilla de Discord al revés.
        Discord,
    }

    /// Solo lo que ve la persona de los ajustes que cambian los pasos.
    type Visto = (u32, bool);

    /// `Acciones` de Ajustes que solo pasa al núcleo lo que cambia el disco
    /// (sin buscar Java ni leer el autoarranque del sistema).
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
        (st.get_memory_mb() as u32, st.get_discord())
    }

    /// Un caso: los pasos se lanzan seguidos con el turno de escritura
    /// retenido y luego se suelta. Lo que se ve acaba siendo lo de aplicar los
    /// guardados en orden, y una lectura pedida después de un guardado no se
    /// publica mientras el guardado espera su turno.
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
            (v.memory_mb, v.discord)
        };
        // Lo que la pantalla (y luego el disco) tendría aplicando los pasos en
        // serie, con los valores completos como los manda Ajustes.
        let mut actual = Values::from_core(&rt.block_on(core.settings()));
        let inicial = (actual.memory_mb, actual.discord);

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
                Paso::Discord => {
                    guardados += 1;
                    actual.discord = !actual.discord;
                    acciones.save(&actual, Fields::DISCORD, guardados);
                }
            }
        }
        let final_esperado = (actual.memory_mb, actual.discord);

        // Con el turno tomado el guardado no se ha escrito: una lectura pedida
        // después de él no puede publicar nada (sería el valor anterior).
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
        // Todas las tareas terminadas y todo lo que publicaron, entregado.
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

    /// Para cualquier mezcla de guardados y lecturas lanzados sin esperar,
    /// lo que se publica en pantalla converge al último guardado: una lectura
    /// pedida tras un guardado espera su turno y nunca publica el valor
    /// anterior, y lo escrito en disco es lo de aplicarlos en serie.
    fn lecturas_y_guardados_en_cualquier_orden_convergen_al_ultimo_guardado() {
        use proptest::prelude::*;
        use proptest::test_runner::{Config, RngSeed, TestError, TestRunner};

        let (_dir, rt, core) = entorno();
        let acciones = CoreSettings::new(Backend::new(core.clone(), rt.handle().clone()), "es");
        let reposo = rt.metrics().num_alive_tasks();
        let paso =
            prop_oneof![3 => Just(Paso::Abrir), 2 => Just(Paso::Memoria), 2 => Just(Paso::Discord)];
        // Semilla fija y sin persistencia: CI determinista.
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
