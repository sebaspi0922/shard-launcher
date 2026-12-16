//! El `.desktop` del AppImage dice a qué ventana corresponde: sin
//! `StartupWMClass` los entornos X11 que asocian el acceso por la clase de la
//! ventana (`WM_CLASS`, que Shard pone a `dev.shard.Shard`) no la agrupan con
//! él. Se lee el texto de `tools/release/linux.sh`, no un AppImage construido.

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
