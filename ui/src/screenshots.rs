//! Screenshots tab (screenshots_tab.dart): thumbnail grid with the date, open the folder
//! and the full-screen viewer (← →, Escape, open with the system viewer and delete with
//! confirmation).
//!
//! `Screenshots` runs on the UI thread and copies the state to `ScreenshotsState`. The core
//! and the disk are touched by a [`ScreenshotActions`] ([`CoreScreenshots`] in the app,
//! `fixtures::Recorder` in the tests) that answers with [`post`].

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

/// Width of the thumbnails (`cacheWidth: 600`).
pub const THUMB_WIDTH: u32 = 600;
/// The most that the thumbnails of an instance hold (RGBA): about 165 of 16:9 at 600 px.
/// Past the limit, the oldest ones (the list goes from new to old) keep the landscape
/// placeholder in the grid so the new ones fit (the viewer still opens them, with the full
/// image).
pub const THUMBS_MAX_BYTES: usize = 128 << 20;

/// Different placeholder landscapes in the grid; the rows after them repeat them. Each one is
/// painted on the UI thread: one per screenshot froze the window with a long list. These fit
/// together in the cache of the controller, also on a screen at 200 %.
const LANDSCAPES: usize = 32;

/// Bytes (RGBA) of a thumbnail.
fn thumb_cost(img: &Image) -> usize {
    let size = img.size();
    size.width as usize * size.height as usize * 4
}
/// Maximum width of the viewer image (0 = the original).
pub const FULL_WIDTH: u32 = 0;

/// Pixels of a decoded image (crosses from tokio to the UI thread).
pub type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// `formatDateTime` (`DateFormat.yMMMd().add_Hm()`) of Unix seconds already in local time:
/// «11 oct 2026 13:30», «6 oct 2026 0:30» / «Oct 11, 2026 13:30».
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

/// Index left in view after deleting the screenshot `index` from a list that now has
/// `left` (`None` = none left: it closes).
pub fn after_delete(index: usize, left: usize) -> Option<usize> {
    (left > 0).then(|| index.min(left - 1))
}

/// What the controller requests outside the UI.
pub trait ScreenshotActions {
    /// → [`Screenshots::listed`].
    fn list(&self, instance: &str, seq: u64);
    /// Decodes and shrinks to `max_width` (0 = no shrinking) →
    /// [`Screenshots::image_loaded`].
    fn load_image(&self, path: &Path, max_width: u32);
    /// → [`Screenshots::deleted`].
    fn delete(&self, instance: &str, file: &str);
    /// Opens a folder or an image with the system program.
    fn open_path(&self, path: &Path);
}

thread_local! {
    static SHOTS: RefCell<Option<Rc<Screenshots>>> = const { RefCell::new(None) };
}

/// Runs `f` on the UI thread with the Screenshots controller.
pub fn post(f: impl FnOnce(&Screenshots) + Send + 'static) {
    crate::slot::post_to(&SHOTS, move |x| f(x));
}

