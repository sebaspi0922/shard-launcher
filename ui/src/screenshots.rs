//! Pestaña Capturas (screenshots_tab.dart): rejilla de miniaturas con la
//! fecha, abrir la carpeta y el visor a pantalla completa (← →, Escape,
//! abrir con el visor del sistema y borrar con confirmación).
//!
//! `Screenshots` corre en el hilo de la UI y copia el estado a
//! `ScreenshotsState`. El núcleo y el disco los toca un
//! [`ScreenshotActions`] ([`CoreScreenshots`] en la app,
//! `fixtures::Recorder` en los tests) que responde con [`post`].

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lcore::world::ScreenshotInfo;
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};

use crate::backend::Backend;
use crate::controller::sync;
use crate::errors::Failure;
use crate::i18n;
use crate::instance::{DetailEvent, InstanceDetail};
use crate::instances::Phase;
use crate::{InstanceTab, MainWindow, ScreenshotsState, ShotItem};

/// Ancho de las miniaturas (`cacheWidth: 600`).
pub const THUMB_WIDTH: u32 = 600;
/// Lo máximo que guardan las miniaturas de una instancia (RGBA): unas 165 de
/// 16:9 a 600 px. Al pasar del tope, las más viejas (la lista va de nueva a
/// vieja) se quedan con el paisaje en la rejilla para que quepan las nuevas
/// (el visor las abre igual, con la imagen completa).
pub const THUMBS_MAX_BYTES: usize = 128 << 20;
/// Bytes (RGBA) de una miniatura.
fn thumb_cost(img: &Image) -> usize {
    let size = img.size();
    size.width as usize * size.height as usize * 4
}
/// Ancho máximo de la imagen del visor (0 = la original).
pub const FULL_WIDTH: u32 = 0;

/// Píxeles de una imagen decodificada (cruza de tokio al hilo de la UI).
pub type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// `formatDateTime` (`DateFormat.yMMMd().add_Hm()`) de segundos Unix ya en
/// hora local: «11 oct 2026 13:30», «6 oct 2026 0:30» / «Oct 11, 2026 13:30».
pub fn format_datetime(lang: &str, local_secs: i64) -> String {
    let (y, m, d) = i18n::civil_from_days(local_secs.div_euclid(86_400));
    let s = local_secs.rem_euclid(86_400);
    let (hh, mm) = (s / 3600, s % 3600 / 60);
    if lang == "es" {
        format!("{d} {} {y} {hh}:{mm:02}", i18n::MONTHS_ES[m as usize - 1])
    } else {
        format!(
            "{} {d}, {y} {hh:02}:{mm:02}",
            i18n::MONTHS_EN[m as usize - 1]
        )
    }
}

/// Índice que queda a la vista tras borrar la captura `index` de una lista
/// que ahora tiene `left` (`None` = ya no queda ninguna: se cierra).
pub fn after_delete(index: usize, left: usize) -> Option<usize> {
    (left > 0).then(|| index.min(left - 1))
}

/// Lo que el controlador pide fuera de la UI.
pub trait ScreenshotActions {
    /// → [`Screenshots::listed`].
    fn list(&self, instance: &str);
    /// Decodifica y reduce a `max_width` (0 = sin reducir) →
    /// [`Screenshots::image_loaded`].
    fn load_image(&self, path: &Path, max_width: u32);
    /// → [`Screenshots::deleted`].
    fn delete(&self, instance: &str, file: &str);
    /// Abre una carpeta o una imagen con el programa del sistema.
    fn open_path(&self, path: &Path);
}

thread_local! {
    static SHOTS: RefCell<Option<Rc<Screenshots>>> = const { RefCell::new(None) };
}

/// Ejecuta `f` en el hilo de la UI con el controlador de Capturas.
pub fn post(f: impl FnOnce(&Screenshots) + Send + 'static) {
    crate::slot::post_to(&SHOTS, move |x| f(x));
}

pub struct Screenshots {
    ui: slint::Weak<MainWindow>,
    detail: Rc<InstanceDetail>,
    actions: Box<dyn ScreenshotActions>,
    /// Desfase de la hora local en segundos para un instante Unix (fijo en
    /// las escenas).
    utc_offset: Box<dyn Fn(i64) -> i64>,
    instance: RefCell<Option<String>>,
    list: RefCell<Vec<ScreenshotInfo>>,
    items: Rc<VecModel<ShotItem>>,
    /// Miniaturas ya decodificadas, con tope de [`THUMBS_MAX_BYTES`] en total
    /// (la lista las tiene vivas, así que el tope se aplica al aceptarlas:
    /// para que quepa una se sueltan las de capturas más viejas, y si ni así
    /// cabe no se guarda; ninguna suelta se vuelve a pedir).
    thumbs: RefCell<HashMap<PathBuf, Image>>,
    thumbs_bytes: Cell<usize>,
    /// Miniaturas que no cupieron o se soltaron: se quedan con el paisaje.
    no_caben: RefCell<HashSet<PathBuf>>,
    pending: RefCell<HashSet<(PathBuf, u32)>>,
    /// Tamaño de una celda (paisajes de reserva).
    cell: Cell<(f32, f32)>,
    /// Captura del visor y su imagen completa, si ya llegó.
    viewing: RefCell<Option<PathBuf>>,
    running: Cell<bool>,
}

