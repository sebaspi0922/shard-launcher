# Performance

How fast the launcher opens and how much memory it uses, measured with [`tools/medir.sh`](../tools/medir.sh). It is the launcher alone, with no game running.

| | Median of 5 runs | Lowest and highest |
|---|---:|---:|
| From starting the program to seeing its window | 84 ms | 83 to 89 ms |
| Memory after 10 seconds (RSS) | 53.9 MiB (57 MB) | 53.2 to 54.3 MiB |
| CPU while idle, seconds 10 to 20 | 0 % of one core | 0 to 0.4 % |

- **Date and version:** 23 December 2026, the published `Shard-0.2.0-beta.3-linux-x86_64.tar.gz`. A build of that day's `main` (`f618c7c`, `release-ui` profile) gave 74 ms and 53.5 MiB.
- **Machine:** a Linux cloud machine with an Intel Xeon at 2.1 GHz (4 threads), 15 GB of RAM and no graphics card. The screen was virtual (Xvfb, 1280×800).
- **What was open:** **Home**, with the 5 sample instances of `shard-ui --seed` and no account.
- **What it doesn't tell:** the program's files were already in the system's cache, so the first start after turning the computer on takes longer. The AppImage also has to mount itself. Windows, macOS and larger libraries were not measured.

To repeat it, on X11 with `xdotool`:

```sh
tools/medir.sh --slint path/to/shard-ui --runs 5 --modes anim --no-usage
```
