//! The accent says three things: this is the action, this is chosen, the focus is here. The
//! small play and join buttons of Home and «Entrar» in Servidores are neutral until the pointer
//! or the keyboard is on them, no dot repeats the loader the line next to it already names, and in the content of an
//! instance only the chosen filter wears it. Real pixels of the software renderer.
//!
//! A single `#[test]`: the Slint test backend starts once per process.

mod comun;
use comun::teclado::{focused, quitar_foco, tab};
use comun::{NoActions, by_id, by_label, settle};

use std::rc::Rc;

use i_slint_backend_testing::ElementHandle;
use shard_ui::accounts::Accounts;
use shard_ui::content::{Content, PAGE};
use shard_ui::controller::Controller;
use shard_ui::fixtures::Recorder;
use shard_ui::inst_content::InstContent;
use shard_ui::instance::InstanceDetail;
use shard_ui::instances::Phase;
use shard_ui::launch::Failure;
use shard_ui::prefs::UiPrefs;
use shard_ui::servers::Servers;
use shard_ui::settings::Settings;
use shard_ui::theme::Style;
use shard_ui::{
    AccountsState, InstContentState, InstanceTab, MainWindow, Palette, Route, Tips, fixtures,
};
use slint::platform::WindowEvent;
use slint::{Color, ComponentHandle, LogicalPosition, Rgba8Pixel, SharedPixelBuffer};

/// The colours the loaders had, which no screen paints any more.
const LOADERS: [(&str, [u8; 3]); 6] = [
    ("vanilla", [0x6C, 0xCB, 0x5F]),
    ("fabric", [0xDB, 0xC5, 0x9C]),
    ("forge", [0x8F, 0xA6, 0xC9]),
    ("quilt", [0xB2, 0x8C, 0xF5]),
    ("bedrock", [0xB5, 0xC4, 0x55]),
    ("horizon", [0x4F, 0xD1, 0xC5]),
];

fn app(route: Route) -> (MainWindow, Rc<Controller>) {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    let mut instances = fixtures::sample_instances();
    instances[1].loader = "bedrock".into();
    instances[3].loader = "horizon".into();
    ctl.set_instances(instances);
    ctl.set_servers(fixtures::sample_servers());
    ctl.set_statuses(fixtures::sample_statuses());
    ui.set_route(route);
    ui.show().unwrap();
    settle();
    (ui, ctl)
}

fn snap(ui: &MainWindow) -> SharedPixelBuffer<Rgba8Pixel> {
    let s = ui.window().take_snapshot().expect("snapshot");
    assert_eq!(s.width(), 1280, "one pixel per logical pixel");
    s
}

fn pixel(s: &SharedPixelBuffer<Rgba8Pixel>, x: f32, y: f32) -> [u8; 3] {
    let p = s.as_slice()[y as usize * s.width() as usize + x as usize];
    [p.r, p.g, p.b]
}

fn near(got: [u8; 3], want: Color) -> bool {
    let want = [want.red(), want.green(), want.blue()];
    got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 3)
}

/// `fg` at `alpha` over the opaque `bg`.
fn over(fg: Color, alpha: f32, bg: Color) -> Color {
    let ch = |f: u8, b: u8| (f as f32 * alpha + b as f32 * (1.0 - alpha)).round() as u8;
    Color::from_rgb_u8(
        ch(fg.red(), bg.red()),
        ch(fg.green(), bg.green()),
        ch(fg.blue(), bg.blue()),
    )
}

/// Fill of each button with that id: 5 px inside its visible 40 × 40, left of the icon. Without
/// the tooltip, which can fall on the button of the next row.
fn fills(ui: &MainWindow, id: &str) -> Vec<[u8; 3]> {
    ui.global::<Tips>().invoke_hide();
    settle();
    let s = snap(ui);
    by_id(ui, id)
        .iter()
        .map(|e| {
            let p = e.absolute_position();
            pixel(&s, p.x + 9.0, p.y + 24.0)
        })
        .collect()
}

fn point(ui: &MainWindow, position: LogicalPosition) {
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    settle();
}

fn center(e: &ElementHandle) -> LogicalPosition {
    let (p, s) = (e.absolute_position(), e.size());
    LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0)
}

