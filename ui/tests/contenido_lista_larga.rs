//! Explore, scrolled past the pixels the software renderer can count (it keeps positions in
//! `i16`): the list keeps painting. In 0.2.1-beta.1 the window closed there, with the panic of
//! an `Option::unwrap` in the renderer.
//!
//! A single `#[test]`: the Slint test backend starts once per process.

mod comun;

use shard_ui::content::{Content, Page, Project};
use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::{MainWindow, Route};
use slint::platform::WindowEvent;
use slint::{ComponentHandle, LogicalPosition};

/// Two columns of cards every 132 px: 39 600 px.
const PROJECTS: usize = 600;

#[test]
fn explore_paints_past_32767_pixels() {
    comun::plataforma();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(rec.clone()));
    let content = Content::new(&ui, ctl, Box::new(rec));
    ui.show().unwrap();
    ui.set_route(Route::Content);
    content.shown();
    let base = fixtures::sample_projects().remove(0);
    let items = (0..PROJECTS)
        .map(|i| Project {
            id: format!("p{i}"),
            title: format!("Project {i}"),
            ..base.clone()
        })
        .collect();
    let page = Page {
        items,
        total: PROJECTS as u32,
    };
    content.page(content.search_state().generation(), Ok(page));
    comun::settle();

    ui.window().dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(640.0, 600.0),
        delta_x: 0.0,
        delta_y: -100_000.0,
    });
    comun::settle();
    ui.window().take_snapshot().expect("paint");

    // It is the end of the list: the footer only shows there.
    let footer = comun::by_id(&ui, "txt-results").remove(0);
    let y = footer.absolute_position().y;
    assert!((0.0..800.0).contains(&y), "the footer is at {y}");
}
