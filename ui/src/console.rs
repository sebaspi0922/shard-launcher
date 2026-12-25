//! Logs tab: live console of an instance's game (console_view.dart, core/logs.dart).
//!
//! `backend::pump_events` groups the `GameLog` lines with [`Batcher`] (50 ms or 200
//! lines, like the bridge) and delivers them to [`Console`] with [`post`]. `Console`
//! keeps a bounded [`Buffer`] per instance (its most recent game since the app started,
//! like the bridge's hub) and shows the open instance's one through [`LogModel`], a
//! Slint model that builds each row when the list asks for it: the list only
//! instantiates the ones that are visible, so 5000 lines cost the same as 20.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::time::{Duration, Instant};

use lcore::events::LogStream;
use slint::{ComponentHandle, Model, ModelNotify, ModelRc, ModelTracker, VecModel};

use crate::instance::{DetailEvent, InstanceDetail};
use crate::{ConsoleState, InstanceTab, LogGroup, LogRow, MainWindow};

/// Lines per instance, like the core's ring (`kLogCapacity`).
pub const CAPACITY: usize = lcore::logs::DEFAULT_LOG_CAPACITY;
/// How often the lines cross to the UI thread (the bridge's `LOG_FLUSH`).
pub const FLUSH: Duration = Duration::from_millis(50);
/// Cap on the lines of one delivery (the bridge's `LOG_BATCH`).
pub const BATCH: usize = 200;

/// Level of a line (`LogLevel` in core/logs.dart).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    Other,
}

/// Group of levels hidden from the bar (`_LevelGroup`), in the order of the chips.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Error = 0,
    Warn = 1,
    Info = 2,
    Debug = 3,
}

impl Group {
    pub fn from_index(i: i32) -> Option<Group> {
        [Group::Error, Group::Warn, Group::Info, Group::Debug]
            .get(usize::try_from(i).ok()?)
            .copied()
    }
}

impl Level {
    pub fn group(self) -> Group {
        match self {
            Level::Error => Group::Error,
            Level::Warn => Group::Warn,
            Level::Debug | Level::Trace => Group::Debug,
            Level::Info | Level::Other => Group::Info,
        }
    }
}

/// In the order of the alternation in the Dart expressions.
const LEVELS: [&str; 8] = [
    "TRACE", "DEBUG", "INFO", "WARN", "WARNING", "ERROR", "FATAL", "SEVERE",
];

fn level_name(s: &str) -> Level {
    match s {
        "TRACE" => Level::Trace,
        "DEBUG" => Level::Debug,
        "INFO" => Level::Info,
        "WARN" | "WARNING" => Level::Warn,
        "ERROR" | "FATAL" | "SEVERE" => Level::Error,
        _ => Level::Other,
    }
}

/// `[thread/LEVEL]` or `[LEVEL]` at the start of `s`: the level name.
fn bracket(s: &str) -> Option<&str> {
    let inner = s.strip_prefix('[')?;
    let inner = &inner[..inner.find(']')?];
    let name = inner.split_once('/').map_or(inner, |(_, n)| n);
    LEVELS.contains(&name).then_some(name)
}

/// `_levelRe`: `^\s*(?:\[[^\]]*\]\s*)?\[(?:[^\]/]*/)?(NIVEL)\]` (the optional bracket
/// is tried first, like the expression).
fn leading_level(line: &str) -> Option<&str> {
    let s = line.trim_start();
    let after_first = s
        .strip_prefix('[')
        .and_then(|r| r.find(']').map(|i| r[i + 1..].trim_start()));
    after_first.and_then(bracket).or_else(|| bracket(s))
}

/// `_bareLevelRe`: `\b(NIVEL)\]?:` anywhere (the first one).
fn bare_level(line: &str) -> Option<&str> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    for (i, _) in line.char_indices() {
        if line[..i].chars().next_back().is_some_and(word) {
            continue;
        }
        let rest = &line[i..];
        for name in LEVELS {
            if let Some(after) = rest.strip_prefix(name) {
                let after = after.strip_prefix(']').unwrap_or(after);
                if after.starts_with(':') {
                    return Some(name);
                }
            }
        }
    }
    None
}

/// `_continuationRe`: stack trace lines (`\tat …`, `Caused by: …`, `... 12 more`).
fn continuation(line: &str) -> bool {
    let trimmed = line.trim_start();
    let indented = trimmed.len() < line.len();
    line.starts_with('\t')
        || (indented && trimmed.starts_with("at "))
        || trimmed.starts_with("Caused by: ")
        || trimmed.strip_prefix("... ").is_some_and(|r| {
            let digits = r.len() - r.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            digits > 0 && r[digits..].starts_with(" more")
        })
}

