//! Arenas de malloc en Linux con glibc: cada hilo que asigna memoria acaba
//! con su propia arena y la memoria que libera (p. ej. el decodificado de las
//! capturas, que van en hilos aparte) no vuelve al sistema. Con 2 arenas el
//! PSS de la pestaña Capturas baja de ~735 a ~260 MB (mediana de 13 corridas)
//! y el arranque no cambia (medidas en el PR). El usuario manda: si define
//! `MALLOC_ARENA_MAX`, no se toca.

/// Arenas que se piden a glibc.
pub const ARENAS: i32 = 2;

/// Qué pasar a `mallopt(M_ARENA_MAX)` dado el valor de `MALLOC_ARENA_MAX` en
/// el entorno; `None` si el usuario ya eligió (glibc lo aplicó al arrancar).
pub fn arenas_a_pedir(entorno: Option<&std::ffi::OsStr>) -> Option<i32> {
    entorno.is_none().then_some(ARENAS)
}

/// Limita las arenas de malloc. Se llama al principio de `main`, antes de
/// crear hilos: las arenas ya creadas no se deshacen.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn limitar() {
    if let Some(n) = arenas_a_pedir(std::env::var_os("MALLOC_ARENA_MAX").as_deref()) {
        // SAFETY: `mallopt` solo cambia un parámetro del asignador y es
        // seguro llamarlo en cualquier momento; con 1 devuelve que se aplicó.
        unsafe { libc::mallopt(libc::M_ARENA_MAX, n) };
    }
}

/// En el resto de sistemas no hay arenas de glibc: no hace nada.
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn limitar() {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn sin_variable_pide_dos_arenas() {
        assert_eq!(arenas_a_pedir(None), Some(2));
    }

    #[test]
    fn con_variable_no_toca_nada() {
        // También con un valor vacío o raro: glibc ya decidió qué hace con él.
        for v in ["1", "8", "", "basura"] {
            assert_eq!(arenas_a_pedir(Some(OsStr::new(v))), None, "{v:?}");
        }
    }

    /// Llamarla (también dos veces) no rompe nada: en Linux/glibc aplica el
    /// límite y en el resto no hace nada.
    #[test]
    fn limitar_se_puede_llamar_dos_veces() {
        limitar();
        limitar();
    }
}
