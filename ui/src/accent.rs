//! Accent extracted from a background image (`app/lib/ui/theme/accent.dart`):
//! the image at 96 px wide, a 128-color Celebi quantizer and
//! Material scoring. Wu, k-means and the scaling are copied from Dart/Skia
//! because `material-colors` rounds differently and picks another color; from that
//! crate only Lab/Hct and `Score` are used, which give the same as Dart.

use std::path::Path;

use material_colors::color::{Lab, Rgb};
use material_colors::quantize::{PointProvider, PointProviderLab, QuantizerResult};
use material_colors::score::Score;

use crate::art::DartRandom;

mod wu;

type IndexMap<K, V> = indexmap::IndexMap<K, V, std::hash::BuildHasherDefault<ahash::AHasher>>;

/// `accentFromPixels`: dominant "nice" color of some ARGB pixels. `None`
/// if the image has no useful color. Alpha matters: Wu only counts the
/// opaque ones and k-means separates equal colors with different alpha.
pub fn from_pixels(pixels: &[u32]) -> Option<u32> {
    if pixels.is_empty() {
        return None;
    }
    let result = celebi(pixels, 128);
    let best = *Score::score(&result.color_to_count, None, Some(Rgb::from_u32(0)), None).first()?;
    let argb = ((best.red as u32) << 16) | ((best.green as u32) << 8) | best.blue as u32;
    if argb == 0 {
        None
    } else {
        Some(0xFF00_0000 | argb)
    }
}

/// material_color_utilities' (Dart) `QuantizerCelebi`: Wu for the
/// initial centers and weighted k-means. `material-colors` ships its own
/// k-means with 10 iterations and Java's random generator; Dart's
/// does 5 and uses Dart's `Random`, and that changes the chosen color.
fn celebi(pixels: &[u32], max_colors: usize) -> QuantizerResult {
    wsmeans(pixels, max_colors, &wu::quantize(pixels, max_colors))
}

/// `QuantizerWsmeans.quantize` de Dart (5 iteraciones).
fn wsmeans(input: &[u32], max_colors: usize, starting: &[Rgb]) -> QuantizerResult {
    let mut pixel_to_count: IndexMap<u32, u32> = IndexMap::default();
    let mut points: Vec<Lab> = vec![];
    for p in input {
        let c = pixel_to_count.entry(*p).or_insert(0);
        *c += 1;
        if *c == 1 {
            points.push(PointProviderLab::lab_from_int(&Rgb::from_u32(*p)));
        }
    }
    let counts: Vec<u32> = pixel_to_count.values().copied().collect();
    let point_count = points.len();
    let cluster_count = max_colors.min(point_count);
    let mut clusters: Vec<Lab> = starting
        .iter()
        .map(PointProviderLab::lab_from_int)
        .collect();
    if cluster_count > clusters.len() {
        let mut random = DartRandom::new(0x42688);
        let mut indices: Vec<usize> = vec![];
        for _ in 0..cluster_count - clusters.len() {
            let mut index = random.next_int(point_count as u32) as usize;
            while indices.contains(&index) {
                index = random.next_int(point_count as u32) as usize;
            }
            indices.push(index);
        }
        clusters.extend(indices.into_iter().map(|i| points[i]));
    }
    let mut cluster_indices: Vec<usize> =
        (0..point_count).map(|i| i % cluster_count.max(1)).collect();
    // Matrix of distances between centers that persists across iterations and
    // is sorted by rows in place, as in Dart: afterwards the comparison is with
    // the j-th smallest (not with the center j's) and the cell's own entry carries
    // an old value. Copied as is to pick the same color.
    let mut sorted = vec![vec![0f64; cluster_count]; cluster_count];
    let mut sums = vec![0u32; cluster_count];
    for iteration in 0..5 {
        for i in 0..cluster_count {
            for j in i + 1..cluster_count {
                let d = PointProviderLab::distance(&clusters[i], &clusters[j]);
                sorted[j][i] = d;
                sorted[i][j] = d;
            }
            sorted[i].sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        }
        let mut moved = 0;
        for i in 0..point_count {
            let prev = cluster_indices[i];
            let prev_d = PointProviderLab::distance(&points[i], &clusters[prev]);
            let mut min = prev_d;
            let mut best = None;
            for j in 0..cluster_count {
                if sorted[prev][j] >= 4.0 * prev_d {
                    continue;
                }
                let d = PointProviderLab::distance(&points[i], &clusters[j]);
                if d < min {
                    min = d;
                    best = Some(j);
                }
            }
            if let Some(j) = best {
                moved += 1;
                cluster_indices[i] = j;
            }
        }
        if moved == 0 && iteration > 0 {
            break;
        }
        let mut acc = vec![[0f64; 3]; cluster_count];
        sums.iter_mut().for_each(|s| *s = 0);
        for i in 0..point_count {
            let (c, n) = (cluster_indices[i], counts[i]);
            sums[c] += n;
            acc[c][0] += points[i].l * n as f64;
            acc[c][1] += points[i].a * n as f64;
            acc[c][2] += points[i].b * n as f64;
        }
        for i in 0..cluster_count {
            let n = sums[i] as f64;
            clusters[i] = if sums[i] == 0 {
                Lab::new(0.0, 0.0, 0.0)
            } else {
                Lab::new(acc[i][0] / n, acc[i][1] / n, acc[i][2] / n)
            };
        }
    }
    let mut color_to_count: IndexMap<Rgb, u32> = IndexMap::default();
    for i in 0..cluster_count {
        if sums[i] == 0 {
            continue;
        }
        let rgb = PointProviderLab::lab_to_int(&clusters[i]);
        color_to_count.entry(rgb).or_insert(sums[i]);
    }
    QuantizerResult {
        color_to_count,
        input_pixel_to_cluster_pixel: IndexMap::default(),
    }
}

