//! malloc arenas on Linux with glibc: each thread that allocates memory ends up with
//! its own arena and the memory it frees (e.g. the decoding of screenshots, which run
//! on separate threads) does not go back to the system. With 2 arenas the PSS of the
//! Screenshots tab drops from ~735 to ~260 MB (median of 13 runs) and startup does not
//! change (measured in the PR). The user decides: if they set `MALLOC_ARENA_MAX`, it
//! is left alone.

/// Arenas requested from glibc.
pub const ARENAS: i32 = 2;

/// What to pass to `mallopt(M_ARENA_MAX)` given the value of `MALLOC_ARENA_MAX` in the
/// environment; `None` if the user already chose (glibc applied it at startup).
pub fn arenas_a_pedir(entorno: Option<&std::ffi::OsStr>) -> Option<i32> {
    entorno.is_none().then_some(ARENAS)
}

/// Limits the malloc arenas. Called at the start of `main`, before creating threads:
/// arenas that already exist are not undone.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn limitar() {
    if let Some(n) = arenas_a_pedir(std::env::var_os("MALLOC_ARENA_MAX").as_deref()) {
        // SAFETY: `mallopt` only changes an allocator parameter and is safe to call at any
        // time; with 1 it returns that it was applied.
        unsafe { libc::mallopt(libc::M_ARENA_MAX, n) };
    }
}

/// On other systems there are no glibc arenas: it does nothing.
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
        // Also with an empty or odd value: glibc already decided what to do with it.
        for v in ["1", "8", "", "basura"] {
            assert_eq!(arenas_a_pedir(Some(OsStr::new(v))), None, "{v:?}");
        }
    }

    /// Calling it (even twice) breaks nothing: on Linux/glibc it applies the limit and on
    /// the rest it does nothing.
    #[test]
    fn limitar_se_puede_llamar_dos_veces() {
        limitar();
        limitar();
    }
}
