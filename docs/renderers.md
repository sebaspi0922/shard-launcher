# Slint renderer: software, femtovg or Skia (step 1b, 2026-12-04)

**Decision: the software renderer stays as the default.** On the real GPU (RTX 4070 at 144 Hz) all three
renderers scroll without dropping frames, and software paints the new page as fast as Skia or sooner, and about
6 times sooner than femtovg, with a third of the RAM. `SLINT_BACKEND` still forces any of them
(`winit-femtovg`, `winit-skia`, `winit-software`); the release build does not include Skia.

## How it was measured

Tools in `tools/medir-renderers/`: `preparar.sh` builds an instrumented copy (time of each
render, route change and an input driver with Slint events), `medir.sh` runs the sequence and
`resumen.py` computes p50/p95. The sequence is the same on both machines: go to Instancias (17 instances), 6
wheel steps down and 10 up as warm-up, 4 × (12 down + 12 up) at 50 ms per step
and 12 × (Inicio → Instancias) with 250 ms between clicks. 4 runs per renderer and size, with the order rotated.

| | Bash (2026-12-02) | Sebas's PC (2026-12-04) |
|---|---|---|
| GPU | none: OpenGL on CPU (llvmpipe) | RTX 4070, NVIDIA driver 620.85 |
| Compositor | Xvnc, X11, 59.81 Hz | Weston 15 headless with GL on the GPU, 144 Hz, native Wayland |
| Window | 1120×640, scale 1 | typical 1680×960 and maximized 1920×1080 physical (`SLINT_SCALE_FACTOR=1.5`, like his screen) |
| Input | xdotool | Slint events (`bench_driver.rs`), same steps and pauses |

On the PC a separate headless Weston was used because Sebas's session was not open (login screen).
It uses the same GPU and the same EGL/Wayland path as a real session, but it does not present on the monitor: the
144 Hz rate comes from the Weston timer (test EGL client: 144.4 fps). With GL, `draw` includes the
swap wait (it comes out fixed at ~5.0 ms), so for scrolling the figure that counts is the interval between frames.

## Criterion (fixed before measuring on the PC)

- A renderer meets 144 Hz at a size if, in the scroll, `draw` p95 ≤ 6.9 ms and interval p95 ≤ 10.4 ms
  (1.5 periods: at p95 no frame is lost).
- Among those that meet it at both sizes, the one with the lowest p50 of "click → end of the first render of the
  new page" wins. If the difference with software is < 1 ms, software wins (it does not depend on OpenGL).
- Skia could only be the default if it improves on femtovg by ≥ 20 %, because it adds a large native
  dependency to the build.
- If none meets it, the one with the lowest p95 interval when maximized wins.

## Results (p50 / p95 in ms; all runs together)

| Machine, window | Renderer | Scroll: render | Scroll: between frames | Page: first render | Page: click → end of render | Max RAM |
|---|---|---|---|---|---|---|
| Bash, 1120×640 | software | 4.84 / 7.39 | 16.42 / 19.18 | 3.91 / 8.66 | 13.76 / 18.37 | — |
| Bash, 1120×640 | femtovg (llvmpipe) | 9.69 / 11.90 | 16.17 / 18.58 | 32.69 / 40.73 | 38.51 / 47.20 | — |
| PC, typical | software | 4.11 / 4.34 | 6.95 / 7.20 | 6.20 / 6.63 | **7.73** / 9.03 | 93 MB |
| PC, typical | femtovg | 5.01 / 5.03 | 6.94 / 6.96 | 42.60 / 51.05 | 44.40 / 52.86 | 299 MB |
| PC, typical | Skia (OpenGL) | 5.01 / 5.03 | 6.94 / 6.96 | 7.33 / 9.55 | 8.53 / 10.88 | 268 MB |
| PC, maximized | software | 5.29 / 5.62 | 6.95 / 7.24 | 7.83 / 8.48 | **8.58** / 10.05 | 94 MB |
| PC, maximized | femtovg | 5.01 / 5.03 | 6.94 / 6.96 | 53.56 / 59.27 | 55.26 / 60.90 | 297 MB |
| PC, maximized | Skia (OpenGL) | 5.01 / 5.02 | 6.94 / 6.96 | 7.75 / 10.19 | 9.26 / 11.80 | 260 MB |


Both sizes together, "click → end of render" p50: software 8.26, Skia 8.71, femtovg 50.51.
Max RAM = VmHWM of the process at the end (median of 4).

## Reading

- Scroll: all three meet it at both sizes (interval p95 ≤ 7.24 ms, budget 6.94 ms).
- Page change: femtovg takes 44–55 ms (≈ 6–8 frames lost at 144 Hz each time). This is what is most noticeable
  as a stutter; it already happened on Bash (39 ms) and does not improve with the real GPU, so it is not a drawing cost. It was not
  profiled; the hypothesis is the texture upload (images and glyphs) of the new page.
- Software and Skia tie (difference 0.45 ms < 1 ms), and Skia triples the RAM and adds a native
  dependency to the build. Software wins.
- With GL, on exit under Wayland, femtovg and Skia hit SIGSEGV in the smithay clipboard thread
  (`wl_display_read_events` after closing the connection). It does not affect the measurement; noted here.

If someone forces `SLINT_BACKEND=winit-femtovg` to make the UI feel smoother, the effect is the opposite
when changing page.
