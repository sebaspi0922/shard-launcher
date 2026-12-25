# Performance

How fast the launcher opens and how much memory it uses. It is the launcher alone, with no game running.

| Median of 10 runs | 0.2.0 | Lowest and highest | 0.2.0-beta.3 |
|---|---:|---:|---:|
| From starting the program to seeing its window | 167 ms | 124 to 2171 ms | 153 ms |
| Memory after 10 seconds (RSS) | 69.8 MiB (73 MB) | 55.9 to 70.9 MiB | 54.0 MiB |
| The same, sharing out common libraries (PSS) | 64.6 MiB | 50.8 to 65.8 MiB | 48.8 MiB |

While idle, 0.2.0 used between 0 and 0.5 % of one core.

- **Date and version:** 24 December 2026, the published `Shard-0.2.0-linux-x86_64.tar.gz` and `Shard-0.2.0-beta.3-linux-x86_64.tar.gz`, taking turns on the same machine.
- **Memory went up in 0.2.0**, about 16 MiB over beta 3. The cause has not been looked into yet.
- **Machine:** a Linux server with 2 threads of an AMD EPYC 9354P, 8 GB of RAM and no graphics card, busy with other work. That is why the slowest start took 2 seconds; beta 3 had one of 1.7. The screen was virtual (Xvfb, 1280×800).
- **What was open:** **Home**, with the 5 sample instances of `shard-ui --seed` and no account.
- **What it doesn't tell:** the program's files were already in the system's cache, so the first start after turning the computer on takes longer. The AppImage also has to mount itself. Windows, macOS and larger libraries were not measured.

To measure one version, on X11 with `xdotool`:

```sh
tools/medir.sh --slint path/to/shard-ui --runs 10 --modes anim --no-usage
```
