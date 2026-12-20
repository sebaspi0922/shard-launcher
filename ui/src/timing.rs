//! Timestamps for measuring (`SHARD_TIMING=1`), on stderr and one line per milestone:
//!
//! ```text
//! SHARD_T fase=<phase> ms=<since main, 3 decimals> unix_us=<µs since epoch> [key=value …]
//! SHARD_READY ms=… unix_us=… n=<instances>     (once: Home already has the instances)
//! ```
//!
//! `unix_us` is the same clock as `SHARD_FRAME` and `SHARD_ROUTE` of the binary of
//! `tools/medir-renderers/preparar.sh`, so they can be cross-referenced. Without the
//! variable nothing is printed: it is read only once and each stamp costs an already read
//! `bool` (the arguments of [`stamp!`] are not evaluated).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

static START: OnceLock<Instant> = OnceLock::new();
static ENABLED: OnceLock<bool> = OnceLock::new();
static READY: AtomicBool = AtomicBool::new(false);
/// Stamps already emitted (`fase clave=valor…`), so the script of
/// `tools/medir-renderers/bench_driver.rs` can wait for a milestone. It is filled only with
/// the variable defined.
static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Sets the origin of the `ms` (first line of `main`) and returns that instant.
pub fn init() -> Instant {
    *START.get_or_init(Instant::now)
}

/// `SHARD_TIMING` is defined (read once).
pub fn enabled() -> bool {
    *ENABLED.get_or_init(|| std::env::var_os("SHARD_TIMING").is_some())
}

fn unix_us() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_micros())
}

/// Text of the stamp (without a line break). `extra` already comes as `k=v k=v`.
pub fn line(tag: &str, fase: Option<&str>, ms: f64, unix_us: u128, extra: &str) -> String {
    let mut s = String::from(tag);
    if let Some(f) = fase {
        s.push_str(&format!(" fase={f}"));
    }
    s.push_str(&format!(" ms={ms:.3} unix_us={unix_us}"));
    if !extra.is_empty() {
        s.push(' ');
        s.push_str(extra);
    }
    s
}

fn emit(tag: &str, fase: Option<&str>, extra: &str) {
    if let Ok(mut log) = LOG.lock() {
        log.push(format!("{} {extra}", fase.unwrap_or("ready")));
    }
    let ms = START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0;
    eprintln!("{}", line(tag, fase, ms, unix_us(), extra));
}

/// Stamp of a phase. Use [`stamp!`], which does not evaluate the arguments without the
/// variable.
pub fn stamp(fase: &str, extra: &str) {
    if enabled() {
        emit("SHARD_T", Some(fase), extra);
    }
}

/// `SHARD_READY`, only the first time (the first instance list).
pub fn ready(instances: usize) {
    if enabled() && !READY.swap(true, Ordering::Relaxed) {
        emit("SHARD_READY", None, &format!("n={instances}"));
    }
}

/// How many stamps there are so far (for [`seen_since`]).
pub fn mark() -> usize {
    LOG.lock().map_or(0, |l| l.len())
}

/// Is there a stamp after `mark` whose line (`fase clave=valor…`) contains `needle`?
pub fn seen_since(mark: usize, needle: &str) -> bool {
    LOG.lock()
        .is_ok_and(|l| l.iter().skip(mark).any(|s| s.contains(needle)))
}

/// How the last Content search is going (see [`busqueda`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Busqueda {
    /// Its page or its icons are still missing.
    Pendiente,
    /// Its page arrived with an error (no network and no cache, for example).
    Fallida,
    /// Its page arrived fine and the icons of that page are already there.
    Lista,
}

/// State of the last search requested according to the stamps after a [`mark`]: the last
/// `search_filters`/`search_fetch` sets the generation and ITS `search_page` (with
/// `vigente=1`) and a `search_icons_done` after it are awaited; pages of other generations
/// and icons of the previous query do not count.
pub fn busqueda(lineas: &[String]) -> Busqueda {
    fn fase(l: &str) -> Option<&str> {
        l.split_whitespace().next()
    }
    fn campo<'a>(l: &'a str, clave: &str) -> Option<&'a str> {
        l.split_whitespace().find_map(|p| p.strip_prefix(clave))
    }
    let Some(gen_) = lineas
        .iter()
        .rev()
        .find(|l| matches!(fase(l), Some("search_filters" | "search_fetch")))
        .and_then(|l| campo(l, "gen="))
    else {
        return Busqueda::Pendiente;
    };
    let Some(i) = lineas.iter().position(|l| {
        fase(l) == Some("search_page")
            && campo(l, "gen=") == Some(gen_)
            && campo(l, "vigente=") == Some("1")
    }) else {
        return Busqueda::Pendiente;
    };
    if campo(&lineas[i], "ok=") == Some("0") {
        return Busqueda::Fallida;
    }
    if lineas[i + 1..]
        .iter()
        .any(|l| fase(l) == Some("search_icons_done"))
    {
        Busqueda::Lista
    } else {
        Busqueda::Pendiente
    }
}