pub struct Screenshots {
    ui: slint::Weak<MainWindow>,
    detail: Rc<InstanceDetail>,
    actions: Box<dyn ScreenshotActions>,
    /// Local time offset in seconds for a Unix instant (fixed in the scenes).
    utc_offset: Box<dyn Fn(i64) -> i64>,
    instance: RefCell<Option<String>>,
    list: RefCell<Vec<ScreenshotInfo>>,
    items: Rc<VecModel<ShotItem>>,
    /// Already decoded thumbnails, capped at [`THUMBS_MAX_BYTES`] in total (the list keeps them
    /// alive, so the cap is applied when accepting them: to fit one, those of older screenshots
    /// are released, and if it still does not fit it is not kept; no released one is requested
    /// again).
    thumbs: RefCell<HashMap<PathBuf, Image>>,
    thumbs_bytes: Cell<usize>,
    /// Thumbnails that did not fit or were released: they keep the landscape placeholder.
    no_caben: RefCell<HashSet<PathBuf>>,
    pending: RefCell<HashSet<(PathBuf, u32)>>,
    /// Size of a cell (placeholder landscapes).
    cell: Cell<(f32, f32)>,
    /// Viewer screenshot and its full image, if it has arrived.
    viewing: RefCell<Option<PathBuf>>,
    running: Cell<bool>,
    /// Number of the last read requested: only its answer is applied.
    list_seq: Cell<u64>,
    /// The last one answered.
    list_seen: Cell<u64>,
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
            list_seq: Cell::new(0),
            list_seen: Cell::new(0),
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
        // When the game closes there may be new screenshots.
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
                    s.request_list(&id);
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
        self.list_seen.set(self.list_seq.get());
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
        self.request_list(&id);
    }

    /// Requests the list again. Only the last requested answer counts.
    fn request_list(&self, id: &str) {
        let seq = self.list_seq.get() + 1;
        self.list_seq.set(seq);
        self.actions.list(id, seq);
    }

    /// [`Self::listed_seq`] with the last read requested.
    pub fn listed(&self, instance: &str, result: Result<Vec<ScreenshotInfo>, Failure>) {
        self.listed_seq(instance, self.list_seq.get(), result);
    }

    /// Result of [`ScreenshotActions::list`], with the `seq` of its request: if another read
    /// was already requested, this answer does not count.
    pub fn listed_seq(
        &self,
        instance: &str,
        seq: u64,
        result: Result<Vec<ScreenshotInfo>, Failure>,
    ) {
        if seq != self.list_seq.get() || self.instance.borrow().as_deref() != Some(instance) {
            return;
        }
        self.list_seen.set(seq);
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
        // Without screenshots (or with nothing new to request) no thumbnail will arrive.
        self.stamp_loaded();
    }

    /// Releases the thumbnails of screenshots that are no longer in `list` (deleted from
    /// outside the launcher): their bytes stop counting.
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

    /// Releases thumbnails of screenshots older than the one in row `i` until `excess` bytes
    /// are freed, starting with the oldest (their rows go back to the landscape placeholder).
    /// `None` if even releasing all of them is not enough (it releases none); `Some(true)` if it
    /// released any.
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

    /// Copies the list to the UI and requests the missing thumbnails.
    fn refresh(&self) {
        let lang = self.lang();
        let (w, h) = self.cell.get();
        let ctl = self.detail.controller();
        let list = self.list.borrow();
        let mut items = Vec::with_capacity(list.len());
        for (i, s) in list.iter().enumerate() {
            let image = match self.thumbs.borrow().get(&s.path) {
                Some(img) => img.clone(),
                // BlockLandscape(seed: archivo, block: 12) mientras tanto.
                None if w >= 1.0 && h >= 1.0 => {
                    ctl.landscape(&list[i % LANDSCAPES].file, 12.0, w, h)
                }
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

    /// Result of [`ScreenshotActions::load_image`] (`None` = it could not be done: the
    /// landscape placeholder stays).
    pub fn image_loaded(&self, path: &Path, max_width: u32, pixels: Option<Pixels>) {
        self.pending
            .borrow_mut()
            .remove(&(path.to_owned(), max_width));
        let Some(px) = pixels else {
            // A thumbnail that fails also stops being pending.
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
            // Only the image of its row changes (the whole list does not need to be rebuilt).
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

    /// `loaded` stamp: no thumbnail is left to answer (the last one is already on screen,
    /// failed, or there was none to request).
    fn stamp_loaded(&self) {
        if crate::timing::enabled() && self.pending.borrow().is_empty() {
            crate::stamp!("loaded", "tab=capturas n={}", self.thumbs.borrow().len());
        }
    }

    /// Opens the viewer on screenshot `i` (or moves to it).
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

    /// After the list changes, the viewer stays on the screenshot being seen (`viewing`): its
    /// index moves to the new position, or the viewer closes if it is no longer there.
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

    /// Deletes the screenshot being seen (`viewing`), not the one at the viewer index.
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

    /// Result of [`ScreenshotActions::delete`]: out of the list and the viewer moves to the
    /// next one (or closes if none are left).
    pub fn deleted(&self, instance: &str, file: &str, result: Result<(), Failure>) {
        if self.instance.borrow().as_deref() != Some(instance) {
            return;
        }
        if let Err(f) = result {
            self.detail.controller().toast(&f.message, true);
            // Its file may be gone (deleted in the file manager).
            self.load();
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
        if self.list_seen != self.list_seq {
            // A read already under way may still have it: its answer does not count.
            self.request_list(instance);
        }
        if self.viewing.borrow().as_deref() == Some(removed.path.as_path()) {
            *self.viewing.borrow_mut() = None;
            // Asked about the one that is gone, not about the next one.
            st.set_confirm_delete(false);
            match after_delete(index, left) {
                Some(next) => self.view(next as i32),
                None => st.set_viewer_open(false),
            }
        } else {
            self.follow_viewing(&st);
        }
    }
}

/// [`ScreenshotActions`] against the core.
pub struct CoreScreenshots(pub Backend);

/// The most that is decoded from a screenshot (RGBA): the same 512 MiB cap that `image`
/// already had, so what was accepted before is still accepted. It is a local screenshot
/// and only one is alive in the viewer; what is kept per screenshot (the thumbnail) has its
/// own, [`MAX_DECODED`](crate::media::MAX_DECODED).
pub const MAX_CAPTURA: u64 = 512 << 20;

/// Decodes `path` and shrinks it to `max_width` wide (0 = no shrinking). `None` if it is
/// not an image or if, decoded, it would exceed [`MAX_CAPTURA`]. A thumbnail
/// (`max_width` > 0) does not exceed [`MAX_DECODED`](crate::media::MAX_DECODED): a very tall
/// image is cropped at the bottom.
///
/// If what comes out of here changes (the shrink filter, the color, the size), also change
/// [`THUMB_MAGIC`]: the thumbnail cache does not store the algorithm version, and without
/// that the old ones would keep being served for screenshots that have not changed.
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
    // The default limits of `image` (512 MiB reserve), as when `decode()` was called.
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

/// Disk thumbnail cache of an instance: one per screenshot, named
/// `<hash del archivo>-<mtime en ns>-<bytes>`. If the screenshot changes date or size, the
/// old thumbnail is no longer valid. Any I/O failure only drops the cache: the thumbnail is
/// decoded again.
pub struct ThumbCache {
    dir: PathBuf,
}

/// Header of a saved thumbnail: mark, width, height and bytes of the PNG that follows it
/// (compressed it weighs a fraction of the raw pixels).
///
/// The mark is also the version of [`decode`]: bump it (`SHT3`...) every time its shrinking
/// changes. Thumbnails saved with another mark are not accepted and are redone; the entry
/// name carries only the state of the screenshot.
const THUMB_MAGIC: &[u8; 4] = b"SHT3";
const THUMB_HEADER: usize = 16;
/// Pixel cap that is accepted when reading a saved thumbnail.
const THUMB_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// After how long an unrenamed `.tmp-` is taken as a cut-off write (the app closed or was
/// killed while saving) and [`ThumbCache::keep_only`] deletes it.
const TMP_VIEJO: Duration = Duration::from_secs(10 * 60);

fn prefix(file: &str) -> String {
    format!("{:016x}-", crate::media::fnv64(file))
}

impl ThumbCache {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Folder of the thumbnails of instance `id` (`<datos>/cache/thumbs/<id>`); `None` if `id`
    /// is not a single-piece name (`..`, `a/b`, empty...), so it never points outside `thumbs`.
    pub fn instance_dir(paths: &lcore::paths::Paths, id: &str) -> Option<PathBuf> {
        let id = lcore::paths::single_segment(id).ok()?;
        Some(paths.root().join("cache").join("thumbs").join(id))
    }

    /// The cache of the instance that screenshot `path` belongs to
    /// (`<instancias>/<id>/game/screenshots/<archivo>`); `None` if it is not under the
    /// instances folder.
    pub fn for_screenshot(paths: &lcore::paths::Paths, path: &Path) -> Option<Self> {
        let rel = path.strip_prefix(paths.instances_dir()).ok()?;
        let id = rel.components().next()?.as_os_str().to_str()?;
        Self::for_instance(paths, id)
    }

    /// The cache of instance `id`; `None` if the id is not valid.
    pub fn for_instance(paths: &lcore::paths::Paths, id: &str) -> Option<Self> {
        Some(Self::new(Self::instance_dir(paths, id)?))
    }

    /// Name of the entry for `path` with its current state on disk.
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
        // Fast: it is saved on the first load and weighs almost the same as the best one.
        enc.set_compression(png::Compression::Fast);
        enc.write_header()?.write_image_data(px.as_bytes())?;
        let len = u32::try_from(out.len() - THUMB_HEADER)
            .map_err(|_| png::EncodingError::LimitsExceeded)?;
        out[12..THUMB_HEADER].copy_from_slice(&len.to_le_bytes());
        Ok(out)
    }

    /// Saves thumbnail `px` of screenshot `path` as `entry`, unless the screenshot is gone or
    /// has changed since it was decoded: this way a deferred write does not recreate what
    /// `forget` or `forget_instance` just deleted. Each check and the write that follows it run
    /// under [`BORRADO`], which deletes also take, and they cannot interleave.
    ///
    /// Before encoding the PNG (which costs CPU) it checks that there is something to save
    /// and somewhere to put it: that the screenshot is unchanged and that a file can be
    /// created in the folder. If not, nothing is encoded.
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
                // It is written separately and renamed: nobody reads a half-written thumbnail.
                fs::write(&tmp, data)
                    .and_then(|()| fs::rename(&tmp, entry))
                    .map(|()| true)
            });
        if !matches!(r, Ok(true)) {
            let _ = fs::remove_file(&tmp);
        }
        r.map(drop)
    }

    /// Deletes the thumbnails of screenshot `file` (all its versions).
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

    /// Keeps only the thumbnails of the screenshots `files`, and of each one the last written
    /// (the others are from an earlier state of the screenshot and are no longer used). It is
    /// done when listing, once per folder, and not when saving each thumbnail: walking the
    /// whole folder for each one costs more the more screenshots there are.
    pub fn keep_only(&self, files: &[&str]) {
        let keep: HashSet<String> = files.iter().map(|f| prefix(f)).collect();
        let Ok(rd) = fs::read_dir(&self.dir) else {
            return;
        };
        // (screenshot, width) -> the newest: (write date, name, path).
        let mut ultima: HashMap<(String, String), (SystemTime, String, PathBuf)> = HashMap::new();
        for e in rd.flatten() {
            let name = e.file_name();
            let Some(name) = name.to_str() else { continue };
            // The `.tmp` files of a write in progress (it lasts milliseconds) are respected; those
            // left by a cut-off one are not.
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

    /// Deletes the folder of instance `id` (it was deleted or sent to the trash).
    pub fn forget_instance(paths: &lcore::paths::Paths, id: &str) {
        if let Some(dir) = Self::instance_dir(paths, id) {
            let _borrado = BORRADO.lock().unwrap_or_else(|e| e.into_inner());
            let _ = fs::remove_dir_all(dir);
        }
    }

    /// Deletes the thumbnail folders of instances that no longer exist: those not in `ids`
    /// (the listed instances). An instance deleted from the CLI does not go through
    /// `forget_instance`. Those in the trash are not kept either: when sent there they were
    /// already deleted and, if restored, they are rebuilt. It only looks at folders; it touches
    /// nothing if it cannot read `thumbs`.
    pub fn forget_orphans(paths: &lcore::paths::Paths, ids: &[String]) {
        let Ok(rd) = fs::read_dir(paths.root().join("cache").join("thumbs")) else {
            return;
        };
        for e in rd.flatten() {
            let Ok(t) = e.file_type() else { continue };
            let Some(name) = e.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if t.is_dir() && !ids.contains(&name) {
                let _borrado = BORRADO.lock().unwrap_or_else(|e| e.into_inner());
                let _ = fs::remove_dir_all(e.path());
            }
        }
    }
}

/// What is left to save of a freshly decoded thumbnail: the screenshot, its cache entry
/// (computed when decoding) and the pixels.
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

/// Serializes saving a thumbnail with deleting (a screenshot or an instance): without it,
/// a delete could land between the check that the screenshot is still there and the write,
/// and the entry would reappear.
static BORRADO: Mutex<()> = Mutex::new(());

/// Thumbnail of `path` at `max_width`: from the cache if it is still valid and, if not,
/// decoded. In that case it also returns what must be saved for next time (it is not saved
/// here, so the turn can be released sooner).
fn cargar(cache: &ThumbCache, path: &Path, max_width: u32) -> (Option<Pixels>, Option<PorGuardar>) {
    // The state is read before reading: if the screenshot changes in the meantime, the entry
    // that gets saved no longer matches its new state.
    let entry = cache.entry(path, max_width);
    if let Some(px) = entry.as_deref().and_then(ThumbCache::read) {
        return (Some(px), None);
    }
    let Some(px) = decode(path, max_width) else {
        return (None, None);
    };
    // `clone` shares the pixels, it does not copy them.
    let guardar = entry.map(|entry| PorGuardar {
        path: path.to_owned(),
        max_width,
        entry,
        px: px.clone(),
    });
    (Some(px), guardar)
}

/// Thumbnail of `path` at `max_width`: from the cache if it is still valid and, if not,
/// decoded (and saved for next time). Old versions of the same screenshot are removed by
/// [`ThumbCache::keep_only`] when listing.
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

/// How many thumbnails are decoded at once: one per core. Without a cap, an instance with a
/// hundred screenshots launched a hundred decodes (8 MB each) that shared the CPU and all
/// arrived at the end. With 2 or 3 turns per core the full open takes less time, but the
/// first ones arrive later and memory goes up (measured in PR #220).
fn thumb_gate() -> &'static Arc<tokio::sync::Semaphore> {
    static GATE: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
    GATE.get_or_init(|| {
        Arc::new(tokio::sync::Semaphore::new(
            std::thread::available_parallelism().map_or(1, usize::from),
        ))
    })
}

/// Thumbnails requested from [`spawn_load`] whose result has not been given yet.
static EN_CURSO: AtomicUsize = AtomicUsize::new(0);

/// Already decoded thumbnails waiting to be saved (the cache, what is left).
static POR_GUARDAR: Mutex<Vec<(Arc<ThumbCache>, PorGuardar)>> = Mutex::new(Vec::new());

/// Cap of thumbnails waiting to be saved (about 0.8 MB each): if reached, they are saved
/// now, even if some are still left to load.
const TOPE_POR_GUARDAR: usize = 64;

/// A thumbnail that was requested and is not yet resolved. When dropped, if it was the last
/// one in progress, it saves the ones that were waiting: the write (encoding the PNG) is CPU
/// work that is not urgent, and done in between it delays the ones being viewed.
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

/// Loads `path` in tokio and calls `done` with the result from a background thread.
/// Thumbnails enter by turn (in the order they are requested, that is, the list order); the
/// viewer image waits for none.
///
/// The turn covers only what is needed to have the thumbnail (reading or decoding it):
/// `done` is called as soon as it is ready and the turn is released. Freshly decoded ones
/// are saved to the cache afterwards, when no other is left to load. That is why when
/// `done` is called the thumbnail may not be on disk yet.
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
    fn list(&self, instance: &str, seq: u64) {
        let (core, id) = (self.0.core.clone(), instance.to_owned());
        self.0.rt.spawn(async move {
            let r = core.list_screenshots(&id).await;
            if let Ok(list) = &r
                && let Some(cache) = ThumbCache::for_instance(core.paths(), &id)
            {
                // Thumbnails of screenshots that are no longer there (deleted outside Shard).
                let files: Vec<String> = list.iter().map(|s| s.file.clone()).collect();
                tokio::task::spawn_blocking(move || {
                    cache.keep_only(&files.iter().map(String::as_str).collect::<Vec<_>>())
                });
            }
            post(move |s| s.listed_seq(&id, seq, r.map_err(|e| Failure::new(&s.lang(), &e))));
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
                // Disk I/O: off the tokio threads.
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
    fn list(&self, instance: &str, _: u64) {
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
        // 2026-10-11 13:30 and 2026-10-06 0:30 (UTC, already "local").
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