/// Level of a line (`parseLogLevel`). Continuations inherit the previous one's.
pub fn parse_level(line: &str, previous: Option<Level>, stderr: bool) -> Level {
    if let Some(name) = leading_level(line).or_else(|| bare_level(line)) {
        return level_name(name);
    }
    if let Some(p) = previous
        && continuation(line)
    {
        return p;
    }
    if line.contains("Exception") || line.contains("Error:") {
        return Level::Error;
    }
    if stderr { Level::Warn } else { Level::Other }
}

/// A line as it comes out of the game.
#[derive(Clone, Debug, PartialEq)]
pub struct RawLine {
    pub text: String,
    pub stderr: bool,
}

impl RawLine {
    pub fn new(text: impl Into<String>, stderr: bool) -> Self {
        Self {
            text: text.into(),
            stderr,
        }
    }
}

/// Pending lines of a game.
pub type Batch = (u64, Vec<RawLine>);

/// Groups the lines before crossing to the UI thread (the bridge's `subscribe_events`): a
/// game goes out whole on reaching [`BATCH`] lines, and all of them after [`FLUSH`] from
/// the first pending one or before another event.
#[derive(Default)]
pub struct Batcher {
    pending: Vec<Batch>,
    since: Option<Instant>,
}

impl Batcher {
    /// Records a line; returns the batch of its game if it is already full.
    pub fn push(
        &mut self,
        game_id: u64,
        stream: LogStream,
        text: String,
        now: Instant,
    ) -> Option<Batch> {
        self.since.get_or_insert(now);
        let i = match self.pending.iter().position(|(g, _)| *g == game_id) {
            Some(i) => i,
            None => {
                self.pending.push((game_id, Vec::new()));
                self.pending.len() - 1
            }
        };
        self.pending[i].1.push(RawLine {
            text,
            stderr: stream == LogStream::Stderr,
        });
        if self.pending[i].1.len() < BATCH {
            return None;
        }
        let batch = self.pending.remove(i);
        if self.pending.is_empty() {
            self.since = None;
        }
        Some(batch)
    }

    /// When to flush (`None` = nothing is pending).
    pub fn deadline(&self) -> Option<Instant> {
        self.since.map(|t| t + FLUSH)
    }

    /// Everything pending, in the order in which each game started.
    pub fn take(&mut self) -> Vec<Batch> {
        self.since = None;
        std::mem::take(&mut self.pending)
    }
}

/// A line with its level.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub text: String,
    pub level: Level,
}

/// Latest lines of an instance (`LogBuffer` in core/logs.dart), with the per-group count
/// kept up to date.
#[derive(Clone, Debug)]
pub struct Buffer {
    lines: VecDeque<Entry>,
    counts: [usize; 4],
    capacity: usize,
    /// Game the lines belong to.
    pub game: Option<u64>,
}

impl Default for Buffer {
    fn default() -> Self {
        Self::new(CAPACITY)
    }
}

impl Buffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            lines: VecDeque::new(),
            counts: [0; 4],
            capacity: capacity.max(1),
            game: None,
        }
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn get(&self, i: usize) -> Option<&Entry> {
        self.lines.get(i)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Entry> {
        self.lines.iter()
    }

    /// Lines per group (Errors, Warnings, Info, Debug).
    pub fn counts(&self) -> [usize; 4] {
        self.counts
    }

    /// Adds the lines; returns how many old ones were discarded.
    pub fn push(&mut self, lines: impl IntoIterator<Item = RawLine>) -> usize {
        let mut prev = self.lines.back().map(|e| e.level);
        let mut dropped = 0;
        for l in lines {
            let text = lcore::logs::strip_ansi(&l.text);
            let level = parse_level(&text, prev, l.stderr);
            prev = Some(level);
            self.counts[level.group() as usize] += 1;
            self.lines.push_back(Entry { text, level });
            if self.lines.len() > self.capacity
                && let Some(old) = self.lines.pop_front()
            {
                self.counts[old.level.group() as usize] -= 1;
                dropped += 1;
            }
        }
        dropped
    }

    /// Empties the view without forgetting the game.
    pub fn clear(&mut self) {
        self.lines.clear();
        self.counts = [0; 4];
    }

    /// New game: empty lines.
    pub fn reset(&mut self, game: u64) {
        self.clear();
        self.game = Some(game);
    }
}

/// Bar filter: text (case-folded) and hidden groups.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    query: String,
    pub hidden: [bool; 4],
}

impl Filter {
    pub fn set_query(&mut self, q: &str) {
        self.query = q.trim().to_lowercase();
    }

    pub fn toggle(&mut self, g: Group) {
        self.hidden[g as usize] = !self.hidden[g as usize];
    }

    pub fn is_empty(&self) -> bool {
        self.query.is_empty() && !self.hidden.contains(&true)
    }

    pub fn matches(&self, e: &Entry) -> bool {
        !self.hidden[e.level.group() as usize]
            && (self.query.is_empty() || e.text.to_lowercase().contains(&self.query))
    }
}

