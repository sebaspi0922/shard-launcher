//! Sellos de tiempo para medir (`SHARD_TIMING=1`), por stderr y una línea por
//! hito:
//!
//! ```text
//! SHARD_T fase=<fase> ms=<desde main, 3 decimales> unix_us=<µs desde epoch> [clave=valor …]
//! SHARD_READY ms=… unix_us=… n=<instancias>     (una vez: Inicio ya tiene las instancias)
//! ```
//!
//! `unix_us` es el mismo reloj que `SHARD_FRAME` y `SHARD_ROUTE` del binario
//! de `tools/medir-renderers/preparar.sh`, así que se pueden cruzar. Sin la
//! variable no se imprime nada: se lee una sola vez y cada sello cuesta un
//! `bool` ya leído (los argumentos de [`stamp!`] no se evalúan).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

static START: OnceLock<Instant> = OnceLock::new();
static ENABLED: OnceLock<bool> = OnceLock::new();
static READY: AtomicBool = AtomicBool::new(false);
/// Sellos ya emitidos (`fase clave=valor…`), para que el guion de
/// `tools/medir-renderers/bench_driver.rs` espere a un hito. Solo se llena
/// con la variable definida.
static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Fija el origen de los `ms` (primera línea de `main`) y devuelve ese
/// instante.
pub fn init() -> Instant {
    *START.get_or_init(Instant::now)
}

/// `SHARD_TIMING` está definida (se lee una vez).
pub fn enabled() -> bool {
    *ENABLED.get_or_init(|| std::env::var_os("SHARD_TIMING").is_some())
}

fn unix_us() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_micros())
}

/// Texto del sello (sin salto de línea). `extra` ya viene como `k=v k=v`.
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

/// Sello de una fase. Usar [`stamp!`], que no evalúa los argumentos sin la
/// variable.
pub fn stamp(fase: &str, extra: &str) {
    if enabled() {
        emit("SHARD_T", Some(fase), extra);
    }
}

/// `SHARD_READY`, solo la primera vez (la primera lista de instancias).
pub fn ready(instances: usize) {
    if enabled() && !READY.swap(true, Ordering::Relaxed) {
        emit("SHARD_READY", None, &format!("n={instances}"));
    }
}

/// Cuántos sellos hay hasta ahora (para [`seen_since`]).
pub fn mark() -> usize {
    LOG.lock().map_or(0, |l| l.len())
}

/// ¿Hay un sello posterior a `mark` cuya línea (`fase clave=valor…`) contiene
/// `needle`?
pub fn seen_since(mark: usize, needle: &str) -> bool {
    LOG.lock()
        .is_ok_and(|l| l.iter().skip(mark).any(|s| s.contains(needle)))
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
