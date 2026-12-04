//! Driver de la medición de renderers. `preparar.sh` lo copia como
//! `ui/src/bench1b.rs` en la copia instrumentada; no se compila en el
//! build normal. Repite lo que hacía xdotool en la medición de Bash, pero
//! con eventos de Slint, porque en un compositor headless no hay xdotool.
//! Con `SHARD_BENCH_MAX=1` maximiza la ventana. Clic en la barra lateral (36,135) =
//! Instancias y (36,100) = Inicio, rueda de 60 px lógicos por paso (lo mismo
//! que winit da por una línea), pausas iguales.

use std::rc::Rc;
use std::time::Duration;

use slint::platform::{PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, Timer};

#[derive(Clone, Copy)]
enum Step {
    Wait(u64),
    Move(f32, f32),
    Click(f32, f32),
    Wheel(f32, f32, f32),
    Stamp(&'static str),
    Quit,
}

fn unix_us() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_micros()
}

fn script() -> Vec<Step> {
    use Step::*;
    let (sx, sy) = (710.0, 425.0);
    let mut s = vec![Wait(1000), Click(36.0, 135.0), Wait(600), Move(sx, sy)];
    let wheel = |s: &mut Vec<Step>, n: usize, dy: f32| {
        for _ in 0..n {
            s.push(Wheel(sx, sy, dy));
            s.push(Wait(50));
        }
    };
    wheel(&mut s, 6, -60.0);
    s.push(Wait(400));
    wheel(&mut s, 10, 60.0);
    s.push(Wait(400));
    s.push(Stamp("scroll_start"));
    for _ in 0..4 {
        wheel(&mut s, 12, -60.0);
        wheel(&mut s, 12, 60.0);
    }
    s.push(Stamp("scroll_end"));
    s.push(Wait(400));
    s.push(Stamp("pages_start"));
    for _ in 0..12 {
        s.extend([Click(36.0, 100.0), Wait(250), Click(36.0, 135.0), Wait(250)]);
    }
    s.push(Stamp("pages_end"));
    s.push(Quit);
    s
}

pub fn start<C: ComponentHandle + 'static>(ui: &C) {
    if std::env::var_os("SHARD_BENCH_MAX").is_some() {
        ui.window().set_maximized(true);
    }
    run(ui.as_weak(), Rc::new(script()), 0);
}

fn run<C: ComponentHandle + 'static>(w: slint::Weak<C>, steps: Rc<Vec<Step>>, mut i: usize) {
    let Some(ui) = w.upgrade() else { return };
    let win = ui.window();
    while let Some(&step) = steps.get(i) {
        i += 1;
        match step {
            Step::Wait(ms) => {
                Timer::single_shot(Duration::from_millis(ms), move || run(w, steps, i));
                return;
            }
            Step::Move(x, y) => win.dispatch_event(WindowEvent::PointerMoved { position: LogicalPosition::new(x, y) }),
            Step::Click(x, y) => {
                let position = LogicalPosition::new(x, y);
                win.dispatch_event(WindowEvent::PointerMoved { position });
                win.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
                win.dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
            }
            Step::Wheel(x, y, dy) => {
                win.dispatch_event(WindowEvent::PointerScrolled { position: LogicalPosition::new(x, y), delta_x: 0.0, delta_y: dy })
            }
            Step::Stamp(name) => eprintln!("SHARD_PHASE {name} {}", unix_us()),
            Step::Quit => {
                let size = win.size();
                let hwm = std::fs::read_to_string("/proc/self/status")
                    .ok()
                    .and_then(|s| s.lines().find(|l| l.starts_with("VmHWM")).map(|l| l.split_whitespace().nth(1).unwrap_or("0").to_owned()))
                    .unwrap_or_default();
                eprintln!("SHARD_BENCH_END size={}x{} scale={} vmhwm_kb={hwm}", size.width, size.height, win.scale_factor());
                let _ = slint::quit_event_loop();
                return;
            }
        }
    }
}
