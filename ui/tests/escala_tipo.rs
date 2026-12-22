//! The `nudge` of each text role (`Type` in `theme.slint`), measured on what the software
//! renderer paints at scale 1: a capital letter has to sit in the middle of the line, where
//! the icons and boxes next to it have theirs.
//!
//! A single `#[test]`: Slint's test backend starts once per process.

use slint::ComponentHandle;

slint::slint! {
    #[edition = "1.19"]
    import { Txt, Wrapped } from "slint/components/base.slint";
    import { Theme, Type, TextStyle } from "slint/theme.slint";
    export component Probe inherits Window {
        in property <int> role;
        in property <int> piece;
        property <[TextStyle]> roles: [
            Type.display, Type.headline, Type.title-large, Type.title,
            Type.body, Type.label, Type.caption, Type.mono,
        ];
        property <TextStyle> style: roles[role];
        property <string> family: role == 7 ? Theme.family-mono : Theme.family;
        property <float> natural: role == 7 ? 1.32 : 1.20996;
        out property <length> line: t.height;
        width: 100px;
        height: 100px;
        background: #000000;
        t := Txt {
            visible: root.piece == 0;
            x: 10px;
            y: 20px;
            text: "H";
            style: root.style;
            family: root.family;
            color: #FFFFFF;
        }
        if root.piece > 0: Wrapped {
            x: 10px;
            y: 20px;
            width: 80px;
            text: "H";
            spaced: root.piece == 2;
            natural: root.natural;
            style: root.style;
            font-family: root.family;
            color: #FFFFFF;
        }
    }
}

const ROLES: [&str; 8] = [
    "display",
    "headline",
    "title-large",
    "title",
    "body",
    "label",
    "caption",
    "mono",
];
const PIECES: [&str; 3] = ["Txt", "Wrapped", "Wrapped (spaced)"];

#[test]
fn capitals_sit_in_the_middle_of_the_line() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .expect("platform");
    let ui = Probe::new().unwrap();
    ui.show().unwrap();
    let mut off = Vec::new();
    for (i, role) in ROLES.iter().enumerate() {
        for (j, piece) in PIECES.iter().enumerate() {
            ui.set_role(i as i32);
            ui.set_piece(j as i32);
            let snap = ui.window().take_snapshot().unwrap();
            // Brightest pixel of each row: 255 inside the letter, less where it only
            // covers part of the row.
            let rows: Vec<f32> = snap
                .as_slice()
                .chunks(snap.width() as usize)
                .map(|r| r.iter().map(|p| p.g).max().unwrap() as f32)
                .collect();
            let ink: f32 = rows.iter().sum();
            assert!(ink > 0.0, "{role} in {piece}: nothing painted");
            let sum: f32 = (0..).zip(&rows).map(|(y, v)| (y as f32 + 0.5) * v).sum();
            let below = sum / ink - (20.0 + ui.get_line() / 2.0);
            if below.abs() > 0.5 {
                off.push(format!("{role} in {piece}: {below:+.2} px"));
            }
        }
    }
    assert!(
        off.is_empty(),
        "off the middle of the line (fix the role's nudge):\n{}",
        off.join("\n")
    );
}
