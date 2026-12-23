//! Properties of the rules that blame a mod: neither a prefix shared between files nor
//! a platform library makes the wrong mod guilty.

use proptest::prelude::*;

use super::*;
use crate::doctor::metadata::{MetaFormat, ModMeta};
use crate::instance::LoaderKind;
use crate::proptest_util::config;

fn mod_file(name: &str, enabled: bool) -> ModFile {
    ModFile {
        file_name: name.to_owned(),
        enabled,
    }
}

fn meta(file: &str, id: &str) -> JarMeta {
    JarMeta::Mods {
        mods: vec![ModMeta {
            file: file.to_owned(),
            enabled: true,
            format: MetaFormat::Fabric,
            id: id.to_owned(),
            version: "1.0".into(),
            name: None,
            provides: Vec::new(),
            depends: Vec::new(),
            breaks: Vec::new(),
            conflicts: Vec::new(),
        }],
        packages: Vec::new(),
        forge_era: Default::default(),
    }
}

fn loader_input(files: Vec<ModFile>, jars: Option<Vec<JarMeta>>, crash: String) -> DoctorInput {
    DoctorInput {
        crash_text: Some(crash),
        mods: files,
        jars,
        loader: LoaderKind::Fabric,
        ..Default::default()
    }
}

// --- B036: "Suspected Mods" and files with the same prefix --------------------------

/// Ids that overlap as a prefix (`sodium`, `sodium-extra`, `sodium2`, `sodium_ext`…) and
/// which of them is the suspect. Each file may be disabled.
fn ids_con_prefijo() -> impl Strategy<Value = (Vec<(String, bool)>, usize)> {
    const SUFIJOS: [&str; 7] = ["", "-extra", "2", "_ext", "x", "-lib", "-compat"];
    ("[a-z]{4,8}", prop::sample::subsequence(&SUFIJOS[..], 2..=5)).prop_flat_map(|(base, sufs)| {
        let n = sufs.len();
        let ids: Vec<String> = sufs.iter().map(|s| format!("{base}{s}")).collect();
        (
            Just(ids).prop_shuffle(),
            prop::collection::vec(prop::bool::weighted(0.8), n),
            0..n,
        )
            .prop_map(|(ids, enabled, k)| (ids.into_iter().zip(enabled).collect(), k))
    })
}

fn crash_sospechoso(id: &str) -> String {
    format!(
        "---- Minecraft Crash Report ----\nDescription: Rendering screen\n\njava.lang.NullPointerException: boom\n\n-- Head --\nSuspected Mods: Nombre ({id})\n"
    )
}

fn archivo(id: &str) -> String {
    format!("{id}-fabric-1.2.3+mc1.20.1.jar")
}