fn play_and_join_are_neutral_until_pointed_or_focused() {
    let (ui, ctl) = app(Route::Home);
    let c = ui.global::<Palette>();
    // At rest they are only an icon on the page.
    let (rest, lit) = (c.get_background(), c.get_accent());
    let running = over(c.get_success(), 0.15, rest);
    let nowhere = LogicalPosition::new(640.0, 60.0);
    for id in ["mini-play", "server-join"] {
        let all_at_rest = |when: &str| {
            let f = fills(&ui, id);
            assert_eq!(f.len(), 3, "{id}");
            assert!(f.iter().all(|&p| near(p, rest)), "{id} {when}: {f:02X?}");
        };
        // One button wears the accent and the other two stay as they were.
        let one_lit = |when: &str| {
            let f = fills(&ui, id);
            let n = f.iter().filter(|&&p| near(p, lit)).count();
            let quiet = f.iter().filter(|&&p| near(p, rest)).count();
            assert_eq!((n, quiet), (1, 2), "{id} {when}: {f:02X?}");
        };
        all_at_rest("at rest");
        point(&ui, center(by_id(&ui, id).last().unwrap()));
        one_lit("under the pointer");
        point(&ui, nowhere);
        all_at_rest("after the pointer left");

        let reached = (0..60).any(|_| {
            tab(&ui);
            focused(&ui).is_some_and(|f| f.id == id)
        });
        assert!(reached, "Tab does not reach {id}");
        one_lit("with the keyboard focus");
        quitar_foco(&ui);
        all_at_rest("after the focus left");
    }

    // «Vanilla puro» is a recent and the instance of the second server.
    ctl.set_phase("vanilla-puro", Phase::Running);
    settle();
    for id in ["mini-play", "server-join"] {
        let f = fills(&ui, id);
        let n = f.iter().filter(|&&p| near(p, running)).count();
        assert_eq!(n, 1, "{id} while its instance runs: {f:02X?}");
        assert!(!f.iter().any(|&p| near(p, lit)), "{id}: {f:02X?}");
    }
    // It stops the game: red under the pointer, on a row that stays lit, never the accent.
    let red = over(c.get_danger(), 0.25, c.get_surface2());
    let stop = by_id(&ui, "mini-play")
        .into_iter()
        .find(|e| e.accessible_label().as_deref() == Some("Parar"))
        .expect("the running recent offers Parar");
    point(&ui, center(&stop));
    let f = fills(&ui, "mini-play");
    let n = f.iter().filter(|&&p| near(p, red)).count();
    assert_eq!(n, 1, "mini-play under the pointer while it runs: {f:02X?}");
    assert!(!f.iter().any(|&p| near(p, lit)), "mini-play: {f:02X?}");
    point(&ui, nowhere);

    // The first server loses its instance: its button is disabled and has no fill either.
    let mut servers = fixtures::sample_servers();
    servers[0].instance_id = None;
    ctl.set_servers(servers);
    settle();
    assert_eq!(
        by_id(&ui, "server-join")[0].accessible_enabled(),
        Some(false)
    );
    let f = fills(&ui, "server-join");
    assert!(near(f[0], rest), "disabled server-join: {f:02X?}");
    ui.hide().unwrap();
}

/// Loader colours painted in a box of the window.
fn loader_dots(ui: &MainWindow, x: f32, y: f32, w: f32, h: f32) -> Vec<&'static str> {
    let s = snap(ui);
    LOADERS
        .into_iter()
        .filter(|(_, hue)| {
            (0..h as usize)
                .any(|dy| (0..w as usize).any(|dx| pixel(&s, x + dx as f32, y + dy as f32) == *hue))
        })
        .map(|(l, _)| l)
        .collect()
}

fn the_hero_and_the_cards_have_no_loader_dot() {
    let (ui, _ctl) = app(Route::Home);
    // The data line of the hero: between its name and its play button.
    let name = &by_id(&ui, "txt-hero-name")[0];
    let play = &by_id(&ui, "hero-play-btn")[0];
    let (top, left) = (
        name.absolute_position().y + name.size().height,
        play.absolute_position().x,
    );
    let height = play.absolute_position().y - top;
    assert!(height > 28.0, "the line fits in {height} px");
    let dots = loader_dots(&ui, left, top, 400.0, height);
    assert!(dots.is_empty(), "hero: {dots:?}");
    ui.hide().unwrap();

    let (ui, _ctl) = app(Route::Instances);
    let cards = by_id(&ui, "card");
    assert_eq!(cards.len(), 5);
    for card in cards {
        let p = card.absolute_position();
        // The data line, under the cover and the name.
        let dots = loader_dots(&ui, p.x + 16.0, p.y + 154.0, 40.0, 17.0);
        assert!(dots.is_empty(), "{:?}: {dots:?}", card.accessible_label());
    }
    ui.hide().unwrap();
}

