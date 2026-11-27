//! Sixel output (DEC sixel graphics, ISO 8613-6 image compression).
//!
//! Pixels are quantized to ≤256 colors (uniform 8×8×4 RGB buckets — QR
//! scenes are few-colored, gradients included) and emitted as six-row
//! bands of sixel characters with RLE compression. Sixel has no alpha, so
//! translucent pixels composite over white. Terminals: xterm (`-ti
//! vt340`), foot, WezTerm, mintty, Windows Terminal (1.22+), others.

use super::raster::rasterize;
use crate::scene::VectorScene;
use std::fmt::Write as _;

/// Encode a scene as sixel graphics at `px_per_module`.
pub fn write(scene: &VectorScene, px_per_module: u32) -> Vec<u8> {
    let pm = rasterize(scene, px_per_module);
    // Demultiply (tiny-skia stores premultiplied) and composite over white.
    let opaque: Vec<u8> = pm
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply(); // ColorU8: straight u8 components
            let a = c.alpha() as f32 / 255.0;
            let over = |v: u8| ((v as f32 / 255.0 * a + (1.0 - a)) * 255.0).round() as u8;
            [over(c.red()), over(c.green()), over(c.blue()), 255]
        })
        .collect();
    encode(&opaque, pm.width() as usize, pm.height() as usize)
}

/// Quantize `rgba` (w×h, row-major, straight alpha) and encode as a sixel
/// byte stream.
pub fn encode(rgba: &[u8], w: usize, h: usize) -> Vec<u8> {
    // ---- quantize: 256 uniform RGB buckets (8 red x 8 green x 4 blue) ----
    let bucket = |p: &[u8]| -> usize {
        ((p[0] as usize >> 5) << 5) | ((p[1] as usize >> 5) << 2) | (p[2] as usize >> 6)
    };
    // Pixels map to dense color ids; each id also accumulates the sum of
    // the colors assigned to it.
    let mut bucket_id = [u16::MAX; 256];
    let mut sums: Vec<[u64; 4]> = Vec::new(); // r, g, b, count
    let mut idx = vec![0u16; w * h];
    for (i, p) in rgba.chunks_exact(4).enumerate() {
        let b = bucket(p);
        let id = if bucket_id[b] == u16::MAX {
            bucket_id[b] = sums.len() as u16;
            sums.push([0; 4]);
            bucket_id[b]
        } else {
            bucket_id[b]
        };
        let sum = &mut sums[id as usize];
        sum[0] += u64::from(p[0]);
        sum[1] += u64::from(p[1]);
        sum[2] += u64::from(p[2]);
        sum[3] += 1;
        idx[i] = id;
    }
    // A bucket is represented by the mean of its own pixels rather than the
    // bucket's centre, so the colors that matter come out exactly right:
    // pure white stays white and pure black stays black.
    let palette: Vec<(u8, u8, u8)> = sums
        .into_iter()
        .map(|[r, g, b, n]| {
            let mean = |v: u64| ((v + n / 2) / n) as u8;
            (mean(r), mean(g), mean(b))
        })
        .collect();

    let mut out = String::new();
    let _ = write!(out, "\x1bPq\"1;1;{w};{h}");
    // Color definitions: #id;2;R;G;B on the 0..100 sixel scale.
    for (i, &(r, g, b)) in palette.iter().enumerate() {
        let s = |v: u8| v as u32 * 100 / 255;
        let _ = write!(out, "#{i};2;{};{};{}", s(r), s(g), s(b));
    }
    // ---- six-row bands ----
    // One linear pass per band: collect which color ids are present.
    let mut y0 = 0;
    while y0 < h {
        let rows = (h - y0).min(6);
        let mut present = vec![false; palette.len()];
        for y in y0..y0 + rows {
            for x in 0..w {
                present[idx[y * w + x] as usize] = true;
            }
        }
        let mut first_color = true;
        for (id, here) in present.iter().enumerate() {
            if !*here {
                continue;
            }
            let id = id as u16;
            if first_color {
                first_color = false;
            } else {
                out.push('$'); // carriage return within the band
            }
            let _ = write!(out, "#{id}");
            let mut x = 0;
            while x < w {
                // Bits: which rows of this column carry the color.
                let mut bits = 0u8;
                for r in 0..rows {
                    if idx[(y0 + r) * w + x] == id {
                        bits |= 1 << r;
                    }
                }
                // RLE: count the run of identical columns (all rows equal).
                let mut run = 1;
                while x + run < w {
                    let mut same = true;
                    for r in 0..rows {
                        if (idx[(y0 + r) * w + x + run] == id) != (bits & (1 << r) != 0) {
                            same = false;
                            break;
                        }
                    }
                    if !same {
                        break;
                    }
                    run += 1;
                }
                if run > 3 {
                    let _ = write!(out, "!{run}");
                }
                out.push(char::from_u32(0x3f + bits as u32).unwrap());
                x += run;
            }
        }
        out.push('-'); // next band
        y0 += 6;
    }
    out.push_str("\x1b\\");
    out.into_bytes()
}
