//! The accent says three things: this is the action, this is chosen, the focus is here. The
//! small play and join buttons of Home are neutral until the pointer or the keyboard is on
//! them, and no dot repeats the loader the line next to it already names. Real pixels of the
//! software renderer.
//!
//! A single `#[test]`: the Slint test backend starts once per process.

mod comun;
use comun::teclado::{focused, quitar_foco, tab};
use comun::{NoActions, by_id, settle};

use std::rc::Rc;

use i_slint_backend_testing::ElementHandle;
use shard_ui::controller::Controller;
use shard_ui::instances::Phase;
use shard_ui::prefs::UiPrefs;
use shard_ui::theme::Style;
use shard_ui::{Fmt, MainWindow, Palette, Route, fixtures};
use slint::platform::WindowEvent;
use slint::{Color, ComponentHandle, LogicalPosition, Rgba8Pixel, SharedPixelBuffer};

const LOADERS: [&str; 6] = ["vanilla", "fabric", "forge", "quilt", "bedrock", "horizon"];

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

/// Fill of each button with that id: 5 px inside its visible 40 × 40, left of the icon.
fn fills(ui: &MainWindow, id: &str) -> Vec<[u8; 3]> {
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
    let (rest, lit) = (c.get_surface3(), c.get_accent_container());
    let running = over(c.get_success(), 0.15, c.get_surface1());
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
        // The last one, so that its tooltip covers no other.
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
    // It stops the game: red under the pointer, on a card that stays lit, never the accent.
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

    // The first server loses its instance: its button is disabled and no brighter than an
    // enabled one.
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
    let fmt = ui.global::<Fmt>();
    LOADERS
        .into_iter()
        .filter(|l| {
            let c = fmt.invoke_loader_color((*l).into());
            let want = [c.red(), c.green(), c.blue()];
            (0..h as usize)
                .any(|dy| (0..w as usize).any(|dx| pixel(&s, x + dx as f32, y + dy as f32) == want))
        })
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
        // The version line, under the cover, the icon and the name.
        let dots = loader_dots(&ui, p.x + 16.0, p.y + 158.0, 40.0, 20.0);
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
    // 6 px inside the left edge, at mid height: clear of the cover, the icon and the dividers.
    let grounds = |id: &str| {
        let s = snap(&ui);
        by_id(&ui, id)
            .iter()
            .map(|e| {
                let (p, size) = (e.absolute_position(), e.size());
                pixel(&s, p.x + 6.0, p.y + size.height / 2.0)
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
        let g = grounds(cell);
        assert_eq!(g.len(), count, "{cell}");
        assert!(g.iter().all(|&p| near(p, c.get_surface1())), "{g:02X?}");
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
            assert!(
                near(g[1], c.get_surface1()),
                "{cell} next, {label}: {g:02X?}"
            );
        }
        // Pressed and gone: while it prepares, a recent has a spinner instead of its button, and
        // neither that nor the button that comes back lights the card without the pointer.
        ctl.set_phase(id, Phase::Preparing);
        settle();
        point(&ui, away);
        for phase in [Phase::Preparing, Phase::Idle] {
            ctl.set_phase(id, phase);
            settle();
            let g = grounds(cell);
            let when = format!("{cell}, gone, {phase:?}");
            assert!(near(g[0], c.get_surface1()), "{when}: {g:02X?}");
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
    the_hero_and_the_cards_have_no_loader_dot();
    cards_and_rows_stay_lit_over_their_play_button();
}
