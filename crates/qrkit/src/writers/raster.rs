//! Production rasterizer: a [`VectorScene`] to RGBA pixels via tiny-skia.
//!
//! Shared by the PNG writer, the terminal image protocols (kitty/iTerm2
//! payload both embed a PNG; sixel encodes the pixels directly), and the
//! end-to-end decode tests. Paints background, then items in scene order,
//! then the logo — the same order as every other writer.

use crate::scene::{Fill, FillRule, PathCmd, Rgba, Shape, VectorScene};
use crate::writers::common::linear_endpoints;
use tiny_skia::{
    Color, FillRule as SkFillRule, GradientStop, LinearGradient, Paint, Path, PathBuilder, Pixmap,
    RadialGradient, Rect, Shader, SpreadMode, Transform,
};

/// Longest pixmap side the rasterizer will produce.
///
/// Larger requests are scaled down to fit: a QR has no use for more, and an
/// unbounded request would try to allocate gigabytes (a version-40 code at
/// 256 px per module asks for a 47,000 × 47,000 image).
pub const MAX_SIDE_PX: u32 = 8192;

/// Pixmap side for a scene: never zero, never above [`MAX_SIDE_PX`].
///
/// When the requested resolution does not fit, the largest whole number of
/// pixels per module that does is used, so modules stay square. A scene of
/// a size that cannot be drawn at all counts as one module, so its caller
/// gets an empty pixmap of the resolution it asked for.
pub(crate) fn raster_side(scene_size: f32, px_per_module: u32) -> u32 {
    let modules = if (1.0..=MAX_SIDE_PX as f32).contains(&scene_size) {
        scene_size
    } else {
        1.0
    };
    let wanted = modules * px_per_module.clamp(1, MAX_SIDE_PX) as f32;
    if wanted <= MAX_SIDE_PX as f32 {
        wanted.ceil() as u32
    } else {
        // At least 1: `modules` is no larger than the cap.
        ((MAX_SIDE_PX as f32 / modules).floor() * modules).ceil() as u32
    }
}

/// Rasterize `scene` to a square pixmap with `px_per_module` pixels per
/// module unit, bounded by [`MAX_SIDE_PX`].
pub fn rasterize(scene: &VectorScene, px_per_module: u32) -> Pixmap {
    let px = raster_side(scene.size, px_per_module);
    let mut pm = Pixmap::new(px, px).expect("side is bounded by raster_side");
    // A size that is zero, negative or non-finite leaves nothing that can
    // be drawn to scale, and one wider than the cap could only be drawn
    // below a pixel per module. `render` never produces either, but the
    // scene's fields are public.
    if !(scene.size.is_finite() && scene.size > 0.0 && scene.size <= MAX_SIDE_PX as f32) {
        return pm;
    }
    let scale = px as f32 / scene.size;
    let ts = Transform::from_scale(scale, scale);

    if let Some(bg) = &scene.background {
        let mut pb = PathBuilder::new();
        pb.push_rect(Rect::from_xywh(0.0, 0.0, scene.size, scene.size).unwrap());
        let path = pb.finish().unwrap();
        pm.fill_path(
            &path,
            &paint(&Fill::Solid(Rgba::WHITE), scene),
            SkFillRule::Winding,
            ts,
            None,
        );
        pm.fill_path(&path, &paint(bg, scene), SkFillRule::Winding, ts, None);
    }
    for item in &scene.items {
        let path = scene_path(&item.shape);
        let rule = match item.fill_rule {
            FillRule::NonZero => SkFillRule::Winding,
            FillRule::EvenOdd => SkFillRule::EvenOdd,
        };
        pm.fill_path(&path, &paint(&item.fill, scene), rule, ts, None);
    }
    if let Some(img) = &scene.logo {
        if let Ok((w, h, rgba)) = crate::logo::decode_rgba(img.format, &img.bytes) {
            blend_logo(
                pm.data_mut(),
                px,
                (img.x * scale, img.y * scale, img.w * scale, img.h * scale),
                &rgba,
                w,
                h,
            );
        }
    }
    pm
}

