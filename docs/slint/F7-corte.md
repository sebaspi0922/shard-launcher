# Fase 7: corte de Flutter

Plan del último paso de la migración (`PLAN.md` §4, fila 7): dejar de mantener `app/` (Flutter) y `app/rust` (el
bridge). Escrito el 10-dic-2026, con `main` en 705a95f.

**Hecho el 16-dic-2026** (decisión de Sebas del 16-dic, punto 26): A1 y A2 ya estaban; B3, B4 y B5 van en un
solo PR («corte»). Los ARB viven en `ui/i18n/`, `app/` y el bridge ya no están y `cargo build` sin `-p` compila
solo Slint, `lcore` y `shard-release`. De la sección C: las referencias de `tools/paridad/ref` se quedan como están y
se siguen comparando (lo mínimo de la opción (a); el `--refs` desde Slint queda pendiente), `tools/medir.sh` mide
solo Slint, `tools/export-web-shots.sh` lee las escenas de Slint, y el PKGBUILD y el Flatpak de
`app/linux/packaging` se fueron con `app/` (pendiente: portarlos a `shard-ui`). Los docs históricos van aparte
(punto 27). Lo de abajo es el plan tal como se escribió.

## Dónde estamos

- **Los usuarios ya usan solo Slint.** Desde v0.1.0 `release.yml` compila solo `shard-ui`; ningún paquete publicado (v0.1.0, v0.1.1) lleva Flutter. La «versión con las dos UIs» del plan existe
  solo en el repo: Flutter sigue en `app/` y se compila a mano con `tools/flutter.sh` y `tools/package.sh`.
- **CI no compila Flutter.** Los tres checks requeridos de `main` («Linux (build, tests, paridad)», «windows-latest
  (build y tests)», «macos-latest (build y tests)») son de Slint y `lcore`. El arnés de paridad compara contra las
  referencias versionadas en `tools/paridad/ref`; solo `tools/paridad.sh --refs` necesita Flutter.
- **En esta máquina no hay Flutter** (`app/.fvmrc` pide 3.47.7, no instalado). Nada de lo que dependa de compilar
  Flutter se puede verificar aquí.

## Qué depende todavía de `app/`

| Qué | Dónde | Para qué |
|---|---|---|
| Textos (ARB) | `ui/build.rs:14`, `ui/src/i18n.rs:37-38`, `ui/src/arb.rs:269-270` | **Fuente viva** de los textos de Slint: se siguen editando en `app/lib/l10n` |
| Iconos de prueba | `ui/src/fixtures/inst_content.rs:88`, `ui/src/accent.rs:195-198` | escenas de paridad y test del acento |
| Dos goldens de Flutter | `ui/src/accent.rs:199-200` | test `mismo_acento_que_flutter` |
| Crate del bridge | `Cargo.toml:3` (`app/rust` en `members`), `Cargo.lock` (`flutter_rust_bridge`) | solo Flutter; CI no lo compila, `cargo build` sin `-p` sí |
| Perfil `release-ui` | `Cargo.toml:12-18` | existe para no cambiar el `release` del bridge |
| Paso del CI | `.github/workflows/slint.yml:10` (`app/lib/l10n/**` en `paths`), `:46` («Paridad Flutter → Slint») | disparar CI con los ARB; nombre del paso |
| Scripts | `tools/flutter.sh`, `tools/rustup-shim` (solo lo usa `flutter.sh`), `tools/package.sh` (paquetes Flutter: PKGBUILD, Flatpak), `tools/paridad.sh --refs`, `tools/paridad/flutter/*.dart`, `tools/medir.sh` (compara con el bundle Flutter), `tools/export-web-shots.sh` (goldens de `app/test`) | desarrollo |
| Empaquetado Linux extra | `app/linux/packaging/` (PKGBUILD, Flatpak `dev.shard.Shard.yml`, `.desktop`, metainfo) | solo Flutter hoy; el Flatpak declara `--filesystem=xdg-config/autostart:create` |
| Docs | `PLAN.md:168`, `docs/ui.md`, `docs/decisiones.md` (D1, D7), `docs/arquitectura.md`, `docs/plan.md`, `docs/releases.md`, `docs/slint/licencias-f5.md`, `CODEX-IMPLEMENTACION.md` | historia |
| Comentarios | «port de `app/lib/…`» en ~15 archivos de `ui/src`, `ui/build.rs:2`, `ui/slint/{fmt,theme}.slint:1`; cabecera de `slint.yml:1-2` | dicen de qué archivo Dart sale cada pieza |
| `.gitignore` | sección «Flutter / Dart» (`.dart_tool/`, `.fvm/`, `build/`) | — |

