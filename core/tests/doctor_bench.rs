//! Doctor test bench: runs `doctor::analyze` on each case of a corpus and
//! compares with its `esperado.json`. There are two corpora:
//!
//! - `tests/doctor_corpus/`: generated cases plus a first set of GitHub issues.
//! - `tests/doctor_real/`: only real crashes from public GitHub issues whose culprit
//!   was confirmed by the author or by the fix. Half of it (`reservado`) is the
//!   final set, which is only measured, never used to tune rules.
//!
//! - `cargo test -p lcore --test doctor_bench -- --nocapture` prints the tables.
//! - The full reports are left in `target/tmp/doctor-bench/` and
//!   `target/tmp/doctor-bench-real/` (`informe.md`, `informe.json`).
//! - Fails if any percentage gets worse compared with the corpus' `linea-base.json`.
//! - `DOCTOR_BENCH_ACTUALIZAR=1` rewrites the baseline with the current numbers.
//! - Cases with `mods/` (skeleton jars from `generar.py`) also go through
//!   `metadata::check`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use lcore::doctor::metadata::read_jar;
use lcore::doctor::{Diagnosis, DoctorInput, FixAction, ModFile, Severity, analyze};
use lcore::instance::LoaderKind;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// From here on a wrong diagnosis counts as a false positive.
const HIGH_CONFIDENCE: u8 = 70;
/// `kind` of the control cases: the game starts and the doctor should not warn.
const HEALTHY: &str = "sano";

// --- corpus format ----------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Instancia {
    mc: String,
    loader: LoaderKind,
    loader_version: Option<String>,
    memory_mb: u32,
    total_memory_mb: Option<u64>,
    #[serde(default)]
    jvm_args: Vec<String>,
    required_java: Option<u32>,
    mods: Vec<Mod>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mod {
    file: String,
    id: Option<String>,
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Esperado {
    kind: String,
    #[serde(default)]
    tambien: Vec<String>,
    /// The cause has no rule in the doctor (proposed kind).
    #[serde(default)]
    kind_nuevo: bool,
    culpable: Option<String>,
    #[serde(default)]
    tambien_culpable: Vec<String>,
    /// `{"type": ...}` with the same name as `FixAction` or a proposed one.
    arreglo: Option<Value>,
    fuente: Fuente,
    #[serde(default)]
    reservado: bool,
    // Documentation only.
    #[allow(dead_code)]
    url: Option<String>,
    #[allow(dead_code)]
    origen: Option<String>,
    #[allow(dead_code)]
    nota: Option<String>,
    #[allow(dead_code)]
    cerro_solo: Option<bool>,
}

#[derive(Deserialize, Serialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[serde(rename_all = "lowercase")]
enum Fuente {
    Generado,
    Github,
    Sintetico,
}

struct Caso {
    name: String,
    input: DoctorInput,
    mods: Vec<Mod>,
    esperado: Esperado,
}

/// The first corpus (generated cases and a first set of issues).
const CORPUS: &str = "doctor_corpus";
/// Real crashes from public issues, split in halves (tuning and final).
const CORPUS_REAL: &str = "doctor_real";

fn corpus_dir_of(corpus: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(corpus)
}

fn corpus_dir() -> PathBuf {
    corpus_dir_of(CORPUS)
}

fn read_opt(dir: &Path, name: &str) -> Option<String> {
    fs::read_to_string(dir.join(name)).ok()
}

fn load(dir: &Path) -> Caso {
    let name = dir.file_name().unwrap().to_string_lossy().into_owned();
    let parse = |file: &str| -> Value {
        let text =
            fs::read_to_string(dir.join(file)).unwrap_or_else(|e| panic!("{name}/{file}: {e}"));
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name}/{file}: {e}"))
    };
    let inst: Instancia = serde_json::from_value(parse("instancia.json"))
        .unwrap_or_else(|e| panic!("{name}/instancia.json: {e}"));
    let esperado: Esperado = serde_json::from_value(parse("esperado.json"))
        .unwrap_or_else(|e| panic!("{name}/esperado.json: {e}"));
    // The skeleton jars in `mods/` (stored by `generar.py`), if there are any.
    let mods_dir = dir.join("mods");
    let jars = mods_dir.is_dir().then(|| {
        inst.mods
            .iter()
            .map(|m| read_jar(&mods_dir.join(&m.file), &m.file, m.enabled))
            .collect()
    });
    let input = DoctorInput {
        jars,
        mc: Some(inst.mc),
        loader_version: inst.loader_version,
        crash_text: read_opt(dir, "crash-report.txt"),
        hs_err_text: read_opt(dir, "hs_err.log"),
        log_tail: read_opt(dir, "latest.log"),
        mods: inst
            .mods
            .iter()
            .map(|m| ModFile {
                file_name: m.file.clone(),
                enabled: m.enabled,
            })
            .collect(),
        loader: inst.loader,
        memory_mb: inst.memory_mb,
        total_memory_mb: inst.total_memory_mb,
        jvm_args: inst.jvm_args,
        required_java: inst.required_java,
        ..Default::default()
    };
    assert!(
        input.crash_text.is_some() || input.log_tail.is_some() || input.hs_err_text.is_some(),
        "{name}: sin latest.log, crash-report.txt ni hs_err.log"
    );
    Caso {
        name,
        input,
        mods: inst.mods,
        esperado,
    }
}

