//! Bedrock content from a file, with temporary folders and a fake `Host`.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::*;
use crate::bedrock::tests::host;
use crate::bedrock::{EngineId, Os};
use crate::install::{ZipBudget, extract_zip_capped};
use crate::instance::Instance;
use crate::testutil::{core, zip_bytes};

const BP: &str = "11111111-1111-4111-8111-111111111111";
const RP: &str = "22222222-2222-4222-8222-222222222222";
const SKIN: &str = "33333333-3333-4333-8333-333333333333";
const LIB: &str = "44444444-4444-4444-8444-444444444444";

fn manifest(uuid: &str, name: &str, version: [u32; 3], module: &str, deps: &[&str]) -> Vec<u8> {
    json!({
        "format_version": 2,
        "header": {"name": name, "uuid": uuid, "version": version, "min_engine_version": [1, 21, 0]},
        "modules": [{"type": module, "uuid": "99999999-9999-4999-8999-999999999999", "version": version}],
        "dependencies": deps.iter().map(|d| json!({"uuid": d, "version": [1, 0, 0]})).collect::<Vec<_>>(),
    })
    .to_string()
    .into_bytes()
}

fn mcpack(uuid: &str, name: &str, version: [u32; 3], module: &str) -> Vec<u8> {
    zip_bytes(&[
        ("manifest.json", &manifest(uuid, name, version, module, &[])),
        ("pack_icon.png", b"png"),
    ])
}

fn world_files(prefix: &str, name: &str) -> Vec<(String, Vec<u8>)> {
    vec![
        (format!("{prefix}level.dat"), b"nbt".to_vec()),
        (format!("{prefix}levelname.txt"), name.as_bytes().to_vec()),
        (format!("{prefix}db/CURRENT"), b"MANIFEST-000001".to_vec()),
    ]
}

fn zip_of(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let entries: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(n, d)| (n.as_str(), d.as_slice()))
        .collect();
    zip_bytes(&entries)
}

fn save(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let p = dir.join("entrada").join(name);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, bytes).unwrap();
    p
}

/// A `com.mojang` of packs and another of worlds, like those on Windows with an account.
struct Env {
    tmp: tempfile::TempDir,
    packs: PathBuf,
    worlds: PathBuf,
    dirs: ContentDirs,
}

impl Env {
    fn input(&self, name: &str, bytes: &[u8]) -> PathBuf {
        save(self.tmp.path(), name, bytes)
    }
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("appdata/Minecraft Bedrock");
    let account = root.join("Users/1234/games/com.mojang");
    std::fs::create_dir_all(account.join("minecraftpe")).unwrap();
    std::fs::write(account.join("minecraftpe/options.txt"), "x").unwrap();
    Env {
        packs: root.join("Users/Shared/games/com.mojang"),
        worlds: account,
        dirs: ContentDirs::gdk(EngineId::WindowsStore, root),
        tmp,
    }
}

fn import(env: &Env, file: &Path, world: Option<&str>) -> Result<ImportReport> {
    import_sync(&env.dirs, file, world)
}

fn set_enabled(env: &Env, file: &str, world: &str, on: bool) -> Result<BedrockContent> {
    set_active_sync(&env.dirs, file, world, on)
}

fn add_world(env: &Env, folder: &str, name: &str) -> PathBuf {
    let w = env.worlds.join("minecraftWorlds").join(folder);
    std::fs::create_dir_all(w.join("db")).unwrap();
    std::fs::write(w.join("level.dat"), "nbt").unwrap();
    std::fs::write(w.join("levelname.txt"), name).unwrap();
    w
}

fn json_of(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn kinds(r: &ImportReport) -> Vec<(ContentType, String)> {
    r.installed
        .iter()
        .map(|i| (i.kind, i.name.clone()))
        .collect()
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|d| d.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn un_mcpack_de_recursos_va_a_resource_packs_con_uuid_en_el_nombre() {
    let e = env();
    let f = e.input(
        "Bonito.mcpack",
        &mcpack(RP, "Bonito", [1, 0, 0], "resources"),
    );
    let r = import(&e, &f, None).unwrap();
    assert_eq!(kinds(&r), [(ContentType::ResourcePack, "Bonito".into())]);
    let i = &r.installed[0];
    assert_eq!(i.folder, "Bonito_22222222");
    assert_eq!(i.file, "resource_packs/Bonito_22222222");
    assert_eq!(i.version.as_deref(), Some("1.0.0"));
    assert!(
        e.packs
            .join("resource_packs/Bonito_22222222/manifest.json")
            .is_file()
    );
    // Nothing from the temporary folder is left behind.
    assert_eq!(names_in(&e.packs), ["resource_packs"]);
}

#[test]
fn el_nombre_que_es_una_clave_de_idioma_se_cambia_por_el_del_archivo() {
    let e = env();
    let f = e.input(
        "Mi Pack.mcpack",
        &mcpack(RP, "pack.name", [1, 0, 0], "resources"),
    );
    let r = import(&e, &f, None).unwrap();
    assert_eq!(r.installed[0].name, "Mi Pack");
    assert_eq!(r.installed[0].folder, "Mi Pack_22222222");
}

#[test]
fn un_mcaddon_con_behavior_y_resource_uno_anidado_como_mcpack() {
    let e = env();
    let nested = mcpack(RP, "Texturas", [1, 2, 3], "resources");
    let addon = zip_bytes(&[
        (
            "BP/manifest.json",
            &manifest(BP, "Lógica", [1, 0, 0], "data", &[RP]),
        ),
        ("BP/entities/x.json", b"{}"),
        ("Texturas.mcpack", &nested),
    ]);
    let f = e.input("Combo.mcaddon", &addon);
    let r = import(&e, &f, None).unwrap();
    let mut got = kinds(&r);
    got.sort_by_key(|(_, n)| n.clone());
    assert_eq!(
        got,
        [
            (ContentType::BehaviorPack, "Lógica".into()),
            (ContentType::ResourcePack, "Texturas".into())
        ]
    );
    assert!(e.packs.join("behavior_packs/Lógica_11111111").is_dir());
    assert!(e.packs.join("resource_packs/Texturas_22222222").is_dir());
    assert!(r.skipped.is_empty());
}

#[test]
fn un_skin_pack_va_a_skin_packs() {
    let e = env();
    let f = e.input(
        "Skins.mcpack",
        &mcpack(SKIN, "Skins", [1, 0, 0], "skin_pack"),
    );
    let r = import(&e, &f, None).unwrap();
    assert_eq!(r.installed[0].kind, ContentType::SkinPack);
    assert!(e.packs.join("skin_packs/Skins_33333333").is_dir());
}

#[test]
fn un_mcworld_en_la_raiz_va_a_minecraft_worlds_con_un_id_nuevo() {
    let e = env();
    let f = e.input("Mundo.mcworld", &zip_of(&world_files("", "Mi mundo")));
    let r = import(&e, &f, None).unwrap();
    let i = &r.installed[0];
    assert_eq!((i.kind, i.name.as_str()), (ContentType::World, "Mi mundo"));
    assert_eq!(i.folder.len(), 12);
    assert!(i.folder.chars().all(|c| c.is_ascii_alphanumeric()));
    assert_eq!(i.file, format!("minecraftWorlds/{}", i.folder));
    let dir = e.worlds.join("minecraftWorlds").join(&i.folder);
    assert!(dir.join("level.dat").is_file() && dir.join("db/CURRENT").is_file());
    // Worlds do not go to the packs folder.
    assert!(!e.packs.join("minecraftWorlds").exists());
    // Importing it again gives another world.
    let again = import(&e, &f, None).unwrap();
    assert_ne!(again.installed[0].folder, i.folder);
}

#[test]
fn un_mcworld_con_una_carpeta_contenedora_tambien_vale() {
    let e = env();
    let mut files = world_files("Mi mundo/", "Dentro");
    files.push(("__MACOSX/Mi mundo/._level.dat".into(), b"x".to_vec()));
    let f = e.input("Dentro.mcworld", &zip_of(&files));
    let r = import(&e, &f, None).unwrap();
    let dir = e
        .worlds
        .join("minecraftWorlds")
        .join(&r.installed[0].folder);
    assert!(dir.join("level.dat").is_file());
    assert_eq!(r.installed[0].name, "Dentro");
}

#[test]
fn un_mctemplate_va_a_world_templates() {
    let e = env();
    let mut files = world_files("", "Plantilla");
    files.push((
        "manifest.json".into(),
        manifest(LIB, "Aldea", [1, 0, 0], "world_template", &[]),
    ));
    let f = e.input("Aldea.mctemplate", &zip_of(&files));
    let r = import(&e, &f, None).unwrap();
    let i = &r.installed[0];
    assert_eq!(
        (i.kind, i.name.as_str()),
        (ContentType::WorldTemplate, "Aldea")
    );
    assert!(
        e.worlds
            .join("world_templates/Aldea_44444444/level.dat")
            .is_file()
    );
    assert!(!e.worlds.join("minecraftWorlds").exists());
    // Y no es un mundo ni un pack en la lista.
    let list = list_sync(&e.dirs).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].kind, ContentType::WorldTemplate);
    assert_eq!(list[0].file, "world_templates/Aldea_44444444");
}

