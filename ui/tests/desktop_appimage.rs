//! The AppImage `.desktop` says which window it corresponds to: without `StartupWMClass`,
//! X11 environments that associate the launcher by the window class (`WM_CLASS`, which Shard
//! sets to `dev.shard.Shard`) do not group the window with it. The text of
//! `tools/release/linux.sh` is read, not a built AppImage.

#[test]
fn el_desktop_del_appimage_lleva_la_clase_de_la_ventana() {
    let sh = std::fs::read_to_string(format!(
        "{}/../tools/release/linux.sh",
        env!("CARGO_MANIFEST_DIR")
    ))
    .expect("tools/release/linux.sh")
    .replace("\r\n", "\n");
    let desktop: Vec<&str> = sh
        .lines()
        .skip_while(|l| !l.contains("<<'DESKTOP'"))
        .skip(1)
        .take_while(|l| *l != "DESKTOP")
        .collect();
    assert!(!desktop.is_empty(), "no hay heredoc DESKTOP en linux.sh");
    assert!(
        desktop.contains(&"StartupWMClass=dev.shard.Shard"),
        "falta StartupWMClass=dev.shard.Shard: {desktop:?}"
    );
}