fn load_all() -> Vec<Caso> {
    load_corpus(CORPUS)
}

fn load_corpus(corpus: &str) -> Vec<Caso> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(corpus_dir_of(corpus))
        .unwrap_or_else(|e| panic!("tests/{corpus}: {e}"))
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    dirs.iter().map(|d| load(d)).collect()
}

// --- evaluation -------------------------------------------------------------------

fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Names by which the diagnosis points to the culprit.
fn culprit_names(d: &Diagnosis) -> Vec<String> {
    let mut v: Vec<String> = d.culprit.iter().cloned().collect();
    v.extend(d.params.get("mod_file").cloned());
    if let Some(FixAction::DisableMod { file_name }) = &d.fix {
        v.push(file_name.clone());
    }
    v
}

/// Whether `name` (an id or a file name given by the diagnosis) points to one of `wanted`.
fn name_matches(caso: &Caso, name: &str, wanted: &[String]) -> bool {
    let n = norm(name);
    let id_of_file = caso
        .mods
        .iter()
        .find(|m| m.file == name || m.file.strip_suffix(".disabled") == Some(name))
        .and_then(|m| m.id.as_deref())
        .map(norm);
    wanted
        .iter()
        .any(|w| n == *w || id_of_file.as_deref() == Some(w.as_str()) || n.starts_with(w.as_str()))
}

fn expected_culprits(caso: &Caso) -> Vec<String> {
    caso.esperado
        .culpable
        .iter()
        .chain(&caso.esperado.tambien_culpable)
        .map(|s| norm(s))
        .collect()
}

fn culprit_matches(caso: &Caso, d: &Diagnosis) -> bool {
    let wanted = expected_culprits(caso);
    culprit_names(d)
        .iter()
        .any(|name| name_matches(caso, name, &wanted))
}

/// The diagnosis blames a mod installed in the instance that is not the culprit.
/// Naming a mod that is not installed (a missing dependency) or something that is
/// not a mod (a JVM argument, `options.txt`) does not count.
fn accuses_innocent(caso: &Caso, d: &Diagnosis) -> bool {
    let wanted = expected_culprits(caso);
    culprit_names(d).iter().any(|name| {
        let installed = caso.mods.iter().any(|m| {
            m.file == *name
                || m.file.strip_suffix(".disabled") == Some(name)
                || m.id.as_deref().is_some_and(|id| norm(id) == norm(name))
        });
        installed && !name_matches(caso, name, &wanted)
    })
}

fn fix_matches(expected: &Value, d: &Diagnosis) -> bool {
    let Some(fix) = &d.fix else { return false };
    let actual = serde_json::to_value(fix).unwrap();
    if actual["type"] != expected["type"] {
        return false;
    }
    // The parameters the case fixes must match (except `file_name`,
    // which the culprit hit already covers).
    expected
        .as_object()
        .unwrap()
        .iter()
        .all(|(k, v)| k == "type" || k == "file_name" || k == "mod" || actual.get(k) == Some(v))
}

#[derive(Serialize, Clone)]
struct Resultado {
    caso: String,
    fuente: Fuente,
    reservado: bool,
    esperado: String,
    obtenido: Option<String>,
    confianza: Option<u8>,
    causa_ok: bool,
    /// `None` if the case has no culprit.
    culpable_ok: Option<bool>,
    arreglo_ok: Option<bool>,
    falso_positivo: bool,
    desconocido: bool,
    /// The top diagnosis blames an installed mod that is not the culprit.
    acusa_inocente: bool,
    /// The case has a culprit and the top diagnosis names none (or there is none):
    /// the doctor says «I am not sure» instead of pointing to a mod.
    no_seguro: bool,
    /// Why it failed (empty if the cause was hit).
    grupo: String,
}