#[test]
fn un_zip_con_un_mcpack_dentro_tambien_se_instala() {
    let e = env();
    let inner = mcpack(RP, "Dentro", [1, 0, 0], "resources");
    let f = e.input(
        "todo.zip",
        &zip_bytes(&[("lo-que-sea/Dentro.mcpack", &inner)]),
    );
    let r = import(&e, &f, None).unwrap();
    assert_eq!(kinds(&r), [(ContentType::ResourcePack, "Dentro".into())]);
}

#[test]
fn demasiado_anidado_se_salta_con_su_motivo() {
    let e = env();
    let l3 = mcpack(RP, "Hondo", [1, 0, 0], "resources");
    let l2 = zip_bytes(&[("c.mcpack", &l3)]);
    let l1 = zip_bytes(&[("b.mcpack", &l2)]);
    let l0 = zip_bytes(&[
        ("a.mcaddon", &l1),
        (
            "ok/manifest.json",
            &manifest(BP, "Ok", [1, 0, 0], "data", &[]),
        ),
    ]);
    let r = import(&e, &e.input("x.mcaddon", &l0), None).unwrap();
    assert_eq!(kinds(&r), [(ContentType::BehaviorPack, "Ok".into())]);
    assert!(r.skipped[0].reason.contains("nested"), "{:?}", r.skipped);
}

#[test]
fn zip_slip_se_rechaza_y_no_escribe_fuera() {
    let e = env();
    let evil = zip_bytes(&[
        (
            "manifest.json",
            &manifest(RP, "Malo", [1, 0, 0], "resources", &[]),
        ),
        ("../escapado.txt", b"fuera"),
    ]);
    let f = e.input("Malo.mcpack", &evil);
    let err = import(&e, &f, None).unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(err.to_string().contains("unsafe"), "{err}");
    assert!(!e.packs.parent().unwrap().join("escapado.txt").exists());
    assert!(!e.packs.join("resource_packs").exists());
    assert!(names_in(&e.packs).is_empty(), "queda la carpeta temporal");
}

#[test]
fn marketplace_no_se_instala() {
    let e = env();
    let f = e.input(
        "Pagado.mcpack",
        &zip_bytes(&[
            (
                "manifest.json",
                &manifest(RP, "Pagado", [1, 0, 0], "resources", &[]),
            ),
            ("contents.json", b"\x00cifrado"),
        ]),
    );
    let err = import(&e, &f, None).unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(err.to_string().contains("Marketplace"), "{err}");
    assert!(!e.packs.join("resource_packs").exists());
}

#[test]
fn un_manifiesto_roto_da_un_error_que_dice_cual() {
    let e = env();
    let f = e.input(
        "Roto.mcpack",
        &zip_bytes(&[("manifest.json", b"{ esto no es json")]),
    );
    let err = import(&e, &f, None).unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(err.to_string().contains("manifest.json"), "{err}");
    // An add-on with one good pack and one broken one installs the good one and counts the
    // other.
    let mixto = zip_bytes(&[
        (
            "a/manifest.json",
            &manifest(RP, "Bueno", [1, 0, 0], "resources", &[]),
        ),
        ("b/manifest.json", b"[]"),
    ]);
    let r = import(&e, &e.input("Mixto.mcaddon", &mixto), None).unwrap();
    assert_eq!(r.installed.len(), 1);
    assert_eq!(r.skipped.len(), 1);
    assert!(!r.skipped[0].already, "it failed");
}

#[test]
fn lo_que_no_es_de_bedrock_se_rechaza() {
    let e = env();
    let err = import(&e, &e.input("cosa.txt", b"hola"), None).unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    let vacio = e.input("vacio.mcpack", &zip_bytes(&[("x.txt", b"x")]));
    let err = import(&e, &vacio, None).unwrap_err();
    assert!(err.to_string().contains("No pack or world"), "{err}");
    let err = import(&e, &e.input("raro.mcpack", b"no soy un zip"), None).unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
}

#[test]
fn reinstalar_la_misma_version_no_toca_nada_y_una_mayor_reemplaza() {
    let e = env();
    let v1 = e.input("p1.mcpack", &mcpack(RP, "Pack", [1, 0, 0], "resources"));
    import(&e, &v1, None).unwrap();
    let dest = e.packs.join("resource_packs/Pack_22222222");
    std::fs::write(dest.join("mio.txt"), "mío").unwrap();

    let r = import(&e, &v1, None).unwrap();
    assert!(r.installed.is_empty());
    assert!(r.skipped[0].reason.contains("Already installed"));
    assert!(r.skipped[0].already, "not a failure");
    assert!(dest.join("mio.txt").is_file(), "no se debía tocar");

    // A lower one does not either.
    let v0 = e.input("p0.mcpack", &mcpack(RP, "Pack", [0, 9, 0], "resources"));
    assert!(import(&e, &v0, None).unwrap().installed.is_empty());

    let v2 = e.input("p2.mcpack", &mcpack(RP, "Pack", [1, 1, 0], "resources"));
    let r = import(&e, &v2, None).unwrap();
    assert_eq!(r.installed[0].version.as_deref(), Some("1.1.0"));
    assert!(!dest.join("mio.txt").exists(), "se reemplazó la carpeta");
    assert_eq!(
        json_of(&dest.join("manifest.json"))["header"]["version"],
        json!([1, 1, 0])
    );
    assert_eq!(names_in(&e.packs.join("resource_packs")), ["Pack_22222222"]);
}

#[test]
fn reemplazar_un_pack_con_otro_nombre_de_carpeta_deja_una_sola() {
    let e = env();
    // Copied by hand, with another folder name.
    let old = e.packs.join("resource_packs/copiado-a-mano");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(
        old.join("manifest.json"),
        manifest(RP, "Pack", [1, 0, 0], "resources", &[]),
    )
    .unwrap();
    let f = e.input("p.mcpack", &mcpack(RP, "Pack", [2, 0, 0], "resources"));
    import(&e, &f, None).unwrap();
    assert_eq!(names_in(&e.packs.join("resource_packs")), ["Pack_22222222"]);
}

