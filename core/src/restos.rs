//! Leftovers of an abrupt shutdown, cleaned up when the core opens: the `.part` files
//! of downloads and copies that nobody finished, and the `game/` that a restore cut
//! between its two renames left set aside in `game.old-N`.

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use crate::launcher::Core;
use crate::paths::Paths;

/// A `.part` not written to during this time belongs to a dead process. With less, it
/// is left alone: it may be the download of another window or of the CLI.
const PART_EDAD_MIN: Duration = Duration::from_secs(3600);

/// `game/` folders that content is downloaded into (`.part` next to each file). Datapacks
/// go into `saves/<world>/datapacks`.
const CONTENIDO: [&str; 3] = ["mods", "resourcepacks", "shaderpacks"];

impl Core {
    /// Sweeps the old `.part` files and puts back in place the `game/` set aside by a cut
    /// restore. It is best effort: a failure does not prevent opening.
    pub(crate) async fn barrer_restos(&self) {
        let paths = self.paths().clone();
        let _ = tokio::task::spawn_blocking(move || barrer(&paths)).await;
    }
}

fn barrer(paths: &Paths) {
    // Core folders: the whole tree.
    for dir in [
        paths.versions_dir(),
        paths.libraries_dir(),
        paths.assets_dir(),
        paths.java_dir(),
        paths.installers_dir(),
    ] {
        barrer_part(&dir, true);
    }
    for sub in ["downloads", "server"] {
        barrer_part(&paths.root().join("horizon").join(sub), false);
    }

    for e in read_dir_dirs(&paths.backups_dir()) {
        barrer_part(&e, false);
    }
    for instancia in read_dir_dirs(&paths.instances_dir()) {
        if instancia
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with('.'))
        {
            continue;
        }
        let game = instancia.join("game");
        devolver_apartada(&instancia, "game");
        devolver_apartada(&game, "saves");
        for carpeta in CONTENIDO {
            barrer_part(&game.join(carpeta), false);
        }
        // Datapacks go into each world; the rest of the world is not touched.
        for mundo in read_dir_dirs(&game.join("saves")) {
            barrer_part(&mundo.join("datapacks"), false);
        }
    }
}

/// Subfolders (not links) of `dir`; empty if it cannot be read.
fn read_dir_dirs(dir: &Path) -> Vec<std::path::PathBuf> {
    let Ok(entradas) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entradas
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect()
}

/// Deletes from `dir` (and from its subfolders if `recursivo`) the core's `.part`
/// files not written to for `PART_EDAD_MIN`. It does not follow links.
fn barrer_part(dir: &Path, recursivo: bool) {
    let Ok(entradas) = fs::read_dir(dir) else {
        return;
    };
    for e in entradas.flatten() {
        let Ok(tipo) = e.file_type() else { continue };
        if tipo.is_dir() {
            if recursivo {
                barrer_part(&e.path(), true);
            }
        } else if tipo.is_file()
            && es_part_del_nucleo(&e.file_name().to_string_lossy())
            && e.metadata().and_then(|m| m.modified()).is_ok_and(es_viejo)
        {
            let _ = fs::remove_file(e.path());
        }
    }
}

fn es_viejo(modificado: SystemTime) -> bool {
    modificado.elapsed().is_ok_and(|edad| edad >= PART_EDAD_MIN)
}