/// Composite a straight-alpha RGBA8 logo over a premultiplied-RGBA8 canvas.
///
/// `rect` is the logo's placement in canvas pixels, `(x, y, w, h)`. The canvas is a square of `side` pixels. A
/// canvas pixel that lies over at most one source pixel takes that pixel's
/// colour, so small logos keep crisp edges; where the logo is shrunk, each
/// canvas pixel becomes the area-weighted average of the source pixels
/// beneath it, so thin strokes are not sampled away. Pixels the logo only
/// partly covers are blended in proportion. The loop runs once per canvas
/// pixel the logo covers, and does averaging work only when that pixel
/// spans more than one source pixel.
fn blend_logo(
    dst: &mut [u8],
    side: u32,
    rect: (f32, f32, f32, f32),
    src: &[u8],
    src_w: u32,
    src_h: u32,
) {
    let (x, y, w, h) = rect;
    if src_w == 0
        || src_h == 0
        || !(w.is_finite() && h.is_finite() && x.is_finite() && y.is_finite())
        || w <= 0.0
        || h <= 0.0
    {
        return;
    }
    if dst.len() != (side * side * 4) as usize {
        debug_assert!(false, "canvas is not a `side x side` RGBA8 buffer");
        return;
    }

    // Source span (from, to) covered by canvas pixel `d` along one axis,
    // clamped to the image.
    let span = |d: u32, origin: f32, extent: f32, size: f32| -> (f32, f32) {
        (
            ((d as f32 - origin) * size / extent).max(0.0),
            ((d as f32 + 1.0 - origin) * size / extent).min(size),
        )
    };
    let col_end = (x + w).ceil().clamp(0.0, side as f32) as u32;
    let row_end = (y + h).ceil().clamp(0.0, side as f32) as u32;
    let col_start = (x.floor().clamp(0.0, side as f32) as u32).min(col_end);
    let row_start = (y.floor().clamp(0.0, side as f32) as u32).min(row_end);

    for row in row_start..row_end {
        let (v0, v1) = span(row, y, h, src_h as f32);
        for col in col_start..col_end {
            let (u0, u1) = span(col, x, w, src_w as f32);
            if u1 <= u0 || v1 <= v0 {
                continue;
            }
            // The share of this canvas pixel the logo covers on each axis.
            let cover_x = (u1 - u0) * w / src_w as f32;
            let cover_y = (v1 - v0) * h / src_h as f32;
            // Premultiplied colour of the source area under this canvas pixel.
            let (mut pr, mut pg, mut pb, mut pa) = if u1 - u0 <= 1.0 && v1 - v0 <= 1.0 {
                let i = ((v0 as usize).min(src_h as usize - 1) * src_w as usize
                    + (u0 as usize).min(src_w as usize - 1))
                    * 4;
                let a = src[i + 3] as f32 / 255.0;
                (
                    src[i] as f32 * a,
                    src[i + 1] as f32 * a,
                    src[i + 2] as f32 * a,
                    src[i + 3] as f32,
                )
            } else {
                // Area-weighted average of every source pixel in the span.
                let (mut sr, mut sg, mut sb, mut sa, mut total) = (0.0, 0.0, 0.0, 0.0, 0.0);
                for sy in v0.floor() as usize..v1.ceil() as usize {
                    let wy = (sy as f32 + 1.0).min(v1) - (sy as f32).max(v0);
                    for sx in u0.floor() as usize..u1.ceil() as usize {
                        let wx = (sx as f32 + 1.0).min(u1) - (sx as f32).max(u0);
                        let weight = wx * wy;
                        let i = (sy * src_w as usize + sx) * 4;
                        let a = src[i + 3] as f32 / 255.0;
                        sr += src[i] as f32 * a * weight;
                        sg += src[i + 1] as f32 * a * weight;
                        sb += src[i + 2] as f32 * a * weight;
                        sa += src[i + 3] as f32 * weight;
                        total += weight;
                    }
                }
                (sr / total, sg / total, sb / total, sa / total)
            };
            // A canvas pixel the logo only partly covers takes that share.
            pa *= cover_x * cover_y;
            pr *= cover_x * cover_y;
            pg *= cover_x * cover_y;
            pb *= cover_x * cover_y;

            // Source-over, both sides premultiplied: dst = src + dst * (1 - a).
            let keep = 1.0 - pa / 255.0;
            let d = (row * side + col) as usize * 4;
            for (channel, value) in [pr, pg, pb, pa].into_iter().enumerate() {
                dst[d + channel] = (value + dst[d + channel] as f32 * keep).round() as u8;
            }
        }
    }
}