proptest! {
    #![proptest_config(config(256))]

    /// With the jars' metadata, the culprit is the file whose id is the suspect, wherever it
    /// is in the list and whatever prefix it shares. If that file is disabled, nobody is
    /// blamed: neither it nor another by the prefix.
    #[test]
    fn suspected_mods_con_metadatos_culpa_al_del_id(
        (ids, k) in ids_con_prefijo(),
        // The jar's id may come in capitals; the crash report's is in lowercase.
        mayusculas in any::<bool>(),
    ) {
        let (id, activo) = ids[k].clone();
        let files: Vec<ModFile> = ids.iter().map(|(i, e)| mod_file(&archivo(i), *e)).collect();
        let jars = ids
            .iter()
            .map(|(i, _)| meta(&archivo(i), &if mayusculas { i.to_uppercase() } else { i.clone() }))
            .collect();
        let input = loader_input(files, Some(jars), crash_sospechoso(&id));
        let esperado = archivo(&id);
        if activo {
            let d = mod_code_crash(&input).expect("el id sospechoso está instalado");
            prop_assert_eq!(d.params["mod_file"].as_str(), esperado.as_str());
        } else {
            let culpable = mod_code_crash(&input).map(|d| d.params["mod_file"].clone());
            prop_assert_eq!(culpable, None, "se culpa a un archivo desactivado o a otro");
        }
    }

    /// Without metadata, blame is assigned only if exactly one active file starts with the
    /// id; with two candidates it is not guessed, and a file of another id never comes out.
    /// Among the files there are foreign ones: one with the id in the middle of the name
    /// (`extra-<id>-addon`) or unrelated, which do not start with the id and are never
    /// culprits.
    #[test]
    fn suspected_mods_sin_metadatos_solo_con_un_candidato(
        (ids, k) in ids_con_prefijo(),
        ajenos in prop::collection::vec((any::<prop::sample::Index>(), any::<bool>()), 0..4),
    ) {
        let id = ids[k].0.clone();
        let normalizado = |s: &str| -> String {
            s.chars().filter(|c| c.is_ascii_alphanumeric()).collect()
        };
        let n = normalizado(&id);
        let mut files: Vec<ModFile> = ids.iter().map(|(i, e)| mod_file(&archivo(i), *e)).collect();
        for (n_ajeno, (cual, con_id)) in ajenos.iter().enumerate() {
            let nombre = if *con_id {
                format!("extra-{}-addon-fabric-1.0.jar", ids[cual.index(ids.len())].0)
            } else {
                format!("otromod{n_ajeno}-fabric-1.0.jar")
            };
            files.push(mod_file(&nombre, true));
        }
        let candidatos: Vec<String> = files
            .iter()
            .filter(|f| f.enabled && normalizado(&f.file_name).starts_with(&n))
            .map(|f| f.file_name.clone())
            .collect();
        let input = loader_input(files, None, crash_sospechoso(&id));
        match (mod_code_crash(&input), candidatos.as_slice()) {
            (Some(d), [uno]) => prop_assert_eq!(&d.params["mod_file"], uno),
            (None, []) => {}
            (None, [_, _, ..]) => {}
            (otro, c) => prop_assert!(false, "culpable {:?} con candidatos {:?}", otro.map(|d| d.params["mod_file"].clone()), c),
        }
    }
}

// --- B052: platform libraries have no owner ------------------------------

/// The packages that do not belong to a mod (the platform and the libraries it ships),
/// written here by hand so that removing one from `PLATFORM_PREFIXES` makes the test
/// fail.
const PAQUETES: [&str; 23] = [
    "java.",
    "javax.",
    "jdk.",
    "sun.",
    "com.sun.",
    "net.minecraft.",
    "com.mojang.",
    "net.fabricmc.",
    "org.quiltmc.",
    "net.minecraftforge.",
    "net.neoforged.",
    "cpw.mods.",
    "org.spongepowered.",
    "com.google.",
    "org.lwjgl.",
    "it.unimi.",
    "io.netty.",
    "org.apache.",
    "kotlin.",
    "org.objectweb.",
    "com.llamalad7.",
    "org.slf4j.",
    "org.joml.",
];

/// A class name after the prefix: alphanumeric segments, with capitals.
fn sufijo_de_clase() -> impl Strategy<Value = String> {
    "[A-Za-z][A-Za-z0-9_$]{0,7}(\\.[A-Za-z][A-Za-z0-9_$]{0,7}){0,3}"
}

/// A jar that ships that library: it is named like the package (`kotlin-1.0.jar`) and
/// declares the package, so that either of the two paths of `class_owner` finds it.
fn jar_de_la_biblioteca(prefijo: &str) -> (Vec<ModFile>, Vec<JarMeta>) {
    let paquete = prefijo.trim_end_matches('.');
    let mut files = Vec::new();
    let mut jars = Vec::new();
    for seg in paquete.split('.').filter(|s| s.len() >= 4) {
        let file = format!("{seg}-1.0.jar");
        files.push(mod_file(&file, true));
        let JarMeta::Mods { mods, .. } = meta(&file, seg) else {
            unreachable!()
        };
        jars.push(JarMeta::Mods {
            mods,
            packages: vec![paquete.to_owned()],
            forge_era: Default::default(),
        });
    }
    (files, jars)
}

