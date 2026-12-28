//! In a window that opens at another scale than 1, choosing the language repaints every text. When
//! the scale settles, Slint drops the texts it has shaped, and with them who to tell of a change.
//!
//! The window paints like the one of the app: on top of the previous frame, and only what changed.

mod comun;
use comun::NoActions;

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use shard_ui::MainWindow;
use shard_ui::controller::Controller;
use shard_ui::fixtures;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter};
use slint::{ComponentHandle, PlatformError, Rgb8Pixel};

const WIDTH: usize = 1120;
const HEIGHT: usize = 640;

struct Screen {
    window: Rc<MinimalSoftwareWindow>,
    clock: Rc<Cell<Duration>>,
}

impl Platform for Screen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.window.clone())
    }

    fn duration_since_start(&self) -> Duration {
        self.clock.get()
    }
}

#[test]
fn the_language_repaints_every_text() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
    let clock = Rc::new(Cell::new(Duration::ZERO));
    slint::platform::set_platform(Box::new(Screen {
        window: window.clone(),
        clock: clock.clone(),
    }))
    .unwrap();
    let ui = MainWindow::new().unwrap();
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ui.set_first_run(true);
    window.set_size(slint::PhysicalSize::new(WIDTH as u32, HEIGHT as u32));
    ui.show().unwrap();
    ctl.appearance.resized(WIDTH as f32, HEIGHT as f32);
    assert_ne!(ui.window().scale_factor(), 1.0);

    let mut frame = vec![Rgb8Pixel::default(); WIDTH * HEIGHT];
    let mut paint = || {
        window.draw_if_needed(|r| {
            r.render(&mut frame, WIDTH);
        });
        frame.clone()
    };
    // Until everything that starts with the window is over.
    let mut settle = || {
        for _ in 0..40 {
            clock.set(clock.get() + Duration::from_millis(16));
            slint::platform::update_timers_and_animations();
            paint();
        }
        paint()
    };
    let before = settle();
    ctl.set_language("en");
    let after = settle();
    assert_ne!(before, after);

    let mut whole = vec![Rgb8Pixel::default(); WIDTH * HEIGHT];
    window.request_redraw();
    window.draw_if_needed(|r| {
        r.set_repaint_buffer_type(RepaintBufferType::NewBuffer);
        r.render(&mut whole, WIDTH);
    });
    // The page only: the landscape has pictures, whose edge changes a little when they are painted
    // in parts.
    let page = |i: &usize| i % WIDTH > WIDTH / 4;
    let stale = (0..whole.len()).filter(page);
    let stale = stale.filter(|&i| after[i] != whole[i]).count();
    assert_eq!(stale, 0, "pixels that are still in the other language");
}