/// Cards and rows have no line that marks the pointer: only their tone. A row keeps it over
/// its play button, whose TouchArea takes the pointer from the row's. So do a card and a recent
/// of Home, and it is the same with Play, with the Stop of a running game and while it is
/// stopping.
fn cards_and_rows_stay_lit_over_their_play_button() {
    let (ui, ctl) = app(Route::Instances);
    let c = ui.global::<Palette>();
    // 6 px inside the left edge, near the bottom: clear of the cover, the icon and the dividers.
    let grounds = |id: &str| {
        let s = snap(&ui);
        by_id(&ui, id)
            .iter()
            .map(|e| {
                let (p, size) = (e.absolute_position(), e.size());
                pixel(&s, p.x + 6.0, p.y + size.height * 0.8)
            })
            .collect::<Vec<_>>()
    };
    let away = LogicalPosition::new(640.0, 4.0);
    for (cell, play, id, route, grid, count) in [
        (
            "card",
            "card-play",
            "survival-amigos",
            Route::Instances,
            true,
            5,
        ),
        ("recent", "mini-play", "vanilla-puro", Route::Home, true, 3),
        (
            "row",
            "row-play",
            "survival-amigos",
            Route::Instances,
            false,
            5,
        ),
    ] {
        ui.set_route(route);
        ctl.model.borrow_mut().grid = grid;
        ctl.set_phase(id, Phase::Idle);
        settle();
        point(&ui, away);
        // A recent is a flat row on the page.
        let rest = match cell {
            "recent" => c.get_background(),
            _ => c.get_surface1(),
        };
        let g = grounds(cell);
        assert_eq!(g.len(), count, "{cell}");
        assert!(g.iter().all(|&p| near(p, rest)), "{cell}: {g:02X?}");
        for label in ["Jugar", "Parar", "Parando…"] {
            match label {
                "Parar" => ctl.set_phase(id, Phase::Running),
                "Parando…" => {
                    ctl.ask_stop(id);
                    ctl.accept_stop();
                }
                _ => {}
            }
            settle();
            let button = &by_id(&ui, play)[0];
            assert_eq!(button.accessible_label().as_deref(), Some(label));
            point(&ui, center(button));
            let g = grounds(cell);
            assert!(near(g[0], c.get_surface2()), "{cell}, {label}: {g:02X?}");
            assert!(near(g[1], rest), "{cell} next, {label}: {g:02X?}");
        }
        // Pressed and gone: neither the busy button nor the one that comes back lights the card
        // without the pointer.
        ctl.set_phase(id, Phase::Preparing);
        settle();
        point(&ui, away);
        for phase in [Phase::Preparing, Phase::Idle] {
            ctl.set_phase(id, phase);
            settle();
            let g = grounds(cell);
            let when = format!("{cell}, gone, {phase:?}");
            assert!(near(g[0], rest), "{when}: {g:02X?}");
        }
    }

    // In a style that draws the edge of its panels, the lit row does not cover it.
    ctl.set_prefs(UiPrefs {
        style: Style::Graphite,
        ..Default::default()
    });
    settle();
    let s = snap(&ui);
    let row = &by_id(&ui, "row")[0];
    let (x, y) = (
        row.absolute_position().x,
        row.absolute_position().y + row.size().height / 2.0,
    );
    let (edge, fill) = (pixel(&s, x, y), pixel(&s, x + 6.0, y));
    assert!(edge[0] > fill[0] + 10, "edge {edge:02X?}, row {fill:02X?}");
    ui.hide().unwrap();
}

