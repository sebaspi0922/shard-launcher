//! Properties of the dependencies that the log reads: what is not a mod (Minecraft, the
//! loader, Java) is never requested as a "missing mod". The blame is on the mod that
//! asks for it.

use proptest::prelude::*;

use super::super::{Diagnosis, DoctorInput, FixAction, ModFile, analyze};
use crate::doctor::Category;
use crate::proptest_util::config;

/// Ids that the platform sets, written by hand (`PLATFORM_IDS` is not imported so that
/// removing one from there makes the test fail).
const PLATAFORMA: [&str; 7] = [
    "minecraft",
    "fabricloader",
    "fabric-loader",
    "quilt_loader",
    "forge",
    "neoforge",
    "javafml",
];

/// How each loader reports that a mod is missing something or has the wrong version.
#[derive(Debug, Clone, Copy)]
enum Formato {
    FabricFalta,
    FabricVersion,
    ForgeFalta,
    ForgeVersion,
    ForgeBloqueFalta,
    ForgeBloqueVersion,
}

fn formato() -> impl Strategy<Value = Formato> {
    prop::sample::select(vec![
        Formato::FabricFalta,
        Formato::FabricVersion,
        Formato::ForgeFalta,
        Formato::ForgeVersion,
        Formato::ForgeBloqueFalta,
        Formato::ForgeBloqueVersion,
    ])
}

fn rango() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec!["1.20.1", "0.15.11", "21", "47.1.79"])
}

/// The line with which the loader says that `por` requires `dep` and it is not met.
fn linea(f: Formato, por: &str, dep: &str, rango: &str) -> String {
    match f {
        Formato::FabricFalta => format!(
            "\t - Mod '{por}' ({por}) 1.0 requires version {rango} of '{dep}' ({dep}), which is missing!\n"
        ),
        Formato::FabricVersion => format!(
            "\t - Mod '{por}' ({por}) 1.0 requires version {rango} of '{dep}' ({dep}), but only the wrong version is present: 9.9!\n"
        ),
        Formato::ForgeFalta => format!(
            "\tFailure message: Mod {por} requires {dep} {rango} or above\n\t\tCurrently, {dep} is not installed\n"
        ),
        Formato::ForgeVersion => format!(
            "\tFailure message: Mod {por} requires {dep} {rango} or above\n\t\tCurrently, {dep} is 9.9\n"
        ),
        Formato::ForgeBloqueFalta => format!(
            "\tMod ID: '{dep}', Requested by: '{por}', Expected range: '[{rango},)', Actual version: '[MISSING]'\n"
        ),
        Formato::ForgeBloqueVersion => format!(
            "\tMod ID: '{dep}', Requested by: '{por}', Expected range: '[{rango},)', Actual version: '9.9'\n"
        ),
    }
}

fn archivo(id: &str) -> String {
    format!("{id}-1.0.jar")
}

fn entrada(texto: String, ids: &[&str]) -> DoctorInput {
    DoctorInput {
        log_tail: Some(texto),
        mods: ids
            .iter()
            .map(|id| ModFile {
                file_name: archivo(id),
                enabled: true,
            })
            .collect(),
        ..Default::default()
    }
}

fn dependencia(d: &Diagnosis) -> Option<&str> {
    d.params.get("dependency").map(String::as_str)
}