fn evaluate(caso: &Caso) -> Resultado {
    let all = analyze(&caso.input);
    // `info` entries are not a diagnosis of the problem.
    let diagnoses: Vec<&Diagnosis> = all
        .iter()
        .filter(|d| d.severity != Severity::Info)
        .collect();
    let top = diagnoses.first().copied();
    let e = &caso.esperado;
    let accepted = |k: &str| k == e.kind || e.tambien.iter().any(|t| t == k);
    let causa_ok = match top {
        None => e.kind == HEALTHY,
        Some(d) => accepted(&d.kind),
    };
    let desconocido = e.kind != HEALTHY && top.is_none_or(|d| d.kind == "unknown_crash");
    let falso_positivo =
        !causa_ok && !desconocido && top.is_some_and(|d| d.confidence >= HIGH_CONFIDENCE);
    let culpable_ok = e
        .culpable
        .as_ref()
        .map(|_| top.is_some_and(|d| culprit_matches(caso, d)));
    let acusa_inocente = top.is_some_and(|d| accuses_innocent(caso, d));
    let no_seguro = e.culpable.is_some()
        && top.is_none_or(|d| d.kind == "unknown_crash" || culprit_names(d).is_empty());
    let arreglo_ok = e
        .arreglo
        .as_ref()
        .filter(|v| !v.is_null())
        .map(|v| top.is_some_and(|d| fix_matches(v, d)));
    let grupo = if causa_ok {
        match (culpable_ok, arreglo_ok) {
            (Some(false), _) => "culpable equivocado".to_owned(),
            (_, Some(false)) => match &e.arreglo.as_ref().and_then(|v| v["type"].as_str()) {
                Some(t) if !KNOWN_FIXES.contains(t) => format!("falta el arreglo {t}"),
                _ => "arreglo equivocado".to_owned(),
            },
            _ => String::new(),
        }
    } else if e.kind_nuevo {
        format!("falta la regla ({})", e.kind)
    } else if desconocido {
        format!("falla la regla {}", e.kind)
    } else if e.kind == HEALTHY {
        format!("falso aviso {} en un caso sano", top.unwrap().kind)
    } else {
        let got = &top.unwrap().kind;
        let lower = diagnoses.iter().skip(1).any(|d| accepted(&d.kind));
        format!(
            "confunde {} con {}{}",
            e.kind,
            got,
            if lower {
                " (el correcto sale más abajo)"
            } else {
                ""
            }
        )
    };
    Resultado {
        caso: caso.name.clone(),
        fuente: e.fuente,
        reservado: e.reservado,
        esperado: e.kind.clone(),
        obtenido: top.map(|d| d.kind.clone()),
        confianza: top.map(|d| d.confidence),
        causa_ok,
        culpable_ok,
        arreglo_ok,
        falso_positivo,
        desconocido,
        acusa_inocente,
        no_seguro,
        grupo,
    }
}

/// `FixAction` variants (the other types in `esperado.json` are proposals).
const KNOWN_FIXES: [&str; 13] = [
    "disable_mod",
    "set_memory",
    "install_java",
    "remove_jvm_arg",
    "clear_jvm_args",
    "delete_instance_file",
    "reinstall_loader",
    "update_loader",
    "clear_world_locks",
    "install_dependency",
    "update_mod",
    "select_resource_pack",
    "set_shader_pack",
];

// --- metrics ----------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
struct Metricas {
    casos: usize,
    /// Percentages (0-100), with one decimal.
    causa_top1: f64,
    culpable: f64,
    arreglo: f64,
    falsos_positivos: f64,
    desconocido: f64,
    /// Cases where an innocent installed mod is blamed (over all cases).
    #[serde(default)]
    acusa_inocente: f64,
    /// Cases with a culprit where none is named (over the cases with a culprit).
    #[serde(default)]
    no_seguro: f64,
}

fn pct(n: usize, d: usize) -> f64 {
    if d == 0 {
        return 0.0;
    }
    (n as f64 * 1000.0 / d as f64).round() / 10.0
}