fn paint(fill: &Fill, scene: &VectorScene) -> Paint<'static> {
    let shader = match fill {
        Fill::Solid(c) => Shader::SolidColor(sk_color(c)),
        Fill::LinearGradient {
            from,
            to,
            angle_deg,
        } => {
            let ((x0, y0), (x1, y1)) = linear_endpoints(scene.size, *angle_deg);
            let stops = vec![
                GradientStop::new(0.0, sk_color(from)),
                GradientStop::new(1.0, sk_color(to)),
            ];
            LinearGradient::new(
                (x0, y0).into(),
                (x1, y1).into(),
                stops,
                SpreadMode::Pad,
                Transform::identity(),
            )
            .unwrap()
        }
        Fill::RadialGradient { from, to } => {
            let c = scene.size / 2.0;
            let stops = vec![
                GradientStop::new(0.0, sk_color(from)),
                GradientStop::new(1.0, sk_color(to)),
            ];
            RadialGradient::new(
                (c, c).into(),
                (c, c).into(),
                c,
                stops,
                SpreadMode::Pad,
                Transform::identity(),
            )
            .unwrap()
        }
    };
    Paint {
        shader,
        ..Default::default()
    }
}

fn sk_color(c: &Rgba) -> Color {
    Color::from_rgba(
        c.r as f32 / 255.0,
        c.g as f32 / 255.0,
        c.b as f32 / 255.0,
        c.a as f32 / 255.0,
    )
    .unwrap()
}