/// Fixed cases (they do not depend on chance): a package that only starts like a
/// platform one has an owner, and `javax.` is from the platform even though `java.` is
/// another prefix.
#[test]
fn paquetes_parecidos_a_los_de_la_plataforma() {
    let nombre = "modejemplo";
    let propio = format!("{nombre}-1.5.0.jar");
    for con_jars in [false, true] {
        for raiz in ["kotlinx", "javaa", "javaxtra", "jdkx", "sunx", "orgx.lwjgl"] {
            let (mut files, mut jars) = (Vec::new(), Vec::new());
            // A platform library in front, as in a real trace.
            let (f, j) = jar_de_la_biblioteca("kotlin.");
            files.extend(f);
            jars.extend(j);
            files.push(mod_file(&propio, true));
            jars.push(meta(&propio, nombre));
            let clase = format!("{raiz}.{nombre}.Main");
            let input = DoctorInput {
                mods: files.clone(),
                jars: con_jars.then(|| jars.clone()),
                ..Default::default()
            };
            for c in [clase.clone(), clase.replace('.', "/")] {
                let dueno = class_owner(&input, &c).map(|m| m.file_name.as_str());
                assert_eq!(dueno, Some(propio.as_str()), "{c} (con_jars = {con_jars})");
            }
            let crash = format!(
                "---- Minecraft Crash Report ----\nDescription: Ticking\n\njava.lang.NullPointerException: boom\n\tat kotlin.collections.A.check(X.java:1)\n\tat {clase}.tick(Main.java:9)\n"
            );
            let d = mod_code_crash(&loader_input(files, con_jars.then_some(jars), crash))
                .expect("hay un mod en la traza");
            assert_eq!(d.params["mod_file"].as_str(), propio.as_str(), "{raiz}");
        }
        // `javax.` and `java.` are different prefixes and both are from the platform.
        let (f, j) = jar_de_la_biblioteca("javax.");
        let input = DoctorInput {
            mods: f,
            jars: con_jars.then_some(j),
            ..Default::default()
        };
        for c in [
            "javax.swing.JFrame",
            "java.lang.String",
            "javax/swing/JFrame",
            "java/lang/String",
        ] {
            assert!(
                class_owner(&input, c).is_none(),
                "{c} (con_jars = {con_jars})"
            );
        }
    }
}