fn metricas<'a>(rs: impl Iterator<Item = &'a Resultado>) -> Metricas {
    let rs: Vec<_> = rs.collect();
    let count = |f: &dyn Fn(&Resultado) -> bool| rs.iter().filter(|r| f(r)).count();
    let with_culprit = count(&|r| r.culpable_ok.is_some());
    let with_fix = count(&|r| r.arreglo_ok.is_some());
    Metricas {
        casos: rs.len(),
        causa_top1: pct(count(&|r| r.causa_ok), rs.len()),
        culpable: pct(count(&|r| r.culpable_ok == Some(true)), with_culprit),
        arreglo: pct(count(&|r| r.arreglo_ok == Some(true)), with_fix),
        falsos_positivos: pct(count(&|r| r.falso_positivo), rs.len()),
        desconocido: pct(count(&|r| r.desconocido), rs.len()),
        acusa_inocente: pct(count(&|r| r.acusa_inocente), rs.len()),
        no_seguro: pct(count(&|r| r.no_seguro), with_culprit),
    }
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct LineaBase {
    todos: Metricas,
    ajuste: Metricas,
    reservados: Metricas,
}

/// `hide_reserved`: the reserved cases only count in the totals, without their rows, so
/// that whoever tunes the rules does not see them (`informe.json` does have them).
fn markdown(
    base: &LineaBase,
    por_fuente: &BTreeMap<String, Metricas>,
    rs: &[Resultado],
    hide_reserved: bool,
) -> String {
    let mut s = String::from(
        "| Conjunto | Casos | Causa (top-1) | Culpable | Arreglo | Falsos positivos | Desconocido | Acusa inocente | No seguro |\n\
         |---|---:|---:|---:|---:|---:|---:|---:|---:|\n",
    );
    let mut row = |name: &str, m: &Metricas| {
        s.push_str(&format!(
            "| {name} | {} | {:.1} % | {:.1} % | {:.1} % | {:.1} % | {:.1} % | {:.1} % | {:.1} % |\n",
            m.casos,
            m.causa_top1,
            m.culpable,
            m.arreglo,
            m.falsos_positivos,
            m.desconocido,
            m.acusa_inocente,
            m.no_seguro
        ));
    };
    row("Todos", &base.todos);
    row("Ajuste", &base.ajuste);
    row("Reservados", &base.reservados);
    for (f, m) in por_fuente {
        row(&format!("Fuente: {f}"), m);
    }
    s.push_str("\n| Caso | Esperado | Obtenido | Conf. | Causa | Culpable | Arreglo | Fallo |\n|---|---|---|---:|:---:|:---:|:---:|---|\n");
    let mark = |b: Option<bool>| match b {
        Some(true) => "✓",
        Some(false) => "✗",
        None => "–",
    };
    for r in rs.iter().filter(|r| !(hide_reserved && r.reservado)) {
        s.push_str(&format!(
            "| {}{} | {} | {} | {} | {} | {} | {} | {} |\n",
            r.caso,
            if r.reservado { " (R)" } else { "" },
            r.esperado,
            r.obtenido.as_deref().unwrap_or("—"),
            r.confianza.map(|c| c.to_string()).unwrap_or_default(),
            mark(Some(r.causa_ok)),
            mark(r.culpable_ok),
            mark(r.arreglo_ok),
            if r.acusa_inocente {
                format!("acusa a un inocente; {}", r.grupo)
            } else {
                r.grupo.clone()
            }
        ));
    }
    s
}

/// It gets worse if a hit rate drops or an error rate rises (with a rounding margin).
fn worse(now: &Metricas, base: &Metricas) -> Vec<String> {
    let mut v = Vec::new();
    let eps = 0.05;
    for (name, n, b, higher_is_better) in [
        ("causa_top1", now.causa_top1, base.causa_top1, true),
        ("culpable", now.culpable, base.culpable, true),
        ("arreglo", now.arreglo, base.arreglo, true),
        (
            "falsos_positivos",
            now.falsos_positivos,
            base.falsos_positivos,
            false,
        ),
        (
            "acusa_inocente",
            now.acusa_inocente,
            base.acusa_inocente,
            false,
        ),
    ] {
        if (higher_is_better && n + eps < b) || (!higher_is_better && n > b + eps) {
            v.push(format!("{name}: {b:.1} % → {n:.1} %"));
        }
    }
    v
}

fn run_bench(corpus: &str, report: &str) {
    let casos = load_corpus(corpus);
    assert!(!casos.is_empty(), "corpus vacío");
    let rs: Vec<Resultado> = casos.iter().map(evaluate).collect();
    let actual = LineaBase {
        todos: metricas(rs.iter()),
        ajuste: metricas(rs.iter().filter(|r| !r.reservado)),
        reservados: metricas(rs.iter().filter(|r| r.reservado)),
    };
    let mut por_fuente = BTreeMap::new();
    for f in [Fuente::Generado, Fuente::Github, Fuente::Sintetico] {
        let m = metricas(rs.iter().filter(|r| r.fuente == f));
        if m.casos > 0 {
            por_fuente.insert(format!("{f:?}").to_lowercase(), m);
        }
    }

    let md = markdown(&actual, &por_fuente, &rs, corpus == CORPUS_REAL);
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join(report);
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("informe.md"), &md).unwrap();
    let json = serde_json::json!({ "metricas": &actual, "por_fuente": &por_fuente, "casos": &rs });
    fs::write(
        out.join("informe.json"),
        serde_json::to_string_pretty(&json).unwrap(),
    )
    .unwrap();
    println!("{md}\nInforme: {}", out.display());

    let base_path = corpus_dir_of(corpus).join("linea-base.json");
    if std::env::var_os("DOCTOR_BENCH_ACTUALIZAR").is_some() {
        fs::write(
            &base_path,
            serde_json::to_string_pretty(&actual).unwrap() + "\n",
        )
        .unwrap();
        return;
    }
    let base: LineaBase = serde_json::from_str(
        &fs::read_to_string(&base_path).expect("falta linea-base.json (DOCTOR_BENCH_ACTUALIZAR=1)"),
    )
    .expect("linea-base.json válido");
    let mut regressions = Vec::new();
    for (name, now, b) in [
        ("todos", &actual.todos, &base.todos),
        ("reservados", &actual.reservados, &base.reservados),
    ] {
        regressions.extend(worse(now, b).into_iter().map(|w| format!("{name}: {w}")));
    }
    assert!(
        regressions.is_empty(),
        "el doctor empeoró respecto a {corpus}/linea-base.json:\n{}",
        regressions.join("\n")
    );
}

