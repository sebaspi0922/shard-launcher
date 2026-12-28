//! Skins screen (skins/skins_page.dart): Microsoft account profile, textures, change skin
//! (PNG or URL, classic or slim), reset and capes. The logic of what can be applied is in
//! `Model` (pure); `Skins` copies it to `SkinsState` and paints the viewer with `skin_mesh`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use slint::{ComponentHandle, Image, ModelRc, SharedPixelBuffer, VecModel};

use crate::accounts::{Account, Accounts};
use crate::cache::Capped;
use crate::controller::{Controller, sync};
use crate::errors::Failure;
use crate::skin::SkinTexture;
use crate::skin_mesh::{self, Camera, Pixels};
use crate::{AccountChip, CapeItem, LoadState, MainWindow, SkinView, SkinsState, i18n};

#[derive(Clone, Debug, PartialEq)]
pub struct SkinRef {
    pub url: String,
    pub slim: bool,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CapeRef {
    pub id: String,
    pub url: String,
    pub alias: Option<String>,
    pub active: bool,
}

/// Skins and capes of an account (`ProfileView`).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Profile {
    pub skins: Vec<SkinRef>,
    pub capes: Vec<CapeRef>,
}

impl Profile {
    pub fn from_core(p: &lcore::auth::mc::Profile) -> Self {
        Self {
            skins: p
                .skins
                .iter()
                .map(|s| SkinRef {
                    url: s.url.clone(),
                    slim: s.variant.eq_ignore_ascii_case("slim"),
                    active: s.state == "ACTIVE",
                })
                .collect(),
            capes: p
                .capes
                .iter()
                .map(|c| CapeRef {
                    id: c.id.clone(),
                    url: c.url.clone(),
                    alias: c.alias.clone(),
                    active: c.state == "ACTIVE",
                })
                .collect(),
        }
    }

    /// The active one or, if none is, the first.
    pub fn active_skin(&self) -> Option<&SkinRef> {
        self.skins.iter().find(|s| s.active).or(self.skins.first())
    }

    pub fn active_cape(&self) -> Option<&CapeRef> {
        self.capes.iter().find(|c| c.active)
    }
}

/// A requested texture.
#[derive(Clone, Debug)]
pub enum Tex {
    Loading,
    Ready(Rc<SkinTexture>),
    /// It could not be downloaded or it is not an image.
    Missing,
}