impl Screenshots {
    pub fn new(
        ui: &MainWindow,
        detail: &Rc<InstanceDetail>,
        actions: Box<dyn ScreenshotActions>,
        utc_offset: Box<dyn Fn(i64) -> i64>,
    ) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            detail: detail.clone(),
            actions,
            utc_offset,
            instance: RefCell::default(),
            list: RefCell::default(),
            items: Rc::new(VecModel::default()),
            thumbs: RefCell::default(),
            thumbs_bytes: Cell::new(0),
            no_caben: RefCell::default(),
            pending: RefCell::default(),
            cell: Cell::new((0.0, 0.0)),
            viewing: RefCell::default(),
            running: Cell::new(false),
        });
        SHOTS.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<ScreenshotsState>();
        st.set_items(ModelRc::from(me.items.clone()));
        on!(me, st, on_cell_size, |s, w, h| {
            if s.cell.replace((w, h)) != (w, h) {
                s.refresh();
            }
        });
        on!(me, st, on_view, |s, i| s.view(i));
        on!(me, st, on_open_folder, |s| {
            if let Some(d) = s.detail.detail() {
                s.actions.open_path(&d.game_dir.join("screenshots"));
            }
        });
        on!(me, st, on_open_file, |s| {
            if let Some(p) = s.viewing.borrow().clone() {
                s.actions.open_path(&p);
            }
        });
        on!(me, st, on_delete, |s| s.delete());
        let weak = Rc::downgrade(&me);
        detail.on(move |e| {
            if let Some(s) = weak.upgrade() {
                s.on_detail(e);
            }
        });
        // Al cerrarse el juego puede haber capturas nuevas.
        let weak = Rc::downgrade(&me);
        detail.controller().on_refresh(move |m| {
            if let Some(s) = weak.upgrade() {
                let Some(id) = s.instance.borrow().clone() else {
                    return;
                };
                let running = m.phase(&id) == Phase::Running;
                if s.running.replace(running)
                    && !running
                    && s.detail.tab() == InstanceTab::Screenshots
                {
                    s.actions.list(&id);
                }
            }
        });
        me
    }

    pub fn lang(&self) -> String {
        self.detail.lang()
    }

    fn on_detail(&self, e: &DetailEvent) {
        match *e {
            DetailEvent::Shown { id, tab } => {
                if self.instance.borrow().as_deref() != Some(id) {
                    self.reset(Some(id));
                }
                if tab == InstanceTab::Screenshots {
                    self.load();
                }
            }
            DetailEvent::Closed => self.reset(None),
            _ => {}
        }
    }

    fn reset(&self, id: Option<&str>) {
        *self.instance.borrow_mut() = id.map(str::to_owned);
        self.list.borrow_mut().clear();
        self.items.set_vec(Vec::new());
        self.thumbs.borrow_mut().clear();
        self.thumbs_bytes.set(0);
        self.no_caben.borrow_mut().clear();
        *self.viewing.borrow_mut() = None;
        self.running.set(
            id.is_some_and(|id| {
                self.detail.controller().model.borrow().phase(id) == Phase::Running
            }),
        );
        if let Some(ui) = self.ui.upgrade() {
            let st = ui.global::<ScreenshotsState>();
            st.set_loading(false);
            st.set_error("".into());
            st.set_error_detail("".into());
            st.set_viewer_open(false);
            st.set_confirm_delete(false);
        }
    }

    pub fn load(&self) {
        let Some(id) = self.instance.borrow().clone() else {
            return;
        };
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<ScreenshotsState>().set_loading(true);
        }
        self.actions.list(&id);
    }

    /// Resultado de [`ScreenshotActions::list`].
    pub fn listed(&self, instance: &str, result: Result<Vec<ScreenshotInfo>, Failure>) {
        if self.instance.borrow().as_deref() != Some(instance) {
            return;
        }
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<ScreenshotsState>();
        st.set_loading(false);
        crate::stamp!(
            "listed",
            "tab=capturas n={}",
            result.as_ref().map_or(0, Vec::len)
        );
        match result {
            Ok(list) => {
                st.set_error("".into());
                st.set_error_detail("".into());
                self.forget_gone(&list);
                *self.list.borrow_mut() = list;
                self.follow_viewing(&st);
                self.refresh();
            }
            Err(f) if self.list.borrow().is_empty() => {
                st.set_error(f.message.into());
                st.set_error_detail(f.detail.into());
            }
            Err(f) => self.detail.controller().toast(&f.message, true),
        }
        // Sin capturas (o sin nada nuevo que pedir) no llegará ninguna miniatura.
        self.stamp_loaded();
    }

    /// Suelta las miniaturas de las capturas que ya no están en `list`
    /// (borradas desde fuera del launcher): sus bytes dejan de contar.
    fn forget_gone(&self, list: &[ScreenshotInfo]) {
        let alive: HashSet<&Path> = list.iter().map(|s| s.path.as_path()).collect();
        let mut bytes = self.thumbs_bytes.get();
        self.thumbs.borrow_mut().retain(|p, img| {
            let keep = alive.contains(p.as_path());
            if !keep {
                bytes -= thumb_cost(img);
            }
            keep
        });
        self.thumbs_bytes.set(bytes);
        self.no_caben
            .borrow_mut()
            .retain(|p| alive.contains(p.as_path()));
    }

    /// Suelta miniaturas de capturas más viejas que la de la fila `i` hasta
    /// liberar `excess` bytes, empezando por la más vieja (sus filas vuelven al
    /// paisaje). `None` si ni soltándolas todas cabe (no suelta ninguna);
    /// `Some(true)` si soltó alguna.
    fn make_room(&self, i: usize, excess: usize) -> Option<bool> {
        let mut older: Vec<(usize, PathBuf, usize)> = {
            let thumbs = self.thumbs.borrow();
            self.list
                .borrow()
                .iter()
                .enumerate()
                .skip(i + 1)
                .filter_map(|(at, s)| {
                    thumbs
                        .get(&s.path)
                        .map(|img| (at, s.path.clone(), thumb_cost(img)))
                })
                .collect()
        };
        if older.iter().map(|o| o.2).sum::<usize>() < excess {
            return None;
        }
        older.sort_by_key(|o| std::cmp::Reverse(o.0));
        let mut freed = 0;
        for (_, p, cost) in older {
            if freed >= excess {
                break;
            }
            self.thumbs.borrow_mut().remove(&p);
            self.no_caben.borrow_mut().insert(p);
            freed += cost;
        }
        self.thumbs_bytes.set(self.thumbs_bytes.get() - freed);
        Some(freed > 0)
    }

    /// Copia la lista a la UI y pide las miniaturas que falten.
    fn refresh(&self) {
        let lang = self.lang();
        let (w, h) = self.cell.get();
        let ctl = self.detail.controller();
        let list = self.list.borrow();
        let mut items = Vec::with_capacity(list.len());
        for s in list.iter() {
            let image = match self.thumbs.borrow().get(&s.path) {
                Some(img) => img.clone(),
                // BlockLandscape(seed: archivo, block: 12) mientras tanto.
                None if w >= 1.0 && h >= 1.0 => ctl.landscape(&s.file, 12.0, w, h),
                None => Image::default(),
            };
            let caption = match s.modified {
                Some(t) => format_datetime(&lang, t + (self.utc_offset)(t)),
                None => s.file.clone(),
            };
            items.push(ShotItem {
                file: s.file.as_str().into(),
                caption: caption.into(),
                image,
            });
        }
        let missing: Vec<PathBuf> = list
            .iter()
            .filter(|s| {
                !self.thumbs.borrow().contains_key(&s.path)
                    && !self.no_caben.borrow().contains(&s.path)
            })
            .map(|s| s.path.clone())
            .collect();
        drop(list);
        sync(&self.items, items);
        for p in missing {
            self.request(&p, THUMB_WIDTH);
        }
    }

    fn request(&self, path: &Path, max_width: u32) {
        if self
            .pending
            .borrow_mut()
            .insert((path.to_owned(), max_width))
        {
            self.actions.load_image(path, max_width);
        }
    }

    /// Resultado de [`ScreenshotActions::load_image`] (`None` = no se pudo:
    /// se queda el paisaje).
    pub fn image_loaded(&self, path: &Path, max_width: u32, pixels: Option<Pixels>) {
        self.pending
            .borrow_mut()
            .remove(&(path.to_owned(), max_width));
        let Some(px) = pixels else {
            // Una miniatura que falla también deja de estar pendiente.
            if max_width == THUMB_WIDTH {
                self.stamp_loaded();
            }
            return;
        };
        let img = Image::from_rgba8(px);
        if max_width == THUMB_WIDTH {
            let Some(i) = self.list.borrow().iter().position(|s| s.path == path) else {
                return;
            };
            let cost = thumb_cost(&img);
            let old = self.thumbs.borrow().get(path).map_or(0, thumb_cost);
            let used = self.thumbs_bytes.get() - old;
            let mut evicted = false;
            if used + cost > THUMBS_MAX_BYTES {
                match self.make_room(i, used + cost - THUMBS_MAX_BYTES) {
                    Some(any) => evicted = any,
                    None => {
                        self.no_caben.borrow_mut().insert(path.to_owned());
                        self.stamp_loaded();
                        return;
                    }
                }
            }
            self.thumbs_bytes.set(self.thumbs_bytes.get() - old + cost);
            self.thumbs
                .borrow_mut()
                .insert(path.to_owned(), img.clone());
            // Solo cambia la imagen de su fila (no hace falta rehacer toda la lista).
            match self.items.row_data(i) {
                Some(mut row) if !evicted && self.items.row_count() == self.list.borrow().len() => {
                    row.image = img;
                    self.items.set_row_data(i, row);
                }
                _ => self.refresh(),
            }
            self.stamp_loaded();
        } else if self.viewing.borrow().as_deref() == Some(path)
            && let Some(ui) = self.ui.upgrade()
        {
            ui.global::<ScreenshotsState>().set_viewer_image(img);
        }
    }

    /// Sello `loaded`: no queda ninguna miniatura por responder (la última ya
    /// está en pantalla, falló, o no había ninguna que pedir).
    fn stamp_loaded(&self) {
        if crate::timing::enabled() && self.pending.borrow().is_empty() {
            crate::stamp!("loaded", "tab=capturas n={}", self.thumbs.borrow().len());
        }
    }

    /// Abre el visor en la captura `i` (o pasa a ella).
    pub fn view(&self, i: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let Some(path) = usize::try_from(i)
            .ok()
            .and_then(|i| self.list.borrow().get(i).map(|s| s.path.clone()))
        else {
            return;
        };
        let st = ui.global::<ScreenshotsState>();
        st.set_viewer_index(i);
        st.set_viewer_open(true);
        if self.viewing.borrow().as_deref() != Some(path.as_path()) {
            st.set_viewer_image(Image::default());
            *self.viewing.borrow_mut() = Some(path.clone());
            self.request(&path, FULL_WIDTH);
        }
    }

    /// Tras cambiar la lista, el visor sigue en la captura que se ve (`viewing`):
    /// su índice pasa a la nueva posición, o el visor se cierra si ya no está.
    fn follow_viewing(&self, st: &ScreenshotsState<'_>) {
        let Some(path) = self.viewing.borrow().clone() else {
            return;
        };
        let at = self.list.borrow().iter().position(|s| s.path == path);
        match at {
            Some(i) => st.set_viewer_index(i as i32),
            None => {
                *self.viewing.borrow_mut() = None;
                st.set_viewer_open(false);
                st.set_confirm_delete(false);
            }
        }
    }

    /// Borra la captura que se ve (`viewing`), no la que ocupe el índice del visor.
    fn delete(&self) {
        let Some(id) = self.instance.borrow().clone() else {
            return;
        };
        let Some(path) = self.viewing.borrow().clone() else {
            return;
        };
        let file = self
            .list
            .borrow()
            .iter()
            .find(|s| s.path == path)
            .map(|s| s.file.clone());
        if let Some(file) = file {
            self.actions.delete(&id, &file);
        }
    }

    /// Resultado de [`ScreenshotActions::delete`]: fuera de la lista y el
    /// visor pasa a la siguiente (o se cierra si no quedan).
    pub fn deleted(&self, instance: &str, file: &str, result: Result<(), Failure>) {
        if self.instance.borrow().as_deref() != Some(instance) {
            return;
        }
        if let Err(f) = result {
            self.detail.controller().toast(&f.message, true);
            return;
        }
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<ScreenshotsState>();
        let Some(index) = self.list.borrow().iter().position(|s| s.file == file) else {
            return;
        };
        let removed = self.list.borrow_mut().remove(index);
        if let Some(img) = self.thumbs.borrow_mut().remove(&removed.path) {
            self.thumbs_bytes
                .set(self.thumbs_bytes.get() - thumb_cost(&img));
        }
        self.no_caben.borrow_mut().remove(&removed.path);
        let left = self.list.borrow().len();
        self.refresh();
        if self.viewing.borrow().as_deref() == Some(removed.path.as_path()) {
            *self.viewing.borrow_mut() = None;
            match after_delete(index, left) {
                Some(next) => self.view(next as i32),
                None => st.set_viewer_open(false),
            }
        } else {
            self.follow_viewing(&st);
        }
    }
}