/// «Instalar» is text on its card until the pointer or the keyboard is on it, and the card stays
/// lit under it.
fn install_is_quiet_until_pointed_or_focused() {
    let (ui, ctl) = app(Route::Content);
    let content = Content::new(&ui, ctl, Box::new(fixtures::Recorder::default()));
    content.shown();
    let s = content.search_state();
    let page = fixtures::search_page(&s.filters, 0, PAGE);
    content.page(s.generation(), Ok(page));
    settle();
    let c = ui.global::<Palette>();
    let (rest, hovered, lit) = (c.get_surface1(), c.get_surface2(), c.get_accent());
    // 4 px inside the left edge of the first two buttons, at mid height: clear of the text.
    let grounds = || {
        let s = snap(&ui);
        [0, 1].map(|i| {
            let e = &by_id(&ui, "card-play")[i];
            pixel(&s, e.absolute_position().x + 4.0, center(e).y)
        })
    };
    let shows = |want: Color, when: &str| {
        let g = grounds();
        assert!(near(g[0], want), "{when}: {g:02X?}");
        assert!(near(g[1], rest), "the next card, {when}: {g:02X?}");
    };
    shows(rest, "at rest");
    let icon = center(&by_id(&ui, "card-icon")[0]);
    let button = center(&by_id(&ui, "card-play")[0]);
    point(&ui, icon);
    shows(hovered, "with the pointer on the card");
    point(&ui, button);
    shows(lit, "with the pointer on the button");
    // The card under the button: 4 px above its fill, in the same column.
    let s = snap(&ui);
    let above = pixel(&s, button.x, button.y - 22.0);
    assert!(near(above, hovered), "the card goes dark: {above:02X?}");
    point(&ui, LogicalPosition::new(640.0, 60.0));
    shows(rest, "after the pointer left");
    let reached = (0..60).any(|_| {
        tab(&ui);
        focused(&ui).is_some_and(|f| f.id == "card-play")
    });
    assert!(reached, "Tab does not reach card-play");
    shows(lit, "with the keyboard focus");
    ui.hide().unwrap();
}

/// Servidores with its four servers and their statuses.
fn servers_app() -> (MainWindow, Rc<Controller>) {
    let (ui, ctl) = app(Route::Servers);
    let rec = Recorder::default();
    let acc = Accounts::new(&ui, ctl.clone(), Box::new(rec.clone()), Box::new(|| 0));
    let servers = Servers::new(&ui, ctl.clone(), acc, Box::new(rec));
    ctl.on_refresh(move |_| servers.refresh());
    ctl.set_statuses(fixtures::sample_statuses_all());
    settle();
    (ui, ctl)
}

/// «Entrar» weighs the same in every row of Servidores: neutral until the pointer or the
/// keyboard is on it, so the amber of «Añadir servidor» is the only one at rest. The drag handle
/// shows with the pointer on its row.
fn servers_have_one_quiet_join() {
    let (ui, ctl) = servers_app();
    let c = ui.global::<Palette>();
    let (rest, lit, card) = (c.get_surface3(), c.get_accent(), c.get_surface1());
    let nowhere = LogicalPosition::new(640.0, 60.0);
    let count = |when: &str, amber: usize| {
        let f = fills(&ui, "server-play");
        let n = f.iter().filter(|&&p| near(p, lit)).count();
        let quiet = f.iter().filter(|&&p| near(p, rest)).count();
        assert_eq!((n, quiet), (amber, 4 - amber), "{when}: {f:02X?}");
    };
    count("at rest", 0);

    // The 28 px column of the handle, inside the edge of the card.
    let handle_seen = || {
        let s = snap(&ui);
        let p = by_id(&ui, "server")[0].absolute_position();
        (20..64)
            .any(|dy| (9..37).any(|dx| !near(pixel(&s, p.x + dx as f32, p.y + dy as f32), card)))
    };
    assert!(!handle_seen(), "the handle shows at rest");
    point(&ui, center(&by_id(&ui, "server")[0]));
    assert!(handle_seen(), "no handle with the pointer on the row");
    count("with the pointer on the row", 0);

    point(&ui, center(&by_id(&ui, "server-play")[0]));
    count("under the pointer", 1);
    assert!(handle_seen(), "the button takes the handle away");
    point(&ui, nowhere);
    count("after the pointer left", 0);
    let reached = (0..60).any(|_| {
        tab(&ui);
        focused(&ui).is_some_and(|f| f.id == "server-play")
    });
    assert!(reached, "Tab does not reach server-play");
    count("with the keyboard focus", 1);
    quitar_foco(&ui);
    count("after the focus left", 0);

    ctl.set_phase("vanilla-puro", Phase::Running);
    settle();
    let f = fills(&ui, "server-play");
    let running = over(c.get_success(), 0.15, card);
    assert!(near(f[1], running), "«En juego»: {f:02X?}");
    ui.hide().unwrap();
}