/// State of the last search since `mark` (see [`busqueda`]).
pub fn busqueda_desde(mark: usize) -> Busqueda {
    LOG.lock().map_or(Busqueda::Pendiente, |l| {
        busqueda(l.get(mark..).unwrap_or_default())
    })
}

/// `stamp!("fase")` o `stamp!("fase", "tab={} n={}", tab, n)`.
#[macro_export]
macro_rules! stamp {
    ($fase:expr) => {
        if $crate::timing::enabled() {
            $crate::timing::stamp($fase, "");
        }
    };
    ($fase:expr, $($arg:tt)+) => {
        if $crate::timing::enabled() {
            $crate::timing::stamp($fase, &format!($($arg)+));
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamp_no_evalua_los_argumentos_sin_la_variable() {
        // With `SHARD_TIMING` defined in the environment there is nothing to test (the test with
        // the variable is in `tests/sellos.rs`).
        if enabled() {
            return;
        }
        let mut efectos = 0;
        crate::stamp!("x", "{}", {
            efectos += 1;
            efectos
        });
        crate::stamp!("y");
        assert_eq!(efectos, 0);
        assert_eq!(mark(), 0, "tampoco se apunta nada");
    }

    fn l(s: &str) -> String {
        s.to_owned()
    }

    #[test]
    fn busqueda_espera_su_pagina_y_sus_iconos() {
        let mut v = vec![l("search_filters gen=4 debounce=1")];
        assert_eq!(busqueda(&v), Busqueda::Pendiente);
        v.push(l("search_fetch gen=4 offset=0 q=6"));
        v.push(l("search_page gen=4 vigente=1 ok=1 n=20"));
        assert_eq!(busqueda(&v), Busqueda::Pendiente, "faltan los iconos");
        v.push(l("search_icons_done cache=0 n=30"));
        assert_eq!(busqueda(&v), Busqueda::Lista);
    }

    #[test]
    fn busqueda_ignora_lo_de_otra_generacion() {
        // The previous query (gen 3) answers after the `Mark`; the requested one is 4.
        let v = [
            l("search_page gen=3 vigente=0 ok=1 n=20"),
            l("search_icons_done cache=0 n=10"),
            l("search_filters gen=4 debounce=1"),
            l("search_fetch gen=4 offset=0 q=6"),
        ];
        assert_eq!(busqueda(&v), Busqueda::Pendiente);
        // Its non-current page does not count either, nor icons earlier than it.
        let v = [
            l("search_filters gen=4 debounce=1"),
            l("search_icons_done cache=0 n=10"),
            l("search_page gen=4 vigente=0 ok=1 n=20"),
            l("search_page gen=4 vigente=1 ok=1 n=20"),
        ];
        assert_eq!(busqueda(&v), Busqueda::Pendiente);
    }

    #[test]
    fn busqueda_detecta_la_pagina_con_error() {
        let v = [
            l("search_fetch gen=1 offset=0 q=0"),
            l("search_page gen=1 vigente=1 ok=0 n=0"),
            l("search_icons_done cache=1"),
        ];
        assert_eq!(busqueda(&v), Busqueda::Fallida);
    }

    #[test]
    fn linea_de_fase_con_claves() {
        assert_eq!(
            line("SHARD_T", Some("listed"), 12.3456, 99, "tab=worlds n=3"),
            "SHARD_T fase=listed ms=12.346 unix_us=99 tab=worlds n=3"
        );
    }

    #[test]
    fn linea_sin_fase_ni_claves() {
        assert_eq!(
            line("SHARD_READY", None, 0.0, 7, ""),
            "SHARD_READY ms=0.000 unix_us=7"
        );
    }

    #[test]
    fn linea_parseable_por_pares() {
        let l = line("SHARD_T", Some("page"), 1.5, 2, "gen=4 n=20");
        let campos: Vec<(&str, &str)> = l
            .split_whitespace()
            .skip(1)
            .filter_map(|p| p.split_once('='))
            .collect();
        assert_eq!(
            campos,
            [
                ("fase", "page"),
                ("ms", "1.500"),
                ("unix_us", "2"),
                ("gen", "4"),
                ("n", "20")
            ]
        );
    }
}
