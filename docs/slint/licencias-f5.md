# Dependency licenses (phase 5)

Shard moves to **GPLv3** (`LICENSE`, `license = "GPL-3.0-only"` in the
workspace). Repeatable check: `tools/licencias.py` (it reads
`cargo metadata --locked`; it exits with an error if a dependency of `lcore` or
`shard-ui`, leaving out the development ones, has no license compatible with
GPLv3 according to the FSF list).

Result on 2026-11-25: **768 crates, no conflicts.**

| License (SPDX expression) | Crates | Compatible with GPLv3 |
|---|---|---|
| MIT, Apache-2.0 and their combinations (`MIT OR Apache-2.0`, `Apache-2.0 WITH LLVM-exception`…) | ~690 | yes (Apache-2.0 is compatible with GPLv3, not with GPLv2) |
| Unicode-3.0 | 27 | yes |
| Zlib, BSD-2/3-Clause, ISC, 0BSD, Unlicense, CC0-1.0, BSL-1.0 | ~40 | yes (permissive) |
| `GPL-3.0-only OR LicenseRef-Slint-…` (Slint 1.19) | 14 | yes: GPLv3 is chosen |
| LGPL-3.0-or-later (`minecraft-auth`) | 1 | yes |
| MPL-2.0 (`option-ext`) | 1 | yes (MPL-2.0 §3.3) |
| CDLA-Permissive-2.0 (`webpki-root-certs`) | 1 | yes (permissive, data) |
| bzip2-1.0.6 (`libbz2-rs-sys`) | 1 | yes (BSD-like) |

Notes:

- Slint no longer needs the Royalty-free attribution: with GPLv3 there is no
  need to show `AboutSlint`. It stays at the bottom of Settings as a courtesy.
- The bundled fonts (Inter, JetBrains Mono: OFL-1.1; Material Symbols:
  Apache-2.0) are compatible with being distributed alongside a GPLv3 program
  (they are not part of the program).
- `app/` (Flutter) was not reviewed: it is deleted in phase 7. `pubspec.yaml` has
  no license field; `LICENSE` at the root covers the repo.