#[test]
fn la_version_como_texto_semver_se_entiende() {
    let e = env();
    let m = json!({
        "format_version": 3,
        "header": {"name": "Nuevo", "uuid": RP, "version": "1.4.2-beta.1"},
        "modules": [{"type": "resources", "uuid": LIB, "version": "1.0.0"}],
    });
    let f = e.input(
        "n.mcpack",
        &zip_bytes(&[("manifest.json", m.to_string().as_bytes())]),
    );
    let r = import(&e, &f, None).unwrap();
    assert_eq!(r.installed[0].version.as_deref(), Some("1.4.2"));
}

#[test]
fn topes_de_entradas_y_bytes() {
    let e = env();
    let big = vec![0u8; 4096];
    let f = e.input(
        "grande.mcpack",
        &zip_bytes(&[
            (
                "manifest.json",
                &manifest(RP, "G", [1, 0, 0], "resources", &[]),
            ),
            ("a.bin", &big),
        ]),
    );
    let dest = e.tmp.path().join("dest");
    let mut few_entries = ZipBudget {
        entries: 1,
        bytes: u64::MAX,
    };
    let err = extract_zip_capped(&f, &dest, &mut few_entries).unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    let mut few_bytes = ZipBudget {
        entries: 10,
        bytes: 100,
    };
    assert!(extract_zip_capped(&f, &dest, &mut few_bytes).is_err());
    // With slack, what was extracted is subtracted.
    let mut ok = ZipBudget {
        entries: 10,
        bytes: 1 << 20,
    };
    extract_zip_capped(&f, &dest, &mut ok).unwrap();
    assert_eq!(ok.entries, 8);
    assert!(ok.bytes < (1 << 20) - 4096);
}

#[test]
fn un_enlace_simbolico_en_el_zip_se_rechaza() {
    use std::io::Write;
    let e = env();
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("manifest.json", opts).unwrap();
        zip.write_all(&manifest(RP, "Enlace", [1, 0, 0], "resources", &[]))
            .unwrap();
        zip.add_symlink("texts", "/etc", opts).unwrap();
        zip.finish().unwrap();
    }
    let err = import(&e, &e.input("e.mcpack", buf.get_ref()), None).unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(err.to_string().contains("symbolic link"), "{err}");
    assert!(names_in(&e.packs).is_empty());
}

// --- Activar por mundo ---

fn install_pair(e: &Env) {
    let addon = zip_bytes(&[
        (
            "BP/manifest.json",
            &manifest(BP, "Lógica", [1, 0, 0], "data", &[RP]),
        ),
        (
            "RP/manifest.json",
            &manifest(RP, "Texturas", [1, 2, 3], "resources", &[]),
        ),
    ]);
    import(e, &e.input("Combo.mcaddon", &addon), None).unwrap();
}

#[test]
fn con_un_mundo_se_activan_los_packs_y_sus_dependencias() {
    let e = env();
    let w = add_world(&e, "abc123", "Survival");
    // Only the behavior pack is imported with the world: the resource one comes in as a
    // dependency.
    let rp = mcpack(RP, "Texturas", [1, 2, 3], "resources");
    import(&e, &e.input("rp.mcpack", &rp), None).unwrap();
    let bp = zip_bytes(&[(
        "manifest.json",
        &manifest(BP, "Lógica", [1, 0, 0], "data", &[RP]),
    )]);
    let r = import(&e, &e.input("bp.mcpack", &bp), Some("Survival")).unwrap();
    assert_eq!(r.world.as_deref(), Some("minecraftWorlds/abc123"));
    assert_eq!(
        r.activated,
        [
            "behavior_packs/Lógica_11111111",
            "resource_packs/Texturas_22222222"
        ]
    );
    assert_eq!(
        json_of(&w.join("world_behavior_packs.json")),
        json!([{"pack_id": BP, "version": [1, 0, 0]}])
    );
    assert_eq!(
        json_of(&w.join("world_resource_packs.json")),
        json!([{"pack_id": RP, "version": [1, 2, 3]}])
    );
}

#[test]
fn un_pack_que_ya_estaba_tambien_se_activa_con_el_mundo() {
    let e = env();
    let w = add_world(&e, "abc123", "Survival");
    let f = e.input("rp.mcpack", &mcpack(RP, "Texturas", [1, 0, 0], "resources"));
    import(&e, &f, None).unwrap();
    let r = import(&e, &f, Some("abc123")).unwrap();
    assert!(r.installed.is_empty());
    assert_eq!(r.activated, ["resource_packs/Texturas_22222222"]);
    assert!(w.join("world_resource_packs.json").is_file());
}

#[test]
fn activar_conserva_lo_ajeno_y_actualiza_la_version() {
    let e = env();
    install_pair(&e);
    let w = add_world(&e, "abc123", "Survival");
    let path = w.join("world_behavior_packs.json");
    std::fs::write(
        &path,
        json!([
            {"pack_id": "ajeno-ajeno", "version": [9, 9, 9], "priority": 3},
            {"pack_id": BP, "version": [0, 1, 0], "priority": 7}
        ])
        .to_string(),
    )
    .unwrap();
    let r = set_enabled(&e, "behavior_packs/Lógica_11111111", "abc123", true).unwrap();
    assert_eq!(r.worlds, Some(vec!["minecraftWorlds/abc123".to_owned()]));
    assert_eq!(
        json_of(&path),
        json!([
            {"pack_id": "ajeno-ajeno", "version": [9, 9, 9], "priority": 3},
            {"pack_id": BP, "version": [1, 0, 0], "priority": 7}
        ])
    );
    // Its dependency came in too.
    assert!(w.join("world_resource_packs.json").is_file());
    // Deactivating removes only its entry.
    let r = set_enabled(&e, "behavior_packs/Lógica_11111111", "Survival", false).unwrap();
    assert_eq!(r.worlds, Some(vec![]));
    assert_eq!(
        json_of(&path),
        json!([{"pack_id": "ajeno-ajeno", "version": [9, 9, 9], "priority": 3}])
    );
    assert!(w.join("world_resource_packs.json").is_file());
}