impl Tex {
    fn ready(&self) -> Option<&Rc<SkinTexture>> {
        match self {
            Tex::Ready(t) => Some(t),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub enum ProfileLoad {
    #[default]
    Loading,
    Ready(Profile),
    Failed(Failure),
}

/// What «Aplicar skin» does.
#[derive(Clone, Debug, PartialEq)]
pub enum Apply {
    Upload {
        path: String,
        slim: bool,
    },
    Url {
        url: String,
        slim: bool,
    },
    /// Only the model changes: the same texture with other arms.
    Model {
        url: String,
        slim: bool,
    },
    /// The chosen PNG is not a valid skin.
    InvalidPng,
    Nothing,
}

/// State of the screen (what in Flutter is `_SkinsBodyState` + providers).
#[derive(Default)]
pub struct Model {
    pub account: Option<Account>,
    pub accounts_loaded: bool,
    pub profile: ProfileLoad,
    pub textures: HashMap<String, Tex>,
    pub from_url: bool,
    /// PNG local elegido y su textura.
    pub file: Option<String>,
    pub local: Option<Tex>,
    pub url: String,
    /// Chosen model; `None` = that of the current skin.
    pub slim: Option<bool>,
    pub busy: bool,
    /// File, link and model of the skin being applied: if it works, only they are cleared.
    pub sent: (Option<String>, String, Option<bool>),
    /// Cape being applied (`""` = remove cape).
    pub cape_busy: Option<String>,
    /// Last turn handed to a write (skin or cape).
    pub write_seq: u64,
    /// Turn of the apply or reset in flight (0 = none). Only its result turns off `busy` and
    /// changes the profile: that of another visit to the account or of a write that is no longer
    /// in flight is discarded.
    pub apply_turn: u64,
    /// The same for the cape in flight (`cape_busy`).
    pub cape_turn: u64,
    /// Goes up with each texture that arrives (for the viewer's fingerprint).
    pub tex_seq: u64,
    /// Turn of the last profile read requested. A result from apply/reset/cape raises it: reads
    /// requested earlier are no longer valid.
    pub profile_seq: u64,
}

impl Model {
    /// Marks an apply or reset in flight and returns its turn.
    fn start_apply(&mut self) -> u64 {
        self.busy = true;
        self.write_seq += 1;
        self.apply_turn = self.write_seq;
        self.apply_turn
    }

    /// Marca la capa `id` en vuelo y devuelve su turno.
    fn start_cape(&mut self, id: &str) -> u64 {
        self.cape_busy = Some(id.to_owned());
        self.write_seq += 1;
        self.cape_turn = self.write_seq;
        self.cape_turn
    }

    pub fn profile(&self) -> Option<&Profile> {
        match &self.profile {
            ProfileLoad::Ready(p) => Some(p),
            _ => None,
        }
    }

    pub fn slim(&self) -> bool {
        self.slim
            .or_else(|| self.profile().and_then(|p| p.active_skin()).map(|s| s.slim))
            .unwrap_or(false)
    }

    fn preview_tex(&self) -> Option<&Rc<SkinTexture>> {
        if self.from_url || self.file.is_none() {
            return None;
        }
        self.local.as_ref().and_then(Tex::ready)
    }

    /// There is a valid PNG in view (instead of the current skin).
    pub fn show_preview(&self) -> bool {
        self.preview_tex().is_some_and(|t| t.valid_skin_size())
    }

    /// The chosen PNG was already read and is not usable.
    pub fn preview_error(&self) -> bool {
        !self.from_url
            && self.file.is_some()
            && !matches!(self.local, None | Some(Tex::Loading))
            && !self.show_preview()
    }

    fn current(&self) -> Option<&SkinRef> {
        self.profile().and_then(|p| p.active_skin())
    }

    pub fn skin_tex(&self) -> Option<&Tex> {
        self.current().and_then(|s| self.textures.get(&s.url))
    }

    /// Texture that the viewer paints.
    pub fn shown(&self) -> Option<Rc<SkinTexture>> {
        if self.show_preview() {
            return self.preview_tex().cloned();
        }
        self.skin_tex().and_then(Tex::ready).cloned()
    }

    pub fn cape_tex(&self) -> Option<Rc<SkinTexture>> {
        let cape = self.profile()?.active_cape()?;
        self.textures.get(&cape.url).and_then(Tex::ready).cloned()
    }

    pub fn can_apply(&self) -> bool {
        !self.busy
            && ((!self.from_url && self.show_preview())
                || (self.from_url && !self.url.trim().is_empty())
                || self.current().is_some_and(|s| s.slim != self.slim()))
    }

    pub fn plan_apply(&self) -> Apply {
        let slim = self.slim();
        if !self.from_url
            && let Some(path) = &self.file
        {
            return if self.show_preview() {
                Apply::Upload {
                    path: path.clone(),
                    slim,
                }
            } else {
                Apply::InvalidPng
            };
        }
        if self.from_url && !self.url.trim().is_empty() {
            return Apply::Url {
                url: self.url.trim().to_owned(),
                slim,
            };
        }
        match self.current() {
            Some(s) => Apply::Model {
                url: s.url.clone(),
                slim,
            },
            None => Apply::Nothing,
        }
    }
}

/// What the screen requests outside the UI. Each method delivers its result with [`post`].
pub trait SkinActions {
    /// → [`Skins::set_profile`] with the same `seq`.
    fn load_profile(&self, account: &str, seq: u64);
    /// → [`Skins::texture_loaded`].
    fn load_texture(&self, url: &str);
    /// File dialog → [`Skins::file_picked`].
    fn pick_file(&self, filter_label: &str);
    /// → [`Skins::local_loaded`].
    fn load_local(&self, path: &str);
    /// Upload, URL or change the model → [`Skins::changed`] with the same `turn`.
    fn apply(&self, account: &str, what: &Apply, turn: u64);
    /// Reset → [`Skins::changed`] with the same `turn`.
    fn reset(&self, account: &str, turn: u64);
    /// `None` = no cape → [`Skins::cape_done`] with the same `turn`.
    fn cape(&self, account: &str, id: Option<&str>, turn: u64);
}

thread_local! {
    static SKINS: RefCell<Option<Rc<Skins>>> = const { RefCell::new(None) };
}

/// Runs `f` on the UI thread with the Skins controller.
pub fn post(f: impl FnOnce(&Skins) + Send + 'static) {
    crate::slot::post_to(&SKINS, move |x| f(x));
}

/// `f` with the Skins controller, already on the UI thread.
pub fn with(f: impl FnOnce(&Skins)) {
    crate::slot::with_slot(&SKINS, |x| f(x));
}

/// Key of the last image painted by view.
type RenderKey = (i32, u32, u32, i64, i64, i32);

/// Key of a light behind the skin: its size and its colour, which changes with the style.
type StageKey = (u32, u32, [u8; 3]);

/// Cap of the cape previews (one per cape and scale).
const CAPE_PREVIEW_BYTES: usize = 16 << 20;

pub struct Skins {
    ui: slint::Weak<MainWindow>,
    shell: Rc<Controller>,
    accounts: Rc<Accounts>,
    actions: Box<dyn SkinActions>,
    pub model: RefCell<Model>,
    renders: RefCell<HashMap<i32, (RenderKey, Image)>>,
    stages: RefCell<HashMap<StageKey, Image>>,
    capes: Rc<VecModel<CapeItem>>,
    cape_previews: RefCell<Capped<(String, u32)>>,
}

fn image(p: &Pixels) -> Image {
    Image::from_rgba8(SharedPixelBuffer::clone_from_slice(
        &p.rgba, p.width, p.height,
    ))
}

/// Fingerprint of what the viewer paints (texture in view, cape and model): if it changes,
/// Slint requests the image again.
fn visual_revision(m: &Model) -> i32 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    m.shown().map(|t| Rc::as_ptr(&t) as usize).hash(&mut h);
    m.cape_tex().map(|t| Rc::as_ptr(&t) as usize).hash(&mut h);
    m.slim().hash(&mut h);
    m.tex_seq.hash(&mut h);
    h.finish() as i32
}

/// Light behind the skin: a radial gradient of one colour centered at (0, −0.2), radius 0.9 of
/// the short side. Only the alpha changes, from `from_alpha` at the centre to `to_alpha`.
pub fn stage_pixels(
    w: f64,
    h: f64,
    scale: f64,
    tint: [u8; 3],
    from_alpha: f64,
    to_alpha: f64,
) -> Pixels {
    let (pw, ph) = (
        (w * scale).round().max(1.0) as u32,
        (h * scale).round().max(1.0) as u32,
    );
    let (cx, cy) = (w * scale / 2.0, h * scale * 0.4);
    let r = 0.9 * (w.min(h)) * scale;
    let mut rgba = Vec::with_capacity((pw * ph * 4) as usize);
    for y in 0..ph {
        for x in 0..pw {
            let d = ((x as f64 + 0.5 - cx).powi(2) + (y as f64 + 0.5 - cy).powi(2)).sqrt();
            let t = (d / r).min(1.0);
            let a = from_alpha + (to_alpha - from_alpha) * t;
            rgba.extend_from_slice(&[tint[0], tint[1], tint[2], (a * 255.0).round() as u8]);
        }
    }
    Pixels {
        width: pw,
        height: ph,
        rgba,
    }
}

impl Skins {
    pub fn new(
        ui: &MainWindow,
        shell: Rc<Controller>,
        accounts: Rc<Accounts>,
        actions: Box<dyn SkinActions>,
    ) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            shell,
            accounts: accounts.clone(),
            actions,
            model: RefCell::default(),
            renders: RefCell::default(),
            stages: RefCell::default(),
            capes: Rc::new(VecModel::default()),
            cape_previews: RefCell::new(Capped::new(CAPE_PREVIEW_BYTES)),
        });
        SKINS.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<SkinsState>();
        st.set_capes(ModelRc::from(me.capes.clone()));
        let weak = Rc::downgrade(&me);
        st.on_render(move |view, w, h, yaw, pitch, _| {
            weak.upgrade()
                .map(|s| s.render(view, w, h, yaw, pitch))
                .unwrap_or_default()
        });
        let weak = Rc::downgrade(&me);
        st.on_stage(move |w, h| weak.upgrade().map(|s| s.stage(w, h)).unwrap_or_default());
        let weak = Rc::downgrade(&me);
        st.on_source_changed(move |url| {
            if let Some(s) = weak.upgrade() {
                s.model.borrow_mut().from_url = url;
                s.refresh();
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_url_edited(move |t| {
            if let Some(s) = weak.upgrade() {
                s.model.borrow_mut().url = t.to_string();
                s.refresh();
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_slim_changed(move |v| {
            if let Some(s) = weak.upgrade() {
                s.model.borrow_mut().slim = Some(v);
                s.refresh();
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_pick_file(move || {
            if let Some(s) = weak.upgrade() {
                s.actions
                    .pick_file(&i18n::text(&s.shell.lang(), "skinsPngFiles"));
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_clear_file(move || {
            if let Some(s) = weak.upgrade() {
                let mut m = s.model.borrow_mut();
                m.file = None;
                m.local = None;
                drop(m);
                s.refresh();
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_apply(move || {
            if let Some(s) = weak.upgrade() {
                s.apply();
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_reset(move || {
            if let Some(s) = weak.upgrade()
                && let Some(id) = s.account_id()
            {
                let turn = s.model.borrow_mut().start_apply();
                s.refresh();
                s.actions.reset(&id, turn);
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_cape(move |id| {
            if let Some(s) = weak.upgrade() {
                s.select_cape(&id);
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_retry(move || {
            if let Some(s) = weak.upgrade() {
                s.load_profile();
            }
        });
        let weak = Rc::downgrade(&me);
        accounts.on_active(move |a, chip| {
            if let Some(s) = weak.upgrade() {
                s.set_account(a.cloned(), chip);
            }
        });
        // The error and the names of the capes are written here: they follow the language.
        let (weak, painted) = (Rc::downgrade(&me), RefCell::new(me.lang()));
        me.shell.on_refresh(move |_| {
            if let Some(s) = weak.upgrade()
                && painted.replace(s.lang()) != s.lang()
            {
                s.refresh();
            }
        });
        me
    }

    fn lang(&self) -> String {
        self.shell.lang()
    }

    fn account_id(&self) -> Option<String> {
        self.model.borrow().account.as_ref().map(|a| a.id.clone())
    }

    /// New active account (or the same one with another face).
    fn set_account(&self, a: Option<Account>, chip: AccountChip) {
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<SkinsState>().set_chip(chip);
        }
        let changed = {
            let mut m = self.model.borrow_mut();
            m.accounts_loaded = true;
            let changed = m.account.as_ref().map(|x| (&x.id, x.microsoft))
                != a.as_ref().map(|x| (&x.id, x.microsoft));
            m.account = a;
            if changed {
                m.profile = ProfileLoad::Loading;
                m.file = None;
                m.local = None;
                m.url.clear();
                m.slim = None;
                m.from_url = false;
                // What was under way belonged to the other account: its result is no longer valid,
                // not even when coming back to this one (another visit).
                m.busy = false;
                m.cape_busy = None;
                m.apply_turn = 0;
                m.cape_turn = 0;
            }
            changed
        };
        if changed {
            self.load_profile();
        }
        self.refresh();
    }

    fn load_profile(&self) {
        let account = self.model.borrow().account.clone();
        if let Some(a) = account.filter(|a| a.microsoft) {
            let seq = {
                let mut m = self.model.borrow_mut();
                m.profile = ProfileLoad::Loading;
                m.profile_seq += 1;
                m.profile_seq
            };
            self.refresh();
            self.actions.load_profile(&a.id, seq);
        }
    }

    /// A Microsoft sign-in has finished: it is what an expired session asks for, and the same
    /// account may come back.
    pub fn signed_in(&self) {
        let failed = matches!(self.model.borrow().profile, ProfileLoad::Failed(_));
        if failed {
            self.load_profile();
        }
    }

    /// Turn of the last profile read (tests and scenes).
    pub fn profile_seq(&self) -> u64 {
        self.model.borrow().profile_seq
    }

    /// Profile read. Only the last read requested for the active account counts: an old read
    /// (another account, or before a change that already arrived) does not overwrite the new
    /// one.
    pub fn set_profile(&self, account: &str, seq: u64, r: Result<Profile, Failure>) {
        if self.account_id().as_deref() != Some(account) || seq != self.model.borrow().profile_seq {
            return;
        }
        match r {
            Ok(p) => self.use_profile(p),
            Err(f) => {
                self.model.borrow_mut().profile = ProfileLoad::Failed(f);
                self.refresh();
            }
        }
    }

    /// New profile: requests the missing textures.
    fn use_profile(&self, p: Profile) {
        let mut want: Vec<String> = p.active_skin().map(|s| s.url.clone()).into_iter().collect();
        want.extend(p.capes.iter().map(|c| c.url.clone()));
        {
            let mut m = self.model.borrow_mut();
            m.profile = ProfileLoad::Ready(p);
            // Requests what is missing and requests again what failed (no network, etc.).
            want.retain(|u| matches!(m.textures.get(u), None | Some(Tex::Missing)));
            for u in &want {
                m.textures.insert(u.clone(), Tex::Loading);
            }
        }
        for u in &want {
            self.actions.load_texture(u);
        }
        self.refresh();
    }

    pub fn texture_loaded(&self, url: &str, tex: Option<SkinTexture>) {
        let mut m = self.model.borrow_mut();
        m.tex_seq += 1;
        m.textures.insert(
            url.to_owned(),
            tex.map_or(Tex::Missing, |t| Tex::Ready(Rc::new(t))),
        );
        drop(m);
        self.refresh();
    }

    pub fn file_picked(&self, path: Option<String>) {
        let Some(path) = path else { return };
        {
            let mut m = self.model.borrow_mut();
            m.file = Some(path.clone());
            m.local = Some(Tex::Loading);
        }
        self.refresh();
        self.actions.load_local(&path);
    }

    pub fn local_loaded(&self, path: &str, tex: Option<SkinTexture>) {
        {
            let mut m = self.model.borrow_mut();
            if m.file.as_deref() != Some(path) {
                return;
            }
            m.tex_seq += 1;
            m.local = Some(tex.map_or(Tex::Missing, |t| Tex::Ready(Rc::new(t))));
        }
        self.refresh();
    }

    fn apply(&self) {
        let Some(id) = self.account_id() else { return };
        let plan = self.model.borrow().plan_apply();
        match plan {
            Apply::Nothing => {}
            Apply::InvalidPng => self
                .shell
                .toast(&i18n::text(&self.lang(), "skinsInvalidPng"), true),
            what => {
                let turn = {
                    let mut m = self.model.borrow_mut();
                    m.sent = (m.file.clone(), m.url.clone(), m.slim);
                    m.start_apply()
                };
                self.refresh();
                self.actions.apply(&id, &what, turn);
            }
        }
    }

    /// Turn of the apply or reset in flight (tests and scenes).
    pub fn apply_turn(&self) -> u64 {
        self.model.borrow().apply_turn
    }

    /// Turno de la capa en vuelo (tests y escenas).
    pub fn cape_turn(&self) -> u64 {
        self.model.borrow().cape_turn
    }

    /// Result of applying or resetting the skin on `account`. If meanwhile the account was
    /// changed (also if it was returned to), it is not from this screen: `turn` is no longer
    /// that of the write in flight and it is discarded. Accepted effect: the write of that
    /// visit did reach the server, but its profile (or its error) is not shown; the next
    /// profile read brings it.
    pub fn changed(&self, account: &str, turn: u64, reset: bool, r: Result<Profile, Failure>) {
        if self.account_id().as_deref() != Some(account) || turn != self.apply_turn() {
            return;
        }
        if r.is_ok() {
            // This profile is newer than any read in progress.
            self.model.borrow_mut().profile_seq += 1;
        }
        {
            let mut m = self.model.borrow_mut();
            m.busy = false;
            m.apply_turn = 0;
        }
        match r {
            Ok(p) => {
                if !reset {
                    let mut m = self.model.borrow_mut();
                    let (file, url, slim) = std::mem::take(&mut m.sent);
                    if m.file == file {
                        m.file = None;
                        m.local = None;
                    }
                    if m.url == url {
                        m.url.clear();
                    }
                    if m.slim == slim {
                        m.slim = None;
                    }
                }
                self.use_profile(p);
                self.shell.toast(
                    &i18n::text(
                        &self.lang(),
                        if reset {
                            "skinsResetDone"
                        } else {
                            "skinsApplied"
                        },
                    ),
                    false,
                );
                // The avatar face comes from the saved account.
                self.accounts.reload();
            }
            Err(f) => {
                // The service answered and did not take the skin: it is not the connection. Only
                // changing the model sends no image.
                let image = {
                    let m = self.model.borrow();
                    m.sent.0.is_some() || !m.sent.1.is_empty()
                };
                if !reset && image && f.kind == "http_status" && f.cause.is_none() {
                    self.shell
                        .toast(&i18n::text(&self.lang(), "skinsInvalidPng"), true);
                } else {
                    self.shell.toast(&f.message, true);
                }
                self.refresh();
            }
        }
    }

    fn select_cape(&self, id: &str) {
        let Some(account) = self.account_id() else {
            return;
        };
        let turn = {
            let mut m = self.model.borrow_mut();
            if m.cape_busy.is_some() {
                return;
            }
            m.start_cape(id)
        };
        self.refresh();
        self.actions
            .cape(&account, (!id.is_empty()).then_some(id), turn);
    }

    /// Result of setting or removing the cape on `account`; like [`Self::changed`], only that
    /// of the cape in flight (`turn`) counts.
    pub fn cape_done(&self, account: &str, turn: u64, r: Result<Profile, Failure>) {
        if self.account_id().as_deref() != Some(account) || turn != self.cape_turn() {
            return;
        }
        if r.is_ok() {
            // This profile is newer than any read in progress.
            self.model.borrow_mut().profile_seq += 1;
        }
        {
            let mut m = self.model.borrow_mut();
            m.cape_busy = None;
            m.cape_turn = 0;
        }
        match r {
            Ok(p) => self.use_profile(p),
            Err(f) => {
                self.shell.toast(&f.message, true);
                self.refresh();
            }
        }
    }

    fn scale(&self) -> f64 {
        self.ui
            .upgrade()
            .map(|u| u.window().scale_factor())
            .unwrap_or(1.0) as f64
    }

    fn render(&self, view: SkinView, w: f32, h: f32, yaw: f32, pitch: f32) -> Image {
        let scale = self.scale();
        let m = self.model.borrow();
        let Some(skin) = m.shown() else {
            return Image::default();
        };
        let (cam, cape, shadow, slot) = match view {
            SkinView::Main => (
                Camera {
                    yaw: yaw as f64,
                    pitch: pitch as f64,
                },
                m.cape_tex(),
                true,
                0,
            ),
            SkinView::Front => (
                Camera {
                    yaw: 0.0,
                    pitch: 0.0,
                },
                None,
                false,
                1,
            ),
            SkinView::Back => (
                Camera {
                    yaw: std::f64::consts::PI,
                    pitch: 0.0,
                },
                m.cape_tex(),
                false,
                2,
            ),
        };
        let key: RenderKey = (
            slot,
            (w as f64 * scale * 4.0) as u32,
            (h as f64 * scale * 4.0) as u32,
            (cam.yaw * 1e6) as i64,
            (cam.pitch * 1e6) as i64,
            visual_revision(&m),
        );
        if let Some((k, img)) = self.renders.borrow().get(&slot)
            && *k == key
        {
            return img.clone();
        }
        // It is painted directly into the image buffer, without copying it afterwards.
        let img = Image::from_rgba8(skin_mesh::render_buffer(
            &skin,
            cape.as_deref(),
            m.slim(),
            cam,
            w as f64,
            h as f64,
            scale,
            shadow,
        ));
        self.renders.borrow_mut().insert(slot, (key, img.clone()));
        img
    }

    fn stage(&self, w: f32, h: f32) -> Image {
        let Some(ui) = self.ui.upgrade() else {
            return Image::default();
        };
        // Before the cache: reading it is what makes Slint ask again when the style changes.
        let c = ui.global::<crate::Palette>().get_text();
        let tint = [c.red(), c.green(), c.blue()];
        let scale = self.scale();
        let key = (
            (w as f64 * scale * 4.0) as u32,
            (h as f64 * scale * 4.0) as u32,
            tint,
        );
        if let Some(img) = self.stages.borrow().get(&key) {
            return img.clone();
        }
        let img = image(&stage_pixels(w as f64, h as f64, scale, tint, 0.16, 0.0));
        let mut stages = self.stages.borrow_mut();
        // When the window is resized the sizes change: do not keep all of them.
        if stages.len() >= 8 {
            stages.clear();
        }
        stages.insert(key, img.clone());
        img
    }

    fn cape_preview(&self, url: &str, tex: &SkinTexture) -> Image {
        let scale = self.scale();
        let key = (url.to_owned(), (scale * 100.0) as u32);
        if let Some(img) = self.cape_previews.borrow_mut().get(&key) {
            return img;
        }
        let img = image(&skin_mesh::cape_preview(tex, 57.5, 92.0, scale));
        self.cape_previews.borrow_mut().insert(key, img.clone());
        img
    }

    /// Copies the model to the UI.
    pub fn refresh(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<SkinsState>();
        let lang = self.lang();
        let m = self.model.borrow();
        st.set_has_account(m.account.is_some());
        st.set_accounts_loading(!m.accounts_loaded);
        st.set_microsoft(m.account.as_ref().is_some_and(|a| a.microsoft));
        let accounts = self.accounts.accounts();
        st.set_other_microsoft(accounts.iter().any(|a| a.microsoft && !a.unavailable));
        match &m.profile {
            ProfileLoad::Loading => st.set_state(LoadState::Loading),
            ProfileLoad::Ready(_) => st.set_state(LoadState::Ready),
            ProfileLoad::Failed(f) => {
                st.set_error_message(f.text(&lang).into());
                st.set_error_detail(f.detail.as_str().into());
                st.set_state(LoadState::Failed);
            }
        }
        let shown = m.shown().is_some();
        st.set_has_texture(shown);
        st.set_texture_loading(!shown && matches!(m.skin_tex(), Some(Tex::Loading)));
        st.set_preview(m.show_preview());
        st.set_slim(m.slim());
        st.set_from_url(m.from_url);
        let name = m
            .file
            .as_deref()
            .map(|f| f.rsplit(['/', '\\']).next().unwrap_or(f))
            .unwrap_or("");
        st.set_file_name(name.into());
        st.set_preview_error(m.preview_error());
        if st.get_url() != m.url.as_str() {
            st.set_url(m.url.as_str().into());
        }
        st.set_busy(m.busy);
        st.set_can_apply(m.can_apply());
        st.set_cape_busy(m.cape_busy.is_some());
        st.set_revision(visual_revision(&m));
        let capes = m.profile().map(|p| p.capes.clone()).unwrap_or_default();
        st.set_capes_count(capes.len() as i32);
        let mut rows = vec![CapeItem {
            id: "".into(),
            label: i18n::text(&lang, "skinsNoCape").into(),
            selected: !capes.iter().any(|c| c.active),
            busy: m.cape_busy.as_deref() == Some(""),
            ..Default::default()
        }];
        for c in &capes {
            let tex = m.textures.get(&c.url);
            let preview = tex
                .and_then(Tex::ready)
                .map(|t| self.cape_preview(&c.url, t));
            rows.push(CapeItem {
                id: c.id.as_str().into(),
                label: c
                    .alias
                    .clone()
                    .unwrap_or_else(|| i18n::text(&lang, "skinsCape"))
                    .into(),
                selected: c.active,
                busy: m.cape_busy.as_deref() == Some(c.id.as_str()),
                loading: matches!(tex, Some(Tex::Loading)),
                has_preview: preview.is_some(),
                preview: preview.unwrap_or_default(),
            });
        }
        if capes.is_empty() {
            rows.clear();
        }
        // Row by row: recreating the tiles would take the focus and the tooltip away.
        sync(&self.capes, rows);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skin::{sample_cape, sample_skin};

    fn model() -> Model {
        let mut m = Model {
            profile: ProfileLoad::Ready(Profile {
                skins: vec![SkinRef {
                    url: "s".into(),
                    slim: true,
                    active: true,
                }],
                capes: vec![CapeRef {
                    id: "c1".into(),
                    url: "c".into(),
                    alias: None,
                    active: true,
                }],
            }),
            ..Default::default()
        };
        m.textures
            .insert("s".into(), Tex::Ready(Rc::new(sample_skin())));
        m
    }

    #[test]
    fn sin_cambios_no_se_puede_aplicar() {
        let m = model();
        assert!(m.slim());
        assert!(!m.can_apply());
        assert_eq!(
            m.plan_apply(),
            Apply::Model {
                url: "s".into(),
                slim: true
            }
        );
    }

    #[test]
    fn cambiar_solo_el_modelo() {
        let mut m = model();
        m.slim = Some(false);
        assert!(m.can_apply());
        assert_eq!(
            m.plan_apply(),
            Apply::Model {
                url: "s".into(),
                slim: false
            }
        );
        m.busy = true;
        assert!(!m.can_apply());
    }

    #[test]
    fn url_y_png() {
        let mut m = model();
        m.from_url = true;
        m.url = "  ".into();
        assert!(!m.can_apply());
        m.url = " https://x/skin.png ".into();
        assert_eq!(
            m.plan_apply(),
            Apply::Url {
                url: "https://x/skin.png".into(),
                slim: true
            }
        );

        let mut m = model();
        m.file = Some("/tmp/a.png".into());
        m.local = Some(Tex::Loading);
        assert!(!m.can_apply() && !m.preview_error());
        // A cape (64 × 32 but not a skin... it does measure 64 × 32): it is valid as an old
        // template.
        m.local = Some(Tex::Ready(Rc::new(SkinTexture {
            width: 32,
            height: 32,
            argb: vec![0; 1024],
        })));
        assert!(m.preview_error() && !m.can_apply());
        assert_eq!(m.plan_apply(), Apply::InvalidPng);
        m.local = Some(Tex::Ready(Rc::new(sample_cape(0xFF000000, 0xFFFFFFFF))));
        assert!(m.show_preview() && m.can_apply());
        assert_eq!(
            m.plan_apply(),
            Apply::Upload {
                path: "/tmp/a.png".into(),
                slim: true
            }
        );
        // With «URL» chosen, the PNG does not count.
        m.from_url = true;
        assert!(!m.show_preview());
    }

    #[test]
    fn fondo_de_estudio() {
        let p = stage_pixels(100.0, 200.0, 1.0, [255, 255, 255], 0.16, 0.05);
        assert_eq!((p.width, p.height), (100, 200));
        let a = |x: u32, y: u32| p.rgba[((y * 100 + x) * 4 + 3) as usize];
        // Centro en (50, 80): 16 %; lejos: 5 %.
        assert_eq!(a(50, 80), 41);
        assert_eq!(a(0, 199), 13);
    }
}
