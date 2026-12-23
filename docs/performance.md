# Performance

How fast the launcher opens and how much memory it uses, measured with [`tools/medir.sh`](../tools/medir.sh). It is the launcher alone, with no game running.

| | Median of 5 runs | Lowest and highest |
|---|---:|---:|
| From starting the program to seeing its window | 74 ms | 63 to 86 ms |
| Memory after 10 seconds (RSS) | 53.5 MiB (56 MB) | 53.1 to 53.8 MiB |
| CPU while idle, seconds 10 to 20 | 0 % of one core | 0 to 0.1 % |

- **Date and version:** 23 December 2026, `main` at `f618c7c`, built with the `release-ui` profile that the packages use.
- **Machine:** a Linux cloud machine with an Intel Xeon at 2.1 GHz (4 threads), 15 GB of RAM and no graphics card. The screen was virtual (Xvfb, 1280×800).
- **What was open:** the **Instances** screen with 5 sample instances and the animated background.
- **What it doesn't tell:** the program's files were already in the system's cache, so the first start after turning the computer on takes longer. The AppImage also has to mount itself. Windows, macOS and larger libraries were not measured.

To repeat it, on X11 with `xdotool`:

```sh
cargo build --locked -p shard-ui --profile release-ui
tools/medir.sh --runs 5 --modes anim --no-usage
```