## Pasos

Cada paso es un PR propio con los tres checks en verde. «Riesgo» es para los usuarios y para la UI Slint.

### A. Sin riesgo: se hacen ya

1. **Este plan** y el README: `cargo build`/`cargo test` del README pasan a `-p shard-ui -p lcore` (sin `-p`
   compilan también el bridge de Flutter).
2. **Que Slint no lea recursos de prueba de `app/test`.** Los iconos ya tienen copia idéntica en
   `ui/tests/data/icons` (la usa `fixtures.rs`); faltan las dos rutas que aún apuntan a `app/test`
   (`inst_content.rs`, `accent.rs`) y copiar byte a byte los dos goldens que usa `accent.rs`. `app/` sigue entero.
   Verificación: `cargo test -p shard-ui` (escenas de paridad incluidas) y `tools/paridad.sh all` dan lo mismo que
   antes; si una imagen cambiase, el SSIM o el test del acento lo delatarían.

### B. Necesitan la semana de uso de Sebas (criterio del plan)

3. **Sacar los ARB de `app/`** (a `ui/i18n/`, por ejemplo) y cambiar `ui/build.rs`, `i18n.rs`, `arb.rs` y
   `slint.yml:10`. Para Slint es seguro y CI lo comprueba, pero deja a Flutter sin textos salvo que se toque
   `app/l10n.yaml`, y eso no se puede probar sin Flutter. Por eso va con el borrado, no antes.
4. **Quitar `app/rust` del workspace** y regenerar `Cargo.lock` en el mismo PR (CI usa `--locked`). Muy probablemente
   deja a Flutter sin compilar (`app/rust/Cargo.toml` hereda `version.workspace` y `license.workspace`). Después se puede
   simplificar el comentario del perfil `release-ui`.
5. **Borrar `app/`**, `tools/flutter.sh`, `tools/rustup-shim`, `tools/paridad/flutter/`, la opción `--refs` de
   `tools/paridad.sh` y `tools/export-web-shots.sh` (lee los goldens de `app/test`; adaptarlo a Slint o borrarlo). Renombrar el paso «Paridad Flutter → Slint» de `slint.yml` (y su comentario de cabecera)
   **sin** cambiar el nombre del job, que es un check requerido. Limpiar la sección de Flutter de `.gitignore`.
   Los comentarios «port de `app/lib/…`» pueden quedarse (dicen de dónde salió cada pieza) o pasar a «portado de
   Flutter»; da igual para el corte.

Los pasos 3 a 5 pueden ir en un solo PR («corte») o en tres seguidos; lo importante es que vayan juntos en el
tiempo, porque cada uno rompe Flutter.

### C. Necesitan una decisión de Sebas

- **Cuándo cuenta la semana.** Propuesta: desde que Sebas usa a diario el AppImage de Slint (v0.1.1 salió el
  29-nov-2026), sin regresiones abiertas en la checklist de F6.
- **Empaquetado de `app/linux/packaging`.** El PKGBUILD y el Flatpak son de Flutter (el PKGBUILD dice
  `license=('LicenseRef-proprietary')` y depende de GTK3). ¿Se portan a `shard-ui` o se borran? Si Sebas instala
  Flutter con `tools/package.sh arch`, el corte se lo quita.
- **Futuro del arnés de paridad.** Tras el corte las referencias de `tools/paridad/ref` quedan congeladas: cualquier
  cambio visual intencionado obliga a regenerarlas desde Slint (pasan a ser goldens de Slint) o a quitar la escena.
  Opciones: (a) goldens de Slint con un `--refs` nuevo que use `shard-ui`; (b) dejar solo las escenas que aún
  aportan; (c) quitar la paridad del CI. Recomendación: (a).
- **`tools/medir.sh`**: quedarse solo con Slint o quitar la comparación.
- **Docs históricos** (`docs/ui.md`, D1/D7 de `decisiones.md`, `CODEX-IMPLEMENTACION.md`): archivar en
  `docs/historia/` o borrar.

## Cómo comprobar que el corte no rompió nada

- Los tres checks requeridos en verde, y el workflow de paquetes (`release.yml`) lanzado a mano con
  `gh workflow run release.yml --ref <rama>`: el PR del corte no toca ninguno de sus `paths`, así que no se dispara
  solo.
- `cargo build --locked` sin `-p` funciona (ya no hay bridge).
- Ningún código lee de `app/`: `rg -n '\.\./app\b|"app/' ui core tools .github Cargo.toml` no devuelve nada (los
  comentarios «port de `app/lib/…`» no cuentan: no llevan `../app` ni comillas).
- `tools/paridad.sh all` con el mismo resultado que antes del corte.