proptest! {
    #![proptest_config(config(256))]

    /// A mod for another game or loader version: the fix belongs to the mod that asks for it
    /// (its file is disabled) and nothing asks to install `minecraft`, `forge`, etc. Also,
    /// what that same mod is missing from other mods is not reported, but what a foreign mod
    /// is missing is.
    #[test]
    fn la_plataforma_nunca_es_un_mod_que_falta(
        f in formato(),
        dep in prop::sample::select(&PLATAFORMA[..]),
        r in rango(),
        por in "req[a-z]{3,8}",
        ajeno in "aj[a-z]{3,8}",
        falta in "fa[a-z]{3,8}",
    ) {
        let mut texto = linea(f, &por, dep, r);
        // What that same mod is missing, and what another one is missing.
        texto.push_str(&linea(Formato::FabricFalta, &por, &falta, "1.0"));
        texto.push_str(&linea(Formato::FabricFalta, &ajeno, "libreria", "1.0"));
        let ds = analyze(&entrada(texto, &[&por, &ajeno]));

        for d in ds.iter().filter(|d| d.kind == "missing_dependency") {
            prop_assert!(
                dependencia(d).is_none_or(|x| !PLATAFORMA.contains(&x)),
                "{dep} salió como mod que falta: {d:?}"
            );
            prop_assert_ne!(dependencia(d), Some(falta.as_str()), "lo que falta a un mod de otra versión da igual");
        }
        let mismatch = ds
            .iter()
            .find(|d| d.kind.ends_with("dependency_version_mismatch"))
            .expect("hay un mod para otra versión");
        let suyo = archivo(&por);
        prop_assert_eq!(mismatch.culprit.as_deref(), Some(suyo.as_str()));
        prop_assert_eq!(
            mismatch.fix.clone(),
            Some(FixAction::DisableMod { file_name: suyo })
        );
        let mod_ajeno = ds.iter().any(|d| {
            d.kind == "missing_dependency" && dependencia(d) == Some("libreria")
        });
        prop_assert!(mod_ajeno, "se perdió la dependencia que falta de otro mod: {ds:?}");
    }

    /// Java requested by a mod is a Java problem (with its fix), not a mods one.
    #[test]
    fn java_pedida_por_un_mod_es_un_problema_de_java(
        f in formato(),
        n in 8u32..40,
        por in "req[a-z]{3,8}",
    ) {
        let texto = linea(f, &por, "java", &n.to_string());
        let ds = analyze(&entrada(texto, &[&por]));
        let java = ds
            .iter()
            .find(|d| d.kind == "java_version_mismatch")
            .expect("es un problema de Java");
        prop_assert_eq!(java.fix.clone(), Some(FixAction::InstallJava { major: n }));
        for d in &ds {
            prop_assert_ne!(dependencia(d), Some("java"), "{:?}", d);
        }
    }
}

/// Instance arguments that have nothing to do with the one that fails.
fn otros_argumentos() -> impl Strategy<Value = Vec<String>> {
    prop::collection::vec(
        prop::sample::select(vec!["-Xss1M", "-Dfoo=bar", "-XX:+UseG1GC", "-Xms512M"]),
        0..4,
    )
    .prop_map(|v| v.into_iter().map(str::to_owned).collect())
}