/// [`ScreenshotActions`] contra el núcleo.
pub struct CoreScreenshots(pub Backend);

/// Lo máximo que se decodifica de una captura (RGBA): el mismo tope de 512 MiB
/// que ya traía `image`, así que lo que salía antes sigue saliendo. Es una
/// captura local y solo hay una viva en el visor; lo que se guarda por
/// captura (la miniatura) tiene el suyo, [`MAX_DECODED`](crate::media::MAX_DECODED).
pub const MAX_CAPTURA: u64 = 512 << 20;

/// Decodifica `path` y lo reduce a `max_width` de ancho (0 = sin reducir).
/// `None` si no es una imagen o decodificada pasaría de [`MAX_CAPTURA`]. Una
/// miniatura (`max_width` > 0) no pasa de
/// [`MAX_DECODED`](crate::media::MAX_DECODED): una imagen muy alta se recorta
/// por abajo.
///
/// Si cambia lo que sale de aquí (el filtro de reducción, el color, el
/// tamaño), hay que cambiar también [`THUMB_MAGIC`]: la caché de miniaturas
/// no guarda la versión del algoritmo, y sin eso se seguirían sirviendo las
/// viejas de capturas que no han cambiado.
pub fn decode(path: &Path, max_width: u32) -> Option<Pixels> {
    use image::ImageDecoder as _;
    let mut dec = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let (w, h) = dec.dimensions();
    if u64::from(w) * u64::from(h) * 4 > MAX_CAPTURA {
        return None;
    }
    // Los límites por defecto de `image` (512 MiB de reserva), como cuando se
    // llamaba a `decode()`.
    dec.set_limits(image::Limits::default()).ok()?;
    let img = image::DynamicImage::from_decoder(dec).ok()?;
    let mut img = if max_width > 0 && img.width() > max_width {
        let h =
            (u64::from(img.height()) * u64::from(max_width) / u64::from(img.width())).max(1) as u32;
        img.resize_exact(max_width, h, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    if max_width > 0 {
        let rows = (crate::media::MAX_DECODED as u64 / (u64::from(img.width()) * 4)).max(1) as u32;
        if img.height() > rows {
            img = img.crop_imm(0, 0, img.width(), rows);
        }
    }
    let rgba = img.into_rgba8();
    Some(SharedPixelBuffer::clone_from_slice(
        rgba.as_raw(),
        rgba.width(),
        rgba.height(),
    ))
}

/// Caché de miniaturas en disco de una instancia: una por captura, con el
/// nombre `<hash del archivo>-<mtime en ns>-<bytes>`. Si la captura cambia de
/// fecha o de tamaño, la miniatura vieja ya no vale. Todo fallo de E/S solo
/// quita la caché: la miniatura se decodifica de nuevo.
pub struct ThumbCache {
    dir: PathBuf,
}

/// Cabecera de una miniatura guardada: marca, ancho, alto y bytes del PNG que
/// la sigue (comprimida pesa una fracción de los píxeles en bruto).
///
/// La marca es también la versión de [`decode`]: súbela (`SHT3`…) cada vez que
/// cambie su reducción. Las guardadas con otra marca no se aceptan y se
/// rehacen; el nombre de la entrada solo lleva el estado de la captura.
const THUMB_MAGIC: &[u8; 4] = b"SHT3";
const THUMB_HEADER: usize = 16;
/// Tope de píxeles que se acepta al leer una miniatura guardada.
const THUMB_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// Desde cuándo un `.tmp-` sin renombrar se da por una escritura cortada
/// (la app se cerró o la mataron al guardar) y [`ThumbCache::keep_only`] lo borra.
const TMP_VIEJO: Duration = Duration::from_secs(10 * 60);

fn prefix(file: &str) -> String {
    format!("{:016x}-", crate::media::fnv64(file))
}

impl ThumbCache {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Carpeta de las miniaturas de la instancia `id` (`<datos>/cache/thumbs/<id>`);
    /// `None` si `id` no es un nombre de una sola pieza (`..`, `a/b`, vacío…),
    /// para que nunca apunte fuera de `thumbs`.
    pub fn instance_dir(paths: &lcore::paths::Paths, id: &str) -> Option<PathBuf> {
        let id = lcore::paths::single_segment(id).ok()?;
        Some(paths.root().join("cache").join("thumbs").join(id))
    }

    /// La caché de la instancia a la que pertenece la captura `path`
    /// (`<instancias>/<id>/game/screenshots/<archivo>`); `None` si no cuelga
    /// de la carpeta de instancias.
    pub fn for_screenshot(paths: &lcore::paths::Paths, path: &Path) -> Option<Self> {
        let rel = path.strip_prefix(paths.instances_dir()).ok()?;
        let id = rel.components().next()?.as_os_str().to_str()?;
        Self::for_instance(paths, id)
    }

    /// La caché de la instancia `id`; `None` si el id no es válido.
    pub fn for_instance(paths: &lcore::paths::Paths, id: &str) -> Option<Self> {
        Some(Self::new(Self::instance_dir(paths, id)?))
    }

    /// Nombre de la entrada de `path` con su estado actual en disco.
    fn entry(&self, path: &Path, max_width: u32) -> Option<PathBuf> {
        let file = path.file_name()?.to_str()?;
        let meta = fs::metadata(path).ok()?;
        let nanos = meta
            .modified()
            .ok()?
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_nanos();
        Some(self.dir.join(format!(
            "{}{nanos}-{}-{max_width}",
            prefix(file),
            meta.len()
        )))
    }

    fn read(entry: &Path) -> Option<Pixels> {
        let data = fs::read(entry).ok()?;
        let head = data.get(..THUMB_HEADER)?;
        if &head[..4] != THUMB_MAGIC {
            return None;
        }
        let word = |i: usize| head[i..i + 4].try_into().ok().map(u32::from_le_bytes);
        let (w, h, len) = (word(4)?, word(8)?, word(12)?);
        let bytes = u64::from(w).checked_mul(u64::from(h))?.checked_mul(4)?;
        if w == 0
            || h == 0
            || bytes > THUMB_MAX_BYTES
            || data.len() as u64 != THUMB_HEADER as u64 + u64::from(len)
        {
            return None;
        }
        let mut reader = png::Decoder::new(Cursor::new(&data[THUMB_HEADER..]))
            .read_info()
            .ok()?;
        let info = reader.info();
        if (info.width, info.height) != (w, h)
            || reader.output_color_type() != (png::ColorType::Rgba, png::BitDepth::Eight)
        {
            return None;
        }
        let mut px = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
        reader.next_frame(px.make_mut_bytes()).ok()?;
        Some(px)
    }

    fn encode(px: &Pixels) -> Result<Vec<u8>, png::EncodingError> {
        let mut out = Vec::new();
        out.extend_from_slice(THUMB_MAGIC);
        out.extend_from_slice(&px.width().to_le_bytes());
        out.extend_from_slice(&px.height().to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        let mut enc = png::Encoder::new(&mut out, px.width(), px.height());
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        // Rápida: se guarda en la primera carga y pesa casi lo mismo que la mejor.
        enc.set_compression(png::Compression::Fast);
        enc.write_header()?.write_image_data(px.as_bytes())?;
        let len = u32::try_from(out.len() - THUMB_HEADER)
            .map_err(|_| png::EncodingError::LimitsExceeded)?;
        out[12..THUMB_HEADER].copy_from_slice(&len.to_le_bytes());
        Ok(out)
    }

    /// Guarda la miniatura `px` de la captura `path` como `entry`, salvo que
    /// la captura ya no esté o haya cambiado desde que se decodificó: así una
    /// escritura diferida no vuelve a crear lo que `forget` o `forget_instance`
    /// acaban de borrar. Cada comprobación y la escritura que le sigue van
    /// bajo [`BORRADO`], que también toman los borrados, y no se pueden cruzar.
    ///
    /// Antes de codificar el PNG (lo que cuesta CPU) se comprueba que hay algo
    /// que guardar y dónde: que la captura sigue igual y que se puede crear
    /// un archivo en la carpeta. Si no, no se codifica nada.
    fn write(&self, path: &Path, max_width: u32, entry: &Path, px: &Pixels) -> std::io::Result<()> {
        static N: AtomicU64 = AtomicU64::new(0);
        let tmp = self.dir.join(format!(
            ".tmp-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let vigente = || self.entry(path, max_width).as_deref() == Some(entry);
        {
            let _borrado = BORRADO.lock().unwrap_or_else(|e| e.into_inner());
            if !vigente() {
                return Ok(());
            }
            fs::create_dir_all(&self.dir)?;
            File::create(&tmp)?;
        }
        let r = Self::encode(px)
            .map_err(std::io::Error::other)
            .and_then(|data| {
                let _borrado = BORRADO.lock().unwrap_or_else(|e| e.into_inner());
                if !vigente() {
                    return Ok(false);
                }
                // Se escribe aparte y se renombra: nadie lee una miniatura a medias.
                fs::write(&tmp, data)
                    .and_then(|()| fs::rename(&tmp, entry))
                    .map(|()| true)
            });
        if !matches!(r, Ok(true)) {
            let _ = fs::remove_file(&tmp);
        }
        r.map(drop)
    }

    /// Borra las miniaturas de la captura `file` (todas sus versiones).
    pub fn forget(&self, file: &str) {
        let _borrado = BORRADO.lock().unwrap_or_else(|e| e.into_inner());
        let pre = prefix(file);
        let Ok(rd) = fs::read_dir(&self.dir) else {
            return;
        };
        for e in rd.flatten() {
            if e.file_name().to_str().is_some_and(|n| n.starts_with(&pre)) {
                let _ = fs::remove_file(e.path());
            }
        }
    }

    /// Deja solo las miniaturas de las capturas `files`, y de cada una la
    /// última escrita (las demás son de un estado anterior de la captura y ya
    /// no se usan). Se hace al listar, una vez por carpeta, y no al guardar
    /// cada miniatura: recorrer la carpeta entera por cada una cuesta tanto
    /// más cuantas más capturas hay.
    pub fn keep_only(&self, files: &[&str]) {
        let keep: HashSet<String> = files.iter().map(|f| prefix(f)).collect();
        let Ok(rd) = fs::read_dir(&self.dir) else {
            return;
        };
        // (captura, ancho) -> la más nueva: (fecha de escritura, nombre, ruta).
        let mut ultima: HashMap<(String, String), (SystemTime, String, PathBuf)> = HashMap::new();
        for e in rd.flatten() {
            let name = e.file_name();
            let Some(name) = name.to_str() else { continue };
            // Los `.tmp` de una escritura en curso (dura milisegundos) se
            // respetan; los que dejó una cortada, no.
            if name.starts_with(".tmp-") {
                let vieja = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|d| d > TMP_VIEJO);
                if vieja {
                    let _ = fs::remove_file(e.path());
                }
                continue;
            }
            let Some(pre) = name.get(..17).filter(|p| keep.contains(*p)) else {
                let _ = fs::remove_file(e.path());
                continue;
            };
            let ancho = name.rsplit('-').next().unwrap_or_default();
            let hecha = e
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(UNIX_EPOCH);
            let esta = (hecha, name.to_owned(), e.path());
            let key = (pre.to_owned(), ancho.to_owned());
            let sobra = match ultima.get_mut(&key) {
                Some(otra) if (otra.0, &otra.1) < (esta.0, &esta.1) => {
                    std::mem::replace(otra, esta).2
                }
                Some(_) => esta.2,
                None => {
                    ultima.insert(key, esta);
                    continue;
                }
            };
            let _ = fs::remove_file(sobra);
        }
    }

    /// Borra la carpeta de la instancia `id` (se borró o se fue a la papelera).
    pub fn forget_instance(paths: &lcore::paths::Paths, id: &str) {
        if let Some(dir) = Self::instance_dir(paths, id) {
            let _borrado = BORRADO.lock().unwrap_or_else(|e| e.into_inner());
            let _ = fs::remove_dir_all(dir);
        }
    }

    /// Borra las carpetas de miniaturas de instancias que ya no existen: las
    /// que no están en `ids` (las instancias listadas). Una instancia borrada
    /// desde la CLI no pasa por `forget_instance`. Las de la papelera tampoco
    /// se guardan: al mandarlas allí ya se borraron y, si se restauran, se
    /// rehacen. Solo mira carpetas; no toca nada si no puede leer `thumbs`.
    pub fn forget_orphans(paths: &lcore::paths::Paths, ids: &[String]) {
        let Ok(rd) = fs::read_dir(paths.root().join("cache").join("thumbs")) else { return };
        for e in rd.flatten() {
            let Ok(t) = e.file_type() else { continue };
            let Some(name) = e.file_name().to_str().map(str::to_owned) else { continue };
            if t.is_dir() && !ids.contains(&name) {
                let _borrado = BORRADO.lock().unwrap_or_else(|e| e.into_inner());
                let _ = fs::remove_dir_all(e.path());
            }
        }
    }
}

/// Lo que falta por guardar de una miniatura recién decodificada: la captura,
/// su entrada en la caché (calculada al decodificar) y los píxeles.
struct PorGuardar {
    path: PathBuf,
    max_width: u32,
    entry: PathBuf,
    px: Pixels,
}

impl PorGuardar {
    fn guardar(&self, cache: &ThumbCache) {
        let _ = cache.write(&self.path, self.max_width, &self.entry, &self.px);
    }
}

/// Serializa guardar una miniatura con borrar (una captura o una instancia):
/// sin él, un borrado podía caer entre la comprobación de que la captura sigue
/// ahí y la escritura, y la entrada reaparecía.
static BORRADO: Mutex<()> = Mutex::new(());

/// Miniatura de `path` a `max_width`: de la caché si sigue valiendo y, si no,
/// decodificada. En ese caso devuelve también lo que hay que guardar para la
/// próxima vez (no se guarda aquí, para poder soltar antes el turno).
fn cargar(cache: &ThumbCache, path: &Path, max_width: u32) -> (Option<Pixels>, Option<PorGuardar>) {
    // El estado se mira antes de leer: si la captura cambia mientras tanto,
    // la entrada que se guarda ya no coincide con su nuevo estado.
    let entry = cache.entry(path, max_width);
    if let Some(px) = entry.as_deref().and_then(ThumbCache::read) {
        return (Some(px), None);
    }
    let Some(px) = decode(path, max_width) else {
        return (None, None);
    };
    // `clone` comparte los píxeles, no los copia.
    let guardar = entry.map(|entry| PorGuardar {
        path: path.to_owned(),
        max_width,
        entry,
        px: px.clone(),
    });
    (Some(px), guardar)
}

/// Miniatura de `path` a `max_width`: de la caché si sigue valiendo y, si no,
/// decodificada (y guardada para la próxima vez). Las versiones viejas de la
/// misma captura las quita [`ThumbCache::keep_only`] al listar.
pub fn thumbnail(cache: Option<&ThumbCache>, path: &Path, max_width: u32) -> Option<Pixels> {
    let Some(cache) = cache else {
        return decode(path, max_width);
    };
    let (px, guardar) = cargar(cache, path, max_width);
    if let Some(guardar) = guardar {
        guardar.guardar(cache);
    }
    px
}

/// Cuántas miniaturas se decodifican a la vez: una por núcleo. Sin tope, una
/// instancia con cien capturas lanzaba cien decodificaciones (8 MB cada una)
/// que se repartían la CPU y llegaban todas al final. Con 2 o 3 turnos por
/// núcleo la apertura completa tarda menos, pero las primeras llegan más
/// tarde y la memoria sube (medido en el PR #220).
fn thumb_gate() -> &'static Arc<tokio::sync::Semaphore> {
    static GATE: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
    GATE.get_or_init(|| {
        Arc::new(tokio::sync::Semaphore::new(
            std::thread::available_parallelism().map_or(1, usize::from),
        ))
    })
}

/// Miniaturas pedidas a [`spawn_load`] cuyo resultado aún no se ha dado.
static EN_CURSO: AtomicUsize = AtomicUsize::new(0);

/// Miniaturas ya decodificadas a la espera de guardarse (la caché, lo que falta).
static POR_GUARDAR: Mutex<Vec<(Arc<ThumbCache>, PorGuardar)>> = Mutex::new(Vec::new());

/// Tope de miniaturas a la espera de guardarse (unos 0,8 MB cada una): si se
/// llega, se guardan ya, aunque aún queden por cargar.
const TOPE_POR_GUARDAR: usize = 64;

/// Una miniatura pedida y aún sin resolver. Al soltarse, si era la última en
/// curso, guarda las que esperaban: la escritura (codificar el PNG) es CPU
/// que no tiene prisa, y hecha entre medias retrasa a las que se están viendo.
struct EnCurso;

impl EnCurso {
    fn nueva() -> Self {
        EN_CURSO.fetch_add(1, Ordering::AcqRel);
        Self
    }
}

impl Drop for EnCurso {
    fn drop(&mut self) {
        if EN_CURSO.fetch_sub(1, Ordering::AcqRel) == 1 {
            guardar_las_pendientes();
        }
    }
}

fn guardar_las_pendientes() {
    let lista = std::mem::take(&mut *POR_GUARDAR.lock().unwrap_or_else(|e| e.into_inner()));
    for (cache, guardar) in lista {
        guardar.guardar(&cache);
    }
}

/// Carga `path` en tokio y llama a `done` con el resultado desde un hilo de
/// fondo. Las miniaturas entran por turno (en el orden en que se piden, o
/// sea, el de la lista); la imagen del visor no espera a ninguna.
///
/// El turno es solo de lo que hace falta para tener la miniatura (leerla o
/// decodificarla): `done` se llama en cuanto está y se suelta el turno. Las
/// recién decodificadas se guardan en la caché después, cuando no queda
/// ninguna otra por cargar. Por eso cuando `done` se llama la miniatura puede
/// no estar aún en disco.
pub fn spawn_load(
    rt: &tokio::runtime::Handle,
    cache: Option<Arc<ThumbCache>>,
    path: PathBuf,
    max_width: u32,
    done: impl FnOnce(Option<Pixels>) + Send + 'static,
) {
    if max_width != THUMB_WIDTH {
        rt.spawn_blocking(move || done(decode(&path, max_width)));
        return;
    }
    let en_curso = EnCurso::nueva();
    let handle = rt.clone();
    rt.spawn(async move {
        let turn = thumb_gate().clone().acquire_owned().await.ok();
        handle.spawn_blocking(move || {
            let Some(cache) = cache else {
                let px = decode(&path, max_width);
                drop(turn);
                return done(px);
            };
            let (px, guardar) = cargar(&cache, &path, max_width);
            done(px);
            drop(turn);
            if let Some(guardar) = guardar {
                let mut cola = POR_GUARDAR.lock().unwrap_or_else(|e| e.into_inner());
                cola.push((cache, guardar));
                if cola.len() >= TOPE_POR_GUARDAR {
                    drop(cola);
                    guardar_las_pendientes();
                }
            }
            drop(en_curso);
        });
    });
}

impl ScreenshotActions for CoreScreenshots {
    fn list(&self, instance: &str) {
        let (core, id) = (self.0.core.clone(), instance.to_owned());
        self.0.rt.spawn(async move {
            let r = core.list_screenshots(&id).await;
            if let Ok(list) = &r
                && let Some(cache) = ThumbCache::for_instance(core.paths(), &id)
            {
                // Las miniaturas de capturas que ya no están (borradas fuera de Shard).
                let files: Vec<String> = list.iter().map(|s| s.file.clone()).collect();
                tokio::task::spawn_blocking(move || {
                    cache.keep_only(&files.iter().map(String::as_str).collect::<Vec<_>>())
                });
            }
            post(move |s| s.listed(&id, r.map_err(|e| Failure::new(&s.lang(), &e))));
        });
    }

    fn load_image(&self, path: &Path, max_width: u32) {
        let cache = ThumbCache::for_screenshot(self.0.core.paths(), path).map(Arc::new);
        let path = path.to_owned();
        let p = path.clone();
        spawn_load(&self.0.rt, cache, p, max_width, move |px| {
            post(move |s| s.image_loaded(&path, max_width, px))
        });
    }

    fn delete(&self, instance: &str, file: &str) {
        let (core, id, file) = (self.0.core.clone(), instance.to_owned(), file.to_owned());
        self.0.rt.spawn(async move {
            let r = core.delete_screenshot(&id, &file).await;
            if r.is_ok()
                && let Some(cache) = ThumbCache::for_instance(core.paths(), &id)
            {
                // E/S de disco: fuera de los hilos de tokio.
                let file = file.clone();
                tokio::task::spawn_blocking(move || cache.forget(&file));
            }
            post(move |s| s.deleted(&id, &file, r.map_err(|e| Failure::new(&s.lang(), &e))));
        });
    }

    fn open_path(&self, path: &Path) {
        crate::instance::open_path(path);
    }
}

impl ScreenshotActions for crate::fixtures::Recorder {
    fn list(&self, instance: &str) {
        self.push(format!("screenshots {instance}"));
    }
    fn load_image(&self, path: &Path, max_width: u32) {
        self.push(format!("image {} {max_width}", path.display()));
    }
    fn delete(&self, instance: &str, file: &str) {
        self.push(format!("delete-screenshot {instance} {file}"));
    }
    fn open_path(&self, path: &Path) {
        self.push(format!("open {}", path.display()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fechas_como_intl() {
        // 2026-10-11 13:30 y 2026-10-06 0:30 (UTC, ya «locales»).
        let t = 1_791_725_400;
        assert_eq!(format_datetime("es", t), "11 oct 2026 13:30");
        assert_eq!(format_datetime("en", t), "Oct 11, 2026 13:30");
        let t = t - 5 * 86_400 - 13 * 3600;
        assert_eq!(format_datetime("es", t), "6 oct 2026 0:30");
        assert_eq!(format_datetime("en", t), "Oct 6, 2026 00:30");
        assert_eq!(format_datetime("es", 0), "1 ene 1970 0:00");
        assert_eq!(format_datetime("es", 951_782_400), "29 feb 2000 0:00");
        assert_eq!(format_datetime("es", 1_725_148_800), "1 sept 2024 0:00");
    }

    #[test]
    fn tras_borrar() {
        assert_eq!(after_delete(0, 3), Some(0));
        assert_eq!(after_delete(3, 3), Some(2));
        assert_eq!(after_delete(0, 0), None);
    }

    #[test]
    fn miniatura_reducida() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        image::RgbaImage::from_pixel(1200, 600, image::Rgba([10, 20, 30, 255]))
            .save(&path)
            .unwrap();
        let px = decode(&path, 600).unwrap();
        assert_eq!((px.width(), px.height()), (600, 300));
        let px = decode(&path, 0).unwrap();
        assert_eq!((px.width(), px.height()), (1200, 600));
        assert!(decode(&dir.path().join("falta.png"), 600).is_none());
    }
}