#[test]
fn un_json_que_no_es_una_lista_da_error_y_no_se_toca() {
    let e = env();
    install_pair(&e);
    let w = add_world(&e, "abc123", "Survival");
    let path = w.join("world_resource_packs.json");
    std::fs::write(&path, r#"{"no": "es una lista"}"#).unwrap();
    let err = set_enabled(&e, "behavior_packs/Lógica_11111111", "abc123", true).unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(
        err.to_string().contains("world_resource_packs.json"),
        "{err}"
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        r#"{"no": "es una lista"}"#
    );
    // And the other one was not written either: the check goes first.
    assert!(!w.join("world_behavior_packs.json").exists());
}

#[test]
fn el_mundo_se_busca_por_carpeta_o_por_nombre_y_los_repetidos_dan_error() {
    let e = env();
    install_pair(&e);
    add_world(&e, "uno", "Igual");
    add_world(&e, "dos", "Igual");
    add_world(&e, "tres", "Otro");
    let id = "resource_packs/Texturas_22222222";
    assert!(set_enabled(&e, id, "Otro", true).is_ok());
    assert!(set_enabled(&e, id, "minecraftWorlds/uno", true).is_ok());
    assert!(set_enabled(&e, id, "dos", true).is_ok());
    let err = set_enabled(&e, id, "Igual", true).unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    let msg = err.to_string();
    assert!(msg.contains("uno") && msg.contains("dos"), "{msg}");
    let err = set_enabled(&e, id, "No existe", true).unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    // With a nonexistent world on import, nothing is installed.
    let f = e.input("x.mcpack", &mcpack(SKIN, "Otra", [1, 0, 0], "resources"));
    assert!(import(&e, &f, Some("No existe")).is_err());
    assert!(!e.packs.join("resource_packs/Otra_33333333").exists());
}

#[test]
fn solo_los_packs_de_behavior_o_resource_se_activan() {
    let e = env();
    import(
        &e,
        &e.input("s.mcpack", &mcpack(SKIN, "Skins", [1, 0, 0], "skin_pack")),
        None,
    )
    .unwrap();
    add_world(&e, "abc123", "Survival");
    let err = set_enabled(&e, "skin_packs/Skins_33333333", "abc123", true).unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    let err = set_enabled(&e, "minecraftWorlds/abc123", "abc123", true).unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
}

#[test]
fn un_contents_json_normal_no_es_de_marketplace() {
    let e = env();
    let f = e.input(
        "Normal.mcpack",
        &zip_bytes(&[
            (
                "manifest.json",
                &manifest(RP, "Normal", [1, 0, 0], "resources", &[]),
            ),
            (
                "contents.json",
                br#"{"content":[{"path":"manifest.json"}]}"#,
            ),
        ]),
    );
    let r = import(&e, &f, None).unwrap();
    assert_eq!(kinds(&r), [(ContentType::ResourcePack, "Normal".into())]);
    let item = list_sync(&e.dirs)
        .unwrap()
        .into_iter()
        .find(|c| c.file == "resource_packs/Normal_22222222")
        .unwrap();
    assert!(!item.marketplace);
    remove_sync(&e.dirs, "resource_packs/Normal_22222222").unwrap();
    assert!(!e.packs.join("resource_packs/Normal_22222222").exists());
}

#[test]
fn la_cabecera_de_marketplace_basta_aunque_no_se_lea_como_json() {
    let e = env();
    let mp = e.packs.join("resource_packs/Pagado");
    std::fs::create_dir_all(&mp).unwrap();
    std::fs::write(
        mp.join("contents.json"),
        [0, 0, 0, 0, 0xFC, 0xB9, 0xCF, 0x9B, 1],
    )
    .unwrap();
    assert!(is_encrypted_contents(&mp));
    assert!(!is_encrypted_contents(&e.packs));
}

#[test]
fn un_pack_de_marketplace_con_el_mismo_uuid_no_se_reemplaza() {
    let e = env();
    let mp = e.packs.join("resource_packs/Pagado");
    std::fs::create_dir_all(&mp).unwrap();
    std::fs::write(
        mp.join("manifest.json"),
        manifest(RP, "Pagado", [1, 0, 0], "resources", &[]),
    )
    .unwrap();
    std::fs::write(mp.join("contents.json"), "cifrado").unwrap();
    let f = e.input("Nuevo.mcpack", &mcpack(RP, "Nuevo", [2, 0, 0], "resources"));
    let err = import(&e, &f, None).unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(err.to_string().contains("Marketplace"), "{err}");
    assert!(mp.join("contents.json").is_file());
    assert_eq!(names_in(&e.packs.join("resource_packs")), ["Pagado"]);
}

#[test]
fn una_plantilla_sin_manifiesto_se_rechaza() {
    let e = env();
    let f = e.input(
        "Sin.mctemplate",
        &zip_of(&world_files("", "Sin manifiesto")),
    );
    let err = import(&e, &f, None).unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(err.to_string().contains("manifest.json"), "{err}");
    assert!(!e.worlds.join("world_templates").exists());
}

#[test]
fn con_un_mundo_ilegible_no_se_instala_nada() {
    let e = env();
    let w = add_world(&e, "abc123", "Survival");
    std::fs::write(w.join("world_behavior_packs.json"), "{}").unwrap();
    let f = e.input("Pack.mcpack", &mcpack(RP, "Pack", [1, 0, 0], "resources"));
    let err = import(&e, &f, Some("abc123")).unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(
        err.to_string().contains("world_behavior_packs.json"),
        "{err}"
    );
    assert!(!e.packs.join("resource_packs").exists());
}

#[test]
fn reemplazar_un_pack_actualiza_su_version_en_todos_los_mundos() {
    let e = env();
    let v1 = e.input("p1.mcpack", &mcpack(RP, "Pack", [1, 0, 0], "resources"));
    import(&e, &v1, None).unwrap();
    let uno = add_world(&e, "uno", "Uno");
    let dos = add_world(&e, "dos", "Dos");
    let tres = add_world(&e, "tres", "Tres");
    let con_pack = json!([{"pack_id": RP, "version": [1, 0, 0]}]).to_string();
    for w in [&uno, &dos] {
        std::fs::write(w.join("world_resource_packs.json"), &con_pack).unwrap();
    }
    let v2 = e.input("p2.mcpack", &mcpack(RP, "Pack", [1, 1, 0], "resources"));
    import(&e, &v2, Some("uno")).unwrap();
    for w in [&uno, &dos] {
        assert_eq!(
            json_of(&w.join("world_resource_packs.json")),
            json!([{"pack_id": RP, "version": [1, 1, 0]}])
        );
    }
    // Where it was not active, it is not activated.
    assert!(!tres.join("world_resource_packs.json").exists());
}

// --- Listar y quitar ---

#[test]
fn listar_da_packs_mundos_y_plantillas_con_sus_ids() {
    let e = env();
    install_pair(&e);
    let w = add_world(&e, "abc123", "Survival");
    std::fs::write(
        w.join("world_behavior_packs.json"),
        json!([{"pack_id": BP, "version": [1, 0, 0]}]).to_string(),
    )
    .unwrap();
    // Un pack de Marketplace en la carpeta compartida.
    let mp = e.packs.join("resource_packs/Pagado");
    std::fs::create_dir_all(&mp).unwrap();
    std::fs::write(mp.join("contents.json"), "cifrado").unwrap();
    let list = list_sync(&e.dirs).unwrap();
    let get = |file: &str| {
        list.iter()
            .find(|c| c.file == file)
            .unwrap_or_else(|| panic!("{file}: {list:?}"))
    };
    let bp = get("behavior_packs/Lógica_11111111");
    assert_eq!(bp.kind, ContentType::BehaviorPack);
    assert_eq!(bp.uuid.as_deref(), Some(BP));
    assert_eq!(bp.version.as_deref(), Some("1.0.0"));
    assert_eq!(bp.worlds, Some(vec!["minecraftWorlds/abc123".to_owned()]));
    assert!(!bp.marketplace);
    assert_eq!(get("resource_packs/Texturas_22222222").worlds, Some(vec![]));
    assert!(get("resource_packs/Pagado").marketplace);
    let world = get("minecraftWorlds/abc123");
    assert_eq!(
        (world.kind, world.name.as_str()),
        (ContentType::World, "Survival")
    );
    assert_eq!(world.packs, Some(vec![BP.to_owned()]));
    // The CLI's JSON: `type`, `file`, `name`, `version`, `uuid`, and `worlds` only in packs.
    let v = serde_json::to_value(bp).unwrap();
    for k in ["type", "file", "name", "version", "uuid", "worlds"] {
        assert!(v.get(k).is_some(), "falta {k}");
    }
    assert_eq!(v["type"], "behavior_pack");
    assert!(serde_json::to_value(world).unwrap().get("worlds").is_none());
}

#[test]
fn quitar_borra_la_carpeta_y_limpia_los_mundos() {
    let e = env();
    install_pair(&e);
    let w1 = add_world(&e, "uno", "Uno");
    let w2 = add_world(&e, "dos", "Dos");
    for w in [&w1, &w2] {
        std::fs::write(
            w.join("world_behavior_packs.json"),
            json!([
                {"pack_id": "otro", "version": [1, 0, 0]},
                {"pack_id": BP.to_uppercase(), "version": [1, 0, 0]}
            ])
            .to_string(),
        )
        .unwrap();
    }
    // A broken JSON in another file does not prevent removing.
    std::fs::write(w2.join("world_resource_packs.json"), "{}").unwrap();
    let r = remove_sync(&e.dirs, "behavior_packs/Lógica_11111111").unwrap();
    assert_eq!(r.name, "Lógica");
    assert!(!e.packs.join("behavior_packs/Lógica_11111111").exists());
    for w in [&w1, &w2] {
        assert_eq!(
            json_of(&w.join("world_behavior_packs.json")),
            json!([{"pack_id": "otro", "version": [1, 0, 0]}])
        );
    }
    assert_eq!(
        std::fs::read_to_string(w2.join("world_resource_packs.json")).unwrap(),
        "{}"
    );
    // The other pack is still there.
    assert!(e.packs.join("resource_packs/Texturas_22222222").is_dir());
}

#[test]
fn no_se_quitan_ni_marketplace_ni_mundos_ni_ids_raros() {
    let e = env();
    let mp = e.packs.join("resource_packs/Pagado");
    std::fs::create_dir_all(&mp).unwrap();
    std::fs::write(mp.join("contents.json"), "cifrado").unwrap();
    add_world(&e, "abc123", "Survival");
    for file in [
        "resource_packs/Pagado",
        "minecraftWorlds/abc123",
        "behavior_packs/../minecraftWorlds",
        "behavior_packs/../../x",
        "../x",
        "resource_packs/no-existe",
        "suelto",
    ] {
        let err = remove_sync(&e.dirs, file).unwrap_err();
        assert!(
            matches!(err, Error::InvalidInput(_) | Error::InvalidPath(_)),
            "{file}: {err}"
        );
    }
    assert!(mp.is_dir());
    assert!(e.worlds.join("minecraftWorlds/abc123/level.dat").is_file());
}

#[test]
fn quitar_una_plantilla() {
    let e = env();
    let mut files = world_files("", "P");
    files.push((
        "manifest.json".into(),
        manifest(LIB, "Aldea", [1, 0, 0], "world_template", &[]),
    ));
    import(&e, &e.input("a.mctemplate", &zip_of(&files)), None).unwrap();
    remove_sync(&e.dirs, "world_templates/Aldea_44444444").unwrap();
    assert!(!e.worlds.join("world_templates/Aldea_44444444").exists());
}

// --- Folders per engine (with the facade and a fake Host) ---

async fn instance(core: &Core, engine: EngineId, mc: &str) -> Instance {
    core.create_bedrock_instance(&format!("{engine}-{mc}"), engine, Some(mc))
        .await
        .unwrap()
}

fn touch_options(account: &Path, secs_ago: u64) {
    let dir = account.join("games/com.mojang/minecraftpe");
    std::fs::create_dir_all(&dir).unwrap();
    let f = std::fs::File::create(dir.join("options.txt")).unwrap();
    f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(secs_ago))
        .unwrap();
}