/// `accentFromImageBytes`: the image at 96 px wide (proportional height),
/// without the almost transparent pixels. As in Flutter, the colors come out
/// premultiplied by alpha (`toByteData(rawRgba)`) and the scaling is done
/// on premultiplied pixels.
pub fn from_image(img: &image::DynamicImage) -> Option<u32> {
    let w = 96u32;
    let h = ((img.height() as f64 * w as f64 / img.width().max(1) as f64).round() as u32).max(1);
    let mut premul = img.to_rgba8();
    for p in premul.pixels_mut() {
        let a = p[3] as u32;
        for k in 0..3 {
            p[k] = ((p[k] as u32 * a + 127) / 255) as u8;
        }
    }
    let pixels: Vec<u32> = resize_skia(&premul, w, h)
        .into_iter()
        .filter(|p| p >> 24 >= 128)
        .collect();
    from_pixels(&pixels)
}

/// Scaling of `instantiateImageCodec(targetWidth:)`: Skia's
/// `bilerp_clamp_8888` without mipmaps, in f32 and with the same order of operations (no
/// FMA), and round-half-to-even (`cvtps`). That way the bytes come out identical to
/// Flutter's; with any other filter a few pixels change and, with
/// them, the accent.
fn resize_skia(src: &image::RgbaImage, w: u32, h: u32) -> Vec<u32> {
    let (sw, sh) = (src.width() as f32, src.height() as f32);
    let fract = |v: f32| v - v.floor();
    let mut out = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let cx = (x as f32 + 0.5) * (sw / w as f32);
            let cy = (y as f32 + 0.5) * (sh / h as f32);
            let (fx, fy) = (fract(cx + 0.5), fract(cy + 0.5));
            let mut acc = [0f32; 4];
            for py in [-0.5f32, 0.5] {
                for px in [-0.5f32, 0.5] {
                    let p = src.get_pixel(
                        (cx + px).clamp(0.0, sw - 1.0) as u32,
                        (cy + py).clamp(0.0, sh - 1.0) as u32,
                    );
                    let area =
                        if px > 0.0 { fx } else { 1.0 - fx } * if py > 0.0 { fy } else { 1.0 - fy };
                    for k in 0..4 {
                        acc[k] += p[k] as f32 * (1.0 / 255.0) * area;
                    }
                }
            }
            let [r, g, b, a] = acc.map(|v| (v.clamp(0.0, 1.0) * 255.0).round_ties_even() as u8);
            out.push(u32::from_be_bytes([a, r, g, b]));
        }
    }
    out
}

pub fn from_path(path: &Path) -> Option<u32> {
    let img = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    from_image(&img)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    /// What Flutter gives (`tools/paridad/flutter/accent_ref_test.dart`) with
    /// these images (copies of `app/test` in `ui/tests/data`).
    const FLUTTER: [(&str, u32); 6] = [
        ("icons/complementary-reimagined.png", 0xFFBB9199),
        ("icons/fabulously-optimized.png", 0xFFDBCEB3),
        ("icons/terralith.png", 0xFF8FB6E2),
        ("icons/journeymap.png", 0xFF3FD91E),
        ("goldens/home_style_landscape_es.png", 0xFF7F5115),
        ("goldens/home_style_aurora_es.png", 0xFF27CE94),
    ];

    #[test]
    fn mismo_acento_que_flutter() {
        let data = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data");
        let mut wrong = vec![];
        for (path, want) in FLUTTER {
            let got = super::from_path(&data.join(path));
            if got != Some(want) {
                wrong.push(format!("{path}: {got:08X?} ≠ {want:08X}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn sin_pixeles_no_hay_acento() {
        assert_eq!(super::from_pixels(&[]), None);
    }
}