/// The address and its instance read as one line: their first two letters, none with a
/// descender, stand on the same row of pixels with and without a MOTD under them.
fn the_instance_shares_the_baseline_of_the_address() {
    let (ui, _ctl) = servers_app();
    let s = snap(&ui);
    let card = ui.global::<Palette>().get_surface1();
    let inked = |p: [u8; 3]| p[0].abs_diff(card.red()) > 40;
    for server in fixtures::sample_servers() {
        let address = by_label(&ui, &server.address).absolute_position();
        let foot = |x: f32| {
            (0..18)
                .rev()
                .find(|dy| {
                    (0..13).any(|dx| inked(pixel(&s, x + dx as f32, address.y + *dy as f32)))
                })
                .expect("the text is painted")
        };
        let instance = by_id(&ui, "server-instance")
            .into_iter()
            .map(|e| e.absolute_position())
            .find(|p| (p.y - address.y).abs() < 4.0)
            .expect("the instance is next to the address");
        assert_eq!(foot(address.x), foot(instance.x), "{}", server.address);
    }
    ui.hide().unwrap();
}

/// In the accounts panel the accent is the tick of the active account and nothing else: neither
/// its row nor the actions wear it. «Quitar» shows with the pointer on its row.
fn the_accounts_panel_marks_only_the_active_one() {
    let (ui, ctl) = app(Route::Instances);
    let acc = Accounts::new(&ui, ctl, Box::new(Recorder::default()), Box::new(|| 0));
    acc.set_accounts(Ok(fixtures::sample_accounts()));
    ui.global::<AccountsState>().set_panel_open(true);
    settle();
    let accent = ui.global::<Palette>().get_accent();
    let s = snap(&ui);
    let row = &by_id(&ui, "account")[0];
    let (p, size) = (row.absolute_position(), row.size());
    let panel = &by_id(&ui, "panel")[0];
    let bottom = panel.absolute_position().y + panel.size().height;
    let actions = by_id(&ui, "action")[0].absolute_position().y;
    // The faces, at the left of the rows, have colours of their own.
    let amber: Vec<(f32, f32)> = (p.y as u32..bottom as u32)
        .flat_map(|y| (p.x as u32..(p.x + size.width) as u32).map(move |x| (x as f32, y as f32)))
        .filter(|&(x, y)| y >= actions || x >= p.x + 44.0)
        // The stroke of the tick covers no pixel whole.
        .filter(|&(x, y)| {
            let p = pixel(&s, x, y);
            let want = [accent.red(), accent.green(), accent.blue()];
            p.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 15)
        })
        .collect();
    assert!(!amber.is_empty(), "no tick on the active account");
    let stray = amber
        .iter()
        .find(|(x, y)| *y >= p.y + size.height || *x < p.x + size.width - 34.0);
    assert_eq!(stray, None, "the accent is somewhere else too");

    let colours = || {
        let s = snap(&ui);
        let p = by_id(&ui, "account-remove")[1].absolute_position();
        (0..40)
            .flat_map(|y| (0..40).map(move |x| (x, y)))
            .map(|(x, y)| pixel(&s, p.x + x as f32, p.y + y as f32))
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    };
    assert_eq!(colours(), 1, "«Quitar» shows at rest");
    point(&ui, center(&by_id(&ui, "account")[1]));
    assert!(colours() > 1, "no «Quitar» with the pointer on its row");
    ui.hide().unwrap();
}

/// Whether something in the box of `e` is painted with `want`.
fn paints(ui: &MainWindow, e: &ElementHandle, want: Color) -> bool {
    let s = snap(ui);
    let (p, z) = (e.absolute_position(), e.size());
    (0..z.height as usize).any(|dy| {
        (0..z.width as usize).any(|dx| near(pixel(&s, p.x + dx as f32, p.y + dy as f32), want))
    })
}