proptest! {
    #![proptest_config(config(256))]

    /// No class of a platform package has an owner, with `.` or with `/`, whether or not
    /// the jars are read; and a class from a mod of its own does have one in both forms (so
    /// `/` is really normalized and it is not "never has an owner"), also that of a mod
    /// whose first package starts like a platform one (`kotlinx.`, `javaxtra.`) without
    /// being one.
    #[test]
    fn una_clase_de_la_plataforma_no_tiene_dueno(
        prefijo in prop::sample::select(&PAQUETES[..]),
        sufijo in sufijo_de_clase(),
        nombre in "[a-z]{5,9}",
        extra in "[a-z]{1,3}",
        con_jars in any::<bool>(),
    ) {
        let (mut files, mut jars) = jar_de_la_biblioteca(prefijo);
        let nombre = format!("mod{nombre}");
        let propio = format!("{nombre}-1.5.0.jar");
        files.push(mod_file(&propio, true));
        jars.push(meta(&propio, &nombre));
        let input = DoctorInput {
            mods: files,
            jars: con_jars.then_some(jars),
            ..Default::default()
        };
        let clase = format!("{prefijo}{sufijo}");
        prop_assert!(class_owner(&input, &clase).is_none(), "{clase}");
        prop_assert!(class_owner(&input, &clase.replace('.', "/")).is_none(), "{clase}");

        let suya = format!("com.example.{nombre}.Main");
        for c in [suya.clone(), suya.replace('.', "/")] {
            let dueno = class_owner(&input, &c).map(|m| m.file_name.as_str());
            prop_assert_eq!(dueno, Some(propio.as_str()), "{}", c);
        }

        // A package that only starts like a platform one is not from the platform.
        let parecido = format!("{}{extra}.{nombre}.Main", prefijo.trim_end_matches('.'));
        // `java` + `x` is already a platform package (`javax.`): that case does not count.
        prop_assume!(!PAQUETES.iter().any(|p| parecido.starts_with(p)));
        for c in [parecido.clone(), parecido.replace('.', "/")] {
            let dueno = class_owner(&input, &c).map(|m| m.file_name.as_str());
            prop_assert_eq!(dueno, Some(propio.as_str()), "{}", c);
        }

        // And a platform one that appears in the middle of the package name is not from the
        // platform: the class of a mod with a `sun`/`java`… segment still has an owner.
        // Without the library's jar, which is named like the segment and would cast doubt on
        // whose it is.
        let solo_el_mod = DoctorInput {
            mods: vec![mod_file(&propio, true)],
            jars: con_jars.then(|| vec![meta(&propio, &nombre)]),
            ..Default::default()
        };
        let en_medio = format!("com.example.{}.{nombre}.Main", prefijo.trim_end_matches('.'));
        for c in [en_medio.clone(), en_medio.replace('.', "/")] {
            let dueno = class_owner(&solo_el_mod, &c).map(|m| m.file_name.as_str());
            prop_assert_eq!(dueno, Some(propio.as_str()), "{}", c);
        }
    }

    /// With platform frames in front, the culprit is the mod in the trace, wherever the
    /// frames come from and whichever they are.
    #[test]
    fn marcos_de_la_plataforma_no_cambian_el_culpable(
        marcos in prop::collection::vec(
            (prop::sample::select(&PAQUETES[..]), sufijo_de_clase()),
            0..4,
        ),
        nombre in "[a-z]{5,9}",
        con_jars in any::<bool>(),
        // What the last frame is like: a mod's class, or that of a mod whose first package
        // only starts like a platform one (`javaa.`, `kotlinx.`), which is the only frame in
        // the trace with an owner and must not be skipped.
        (parecido_unico, extra) in (any::<bool>(), "[a-z]{1,3}"),
    ) {
        let nombre = format!("mod{nombre}");
        let propio = format!("{nombre}-1.5.0.jar");
        let mut files = vec![mod_file(&propio, true)];
        let mut jars = vec![meta(&propio, &nombre)];
        let mut crash = String::from(
            "---- Minecraft Crash Report ----\nDescription: Rendering screen\n\njava.lang.NullPointerException: boom\n",
        );
        for (prefijo, sufijo) in &marcos {
            let (f, j) = jar_de_la_biblioteca(prefijo);
            files.extend(f);
            jars.extend(j);
            crash.push_str(&format!("\tat {prefijo}{sufijo}.check(X.java:1)\n"));
        }
        if parecido_unico {
            let prefijo = marcos.last().map_or("java.", |(p, _)| *p);
            let parecido = format!("{}{extra}.{nombre}.Main", prefijo.trim_end_matches('.'));
            // `java` + `x` is already a platform package (`javax.`): that case does not count.
            prop_assume!(!PAQUETES.iter().any(|p| parecido.starts_with(p)));
            crash.push_str(&format!("\tat {parecido}.tick(Main.java:9)\n"));
        } else {
            crash.push_str(&format!("\tat com.example.{nombre}.Main.tick(Main.java:9)\n"));
        }
        let input = loader_input(files, con_jars.then_some(jars), crash);
        let d = mod_code_crash(&input).expect("hay un mod en la traza");
        prop_assert_eq!(d.params["mod_file"].as_str(), propio.as_str());
    }
}