/// The names that the core gives to what it downloads: `<file>.<8 hex>.part`
/// (downloads) and `backup-<n>.zip.part` (copies). Only those: a `.part` of another
/// program, in the mods folder for example, is not touched.
fn es_part_del_nucleo(nombre: &str) -> bool {
    let Some(base) = nombre.strip_suffix(".part") else {
        return false;
    };
    if let Some(n) = base
        .strip_prefix("backup-")
        .and_then(|r| r.strip_suffix(".zip"))
    {
        return !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
    }
    base.rsplit_once('.').is_some_and(|(antes, hex)| {
        !antes.is_empty()
            && hex.len() == 8
            && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// If `carpeta/nombre` is missing and there is any `carpeta/nombre.old-<epoch>[-<n>]`
/// (what `swap_in` sets aside before putting the new one in), it puts the most recent
/// back in place. If `carpeta/nombre` exists it touches nothing, not even the `.old-*`.
fn devolver_apartada(carpeta: &Path, nombre: &str) {
    if fs::symlink_metadata(carpeta.join(nombre)).is_ok() {
        return;
    }
    let Ok(entradas) = fs::read_dir(carpeta) else {
        return;
    };
    let prefijo = format!("{nombre}.old-");
    let mejor = entradas
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            let sufijo = n.strip_prefix(&prefijo)?.to_owned();
            let (epoca, copia) = match sufijo.split_once('-') {
                Some((ep, n)) => (ep.parse::<i64>().ok()?, n.parse::<u32>().ok()?),
                None => (sufijo.parse::<i64>().ok()?, 1),
            };
            Some(((epoca, copia), e.path()))
        })
        .max_by_key(|(clave, _)| *clave);
    let Some((_, apartada)) = mejor else { return };
    let destino = carpeta.join(nombre);
    match fs::rename(&apartada, &destino) {
        Ok(()) => tracing::info!(
            desde = %apartada.display(),
            "moved back the folder that an interrupted restore had set aside"
        ),
        Err(e) => tracing::warn!(
            error = %e,
            desde = %apartada.display(),
            "could not move back the folder set aside by an interrupted restore"
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use super::*;
    use crate::testutil;

    fn escribir(path: &Path, texto: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, texto).unwrap();
    }

    /// A file that nobody has touched for `horas`.
    fn viejo(path: &Path, horas: u64) {
        escribir(path, "resto");
        let hace = SystemTime::now() - Duration::from_secs(horas * 3600);
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(hace)
            .unwrap();
    }

    fn carpeta(path: &Path, texto: &str) {
        escribir(&path.join("marca.txt"), texto);
    }

    fn leer(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    #[tokio::test]
    async fn los_part_viejos_desaparecen_al_abrir() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        let restos = [
            r.join("libraries/org/x/x.jar.0badf00d.part"),
            r.join("assets/objects/ab/abcdef.12345678.part"),
            r.join("versions/1.21/1.21.json.deadbeef.part"),
            r.join("java/jdk-21/lib/modules.0a0b0c0d.part"),
            r.join("installers/forge.jar.00000001.part"),
            r.join("horizon/downloads/b-linux.tar.gz.00000002.part"),
            r.join("horizon/server/26.1.jar.00000003.part"),
            r.join("backups/mi/backup-1700000000.zip.part"),
            r.join("instances/mi/game/mods/m.jar.cafebabe.part"),
            r.join("instances/mi/game/resourcepacks/p.zip.cafebabe.part"),
            r.join("instances/mi/game/shaderpacks/s.zip.cafebabe.part"),
            r.join("instances/mi/game/saves/m/datapacks/d.zip.cafebabe.part"),
        ];
        for p in &restos {
            viejo(p, 2);
        }
        testutil::core(r).await;
        for p in &restos {
            assert!(!p.exists(), "sigue ahí: {}", p.display());
        }
    }

    #[tokio::test]
    async fn solo_se_barren_los_part_del_nucleo_y_los_viejos() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        let quedan = [
            // Recent: it may be a download from another window or from the CLI.
            r.join("libraries/x.jar.0badf00d.part"),
            r.join("backups/mi/backup-1700000000.zip.part"),
            // Names that the core does not give.
            r.join("instances/mi/game/mods/otro.part"),
            r.join("instances/mi/game/mods/m.jar.NOHEX123.part"),
            r.join("instances/mi/game/mods/m.jar.0badf00d"),
            r.join("instances/mi/game/mods/backup-1.zip.part.txt"),
            // Inside the game, outside the content folders (worlds).
            r.join("instances/mi/game/saves/m/x.jar.0badf00d.part"),
            r.join("instances/mi/game/mods/sub/m.jar.0badf00d.part"),
        ];
        for (i, p) in quedan.iter().enumerate() {
            // The first two, recent; the rest, old.
            if i < 2 {
                escribir(p, "resto");
            } else {
                viejo(p, 5);
            }
        }
        testutil::core(r).await;
        for p in &quedan {
            assert!(p.exists(), "se borró: {}", p.display());
        }
    }

    #[tokio::test]
    async fn game_old_vuelve_si_falta_game() {
        let tmp = tempfile::tempdir().unwrap();
        let inst = tmp.path().join("instances/mi");
        carpeta(&inst.join("game.old-1700000000"), "de antes");
        testutil::core(tmp.path()).await;
        assert_eq!(leer(&inst.join("game/marca.txt")), "de antes");
        assert!(!inst.join("game.old-1700000000").exists());
    }

    #[tokio::test]
    async fn si_game_existe_no_se_toca_nada() {
        let tmp = tempfile::tempdir().unwrap();
        let inst = tmp.path().join("instances/mi");
        carpeta(&inst.join("game"), "actual");
        carpeta(&inst.join("game.old-1700000000"), "previa");
        carpeta(&inst.join("game.new-1700000000"), "a medias");
        testutil::core(tmp.path()).await;
        assert_eq!(leer(&inst.join("game/marca.txt")), "actual");
        assert_eq!(leer(&inst.join("game.old-1700000000/marca.txt")), "previa");
        assert_eq!(
            leer(&inst.join("game.new-1700000000/marca.txt")),
            "a medias"
        );
    }

    #[tokio::test]
    async fn vuelve_la_mas_reciente_y_las_otras_se_quedan() {
        let tmp = tempfile::tempdir().unwrap();
        let inst = tmp.path().join("instances/mi");
        // 999 < 1000 as a number, not as text; and `-3` is later than `-2`.
        for (n, t) in [
            ("game.old-999", "a"),
            ("game.old-1000", "b"),
            ("game.old-1000-2", "c"),
            ("game.old-1000-10", "d"),
            ("game.old-1000-3", "e"),
        ] {
            carpeta(&inst.join(n), t);
        }
        // What is not a folder with an epoch does not count.
        escribir(&inst.join("game.old-2000"), "archivo");
        carpeta(&inst.join("game.old-ayer"), "x");
        testutil::core(tmp.path()).await;
        assert_eq!(leer(&inst.join("game/marca.txt")), "d");
        assert!(inst.join("game.old-999").exists());
        assert!(inst.join("game.old-1000-3").exists());
        assert!(!inst.join("game.old-1000-10").exists());
    }

    #[tokio::test]
    async fn saves_old_vuelve_si_falta_saves() {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("instances/mi/game");
        escribir(&game.join("options.txt"), "o");
        carpeta(&game.join("saves.old-1700000000"), "mundos de antes");
        testutil::core(tmp.path()).await;
        assert_eq!(leer(&game.join("saves/marca.txt")), "mundos de antes");
        assert_eq!(leer(&game.join("options.txt")), "o");
    }

    #[tokio::test]
    async fn sin_instancias_ni_carpetas_abrir_no_crea_nada() {
        let tmp = tempfile::tempdir().unwrap();
        testutil::core(tmp.path()).await;
        let nombres: Vec<String> = fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(nombres.is_empty(), "{nombres:?}");
    }

    #[test]
    fn nombres_del_nucleo() {
        for si in [
            "a.jar.0badf00d.part",
            "backup-17.zip.part",
            ".x.00000000.part",
        ] {
            assert!(es_part_del_nucleo(si), "{si}");
        }
        for no in [
            "a.part",
            "a.jar.0BADF00D.part",
            "a.jar.0badf00.part",
            "a.jar.0badf00d",
            "backup-.zip.part",
            "backup-x.zip.part",
            ".0badf00d.part",
        ] {
            assert!(!es_part_del_nucleo(no), "{no}");
        }
    }

    // -----------------------------------------------------------------
    // Cuts in a restore
    // -----------------------------------------------------------------

    use proptest::prelude::*;

    use crate::proptest_util::config;

    type Arbol = BTreeMap<String, String>;

    fn arbol() -> impl Strategy<Value = Arbol> {
        prop::collection::btree_map(
            prop::sample::select(vec![
                "options.txt",
                "mods/a.jar",
                "config/a/b.toml",
                "saves/m/level.dat",
                "saves/n/region/r.0.0.mca",
            ])
            .prop_map(str::to_owned),
            "[a-z]{1,8}",
            1..5,
        )
    }

    fn poner(dir: &Path, arbol: &Arbol) {
        fs::create_dir_all(dir).unwrap();
        for (ruta, texto) in arbol {
            escribir(&dir.join(ruta), texto);
        }
    }

    fn leer_arbol(dir: &Path) -> Arbol {
        fn rec(base: &Path, dir: &Path, out: &mut Arbol) {
            for e in fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    rec(base, &p, out);
                } else {
                    let rel = p
                        .strip_prefix(base)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/");
                    out.insert(rel, fs::read_to_string(&p).unwrap());
                }
            }
        }
        let mut out = Arbol::new();
        rec(dir, dir, &mut out);
        out
    }

    /// Leaves the disk as a restore that died after step `corte` would leave it (the same
    /// steps as `swap_in`, one by one):
    /// 0 nothing, 1 `game.new-E` written, 2 `game` set aside as `game.old-E`,
    /// 3 `game.new-E` put in place as `game`, 4 `game.old-E` deleted.
    fn cortar(inst: &Path, antes: &Arbol, nuevo: &Arbol, corte: u8, previo: Option<&Arbol>) {
        const E: i64 = 1_700_000_000;
        // A `game.old-N` from an earlier cut, older than the current one.
        if let Some(p) = previo {
            poner(&inst.join(format!("game.old-{}", E - 1000)), p);
        }
        poner(&inst.join("game"), antes);
        if corte >= 1 {
            poner(&inst.join(format!("game.new-{E}")), nuevo);
        }
        if corte >= 2 {
            fs::rename(inst.join("game"), inst.join(format!("game.old-{E}"))).unwrap();
        }
        if corte >= 3 {
            fs::rename(inst.join(format!("game.new-{E}")), inst.join("game")).unwrap();
        }
        if corte >= 4 {
            fs::remove_dir_all(inst.join(format!("game.old-{E}"))).unwrap();
        }
    }

    proptest! {
        #![proptest_config(config(24))]

        /// Wherever the restore dies, after opening `game/` exists and has what was there
        /// before (if the new one never got in) or what is in the copy; never empty or absent.
        #[test]
        fn tras_un_corte_game_nunca_falta_ni_esta_vacio(
            antes in arbol(),
            nuevo in arbol(),
            previo in prop::option::of(arbol()),
            corte in 0u8..=4,
        ) {
            let tmp = tempfile::tempdir().unwrap();
            let inst = tmp.path().join("instances/mi");
            cortar(&inst, &antes, &nuevo, corte, previo.as_ref());
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(testutil::core(tmp.path()));

            let game = inst.join("game");
            prop_assert!(game.is_dir(), "falta game/ tras un corte en el paso {}", corte);
            let esperado = if corte >= 3 { &nuevo } else { &antes };
            prop_assert_eq!(&leer_arbol(&game), esperado);
            // Opening again changes nothing.
            rt.block_on(testutil::core(tmp.path()));
            prop_assert_eq!(&leer_arbol(&game), esperado);
        }
    }
}