#[test]
fn doctor_bench() {
    run_bench(CORPUS, "doctor-bench");
}

#[test]
fn doctor_bench_real() {
    run_bench(CORPUS_REAL, "doctor-bench-real");
}

/// Cases with `mods/` pass their jars to `analyze`: otherwise the bench does not measure
/// `metadata::check`.
#[test]
fn el_banco_lee_los_jars_del_caso() {
    let casos = load_all();
    let with_mods: Vec<&Caso> = casos
        .iter()
        .filter(|c| corpus_dir().join(&c.name).join("mods").is_dir())
        .collect();
    assert!(!with_mods.is_empty(), "ningún caso con mods/");
    for c in with_mods {
        let jars = c.input.jars.as_ref();
        assert_eq!(jars.map(Vec::len), Some(c.mods.len()), "{}", c.name);
        assert!(c.input.mc.is_some(), "{}: sin mc", c.name);
    }
}

/// No file in the corpus may carry personal data.
#[test]
fn corpus_sin_datos_personales() {
    let patterns = [
        (
            "ruta de usuario",
            r"(?i)(/home/|/Users/|\\Users\\|:/Users/)(?:[^u/\\\s]|u[^s]|us[^e]|use[^r]|user[^/\\\s])",
        ),
        (
            "UUID",
            r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b",
        ),
        ("token", r"eyJ[A-Za-z0-9_\-]{10,}\."),
        (
            "correo",
            r"[\w.+-]+@[\w-]+\.(?:com|net|org|io|de|fr|es|ru|br)\b",
        ),
        // An IP and a version ("26.3.0.113") can only be told apart by context.
        (
            "IP",
            r"(?i)(?:/|\b(?:ip|host|address)[=: ]\s*|\bto )(?:\d{1,3}\.){3}\d{1,3}\b|\b(?:\d{1,3}\.){3}\d{1,3}:\d{2,5}\b",
        ),
    ];
    let allowed = [
        "00000000-0000-0000-0000-000000000000",
        "user@example.com",
        "0.0.0.0",
        "127.0.0.1",
    ];
    let compiled: Vec<(&str, Regex)> = patterns
        .iter()
        .map(|(n, p)| (*n, Regex::new(p).unwrap()))
        .collect();
    let mut hits = Vec::new();
    let dirs = [CORPUS, CORPUS_REAL]
        .into_iter()
        .flat_map(|c| fs::read_dir(corpus_dir_of(c)).unwrap().flatten());
    for dir in dirs {
        if !dir.path().is_dir() {
            continue;
        }
        for file in fs::read_dir(dir.path()).unwrap().flatten() {
            let text = fs::read_to_string(file.path()).unwrap_or_default();
            for (name, rx) in &compiled {
                for m in rx.find_iter(&text) {
                    if allowed.iter().any(|a| m.as_str().contains(a)) {
                        continue;
                    }
                    hits.push(format!(
                        "{}: {name}: {}",
                        file.path().display(),
                        m.as_str().trim()
                    ));
                }
            }
        }
    }
    assert!(
        hits.is_empty(),
        "datos personales en el corpus:\n{}",
        hits.join("\n")
    );
}