fn scene_path(shape: &Shape) -> Path {
    let mut pb = PathBuilder::new();
    for cmd in crate::render::to_path(shape) {
        match cmd {
            PathCmd::Move(x, y) => pb.move_to(x, y),
            PathCmd::Line(x, y) => pb.line_to(x, y),
            PathCmd::Cubic(c1x, c1y, c2x, c2y, x, y) => pb.cubic_to(c1x, c1y, c2x, c2y, x, y),
            PathCmd::Close => pb.close(),
        };
    }
    pb.finish().unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const BLACK: [u8; 4] = [0, 0, 0, 255];
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const BLACK_RGBA: Rgba = Rgba::BLACK;

    /// Opaque white (premultiplied) square canvas of `side` pixels.
    fn white(side: u32) -> Vec<u8> {
        vec![255; (side * side * 4) as usize]
    }

    /// Pixel `i` of a canvas, in row-major order.
    fn px(buf: &[u8], i: usize) -> [u8; 4] {
        let i = i * 4;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    }

    #[test]
    fn upscaled_logo_keeps_its_pixels() {
        let src: Vec<u8> = [RED, BLUE].concat();
        // A 4x4 canvas; the logo occupies its top two rows.
        let mut canvas = white(4);
        blend_logo(&mut canvas, 4, (0.0, 0.0, 4.0, 2.0), &src, 2, 1);
        assert_eq!(px(&canvas, 0), RED, "each source pixel becomes a 2x2 block");
        assert_eq!(px(&canvas, 1), RED);
        assert_eq!(px(&canvas, 2), BLUE);
        assert_eq!(px(&canvas, 3), BLUE);
        assert_eq!(px(&canvas, 4), RED);
        assert_eq!(px(&canvas, 7), BLUE);
        assert_eq!(px(&canvas, 8), WHITE, "below the logo: untouched");
    }

    #[test]
    fn shrunk_logo_averages_the_pixels_under_each_output_pixel() {
        // 4x4: one black pixel in the top-left corner, the rest white.
        let mut src = Vec::new();
        for i in 0..16 {
            src.extend_from_slice(if i == 0 { &BLACK } else { &WHITE });
        }
        let mut canvas = white(2);
        blend_logo(&mut canvas, 2, (0.0, 0.0, 2.0, 2.0), &src, 4, 4);
        // The top-left output pixel covers black + 3 whites: (0 + 3 * 255) / 4.
        assert_eq!(px(&canvas, 0), [191, 191, 191, 255]);
        assert_eq!(px(&canvas, 3), WHITE);
    }

    #[test]
    fn a_thin_stroke_survives_being_shrunk() {
        // 8x8 with a one-pixel black column; shrunk 4x it must still show up
        // as a 25% tint rather than being sampled away.
        let mut src = Vec::new();
        for _ in 0..8 {
            for col in 0..8 {
                src.extend_from_slice(if col == 3 { &BLACK } else { &WHITE });
            }
        }
        let mut canvas = white(2);
        blend_logo(&mut canvas, 2, (0.0, 0.0, 2.0, 2.0), &src, 8, 8);
        assert_eq!(px(&canvas, 0), [191, 191, 191, 255]);
        assert_eq!(px(&canvas, 1), WHITE);
    }

    #[test]
    fn translucent_logo_blends_over_the_canvas() {
        let src = [255, 0, 0, 128];
        let mut canvas = white(1);
        blend_logo(&mut canvas, 1, (0.0, 0.0, 1.0, 1.0), &src, 1, 1);
        assert_eq!(px(&canvas, 0), [255, 127, 127, 255]);
    }

    #[test]
    fn partly_covered_canvas_pixels_take_only_that_share() {
        // The logo covers the left half of the first canvas pixel.
        let mut canvas = white(2);
        blend_logo(&mut canvas, 2, (0.0, 0.0, 0.5, 1.0), &BLACK, 1, 1);
        assert_eq!(px(&canvas, 0), [128, 128, 128, 255]);
        assert_eq!(px(&canvas, 1), WHITE, "outside the logo: untouched");
    }

    #[test]
    fn a_logo_hanging_over_the_canvas_edge_is_clipped() {
        // Centred exactly on the canvas corner, so the first canvas pixel is
        // half covered on each axis: a 25% tint of black.
        let mut canvas = white(2);
        blend_logo(&mut canvas, 2, (-0.5, -0.5, 1.0, 1.0), &BLACK, 1, 1);
        assert_eq!(px(&canvas, 0), [191, 191, 191, 255]);
        assert_eq!(px(&canvas, 1), WHITE);
        assert_eq!(px(&canvas, 2), WHITE);
    }

    #[test]
    fn degenerate_logo_rectangles_are_ignored() {
        for rect in [
            (f32::NAN, 0.0, 1.0, 1.0),
            (0.0, 0.0, 0.0, 1.0),
            (0.0, 0.0, -1.0, 1.0),
            (0.0, 0.0, f32::INFINITY, 1.0),
        ] {
            let mut canvas = white(2);
            blend_logo(&mut canvas, 2, rect, &BLACK, 1, 1);
            assert_eq!(canvas, white(2), "rect {rect:?} must be a no-op");
        }
        // A logo with no pixels is a no-op too.
        let mut canvas = white(2);
        blend_logo(&mut canvas, 2, (0.0, 0.0, 2.0, 2.0), &[], 0, 0);
        assert_eq!(canvas, white(2));
    }

    #[test]
    fn raster_side_is_bounded_and_never_zero() {
        assert_eq!(raster_side(29.0, 24), 696, "ordinary request is unchanged");
        assert_eq!(
            raster_side(29.0, 0),
            29,
            "zero px per module falls back to 1"
        );
        assert_eq!(raster_side(29.0, 256), 7424, "still within the cap");
        assert_eq!(
            raster_side(185.0, 256),
            8140,
            "too large: 44 px per module fits"
        );
        assert_eq!(
            raster_side(f32::MAX, 24),
            24,
            "a size that cannot be drawn: 1 module"
        );
        assert_eq!(
            raster_side(MAX_SIDE_PX as f32 + 1.0, 24),
            24,
            "wider than the cap: 1 module"
        );
        assert_eq!(raster_side(f32::NAN, 24), 24, "non-finite size: 1 module");
        assert!(raster_side(f32::NAN, u32::MAX) <= MAX_SIDE_PX);
    }

    #[test]
    fn a_scene_with_an_unusable_size_renders_empty() {
        // `VectorScene` has public fields, so a hand-built scene can have a
        // size that is zero, negative or NaN — or simply enormous. The
        // rasterizer must not panic on any of them: there is nothing that
        // could be drawn to scale.
        for size in [
            0.0,
            -5.0,
            f32::NAN,
            f32::INFINITY,
            f32::MAX,
            MAX_SIDE_PX as f32 + 1.0,
        ] {
            let scene = VectorScene {
                size,
                background: Some(Fill::Solid(BLACK_RGBA)),
                items: vec![crate::scene::SceneItem {
                    shape: Shape::Rect {
                        x: 0.0,
                        y: 0.0,
                        w: 1.0,
                        h: 1.0,
                    },
                    fill: Fill::Solid(BLACK_RGBA),
                    fill_rule: FillRule::NonZero,
                }],
                logo: None,
            };
            let pm = rasterize(&scene, 8);
            assert_eq!((pm.width(), pm.height()), (8, 8), "size {size}");
            assert!(
                pm.data().iter().all(|&b| b == 0),
                "nothing is painted for size {size}"
            );
        }
    }

    #[test]
    fn rasterize_survives_a_zero_resolution() {
        let img = crate::builder::QrBuilder::new(crate::content::Content::Text("x".into()))
            .unwrap()
            .build()
            .unwrap();
        let png = crate::writers::png::write(&img.scene, 0);
        assert!(
            png.starts_with(b"\x89PNG"),
            "px_per_module = 0 must not panic"
        );
    }
}