proptest! {
    #![proptest_config(config(256))]

    /// "Initial heap size set to a larger value than the maximum heap size": the culprit is
    /// the last `-Xmx` among the arguments (in any capitalization) and removing it is
    /// proposed.
    #[test]
    fn xmx_menor_que_xms_culpa_al_ultimo_xmx(
        mut args in otros_argumentos(),
        xmx in prop::collection::vec((prop::sample::select(vec!["-Xmx", "-xmx", "-XMX"]), 1u32..512), 0..3),
        sitio in 0usize..5,
    ) {
        let xmx: Vec<String> = xmx.into_iter().map(|(p, n)| format!("{p}{n}M")).collect();
        for (i, a) in xmx.iter().enumerate() {
            args.insert((sitio + i).min(args.len()), a.clone());
        }
        let ultimo = args.iter().rev().find(|a| a.to_lowercase().starts_with("-xmx")).cloned();
        let mut input = DoctorInput {
            log_tail: Some(
                "Error occurred during initialization of VM\nInitial heap size set to a larger value than the maximum heap size\n".into(),
            ),
            ..Default::default()
        };
        input.jvm_args = args;
        let ds = analyze(&input);
        let d = ds.iter().find(|d| d.kind == "bad_jvm_flag").expect("se detecta");
        prop_assert_eq!(d.culprit.clone(), ultimo.clone());
        prop_assert_eq!(d.fix.clone(), ultimo.map(|arg| FixAction::RemoveJvmArg { arg }));
    }

    /// An option that the JVM does not know: if it is not in the instance's arguments the
    /// launcher set it (a Java problem, not the user's); if it is, that one is removed; if
    /// there are other arguments but not it, it is not guessed.
    #[test]
    fn opcion_desconocida_se_atribuye_a_quien_la_puso(
        flag in "zz[a-z]{4,10}",
        mut args in otros_argumentos(),
        puesta_por_el_usuario in any::<bool>(),
        sitio in 0usize..5,
        required in prop::option::of(8u32..30),
    ) {
        let arg = format!("-XX:+{flag}");
        if puesta_por_el_usuario {
            args.insert(sitio.min(args.len()), arg.clone());
        }
        let hay_args = !args.is_empty();
        let input = DoctorInput {
            log_tail: Some(format!(
                "Unrecognized VM option '+{flag}'\nError: Could not create the Java Virtual Machine.\n"
            )),
            jvm_args: args,
            required_java: required,
            ..Default::default()
        };
        let ds = analyze(&input);
        let kinds: Vec<&str> = ds.iter().map(|d| d.kind.as_str()).collect();
        match (puesta_por_el_usuario, hay_args) {
            (true, _) => {
                let d = ds.iter().find(|d| d.kind == "bad_jvm_flag").expect("culpa al argumento");
                prop_assert_eq!(d.fix.clone(), Some(FixAction::RemoveJvmArg { arg }));
            }
            (false, true) => prop_assert!(kinds.contains(&"bad_jvm_flag_unknown"), "{:?}", kinds),
            (false, false) => {
                prop_assert!(kinds.contains(&"java_version_mismatch"), "{:?}", kinds);
                prop_assert!(!kinds.iter().any(|k| k.starts_with("bad_jvm_flag")), "{:?}", kinds);
            }
        }
    }

    /// "Mod A is incompatible with version X of mod B": A declares the `breaks`, so the fix
    /// is to update A (not B), with A's file.
    #[test]
    fn breaks_de_fabric_culpa_a_quien_lo_declara(
        a in "ba[a-z]{3,8}",
        b in "bb[a-z]{3,8}",
        va in "[0-9]\\.[0-9]{1,2}\\.[0-9]",
    ) {
        let texto = format!(
            "[main/ERROR]: Incompatible mods found!\n\t - Mod '{a}' ({a}) {va} is incompatible with version 1.12.0 or earlier of mod '{b}' ({b}), yet a conflicting version is present: 1.11.7!\n"
        );
        let ds = analyze(&entrada(texto, &[&a, &b]));
        let d = ds.iter().find(|d| d.kind == "dependency_version_mismatch").expect("se lee el breaks");
        prop_assert_eq!(d.culprit.as_deref(), Some(a.as_str()));
        prop_assert_eq!(d.params.get("required_by").map(String::as_str), Some(b.as_str()));
        prop_assert_eq!(
            d.fix.clone(),
            Some(FixAction::UpdateMod { mod_id: a.clone(), file_name: Some(archivo(&a)) })
        );
    }

    /// "Duplicate mandatory mod ids" (Quilt): the id is named and disabling one of the
    /// copies is proposed, whether there were two, three or four. A copy that is already
    /// disabled (and that the log also names, and that by name would be the first) is not a
    /// candidate: it is neither proposed for disabling nor counted among the copies.
    #[test]
    fn quilt_ids_duplicados(
        id in "du[a-z]{3,8}",
        versiones in prop::collection::btree_set("[0-9]\\.[0-9]\\.[0-9]", 2..5),
    ) {
        let archivos: Vec<String> = versiones.iter().map(|v| format!("{id}-fabric-mc1.20.1-{v}.jar")).collect();
        let apagado = format!("{id}-aaa-copia-fabric-mc1.20.1-0.0.1.jar");
        let mut texto = format!("-- Error 1 --\n\nDuplicate mandatory mod ids [{id}]\n");
        for f in archivos.iter().chain(std::iter::once(&apagado)) {
            texto.push_str(&format!("- <mods>/{f}\n"));
        }
        let ids: Vec<&str> = vec![];
        let mut input = entrada(texto, &ids);
        input.mods = archivos.iter().map(|f| ModFile { file_name: f.clone(), enabled: true }).collect();
        input.mods.push(ModFile { file_name: apagado.clone(), enabled: false });
        let ds = analyze(&input);
        let d = ds.iter().find(|d| d.kind == "duplicate_mods").expect("se detecta");
        prop_assert_eq!(d.category, Category::ModConflict);
        prop_assert_eq!(d.culprit.as_deref(), Some(id.as_str()));
        let Some(FixAction::DisableMod { file_name }) = &d.fix else {
            return Err(TestCaseError::fail(format!("sin arreglo: {d:?}")));
        };
        prop_assert!(archivos.contains(file_name), "se propone {file_name}");
        let listados = d.params.get("files").cloned().unwrap_or_default();
        prop_assert!(!listados.contains(apagado.as_str()), "se lista la desactivada: {}", listados);
        for f in &archivos {
            prop_assert!(listados.contains(f.as_str()), "falta {} en {}", f, listados);
        }
    }
}
