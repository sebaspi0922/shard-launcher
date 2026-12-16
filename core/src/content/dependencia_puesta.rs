//! Una dependencia que el usuario ya puso a mano en `mods/` no se instala otra
//! vez con otro nombre de archivo: el loader se quejaría de «Duplicate mod».
//! El mod se reconoce por el id que declara su jar, no por el nombre.

use crate::doctor::metadata::ModMeta;

/// La copia que ya hay en `mods/` de alguno de los mods de la dependencia
/// recién bajada (`nuevo`), si sirve para lo que piden los mods bajados
/// (`bajados`, dependencia incluida).
///
/// `presentes` son los mods de los jars activos de `mods/` que no se acaban de
/// bajar: uno desactivado no lo carga el juego y no cuenta. Una copia cuya
/// versión incumple lo que pide algún mod bajado no sirve: entonces no se
/// omite la dependencia (se conserva lo de siempre, instalarla). Si la regla no
/// se puede decidir, la copia sirve.
pub(super) fn copia_puesta<'a>(
    nuevo: &[ModMeta],
    presentes: &'a [ModMeta],
    bajados: &[ModMeta],
) -> Option<&'a ModMeta> {
    presentes.iter().find(|p| {
        nuevo.iter().any(|n| n.id == p.id)
            && bajados
                .iter()
                .flat_map(|b| &b.depends)
                .filter(|r| r.id == p.id)
                .all(|r| r.matches(&p.version) != Some(false))
    })
}