/// What is shown: indices of `buffer` that pass the filter.
fn visible(buffer: &Buffer, filter: &Filter) -> Vec<usize> {
    if filter.is_empty() {
        return (0..buffer.len()).collect();
    }
    buffer
        .iter()
        .enumerate()
        .filter(|(_, e)| filter.matches(e))
        .map(|(i, _)| i)
        .collect()
}

/// Text that «Copiar» ("Copy") copies: the visible lines, one per row, and how many there are.
pub fn copy_text(buffer: &Buffer, filter: &Filter) -> (String, usize) {
    let rows = visible(buffer, filter);
    let text = rows
        .iter()
        .filter_map(|&i| buffer.get(i))
        .map(|e| e.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    (text, rows.len())
}

/// All the consoles: buffer per instance, which instance each game goes to, which one is
/// shown, with what filter and which rows pass.
#[derive(Default)]
pub struct Hub {
    buffers: HashMap<String, Buffer>,
    games: HashMap<u64, String>,
    shown: Option<String>,
    filter: Filter,
    rows: Vec<usize>,
}

/// How what is shown changed.
#[derive(Debug, PartialEq)]
enum Change {
    None,
    Added(usize, usize),
    /// The console is full: the first `gone` rows left and there are `added` new ones at the end.
    Moved {
        gone: usize,
        added: usize,
    },
    Reset,
}

impl Hub {
    pub fn buffer(&self, id: &str) -> Option<&Buffer> {
        self.buffers.get(id)
    }

    fn shown_buffer(&self) -> Option<&Buffer> {
        self.shown.as_deref().and_then(|id| self.buffers.get(id))
    }

    /// `GameStarted` (or a game open at startup): the new game replaces the instance's
    /// previous one.
    fn started(&mut self, game_id: u64, instance_id: &str) -> Change {
        self.games.insert(game_id, instance_id.to_owned());
        let b = self.buffers.entry(instance_id.to_owned()).or_default();
        if b.game == Some(game_id) {
            return Change::None;
        }
        b.reset(game_id);
        self.refilter_if_shown(instance_id)
    }

    fn lines(&mut self, game_id: u64, lines: Vec<RawLine>) -> Change {
        let Some(id) = self.games.get(&game_id).cloned() else {
            return Change::None;
        };
        let b = self.buffers.entry(id.clone()).or_default();
        // Leftovers from a previous game of the instance: they are no longer shown.
        if b.game != Some(game_id) {
            return Change::None;
        }
        let before = b.len();
        let dropped = b.push(lines);
        if dropped > 0 {
            let gone = self.rows.partition_point(|&i| i < dropped);
            let kept = self.rows.len() - gone;
            let change = self.refilter_if_shown(&id);
            if change == Change::None || kept == 0 {
                return change;
            }
            let added = self.rows.len() - kept;
            return Change::Moved { gone, added };
        }
        if self.shown.as_deref() != Some(id.as_str()) {
            return Change::None;
        }
        let b = &self.buffers[&id];
        let old = self.rows.len();
        self.rows
            .extend((before..b.len()).filter(|&i| self.filter.matches(&b.lines[i])));
        if self.rows.len() > old {
            Change::Added(old, self.rows.len() - old)
        } else {
            Change::None
        }
    }

    fn clear_shown(&mut self) -> Change {
        let Some(id) = self.shown.clone() else {
            return Change::None;
        };
        if let Some(b) = self.buffers.get_mut(&id) {
            b.clear();
        }
        self.refilter()
    }

    fn show(&mut self, id: Option<&str>) -> Change {
        self.shown = id.map(str::to_owned);
        self.filter = Filter::default();
        self.refilter()
    }

    fn refilter(&mut self) -> Change {
        self.rows = self
            .shown_buffer()
            .map(|b| visible(b, &self.filter))
            .unwrap_or_default();
        Change::Reset
    }

    fn refilter_if_shown(&mut self, id: &str) -> Change {
        if self.shown.as_deref() == Some(id) {
            self.refilter()
        } else {
            Change::None
        }
    }

    /// Row `i` of what is shown (number = position among what is shown, like Flutter's
    /// `ListView`).
    fn row(&self, i: usize) -> Option<LogRow> {
        let e = self.shown_buffer()?.get(*self.rows.get(i)?)?;
        let level = match e.level.group() {
            Group::Error => LogGroup::Error,
            Group::Warn => LogGroup::Warn,
            Group::Info => LogGroup::Info,
            Group::Debug => LogGroup::Debug,
        };
        Some(LogRow {
            number: i as i32 + 1,
            text: e.text.as_str().into(),
            level,
        })
    }
}

/// Slint model over the [`Hub`]'s visible rows: it copies nothing, each row is built
/// when the list asks for it.
pub struct LogModel {
    hub: Rc<RefCell<Hub>>,
    notify: ModelNotify,
}

impl Model for LogModel {
    type Data = LogRow;

    fn row_count(&self) -> usize {
        self.hub.borrow().rows.len()
    }

    fn row_data(&self, row: usize) -> Option<LogRow> {
        self.hub.borrow().row(row)
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

thread_local! {
    static CONSOLE: RefCell<Option<Rc<Console>>> = const { RefCell::new(None) };
}

/// Runs `f` on the UI thread with the console.
pub fn post(f: impl FnOnce(&Console) + Send + 'static) {
    crate::slot::post_to(&CONSOLE, move |x| f(x));
}

/// The same, already on the UI thread.
pub fn with(f: impl FnOnce(&Console)) {
    crate::slot::with_slot(&CONSOLE, |x| f(x));
}

/// Controller of the Logs tab (UI thread). It requests nothing from the core: the lines
/// reach it from `backend`'s event loop.
pub struct Console {
    ui: slint::Weak<MainWindow>,
    hub: Rc<RefCell<Hub>>,
    model: Rc<LogModel>,
}

impl Console {
    /// Creates the console, registers it for [`post`] and learns from the detail which
    /// instance is shown.
    pub fn new(ui: &MainWindow, detail: &InstanceDetail) -> Rc<Self> {
        let hub = Rc::new(RefCell::new(Hub::default()));
        let model = Rc::new(LogModel {
            hub: hub.clone(),
            notify: ModelNotify::default(),
        });
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            hub,
            model,
        });
        CONSOLE.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<ConsoleState>();
        st.set_rows(ModelRc::from(me.model.clone()));
        st.set_counts(ModelRc::new(VecModel::from(vec![0; 4])));
        st.set_hidden(ModelRc::new(VecModel::from(vec![false; 4])));
        let weak = Rc::downgrade(&me);
        st.on_filter(move |q| {
            if let Some(k) = weak.upgrade() {
                k.set_query(&q);
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_toggle(move |g| {
            if let Some(k) = weak.upgrade()
                && let Some(g) = Group::from_index(g)
            {
                k.toggle(g);
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_clear(move || {
            if let Some(k) = weak.upgrade() {
                k.clear();
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_copy_text(move || {
            weak.upgrade()
                .map(|k| k.copy_text().0.into())
                .unwrap_or_default()
        });
        let ctl = Rc::downgrade(detail.controller());
        st.on_copied(move |msg| {
            if let Some(c) = ctl.upgrade() {
                c.toast(&msg, false);
            }
        });
        let weak = Rc::downgrade(&me);
        detail.on(move |e| {
            let Some(k) = weak.upgrade() else { return };
            match e {
                // Each time the tab is opened, the view starts from scratch (filter, levels and
                // follow the end), like Flutter's new widget.
                DetailEvent::Shown {
                    id,
                    tab: InstanceTab::Logs,
                } => k.show(Some(id)),
                DetailEvent::Shown { .. } | DetailEvent::Closed => k.show(None),
                _ => {}
            }
        });
        me
    }

    /// New game of `instance_id` (or one open when the app started).
    pub fn started(&self, game_id: u64, instance_id: &str) {
        let c = self.hub.borrow_mut().started(game_id, instance_id);
        self.apply(c);
    }

    /// A batch of lines from `game_id`.
    pub fn lines(&self, game_id: u64, lines: Vec<RawLine>) {
        let c = self.hub.borrow_mut().lines(game_id, lines);
        self.apply(c);
    }

    /// Forgets the lines of `id`: it was deleted and another instance may take its id, or its game
    /// was opened outside this Shard, and the lines of the previous one are not its own.
    pub fn forget(&self, id: &str) {
        let c = {
            let mut h = self.hub.borrow_mut();
            h.buffers.remove(id);
            h.refilter_if_shown(id)
        };
        self.apply(c);
    }

    pub fn set_query(&self, q: &str) {
        let c = {
            let mut h = self.hub.borrow_mut();
            h.filter.set_query(q);
            h.refilter()
        };
        self.apply(c);
    }

    pub fn toggle(&self, g: Group) {
        let c = {
            let mut h = self.hub.borrow_mut();
            h.filter.toggle(g);
            h.refilter()
        };
        self.apply(c);
    }

    /// «Limpiar» ("Clear"): empties the console of the instance being shown.
    pub fn clear(&self) {
        let c = self.hub.borrow_mut().clear_shown();
        self.apply(c);
    }

    /// Text that is copied and how many lines it has.
    pub fn copy_text(&self) -> (String, usize) {
        let h = self.hub.borrow();
        match h.shown_buffer() {
            Some(b) => copy_text(b, &h.filter),
            None => (String::new(), 0),
        }
    }

    /// Buffer of an instance.
    pub fn buffer(&self, id: &str) -> Option<Buffer> {
        self.hub.borrow().buffer(id).cloned()
    }

    fn show(&self, id: Option<&str>) {
        let c = self.hub.borrow_mut().show(id);
        if let Some(ui) = self.ui.upgrade() {
            let st = ui.global::<ConsoleState>();
            st.set_query("".into());
            st.set_follow(true);
        }
        self.apply(c);
    }

    /// Avisa a la lista y copia contadores y filtro a `ConsoleState`.
    fn apply(&self, change: Change) {
        let following = || {
            let ui = self.ui.upgrade();
            ui.is_none_or(|ui| ui.global::<ConsoleState>().get_follow())
        };
        let reset = change == Change::Reset;
        match change {
            Change::None => return,
            Change::Added(i, n) => self.model.notify.row_added(i, n),
            // Told row by row, the list keeps in place what is being read.
            Change::Moved { gone, added } if !following() => {
                self.model.notify.row_removed(0, gone);
                self.model
                    .notify
                    .row_added(self.model.row_count() - added, added);
            }
            Change::Moved { .. } | Change::Reset => self.model.notify.reset(),
        }
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<ConsoleState>();
        if reset {
            st.set_down(false);
        }
        let h = self.hub.borrow();
        let (total, counts) = h
            .shown_buffer()
            .map_or((0, [0; 4]), |b| (b.len(), b.counts()));
        st.set_total(total as i32);
        st.set_shown(h.rows.len() as i32);
        let model = st.get_counts();
        for (i, n) in counts.iter().enumerate() {
            if model.row_data(i) != Some(*n as i32) {
                model.set_row_data(i, *n as i32);
            }
        }
        let hidden = st.get_hidden();
        for (i, v) in h.filter.hidden.iter().enumerate() {
            if hidden.row_data(i) != Some(*v) {
                hidden.set_row_data(i, *v);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lvl(s: &str) -> Level {
        parse_level(s, None, false)
    }

    /// Colour codes are not text, and they do not hide the level.
    #[test]
    fn colour_codes_do_not_reach_the_console() {
        let mut b = Buffer::default();
        b.push([RawLine::new(
            "\x1b[33m[12:00:03] [main/WARN]\x1b[0m: \x1b[1;31mcuidado\x1b[m",
            false,
        )]);
        let e = b.get(0).unwrap();
        assert_eq!(e.text, "[12:00:03] [main/WARN]: cuidado");
        assert_eq!(e.level, Level::Warn);
    }

    #[test]
    fn niveles_como_flutter() {
        assert_eq!(lvl("[18:02:11] [main/INFO]: Loading"), Level::Info);
        assert_eq!(lvl("[18:02:12] [main/WARN]: Mod resolution"), Level::Warn);
        assert_eq!(
            lvl("[18:02:16] [Render thread/DEBUG]: Created"),
            Level::Debug
        );
        assert_eq!(lvl("[main/ERROR] algo"), Level::Error);
        assert_eq!(lvl("  [FATAL] x"), Level::Error);
        assert_eq!(
            lvl("[a/b/INFO] x"),
            Level::Other,
            "dos barras no casan con _levelRe"
        );
        assert_eq!(
            lvl("[12:34:56 WARN]: x"),
            Level::Warn,
            "por _bareLevelRe (`WARN]:`)"
        );
        assert_eq!(lvl("2026-10-11 12:34:56 WARNING: lento"), Level::Warn);
        assert_eq!(lvl("Loader INFO: x"), Level::Info);
        assert_eq!(lvl("XINFO: x"), Level::Other, "\\b antes del nivel");
        assert_eq!(lvl("[Thread] [SEVERE] mal"), Level::Error);
        assert_eq!(
            lvl("[INFO] [main/WARN] x"),
            Level::Warn,
            "el primer corchete opcional se salta primero"
        );
        assert_eq!(lvl("java.io.FileNotFoundException: x"), Level::Error);
        assert_eq!(lvl("algo Error: y"), Level::Error);
        assert_eq!(lvl("salida suelta"), Level::Other);
        assert_eq!(parse_level("salida suelta", None, true), Level::Warn);
    }

    #[test]
    fn las_continuaciones_heredan() {
        let e = Some(Level::Error);
        assert_eq!(
            parse_level("\tat net.minecraft.Foo(Foo.java:1)", e, true),
            Level::Error
        );
        assert_eq!(parse_level("    at x", e, false), Level::Error);
        assert_eq!(
            parse_level(
                "Caused by: java.lang.NullPointerException",
                Some(Level::Info),
                false
            ),
            Level::Info
        );
        assert_eq!(parse_level("\t... 12 more", e, false), Level::Error);
        assert_eq!(
            parse_level("... 12 more", Some(Level::Info), false),
            Level::Info
        );
        assert_eq!(
            parse_level("at x", Some(Level::Info), false),
            Level::Other,
            "sin sangría no es continuación"
        );
        assert_eq!(
            parse_level("\t- sodium", Some(Level::Info), false),
            Level::Info
        );
        assert_eq!(parse_level("\t- sodium", None, false), Level::Other);
    }

    #[test]
    fn el_registro_de_ejemplo_cuenta_como_el_golden() {
        let mut b = Buffer::default();
        b.push(crate::fixtures::logs::sample_log());
        assert_eq!(b.len(), 21);
        // Errors 4, Warnings 2, Info 14, Debug 1 (instance_logs_es.png).
        assert_eq!(b.counts(), [4, 2, 14, 1]);
    }

    #[test]
    fn el_bufer_se_acota_y_lleva_la_cuenta() {
        let mut b = Buffer::new(3);
        let d = b.push(
            ["[a/ERROR] 1", "[a/INFO] 2", "[a/INFO] 3", "[a/WARN] 4"]
                .map(|t| RawLine::new(t, false)),
        );
        assert_eq!(d, 1);
        assert_eq!(b.len(), 3);
        assert_eq!(b.get(0).unwrap().text, "[a/INFO] 2");
        assert_eq!(b.counts(), [0, 1, 2, 0]);
        // The continuation inherits from the last line, even if it arrives in another batch.
        b.push([RawLine::new("\tat x", false)]);
        assert_eq!(b.get(2).unwrap().level, Level::Warn);
        b.clear();
        assert!(b.is_empty());
        assert_eq!(b.counts(), [0; 4]);
    }

    #[test]
    fn filtro_por_texto_y_nivel() {
        let mut b = Buffer::default();
        b.push(crate::fixtures::logs::sample_log());
        let mut f = Filter::default();
        assert_eq!(visible(&b, &f).len(), 21);
        f.set_query("  RENDER thread ");
        assert_eq!(visible(&b, &f).len(), 7);
        f.toggle(Group::Info);
        assert_eq!(
            visible(&b, &f),
            vec![8],
            "solo la de depuración del hilo de render"
        );
        f.set_query("");
        f.toggle(Group::Info);
        f.toggle(Group::Error);
        f.toggle(Group::Warn);
        assert_eq!(visible(&b, &f).len(), 15);
        let mut f = Filter::default();
        f.set_query("cape");
        let (text, n) = copy_text(&b, &f);
        assert_eq!(n, 2);
        assert_eq!(
            text,
            "[18:02:19] [Worker-Main-4/ERROR]: Failed to load texture minecraft:textures/entity/cape.png\n\
             java.io.FileNotFoundException: minecraft:textures/entity/cape.png"
        );
    }

    #[test]
    fn el_hub_reparte_por_partida_y_avisa_solo_de_lo_que_se_ve() {
        let mut h = Hub::default();
        let l = |t: &str| vec![RawLine::new(t, false)];
        assert_eq!(
            h.lines(9, l("sin partida")),
            Change::None,
            "partida desconocida: se ignora"
        );
        h.started(1, "a");
        h.started(2, "b");
        assert_eq!(h.show(Some("a")), Change::Reset);
        assert_eq!(h.lines(2, l("[x/INFO] de b")), Change::None);
        assert_eq!(h.lines(1, l("[x/INFO] de a")), Change::Added(0, 1));
        assert_eq!(
            h.lines(
                1,
                vec![
                    RawLine::new("[x/INFO] 2", false),
                    RawLine::new("[x/INFO] 3", false)
                ]
            ),
            Change::Added(1, 2)
        );
        h.filter.set_query("3");
        h.refilter();
        assert_eq!(
            h.lines(1, l("[x/INFO] 4")),
            Change::None,
            "no pasa el filtro"
        );
        assert_eq!(h.lines(1, l("[x/INFO] 33")), Change::Added(1, 1));
        assert_eq!(
            h.row(1).unwrap().number,
            2,
            "número = posición en lo que se ve"
        );
        // The same game again deletes nothing; a new one does.
        assert_eq!(h.started(1, "a"), Change::None);
        assert_eq!(h.buffer("a").unwrap().len(), 5);
        assert_eq!(h.started(3, "a"), Change::Reset);
        assert!(h.buffer("a").unwrap().is_empty());
        assert_eq!(
            h.lines(1, l("[x/INFO] tarde")),
            Change::None,
            "línea tardía de la partida vieja"
        );
        assert!(h.buffer("a").unwrap().is_empty());
        assert_eq!(h.buffer("b").unwrap().len(), 1);
    }

    #[test]
    fn el_hub_rehace_la_vista_al_descartar_lineas_viejas() {
        let mut h = Hub::default();
        h.started(1, "a");
        h.show(Some("a"));
        let many: Vec<RawLine> = (0..CAPACITY + 10)
            .map(|i| RawLine::new(format!("[x/INFO] {i}"), false))
            .collect();
        assert_eq!(h.lines(1, many), Change::Reset);
        assert_eq!(h.rows.len(), CAPACITY);
        assert_eq!(h.row(0).unwrap().text, "[x/INFO] 10");
        // The rows that were already there keep their place: only those that left are told.
        let more = (0..3).map(|i| RawLine::new(format!("[x/INFO] new {i}"), false));
        assert_eq!(
            h.lines(1, more.collect()),
            Change::Moved { gone: 3, added: 3 }
        );
        assert_eq!(h.row(0).unwrap().text, "[x/INFO] 13");
    }

    #[test]
    fn lotes_de_200_o_a_los_50_ms() {
        let t0 = Instant::now();
        let mut b = Batcher::default();
        assert_eq!(b.deadline(), None);
        assert!(b.push(1, LogStream::Stdout, "a".into(), t0).is_none());
        assert!(
            b.push(
                2,
                LogStream::Stderr,
                "b".into(),
                t0 + Duration::from_millis(10)
            )
            .is_none()
        );
        assert_eq!(
            b.deadline(),
            Some(t0 + FLUSH),
            "cuenta desde la primera pendiente"
        );
        for i in 1..BATCH - 1 {
            assert!(b.push(1, LogStream::Stdout, format!("{i}"), t0).is_none());
        }
        let (g, lines) = b
            .push(1, LogStream::Stdout, "última".into(), t0)
            .expect("lote lleno");
        assert_eq!((g, lines.len()), (1, BATCH));
        assert_eq!(lines[0], RawLine::new("a", false));
        assert!(b.deadline().is_some(), "queda la línea de la partida 2");
        assert_eq!(b.take(), vec![(2, vec![RawLine::new("b", true)])]);
        assert_eq!(b.deadline(), None);
        assert!(b.take().is_empty());
    }
}

/// Properties: the console does not lose, invent or reorder lines.
#[cfg(test)]
mod propiedades {
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngSeed, TestCaseError};

    use super::*;

    fn config(cases: u32) -> Config {
        Config {
            cases,
            rng_seed: RngSeed::Fixed(0x53_4841_5244),
            failure_persistence: None,
            ..Config::default()
        }
    }

    /// What reaches the batcher: a burst of lines from one game (sometimes more than one
    /// batch) or the flush.
    #[derive(Clone, Debug)]
    enum Op {
        Rafaga { game: u64, n: usize, stderr: bool },
        Take,
    }

    fn op() -> impl Strategy<Value = Op> {
        let n = prop_oneof![6 => 1usize..5, 2 => 150usize..260, 1 => Just(BATCH), 1 => Just(2 * BATCH + 1)];
        prop_oneof![
            4 => (0u64..3, n, any::<bool>()).prop_map(|(game, n, stderr)| Op::Rafaga { game, n, stderr }),
            1 => Just(Op::Take),
        ]
    }

    /// Records what was delivered per game; returns how many lines there were.
    fn entregar(
        batches: Vec<Batch>,
        recibido: &mut HashMap<u64, Vec<RawLine>>,
    ) -> Result<usize, TestCaseError> {
        let mut n = 0;
        for (game, lines) in batches {
            prop_assert!(!lines.is_empty(), "lote vacío de la partida {}", game);
            prop_assert!(lines.len() <= BATCH, "lote de {} líneas", lines.len());
            n += lines.len();
            recibido.entry(game).or_default().extend(lines);
        }
        Ok(n)
    }

    /// Texts that force different levels, continuations included.
    fn texto() -> impl Strategy<Value = String> {
        prop_oneof![
            Just("[10:00:00] [main/ERROR]: fallo".to_owned()),
            Just("[10:00:00] [main/WARN]: aviso".to_owned()),
            Just("[10:00:00] [main/INFO]: dato".to_owned()),
            Just("[10:00:00] [main/DEBUG]: traza".to_owned()),
            Just("\tat net.minecraft.Foo(Foo.java:1)".to_owned()),
            Just("Caused by: java.lang.Boom".to_owned()),
            Just("... 12 more".to_owned()),
            Just("java.io.IOException: disco".to_owned()),
            Just("salida suelta".to_owned()),
            "[ -~]{0,12}",
        ]
    }

    fn lineas() -> impl Strategy<Value = Vec<RawLine>> {
        prop::collection::vec(
            (texto(), any::<bool>()).prop_map(|(t, e)| RawLine::new(t, e)),
            0..12,
        )
    }

    /// What reaches the buffer.
    #[derive(Clone, Debug)]
    enum OpBufer {
        Push(Vec<RawLine>),
        Clear,
    }

    proptest! {
        #![proptest_config(config(64))]

        /// With several games at once and flushes at any moment, what is delivered for each game
        /// is its lines, whole and in order, and there is a fair flush deadline while anything is
        /// pending: `FLUSH` after the first line once empty, which is not postponed by the
        /// following ones and does not exceed `FLUSH` for the oldest pending one. It fixes a
        /// specific behavior of the `Batcher`: when a full batch goes out with another game
        /// pending, the deadline keeps counting from the oldest line and is not reset. A
        /// `Batcher` that reset `since` there would make the pending one wait more than `FLUSH`
        /// since it arrived: it would break the equality with `desde` and also the cap. If this
        /// is changed on purpose, both have to be reviewed.
        #[test]
        fn el_agrupador_entrega_cada_partida_entera_y_en_orden(ops in prop::collection::vec(op(), 0..24)) {
            let t0 = Instant::now();
            let mut b = Batcher::default();
            let mut recibido: HashMap<u64, Vec<RawLine>> = HashMap::new();
            let mut esperado: HashMap<u64, Vec<RawLine>> = HashMap::new();
            let mut pendientes = 0usize;
            let mut numero = 0u64;
            // Number (= milliseconds since `t0`) of each pending line and that of the first arrival
            // with the batcher empty.
            let mut cola: Vec<(u64, u64)> = Vec::new();
            let mut desde: Option<u64> = None;
            for op in &ops {
                match op {
                    Op::Rafaga { game, n, stderr } => {
                        for _ in 0..*n {
                            numero += 1;
                            let line = RawLine::new(format!("línea {numero}"), *stderr);
                            esperado.entry(*game).or_default().push(line.clone());
                            pendientes += 1;
                            cola.push((*game, numero));
                            desde.get_or_insert(numero);
                            let stream = if *stderr { LogStream::Stderr } else { LogStream::Stdout };
                            if let Some(batch) = b.push(*game, stream, line.text, t0 + Duration::from_millis(numero)) {
                                cola.retain(|(g, _)| *g != batch.0);
                                pendientes -= entregar(vec![batch], &mut recibido)?;
                            }
                            if cola.is_empty() {
                                desde = None;
                            }
                            prop_assert_eq!(cola.len(), pendientes);
                            let plazo = desde.map(|n| t0 + Duration::from_millis(n) + FLUSH);
                            prop_assert_eq!(b.deadline(), plazo, "plazo de vaciado tras la línea {}", numero);
                            if let Some(vieja) = cola.iter().map(|(_, n)| *n).min() {
                                let tope = t0 + Duration::from_millis(vieja) + FLUSH;
                                prop_assert!(b.deadline().unwrap() <= tope, "la línea {} espera más de {:?}", vieja, FLUSH);
                            }
                        }
                    }
                    Op::Take => {
                        pendientes -= entregar(b.take(), &mut recibido)?;
                        cola.clear();
                        desde = None;
                        prop_assert_eq!(b.deadline(), None, "plazo de vaciado tras vaciar");
                    }
                }
            }
            pendientes -= entregar(b.take(), &mut recibido)?;
            prop_assert_eq!(pendientes, 0);
            prop_assert_eq!(recibido, esperado);
        }

        /// After any sequence of additions and flushes: it never exceeds its cap, it keeps the
        /// last lines in order, what was discarded is exactly the excess, the levels are those of
        /// reading the whole stream and the counters are those of recounting what is there.
        #[test]
        fn el_bufer_conserva_las_ultimas_y_sus_cuentas(
            capacidad in 1usize..40,
            ops in prop::collection::vec(prop_oneof![5 => lineas().prop_map(OpBufer::Push), 1 => Just(OpBufer::Clear)], 0..40),
        ) {
            let mut b = Buffer::new(capacidad);
            // What there should be since the last flush, with its level.
            let mut flujo: Vec<(String, Level)> = Vec::new();
            for op in ops {
                match op {
                    OpBufer::Clear => {
                        b.clear();
                        flujo.clear();
                    }
                    OpBufer::Push(nuevas) => {
                        let mut previo = flujo.last().map(|(_, l)| *l);
                        for l in &nuevas {
                            let nivel = parse_level(&l.text, previo, l.stderr);
                            previo = Some(nivel);
                            flujo.push((l.text.clone(), nivel));
                        }
                        let descartadas = b.push(nuevas);
                        let sobran = flujo.len().saturating_sub(capacidad);
                        prop_assert_eq!(descartadas, sobran, "descartadas de más o de menos");
                        flujo.drain(..sobran);
                    }
                }
                prop_assert!(b.len() <= capacidad, "{} líneas con tope {}", b.len(), capacidad);
                let hay: Vec<(String, Level)> = b.iter().map(|e| (e.text.clone(), e.level)).collect();
                prop_assert_eq!(&hay, &flujo);
                let mut cuentas = [0usize; 4];
                for e in b.iter() {
                    cuentas[e.level.group() as usize] += 1;
                }
                prop_assert_eq!(b.counts(), cuentas);
                prop_assert_eq!(b.counts().iter().sum::<usize>(), b.len());
            }
        }
    }
}