#[tokio::test]
async fn la_cuenta_es_la_del_options_txt_mas_reciente() {
    let tmp = tempfile::tempdir().unwrap();
    let h = host(Os::Windows, tmp.path());
    let core = core(&tmp.path().join("datos")).await;
    let inst = instance(&core, EngineId::WindowsStore, "latest").await;
    let root = h.appdata.clone().unwrap().join("Minecraft Bedrock");

    // Without the game folder: a clear error, and the UI can tell it is that.
    let err = core.bedrock_list_content_with(&h, &inst).await.unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(err.to_string().contains("Open the game once"), "{err}");
    assert!(
        core.bedrock_data_folder_missing_with(&h, &inst)
            .await
            .unwrap()
    );

    // With the root but no accounts: packs are installed in Shared, worlds are not.
    std::fs::create_dir_all(root.join("Users/Shared")).unwrap();
    assert!(
        !core
            .bedrock_data_folder_missing_with(&h, &inst)
            .await
            .unwrap()
    );
    let pack = save(
        tmp.path(),
        "p.mcpack",
        &mcpack(RP, "Pack", [1, 0, 0], "resources"),
    );
    core.bedrock_import_content_with(&h, &inst, &pack, None)
        .await
        .unwrap();
    assert!(
        root.join("Users/Shared/games/com.mojang/resource_packs/Pack_22222222")
            .is_dir()
    );
    let world = save(tmp.path(), "w.mcworld", &zip_of(&world_files("", "W")));
    let err = core
        .bedrock_import_content_with(&h, &inst, &world, None)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(err.to_string().contains(NO_ACCOUNT), "{err}");

    // Two accounts: the one with the newest options.txt wins.
    touch_options(&root.join("Users/viejo"), 500);
    touch_options(&root.join("Users/nuevo"), 5);
    let r = core
        .bedrock_import_content_with(&h, &inst, &world, None)
        .await
        .unwrap();
    assert!(
        root.join("Users/nuevo/games/com.mojang/minecraftWorlds")
            .join(&r.installed[0].folder)
            .is_dir()
    );
    assert!(
        !root
            .join("Users/viejo/games/com.mojang/minecraftWorlds")
            .exists()
    );
}