/// In the content of an instance almost every row is on: its switch says it without the accent,
/// and «Añadir» leaves it to «Jugar». The switches of Ajustes keep it.
fn the_content_tab_is_quiet() {
    let (ui, ctl) = app(Route::Instances);
    let rec = Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let content = InstContent::new(&ui, &detail, Box::new(rec));
    let id = "survival-amigos";
    detail.open(id, Some(InstanceTab::Content));
    detail.loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
    fixtures::inst_content::deliver(&content, id);
    settle();
    let c = ui.global::<Palette>();
    let (accent, chosen) = (c.get_accent(), c.get_accent_container());
    // The rows in view, all of them on.
    for (i, e) in by_id(&ui, "content-switch").iter().take(5).enumerate() {
        assert_eq!(e.accessible_checked(), Some(true), "switch {i}");
        assert!(!paints(&ui, e, accent), "switch {i}");
    }
    let add = &by_id(&ui, "content-add-play")[0];
    assert!(!paints(&ui, add, accent), "«Añadir»");
    // Inside the left end of the first two pills, clear of the text.
    let s = snap(&ui);
    let fills = [0, 1].map(|i| {
        let e = &by_id(&ui, "filter")[i];
        pixel(&s, e.absolute_position().x + 8.0, center(e).y)
    });
    assert!(near(fills[0], chosen), "the chosen filter: {fills:02X?}");
    assert!(!near(fills[1], chosen), "the next one: {fills:02X?}");
    // Nor do the spinners of a check and of an update.
    let st = ui.global::<InstContentState>();
    st.invoke_update(fixtures::inst_content::sample_updates()[0].key().into());
    st.invoke_refresh();
    let _ = snap(&ui); // A spinner starts as a dot when it is first drawn.
    settle();
    let s = snap(&ui);
    let amber = |id: &&str| {
        let e = &by_id(&ui, id)[0];
        let (p, z) = (e.absolute_position(), e.size());
        // Its thin arc may not fill a whole pixel: any tone far from grey counts.
        (0..z.height as usize).any(|dy| {
            (0..z.width as usize).any(|dx| {
                let [r, _, b] = pixel(&s, p.x + dx as f32, p.y + dy as f32);
                r.saturating_sub(b) > 60
            })
        })
    };
    let spinners = ["content-refresh", "content-update-play"];
    let wrong: Vec<_> = spinners.iter().filter(|id| amber(id)).collect();
    assert!(wrong.is_empty(), "amber spinners: {wrong:?}");
    ui.hide().unwrap();

    let (ui, ctl) = app(Route::Settings);
    let settings = Settings::new(
        &ui,
        ctl,
        Box::new(Recorder::default()),
        fixtures::TOTAL_MB,
        fixtures::DATA_DIR,
        fixtures::CORE_VERSION,
    );
    settings.loaded(
        settings.last_load(),
        Ok(fixtures::sample_values(Some("es"))),
    );
    settings.autostart_loaded(true);
    settle();
    let on = by_id(&ui, "switch")
        .into_iter()
        .find(|e| e.accessible_checked() == Some(true))
        .expect("a switch that is on");
    assert!(paints(&ui, &on, accent), "the switches of Ajustes");
    ui.hide().unwrap();
}

/// On the hero the reason of the failure is next to it: trying again is as amber as playing.
fn retry_keeps_the_amber() {
    let (ui, ctl) = app(Route::Home);
    let accent = ui.global::<Palette>().get_accent();
    let edge = || {
        settle();
        let play = &by_id(&ui, "hero-play-btn")[0];
        let (p, s) = (play.absolute_position(), play.size());
        pixel(&snap(&ui), p.x + 6.0, p.y + s.height / 2.0)
    };
    assert!(near(edge(), accent), "Jugar");
    ctl.set_failure(
        "survival-amigos",
        Failure::Launch {
            kind: "java_required".into(),
            cause: None,
            message: "hace falta Java 21".into(),
        },
    );
    settle();
    let label = by_id(&ui, "hero-play-btn")[0].accessible_label();
    assert_eq!(label.as_deref(), Some("Reintentar"));
    assert!(near(edge(), accent), "Reintentar");
}

#[test]
fn accent_only_for_play_selection_and_focus() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .expect("platform");
    play_and_join_are_neutral_until_pointed_or_focused();
    retry_keeps_the_amber();
    the_hero_and_the_cards_have_no_loader_dot();
    cards_and_rows_stay_lit_over_their_play_button();
    install_is_quiet_until_pointed_or_focused();
    servers_have_one_quiet_join();
    the_instance_shares_the_baseline_of_the_address();
    the_accounts_panel_marks_only_the_active_one();
    the_content_tab_is_quiet();
}