#[tokio::test]
async fn preview_usa_su_propia_carpeta() {
    let tmp = tempfile::tempdir().unwrap();
    let h = host(Os::Windows, tmp.path());
    let core = core(&tmp.path().join("datos")).await;
    let inst = instance(&core, EngineId::WindowsStore, "preview").await;
    let appdata = h.appdata.clone().unwrap();
    std::fs::create_dir_all(appdata.join("Minecraft Bedrock")).unwrap();
    let err = core.bedrock_list_content_with(&h, &inst).await.unwrap_err();
    assert!(err.to_string().contains("Open the game once"), "{err}");
    std::fs::create_dir_all(appdata.join("Minecraft Bedrock Preview")).unwrap();
    assert!(
        core.bedrock_list_content_with(&h, &inst)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn bedrock_on_linux_usa_el_prefijo_de_wine() {
    let tmp = tempfile::tempdir().unwrap();
    let h = host(Os::Linux, tmp.path());
    let core = core(&tmp.path().join("datos")).await;
    let inst = instance(&core, EngineId::BedrockOnLinux, "latest").await;
    let root = tmp.path().join(
        "home/.local/share/bedrock-on-linux/compatdata/pfx/drive_c/users/steamuser/AppData/Roaming/Minecraft Bedrock",
    );
    touch_options(&root.join("Users/777"), 1);
    let pack = save(
        tmp.path(),
        "p.mcpack",
        &mcpack(BP, "Pack", [1, 0, 0], "data"),
    );
    core.bedrock_import_content_with(&h, &inst, &pack, None)
        .await
        .unwrap();
    assert!(
        root.join("Users/Shared/games/com.mojang/behavior_packs/Pack_11111111")
            .is_dir()
    );
    let list = core.bedrock_list_content_with(&h, &inst).await.unwrap();
    assert_eq!(list.len(), 1);
}

#[tokio::test]
async fn mcpelauncher_usa_una_sola_com_mojang_y_en_mac_no_se_soporta() {
    let tmp = tempfile::tempdir().unwrap();
    let h = host(Os::Linux, tmp.path());
    let core = core(&tmp.path().join("datos")).await;
    let inst = instance(&core, EngineId::Mcpelauncher, "latest").await;
    let err = core.bedrock_list_content_with(&h, &inst).await.unwrap_err();
    assert!(err.to_string().contains("Open the game once"), "{err}");
    assert!(
        core.bedrock_data_folder_missing_with(&h, &inst)
            .await
            .unwrap()
    );

    let data = tmp.path().join("home/.local/share/mcpelauncher");
    std::fs::create_dir_all(&data).unwrap();
    assert!(
        !core
            .bedrock_data_folder_missing_with(&h, &inst)
            .await
            .unwrap()
    );
    let pack = save(
        tmp.path(),
        "p.mcpack",
        &mcpack(RP, "Pack", [1, 0, 0], "resources"),
    );
    core.bedrock_import_content_with(&h, &inst, &pack, None)
        .await
        .unwrap();
    let com = data.join("games/com.mojang");
    assert!(com.join("resource_packs/Pack_22222222").is_dir());
    let world = save(tmp.path(), "w.mcworld", &zip_of(&world_files("", "W")));
    core.bedrock_import_content_with(&h, &inst, &world, None)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_dir(com.join("minecraftWorlds"))
            .unwrap()
            .count(),
        1
    );

    let mac = host(Os::Mac, tmp.path());
    let err = core
        .bedrock_list_content_with(&mac, &inst)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(err.to_string().contains("mcpelauncher app"), "{err}");
    // That error is not the missing-folder one.
    assert!(
        !core
            .bedrock_data_folder_missing_with(&mac, &inst)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn blockintosh_no_se_soporta() {
    let tmp = tempfile::tempdir().unwrap();
    let h = host(Os::Mac, tmp.path());
    let core = core(&tmp.path().join("datos")).await;
    let inst = instance(&core, EngineId::Blockintosh, "latest").await;
    let pack = save(
        tmp.path(),
        "p.mcpack",
        &mcpack(RP, "Pack", [1, 0, 0], "resources"),
    );
    let err = core
        .bedrock_import_content_with(&h, &inst, &pack, None)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(err.to_string().contains("import it from its app"), "{err}");
}

#[tokio::test]
async fn con_el_juego_abierto_no_se_toca_nada() {
    let tmp = tempfile::tempdir().unwrap();
    let h = host(Os::Linux, tmp.path());
    let core = core(&tmp.path().join("datos")).await;
    let inst = instance(&core, EngineId::Mcpelauncher, "latest").await;
    let data = tmp.path().join("home/.local/share/mcpelauncher");
    std::fs::create_dir_all(&data).unwrap();
    core.inner.games.try_lock().unwrap().insert(
        1,
        crate::launch::GameInfo {
            game_id: 1,
            instance_id: inst.id.clone(),
            pid: None,
            started_at: 0,
        },
    );
    let pack = save(
        tmp.path(),
        "p.mcpack",
        &mcpack(RP, "Pack", [1, 0, 0], "resources"),
    );
    let err = core
        .bedrock_import_content_with(&h, &inst, &pack, None)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "instance_running");
    let err = core
        .bedrock_remove_content_with(&h, &inst, "resource_packs/x")
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "instance_running");
    let err = core
        .bedrock_set_content_enabled_with(&h, &inst, "resource_packs/x", "w", true)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "instance_running");
    assert!(!data.join("games").exists());
    // Listing is possible with the game open.
    assert!(
        core.bedrock_list_content_with(&h, &inst)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn una_instancia_que_no_es_bedrock_da_invalid_input() {
    let tmp = tempfile::tempdir().unwrap();
    let h = host(Os::Linux, tmp.path());
    let core = core(&tmp.path().join("datos")).await;
    let id = crate::testutil::instance(&core, "java").await;
    let inst = core.find_instance(&id).await.unwrap();
    let err = core.bedrock_list_content_with(&h, &inst).await.unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
}

/// BedrockOnLinux keeps Preview in its own folder of the same prefix (`DATA_FOLDERS` in its
/// `bol/saves.py`): a Preview instance neither shows nor changes the stable game's packs.
#[tokio::test]
async fn preview_on_bedrock_on_linux_uses_its_own_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let h = host(Os::Linux, tmp.path());
    let core = core(&tmp.path().join("datos")).await;
    let stable = instance(&core, EngineId::BedrockOnLinux, "latest").await;
    let preview = instance(&core, EngineId::BedrockOnLinux, "preview").await;
    let roaming = tmp.path().join(
        "home/.local/share/bedrock-on-linux/compatdata/pfx/drive_c/users/steamuser/AppData/Roaming",
    );
    touch_options(&roaming.join("Minecraft Bedrock/Users/777"), 1);
    touch_options(&roaming.join("Minecraft Bedrock Preview/Users/777"), 1);
    let bp = save(
        tmp.path(),
        "p.mcpack",
        &mcpack(BP, "Stable", [1, 0, 0], "data"),
    );
    core.bedrock_import_content_with(&h, &stable, &bp, None)
        .await
        .unwrap();
    let rp = save(
        tmp.path(),
        "r.mcpack",
        &mcpack(RP, "New", [1, 0, 0], "resources"),
    );
    core.bedrock_import_content_with(&h, &preview, &rp, None)
        .await
        .unwrap();
    let names = |l: Vec<BedrockContent>| l.into_iter().map(|i| i.name).collect::<Vec<_>>();
    let in_preview = names(core.bedrock_list_content_with(&h, &preview).await.unwrap());
    let in_stable = names(core.bedrock_list_content_with(&h, &stable).await.unwrap());
    assert_eq!(
        (in_stable, in_preview),
        (vec!["Stable".to_owned()], vec!["New".to_owned()])
    );
    assert!(
        roaming
            .join("Minecraft Bedrock Preview/Users/Shared/games/com.mojang/resource_packs/New_22222222")
            .is_dir()
    );
}

/// Every BedrockOnLinux instance uses the same prefix, packs and worlds: with the game open from
/// one, the others do not change them either.
#[tokio::test]
async fn bedrock_on_linux_open_from_another_instance_blocks_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let h = host(Os::Linux, tmp.path());
    let core = core(&tmp.path().join("datos")).await;
    let open = instance(&core, EngineId::BedrockOnLinux, "latest").await;
    let other = instance(&core, EngineId::BedrockOnLinux, "1.26.70.3").await;
    let account = tmp.path().join(
        "home/.local/share/bedrock-on-linux/compatdata/pfx/drive_c/users/steamuser/AppData/Roaming/Minecraft Bedrock/Users/777",
    );
    touch_options(&account, 1);
    let world = account.join("games/com.mojang/minecraftWorlds/w1");
    std::fs::create_dir_all(world.join("db")).unwrap();
    std::fs::write(world.join("level.dat"), "nbt").unwrap();
    let pack = save(
        tmp.path(),
        "p.mcpack",
        &mcpack(BP, "Pack", [1, 0, 0], "data"),
    );
    let playing = |instance: &Instance| crate::launch::GameInfo {
        game_id: 1,
        instance_id: instance.id.clone(),
        pid: None,
        started_at: 0,
    };
    let games = &core.inner.games;
    // A game of another engine does not use these folders.
    let android = instance(&core, EngineId::Mcpelauncher, "latest").await;
    games.lock().await.insert(1, playing(&android));
    core.bedrock_import_content_with(&h, &other, &pack, None)
        .await
        .unwrap();

    games.lock().await.insert(1, playing(&open));
    let id = "behavior_packs/Pack_11111111";
    let results = [
        core.bedrock_import_content_with(&h, &other, &pack, Some("w1"))
            .await
            .map(|_| ()),
        core.bedrock_set_content_enabled_with(&h, &other, id, "w1", true)
            .await
            .map(|_| ()),
        core.bedrock_remove_content_with(&h, &other, id)
            .await
            .map(|_| ()),
    ];
    let kinds = results.map(|r| r.map_err(|e| e.kind()));
    assert_eq!(kinds, [Err("instance_running"); 3]);
}

/// Like an agent that enables several packs of a world with parallel MCP calls.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn enabling_several_packs_at_once_loses_none() {
    let tmp = tempfile::tempdir().unwrap();
    let h = host(Os::Linux, tmp.path());
    let core = core(&tmp.path().join("datos")).await;
    let inst = instance(&core, EngineId::BedrockOnLinux, "latest").await;
    let root = tmp.path().join(
        "home/.local/share/bedrock-on-linux/compatdata/pfx/drive_c/users/steamuser/AppData/Roaming/Minecraft Bedrock",
    );
    touch_options(&root.join("Users/777"), 1);
    let world = root.join("Users/777/games/com.mojang/minecraftWorlds/one");
    std::fs::create_dir_all(world.join("db")).unwrap();
    std::fs::write(world.join("level.dat"), "nbt").unwrap();
    let mut files = Vec::new();
    for i in 0..4 {
        let uuid = format!("{i}2222222-2222-4222-8222-222222222222");
        let pack = save(
            tmp.path(),
            "p.mcpack",
            &mcpack(&uuid, &format!("Pack{i}"), [1, 0, 0], "resources"),
        );
        let r = core
            .bedrock_import_content_with(&h, &inst, &pack, None)
            .await
            .unwrap();
        files.push(r.installed[0].file.clone());
    }
    let json = world.join("world_resource_packs.json");
    for round in 0..5 {
        let _ = std::fs::remove_file(&json);
        let calls: Vec<_> = files
            .iter()
            .map(|f| {
                let (core, h, inst, f) = (core.clone(), h.clone(), inst.clone(), f.clone());
                tokio::spawn(async move {
                    core.bedrock_set_content_enabled_with(&h, &inst, &f, "one", true)
                        .await
                })
            })
            .collect();
        let mut ok = 0;
        for c in calls {
            ok += usize::from(c.await.unwrap().is_ok());
        }
        let active = json_of(&json).as_array().unwrap().len();
        assert_eq!(
            (ok, active),
            (4, 4),
            "round {round}: (successful calls, active packs)"
        );
    }
}

/// A file that cannot be deleted (on Windows, one that the game or an antivirus holds; here, one in
/// a read-only folder) does not leave half a pack behind, which would count as Marketplace.
#[cfg(unix)]
#[test]
fn a_pack_that_cannot_be_deleted_is_not_left_half_removed() {
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    let f = e.input(
        "p.mcpack",
        &zip_bytes(&[
            (
                "manifest.json",
                &manifest(RP, "Pack", [1, 0, 0], "resources", &[]),
            ),
            ("textures/a.png", b"png"),
        ]),
    );
    import(&e, &f, None).unwrap();
    let packs = e.packs.join("resource_packs");
    let textures = packs.join("Pack_22222222/textures");
    std::fs::set_permissions(&textures, std::fs::Permissions::from_mode(0o555)).unwrap();
    if std::fs::write(textures.join("x"), "").is_ok() {
        return; // root: permissions do not stop it.
    }
    let removed = remove_sync(&e.dirs, "resource_packs/Pack_22222222");
    // So that the temporary folder can be deleted.
    for left in std::fs::read_dir(&packs).unwrap() {
        let textures = left.unwrap().path().join("textures");
        std::fs::set_permissions(textures, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    removed.unwrap();
    assert!(list_sync(&e.dirs).unwrap().is_empty());
    // And the same file installs again.
    assert_eq!(import(&e, &f, None).unwrap().installed.len(), 1);
}

/// Other Bedrock software reads comments, a comma after the last item and line breaks inside a text
/// in `manifest.json` because real packs have them.
fn manifest_with_comments() -> String {
    format!(
        r#"{{
    // My pack, see https://example.com/pack
    "format_version": 2,
    "header": {{"name": "Not // a \" /* comment */", "uuid": "{RP}", "version": [1, 0, 0],
        "description": "Two
lines, ]",
    }},
    /* textures
       only */
    "modules": [{{"type": "resources", "uuid": "{LIB}", "version": [1, 0, 0]}}, ], // last
}} // end"#
    )
}

#[test]
fn a_manifest_with_comments_installs() {
    let e = env();
    let f = e.input(
        "p.mcpack",
        &zip_bytes(&[("manifest.json", manifest_with_comments().as_bytes())]),
    );
    let r = import(&e, &f, None).unwrap();
    assert_eq!(
        kinds(&r),
        [(
            ContentType::ResourcePack,
            r#"Not // a " /* comment */"#.into()
        )]
    );
}

#[test]
fn a_pack_with_comments_already_in_the_game_is_not_marketplace_and_can_be_removed() {
    let e = env();
    let dir = e.packs.join("resource_packs/FromTheGame");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("manifest.json"), manifest_with_comments()).unwrap();
    let list = list_sync(&e.dirs).unwrap();
    assert!(!list[0].marketplace, "{list:?}");
    remove_sync(&e.dirs, "resource_packs/FromTheGame").unwrap();
    assert!(!dir.exists());
}

/// Windows PowerShell 5.1 (`Compress-Archive`) writes the paths with `\`.
#[test]
fn a_mcworld_with_backslash_paths_is_a_world_even_with_packs_inside() {
    let e = env();
    let f = e.input(
        "M.mcworld",
        &zip_bytes(&[
            ("W\\level.dat", b"nbt"),
            ("W\\levelname.txt", b"My world"),
            ("W\\db\\CURRENT", b"MANIFEST-000001"),
            (
                "W\\behavior_packs\\bp\\manifest.json",
                &manifest(BP, "Its pack", [1, 0, 0], "data", &[]),
            ),
        ]),
    );
    let r = import(&e, &f, None).unwrap();
    assert_eq!(kinds(&r), [(ContentType::World, "My world".into())]);
    let world = e.worlds.join(&r.installed[0].file);
    assert!(world.join("db/CURRENT").is_file());
    assert!(world.join("behavior_packs/bp/manifest.json").is_file());
}

/// All the accounts share the packs folder, so the worlds of all of them must follow.
#[test]
fn updating_and_removing_a_pack_reaches_the_worlds_of_every_account() {
    let e = env();
    let users = e.tmp.path().join("appdata/Minecraft Bedrock/Users");
    std::fs::write(users.join("notes.txt"), "not an account").unwrap();
    touch_options(&users.join("5678"), 500);
    let mine = add_world(&e, "mine", "Mine");
    let theirs = users.join("5678/games/com.mojang/minecraftWorlds/theirs");
    std::fs::create_dir_all(&theirs).unwrap();
    let active = |v: [u32; 3]| json!([{"pack_id": RP, "version": v}]);
    let lists = [&mine, &theirs].map(|w| w.join("world_resource_packs.json"));
    for list in &lists {
        std::fs::write(list, active([1, 0, 0]).to_string()).unwrap();
    }
    for v in [[1, 0, 0], [1, 1, 0]] {
        let f = e.input("p.mcpack", &mcpack(RP, "Pack", v, "resources"));
        import(&e, &f, None).unwrap();
    }
    assert_eq!(
        lists.each_ref().map(|l| json_of(l)),
        [active([1, 1, 0]), active([1, 1, 0])]
    );
    remove_sync(&e.dirs, "resource_packs/Pack_22222222").unwrap();
    assert_eq!(lists.each_ref().map(|l| json_of(l)), [json!([]), json!([])]);
}

#[test]
fn betas_go_before_their_final_version() {
    let e = env();
    // Whether importing that version replaces the installed one.
    let replaces = |version: Value| {
        let m = json!({
            "format_version": 3,
            "header": {"name": "Pack", "uuid": RP, "version": version},
            "modules": [{"type": "resources", "uuid": LIB, "version": "1.0.0"}],
        });
        let zip = zip_bytes(&[("manifest.json", m.to_string().as_bytes())]);
        let r = import(&e, &e.input("p.mcpack", &zip), None).unwrap();
        !r.installed.is_empty()
    };
    assert!(replaces(json!("1.4.2-beta.2")));
    assert!(replaces(json!("1.4.2-beta.10")));
    assert!(!replaces(json!("1.4.2-beta.2")));
    assert!(replaces(json!("1.4.2")));
    assert!(!replaces(json!("1.4.2-beta.11")));
    // The list form is the same version.
    assert!(!replaces(json!([1, 4, 2])));
    assert!(replaces(json!([1, 4, 3])));
}

#[test]
fn files_next_to_the_world_folder_do_not_hide_the_world() {
    let e = env();
    let mut files = world_files("MyMap/", "My map");
    files.push((
        "MyMap/behavior_packs/bp/manifest.json".into(),
        manifest(BP, "Embedded", [1, 0, 0], "data", &[]),
    ));
    files.push(("README.txt".into(), b"Thanks for playing".to_vec()));
    let r = import(&e, &e.input("MyMap.zip", &zip_of(&files)), None).unwrap();
    assert_eq!(kinds(&r), [(ContentType::World, "My map".into())]);
    let world = e
        .worlds
        .join("minecraftWorlds")
        .join(&r.installed[0].folder);
    assert!(world.join("db/CURRENT").is_file());
    // The packs of the world stay in it: they are not for the whole game.
    assert!(world.join("behavior_packs/bp/manifest.json").is_file());
    assert!(!e.packs.join("behavior_packs").exists());
    assert!(!world.join("README.txt").exists());

    // A pack next to the folder is installed as well.
    let textures = mcpack(RP, "Textures", [1, 0, 0], "resources");
    files.push(("Textures.mcpack".into(), textures));
    let r = import(&e, &e.input("MyMap.zip", &zip_of(&files)), None).unwrap();
    assert_eq!(
        kinds(&r),
        [
            (ContentType::ResourcePack, "Textures".into()),
            (ContentType::World, "My map".into())
        ]
    );
    assert!(!e.packs.join("behavior_packs").exists());
}

#[test]
fn a_folder_next_to_the_world_folder_does_not_hide_the_world() {
    let e = env();
    let mut files = world_files("MyMap/", "My map");
    files.push(("Screenshots/1.png".into(), b"png".to_vec()));
    let r = import(&e, &e.input("Plain.zip", &zip_of(&files)), None).unwrap();
    assert_eq!(kinds(&r), [(ContentType::World, "My map".into())]);

    // The pack in the other folder is for the whole game; the one of the world stays in it.
    for (path, uuid, name, module) in [
        ("MyMap/behavior_packs/bp", BP, "Embedded", "data"),
        ("Textures", RP, "Textures", "resources"),
    ] {
        files.push((
            format!("{path}/manifest.json"),
            manifest(uuid, name, [1, 0, 0], module, &[]),
        ));
    }
    let r = import(&e, &e.input("MyMap.zip", &zip_of(&files)), None).unwrap();
    assert_eq!(
        kinds(&r),
        [
            (ContentType::ResourcePack, "Textures".into()),
            (ContentType::World, "My map".into())
        ]
    );
    let world = e.worlds.join(&r.installed[1].file);
    assert!(world.join("behavior_packs/bp/manifest.json").is_file());
    assert!(!e.packs.join("behavior_packs").exists());
}

/// A map zipped again with its folder, or several versions of it: each folder with a world installs
/// as one, and its packs stay in it.
#[test]
fn worlds_at_any_depth_are_installed_with_their_packs() {
    for (file, folders) in [
        ("Again.zip", &["Map/Map/"][..]),
        ("Again.mcworld", &["Map/Map/"]),
        ("Two.zip", &["Easy/", "Hard/"]),
    ] {
        let e = env();
        let mut files = Vec::new();
        for folder in folders {
            files.extend(world_files(folder, folder));
            files.push((
                format!("{folder}behavior_packs/bp/manifest.json"),
                manifest(BP, "Embedded", [1, 0, 0], "data", &[]),
            ));
        }
        let r = import(&e, &e.input(file, &zip_of(&files)), None).unwrap();
        let expected: Vec<_> = folders
            .iter()
            .map(|f| (ContentType::World, f.to_string()))
            .collect();
        assert_eq!(kinds(&r), expected, "{file}");
        for world in &r.installed {
            let world = e.worlds.join(&world.file);
            assert!(world.join("behavior_packs/bp/manifest.json").is_file());
        }
        assert!(!e.packs.join("behavior_packs").exists(), "{file}");
    }
}

/// A world that cannot be installed does not hide the ones of the same file that were: with only an
/// error, trying again would install those twice.
#[test]
fn a_world_that_fails_is_told_with_the_ones_that_were_installed() {
    let e = env();
    let mut files = world_files("A/", "Without manifest");
    files.extend(world_files("B/", "Template"));
    files.push((
        "B/manifest.json".into(),
        manifest(BP, "Template", [1, 0, 0], "world_template", &[]),
    ));
    let r = import(&e, &e.input("two.mctemplate", &zip_of(&files)), None).unwrap();
    assert_eq!(kinds(&r), [(ContentType::WorldTemplate, "Template".into())]);
    let failed: Vec<_> = r.skipped.iter().map(|s| (&s.name[..], s.already)).collect();
    assert_eq!(failed, [("Without manifest", false)]);
}

/// A removal that fails, because the pack cannot be moved or because the list of a world cannot be
/// written, leaves the pack installed and on in its worlds.
#[cfg(unix)]
#[test]
fn a_failed_removal_leaves_the_pack_on_in_its_worlds() {
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    // One world before and another after the one that cannot be written.
    let worlds = ["a", "b", "c"].map(|w| add_world(&e, w, w));
    let f = e.input("p.mcpack", &mcpack(RP, "Pack", [1, 0, 0], "resources"));
    for w in ["a", "b", "c"] {
        import(&e, &f, Some(w)).unwrap();
    }
    let before = list_sync(&e.dirs).unwrap();
    for locked in [vec![e.packs.join("resource_packs")], worlds.to_vec()].concat() {
        let mode = |m| std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(m));
        mode(0o555).unwrap();
        if std::fs::write(locked.join("x"), "").is_ok() {
            return; // root: permissions do not stop it.
        }
        let removed = remove_sync(&e.dirs, "resource_packs/Pack_22222222");
        // So that the temporary folder can be deleted.
        mode(0o755).unwrap();
        assert!(removed.is_err(), "{}", locked.display());
        assert_eq!(list_sync(&e.dirs).unwrap(), before, "{}", locked.display());
    }
}

/// The game that another Shard opened (the window, while the CLI or the MCP server changes content)
/// counts too, although the arguments of `play` do not say which instance it is.
#[cfg(unix)]
#[tokio::test]
async fn a_bedrock_on_linux_opened_by_another_shard_blocks_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let h = host(Os::Linux, tmp.path());
    let core = core(&tmp.path().join("datos")).await;
    let open = instance(&core, EngineId::BedrockOnLinux, "latest").await;
    let other = instance(&core, EngineId::BedrockOnLinux, "1.26.70.3").await;
    std::fs::create_dir_all(tmp.path().join(
        "home/.local/share/bedrock-on-linux/compatdata/pfx/drive_c/users/steamuser/AppData/Roaming/Minecraft Bedrock",
    ))
    .unwrap();
    let pack = save(
        tmp.path(),
        "p.mcpack",
        &mcpack(BP, "Pack", [1, 0, 0], "data"),
    );
    let mut play = crate::sessions::tests::Hijo(
        std::process::Command::new("sh")
            .args(["-c", "read x", "play"])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let record = crate::sessions::LaunchRecord {
        started_at: crate::fsutil::now_secs(),
        pid: Some(play.0.id()),
        running: true,
        ended_at: None,
        stop_requested: false,
        game: None,
        ending: None,
    };
    core.write_launch_record(&open.id, &record).await.unwrap();

    // Opening Shard or running the CLI does not take the game for a closed one.
    assert_eq!(core.reconcile_sessions().await.unwrap(), 0);
    for i in [&open, &other] {
        let r = core.bedrock_import_content_with(&h, i, &pack, None).await;
        assert_eq!(r.map_err(|e| e.kind()), Err("instance_running"));
    }

    play.0.kill().unwrap();
    play.0.wait().unwrap();
    core.bedrock_import_content_with(&h, &other, &pack, None)
        .await
        .unwrap();
}
