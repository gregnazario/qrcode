//! Format gates: render the SVG, PDF and EPS files this library writes with
//! software that is not this library, then decode them.
//!
//! `e2e_decode` rasterizes scenes with qrkit's own rasterizer. That proves the
//! matrix and the geometry, but nothing about the files: a writer can leave a
//! gradient unpainted, or embed an image in a colour space the viewer draws
//! blank, and still pass. So these tests hand the real files to independent
//! renderers — resvg for SVG, hayro for PDF, Ghostscript for EPS where it is
//! installed — and check what was actually drawn: that it decodes, and that
//! the colours are the ones that were asked for.

mod common;

use std::io::Write;
use std::process::{Command, Stdio};

use qrkit::builder::{QrBuilder, QrImage};
use qrkit::content::Content;
use qrkit::logo::LogoConfig;
use qrkit::scene::{EmbeddedImage, Fill, Rgba, VectorScene};
use qrkit::style::{Ecc, EyeShape, ModuleShape, StyleConfig};

const PAYLOAD: &str = "https://example.com/gate";
/// The margin every scene here asks for, in modules.
const MARGIN: f32 = 4.0;
/// Side length the files are rendered to, in pixels.
const PX: u32 = 600;
/// How far a sampled colour may sit from the one asked for, on 0..=255.
const TOLERANCE: f32 = 6.0;
/// The same for logos, which are scaled up from very few pixels: a renderer
/// that interpolates blends neighbouring columns into any sample. The errors
/// this gate is for — a blank image, a colour space read wrong, transparency
/// ignored — are all far larger than this.
const LOGO_TOLERANCE: f32 = 40.0;

// ---------------------------------------------------------------- rendering

/// An RGBA8 bitmap of a whole page as an independent renderer produced it,
/// straight alpha, (0, 0) at the top left.
struct Raster {
    w: usize,
    h: usize,
    rgba: Vec<u8>,
}

impl Raster {
    /// Scene units per pixel; every page here is square and covers the scene.
    fn scale(&self, scene: &VectorScene) -> f32 {
        self.w as f32 / scene.size
    }

    /// Mean colour of the pixels whose centres lie within `radius` scene
    /// units of (`x`, `y`), so one anti-aliased edge pixel cannot decide a
    /// sample. Transparent pixels contribute nothing to the colour.
    fn colour_at(&self, scale: f32, x: f32, y: f32, radius: f32) -> [f32; 4] {
        let (cx, cy) = (x * scale, y * scale);
        let reach = radius * scale;
        let span = |c: f32| {
            let lo = (c - reach).floor().max(0.0) as usize;
            let hi = (c + reach).ceil().min(self.w as f32) as usize;
            lo..hi
        };
        let (mut sum, mut weight) = ([0.0f32; 4], 0.0f32);
        for py in span(cy) {
            for px in span(cx) {
                let dx = px as f32 + 0.5 - cx;
                let dy = py as f32 + 0.5 - cy;
                if dx * dx + dy * dy > reach * reach {
                    continue;
                }
                let p = self.pixel(px, py).map(|v| v as f32);
                // Premultiplied, on 0..=255 like alpha itself.
                for c in 0..3 {
                    sum[c] += p[c] * p[3] / 255.0;
                }
                sum[3] += p[3];
                weight += 1.0;
            }
        }
        assert!(weight > 0.0, "sample at ({x}, {y}) covers no pixels");
        let mut mean = [0.0f32; 4];
        for c in 0..3 {
            // Straight alpha: the colour of the paint, however transparent.
            mean[c] = if sum[3] > 0.0 {
                sum[c] * 255.0 / sum[3]
            } else {
                0.0
            };
        }
        mean[3] = sum[3] / weight;
        mean
    }

    /// A colour as it looks on paper: over white, with the alpha dropped.
    fn on_white(colour: [f32; 4]) -> [f32; 3] {
        let a = colour[3] / 255.0;
        [
            colour[0] * a + 255.0 * (1.0 - a),
            colour[1] * a + 255.0 * (1.0 - a),
            colour[2] * a + 255.0 * (1.0 - a),
        ]
    }

    /// Colour at a point of the logo's placement rect, as fractions of its
    /// width and height.
    fn logo_colour(&self, scale: f32, logo: &EmbeddedImage, fx: f32, fy: f32) -> [f32; 4] {
        self.colour_at(
            scale,
            logo.x + logo.w * fx,
            logo.y + logo.h * fy,
            logo.w * 0.02,
        )
    }

    fn pixel(&self, x: usize, y: usize) -> [u8; 4] {
        let i = (y * self.w + x) * 4;
        self.rgba[i..i + 4].try_into().unwrap()
    }

    fn from_png(png: &[u8]) -> Raster {
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .unwrap();
        let mut buf = vec![
            0;
            reader
                .output_buffer_size()
                .expect("the image fits in memory")
        ];
        let info = reader.next_frame(&mut buf).unwrap();
        let channels = match info.color_type {
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
            other => panic!("unexpected PNG colour type {other:?}"),
        };
        let rgba = buf[..(info.width * info.height) as usize * channels]
            .chunks_exact(channels)
            .flat_map(|p| match channels {
                3 => [p[0], p[1], p[2], 255],
                _ => [p[0], p[1], p[2], p[3]],
            })
            .collect();
        Raster {
            w: info.width as usize,
            h: info.height as usize,
            rgba,
        }
    }

    /// Rec.601 luminance with transparent areas read as the white a scanner
    /// would see behind a transparent file.
    /// Whether every pixel is fully opaque.
    fn is_opaque(&self) -> bool {
        self.rgba.chunks_exact(4).all(|p| p[3] == 255)
    }

    fn greyscale(&self) -> (usize, usize, Vec<u8>) {
        let gray = self
            .rgba
            .chunks_exact(4)
            .map(|p| {
                let a = p[3] as f32 / 255.0;
                let over_white = |c: u8| c as f32 * a + 255.0 * (1.0 - a);
                (0.299 * over_white(p[0]) + 0.587 * over_white(p[1]) + 0.114 * over_white(p[2]))
                    as u8
            })
            .collect();
        (self.w, self.h, gray)
    }
}

fn render_svg(svg: &[u8], scene: &VectorScene) -> Raster {
    let tree = resvg::usvg::Tree::from_data(svg, &resvg::usvg::Options::default())
        .expect("the SVG does not parse");
    let size = tree.size();
    assert_eq!(
        (size.width(), size.height()),
        (scene.size, scene.size),
        "the SVG's size differs from the scene's"
    );
    let scale = PX as f32 / scene.size;
    let side = (scene.size * scale).round() as u32;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(side, side).unwrap();
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let mut rgba = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        for x in 0..side {
            rgba.extend_from_slice(&straight(pixmap.pixel(x, y).unwrap()));
        }
    }
    Raster {
        w: side as usize,
        h: side as usize,
        rgba,
    }
}

/// resvg hands out premultiplied colour; everything here wants straight alpha.
fn straight(c: resvg::tiny_skia::PremultipliedColorU8) -> [u8; 4] {
    let c = c.demultiply();
    [c.red(), c.green(), c.blue(), c.alpha()]
}

fn render_pdf(pdf: &[u8], scene: &VectorScene) -> Raster {
    use hayro::hayro_interpret::InterpreterSettings;
    use hayro::hayro_syntax::Pdf;
    use hayro::vello_cpu::peniko::Color;

    let document = Pdf::new(pdf.to_vec()).expect("the PDF does not parse");
    let page = &document.pages()[0];
    // A PDF page is opaque: what has no paint shows the paper.
    let pixmap = hayro::render(
        page,
        &hayro::RenderCache::new(),
        &InterpreterSettings::default(),
        &hayro::RenderSettings::default(),
        &hayro::PixmapSettings {
            x_scale: PX as f32 / scene.size,
            y_scale: PX as f32 / scene.size,
            bg_color: Color::WHITE,
        },
    );
    let (w, h) = (pixmap.width() as usize, pixmap.height() as usize);
    Raster {
        w,
        h,
        rgba: pixmap
            .data()
            .iter()
            .flat_map(|p| [p.r, p.g, p.b, p.a])
            .collect(),
    }
}

/// Ghostscript reads the file from stdin and writes a PNG to stdout, so no
/// temporary files are needed. `None` when Ghostscript is not installed.
fn render_eps(eps: &[u8]) -> Option<Raster> {
    let page_flag = format!("-g{PX}x{PX}");
    let mut child = Command::new("gs")
        .args([
            "-q",
            "-dNOPAUSE",
            "-dBATCH",
            "-dSAFER",
            // Draw the bounding box, scaled to fit a PX x PX page.
            "-dEPSCrop",
            "-dEPSFitPage",
            page_flag.as_str(),
            "-sDEVICE=png16m",
            "-sOutputFile=%stdout",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    // Writing from another thread: the pipe is small and the renderer does
    // not read it to the end before it starts writing its output.
    let mut stdin = child.stdin.take().unwrap();
    let bytes = eps.to_vec();
    let writer = std::thread::spawn(move || stdin.write_all(&bytes));
    let out = child.wait_with_output().unwrap();
    writer
        .join()
        .unwrap()
        .expect("could not send the EPS to Ghostscript");
    assert!(
        out.status.success(),
        "Ghostscript rejected the EPS:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Some(Raster::from_png(&out.stdout))
}

/// Everything the library can produce for a scene: the raster writer's own
/// pixels, then the SVG, PDF and EPS files as independent renderers draw
/// them.
///
/// EPS is left out when Ghostscript is not installed — except in CI, where
/// it is installed and a missing gate is a failure rather than a silent gap.
fn renderings(scene: &VectorScene) -> Vec<(&'static str, Raster)> {
    let per_module = (PX as f32 / scene.size).ceil() as u32;
    let pixmap = qrkit::writers::raster::rasterize(scene, per_module);
    let (w, h) = (pixmap.width() as usize, pixmap.height() as usize);
    let rgba = pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            // The rasterizer hands out premultiplied colour; a logo has
            // already been blended with what is underneath, as in any PNG.
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    let mut rendered = vec![
        ("PNG", Raster { w, h, rgba }),
        ("SVG", render_svg(&qrkit::writers::svg::write(scene), scene)),
        ("PDF", render_pdf(&qrkit::writers::pdf::write(scene), scene)),
    ];
    match render_eps(&qrkit::writers::eps::write(scene)) {
        Some(raster) => rendered.push(("EPS", raster)),
        None if std::env::var_os("CI").is_some() => {
            panic!("the EPS files cannot be checked: Ghostscript is not installed")
        }
        None => {
            eprintln!("note: Ghostscript is not installed, the EPS files are not being checked")
        }
    }
    rendered
}

// ------------------------------------------------------------------- scenes

fn rgb(r: u8, g: u8, b: u8) -> Rgba {
    Rgba { r, g, b, a: 255 }
}

/// Left-to-right, red to blue.
fn linear_gradient() -> Fill {
    Fill::LinearGradient {
        from: rgb(255, 0, 0),
        to: rgb(0, 0, 255),
        angle_deg: 0.0,
    }
}

fn build(style: StyleConfig) -> QrImage {
    QrBuilder::new(Content::Url(PAYLOAD.into()))
        .unwrap()
        .style(style.margin_modules(MARGIN as u32))
        .build()
        .unwrap()
}

/// The scenes whose files must decode: every module and eye shape, gradients,
/// and a logo.
fn styles() -> Vec<(&'static str, StyleConfig)> {
    vec![
        ("square", StyleConfig::new()),
        (
            "rounded",
            StyleConfig::new()
                .shape(ModuleShape::Rounded)
                .eye_shape(EyeShape::Rounded),
        ),
        (
            "classy with leaf eyes",
            StyleConfig::new()
                .shape(ModuleShape::Classy)
                .eye_shape(EyeShape::Leaf),
        ),
        (
            "dots with circle eyes",
            StyleConfig::new()
                .shape(ModuleShape::Dots { radius: 0.5 })
                .eye_shape(EyeShape::Circle),
        ),
        (
            "linear gradient fill",
            StyleConfig::new().fill(linear_gradient()),
        ),
        (
            "gradient eye rings",
            StyleConfig::new().eye_fill(linear_gradient()),
        ),
        // A ring is a path with a hole, filled by the even-odd rule; with
        // circle eyes both contours run the same way round.
        (
            "gradient eye rings on circle eyes",
            StyleConfig::new()
                .eye_shape(EyeShape::Circle)
                .eye_fill(Fill::RadialGradient {
                    from: rgb(0, 128, 0),
                    to: rgb(0, 0, 64),
                }),
        ),
        (
            "gradient background",
            StyleConfig::new().background(Some(linear_gradient())),
        ),
    ]
}

fn logo(name: &str) -> LogoConfig {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    LogoConfig::from_bytes(std::fs::read(path).unwrap()).unwrap()
}

// -------------------------------------------------------------------- gates

#[test]
fn every_style_decodes_from_every_format() {
    for (name, style) in styles() {
        let image = build(style);
        for (format, raster) in renderings(&image.scene) {
            let (w, h, gray) = raster.greyscale();
            assert_eq!(
                common::decode_greyscale(w, h, &gray).as_deref(),
                Some(PAYLOAD),
                "the {format} file of the {name} style does not decode"
            );
        }
    }
}

#[test]
fn a_logo_still_decodes_from_every_format() {
    let image = build(
        StyleConfig::new()
            .ecc(Ecc::High)
            .logo(Some(logo("logo.png"))),
    );
    for (format, raster) in renderings(&image.scene) {
        let (w, h, gray) = raster.greyscale();
        assert_eq!(
            common::decode_greyscale(w, h, &gray).as_deref(),
            Some(PAYLOAD),
            "the {format} file with a logo does not decode"
        );
    }
}

#[test]
fn gradients_are_painted_in_every_format() {
    // A gradient runs across the whole scene, so the two eyes at the top
    // sample it near its ends.
    let image = build(StyleConfig::new().fill(linear_gradient()));
    let pupil = MARGIN + 3.5;
    for (format, raster) in renderings(&image.scene) {
        let s = raster.scale(&image.scene);
        let left = Raster::on_white(raster.colour_at(s, pupil, pupil, 0.3));
        let right = Raster::on_white(raster.colour_at(s, image.scene.size - pupil, pupil, 0.3));
        assert!(
            left[0] - left[2] > 100.0,
            "{format}: the left eye is {:?}, not on the red end of the gradient",
            left.map(|v| v.round() as u8)
        );
        assert!(
            right[2] - right[0] > 100.0,
            "{format}: the right eye is {:?}, not on the blue end of the gradient",
            right.map(|v| v.round() as u8)
        );
    }
}

#[test]
fn a_gradient_background_is_painted_in_every_format() {
    // The quiet zone is background only, so just inside the left and right
    // edges it shows the gradient at its two ends.
    let image = build(StyleConfig::new().background(Some(linear_gradient())));
    let (left_edge, right_edge) = (0.2, image.scene.size - 0.2);
    for (format, raster) in renderings(&image.scene) {
        let s = raster.scale(&image.scene);
        let left = Raster::on_white(raster.colour_at(s, left_edge, image.scene.size / 2.0, 0.1));
        let right = Raster::on_white(raster.colour_at(s, right_edge, image.scene.size / 2.0, 0.1));
        assert_near(
            format,
            "the left end of the background",
            left,
            rgb(255, 0, 0),
        );
        assert_near(
            format,
            "the right end of the background",
            right,
            rgb(0, 0, 255),
        );
    }
}

#[test]
fn a_translucent_background_stays_off_the_modules() {
    // Over white the half-transparent black reads as mid grey; the modules
    // on top of it must stay fully black.
    let image = build(StyleConfig::new().background(Some(Fill::Solid(Rgba {
        r: 0,
        g: 0,
        b: 0,
        a: 128,
    }))));
    let top = MARGIN / 2.0;
    for (format, raster) in renderings(&image.scene) {
        let s = raster.scale(&image.scene);
        let margin = raster.colour_at(s, top, image.scene.size / 2.0, 0.4);
        let finder = raster.colour_at(s, MARGIN + 3.5, MARGIN + 3.5, 0.3);
        assert_near(
            format,
            "the background over white",
            Raster::on_white(margin),
            rgb(128, 128, 128),
        );
        assert_near(
            format,
            "the finder pattern over it",
            Raster::on_white(finder),
            rgb(0, 0, 0),
        );
        assert_eq!(
            finder[3], 255.0,
            "{format}: the finder pattern is {finder:?}, not opaque"
        );
    }
}

#[test]
fn the_eyes_take_their_own_colours_in_every_format() {
    let image = build(
        StyleConfig::new()
            .eye_fill(Fill::Solid(rgb(0, 0, 128)))
            .eye_inner_fill(Some(Fill::Solid(rgb(255, 140, 0)))),
    );
    for (format, raster) in renderings(&image.scene) {
        let s = raster.scale(&image.scene);
        // The top-left finder pattern starts at (MARGIN, MARGIN): a one-module
        // ring around a 3x3 centre.
        let ring = Raster::on_white(raster.colour_at(s, MARGIN + 0.5, MARGIN + 3.5, 0.3));
        let centre = Raster::on_white(raster.colour_at(s, MARGIN + 3.5, MARGIN + 3.5, 0.3));
        // The timing pattern runs along row 6 and starts with a dark module.
        let module = Raster::on_white(raster.colour_at(s, MARGIN + 8.5, MARGIN + 6.5, 0.3));
        assert_near(format, "the eye ring", ring, rgb(0, 0, 128));
        assert_near(format, "the eye centre", centre, rgb(255, 140, 0));
        assert_near(format, "a data module", module, rgb(0, 0, 0));
    }
}

/// A logo fixture and the colours it should show at fractions of its width.
struct LogoCase {
    name: &'static str,
    logo: LogoConfig,
    /// Whether resvg can check the SVG. Its JPEG decoder misreads
    /// four-component (CMYK) files — it draws the solid yellow one as
    /// rainbow stripes — where browsers draw them correctly, so such a file
    /// is verified in every format but SVG.
    resvg_can_check: bool,
    /// (Fraction of the logo's width, colour as seen on white).
    samples: Vec<(f32, Rgba)>,
}

#[test]
fn logos_keep_their_colours_in_every_format() {
    // Each fixture stands for a way an image can be stored, which the writers
    // pass on differently (a JPEG stays a JPEG in SVG and PDF, and is decoded
    // to pixels for PNG and EPS) and a decoder may read wrong.
    let cases = vec![
        LogoCase {
            name: "a colour JPEG with three bands",
            logo: logo("logo-rgb.jpg"),
            resvg_can_check: true,
            samples: vec![
                (0.16, rgb(255, 0, 0)),
                (0.5, rgb(0, 255, 0)),
                (0.84, rgb(0, 0, 255)),
            ],
        },
        LogoCase {
            name: "a grayscale JPEG",
            logo: logo("logo-gray.jpg"),
            resvg_can_check: true,
            samples: vec![(0.5, rgb(128, 128, 128))],
        },
        LogoCase {
            name: "a CMYK JPEG",
            logo: logo("logo-cmyk.jpg"),
            resvg_can_check: false,
            samples: vec![(0.5, rgb(255, 255, 0))],
        },
        LogoCase {
            name: "a PNG with a transparent column",
            logo: logo("logo.png"),
            resvg_can_check: true,
            samples: vec![
                (0.125, rgb(255, 0, 0)),
                // Half-transparent green over the white behind it.
                (0.375, rgb(128, 255, 128)),
                (0.625, rgb(0, 0, 255)),
                (0.875, rgb(255, 255, 255)),
            ],
        },
    ];
    for case in cases {
        let LogoCase {
            name,
            logo,
            resvg_can_check,
            samples,
        } = case;
        let image = build(
            StyleConfig::new()
                .ecc(Ecc::High)
                .logo(Some(logo))
                .background(Some(Fill::Solid(rgb(255, 255, 255)))),
        );
        let placed = image.scene.logo.clone().expect("the scene has no logo");
        for (format, raster) in renderings(&image.scene) {
            if format == "SVG" && !resvg_can_check {
                continue;
            }
            // The translucent column blends into the opaque background, so
            // nothing behind a code on an opaque background can show through.
            assert!(
                raster.is_opaque(),
                "{format} with {name}: a code on an opaque background has translucent pixels"
            );
            let s = raster.scale(&image.scene);
            for (fx, want) in &samples {
                let got = Raster::on_white(raster.logo_colour(s, &placed, *fx, 0.5));
                assert_within(
                    LOGO_TOLERANCE,
                    &format!("{format} with {name}"),
                    &format!("the logo at {fx:.3} of its width"),
                    got,
                    *want,
                );
            }
        }
    }
}

#[test]
fn an_unpainted_svg_background_stays_transparent() {
    let image = build(StyleConfig::new().background(None));
    let raster = render_svg(&qrkit::writers::svg::write(&image.scene), &image.scene);
    let s = raster.scale(&image.scene);
    let margin = raster.colour_at(s, MARGIN / 2.0, image.scene.size / 2.0, 0.4);
    assert_eq!(
        margin[3], 0.0,
        "the quiet zone of a transparent SVG is {margin:?}"
    );
    let finder = raster.colour_at(s, MARGIN + 3.5, MARGIN + 3.5, 0.3);
    assert_eq!(
        finder,
        [0.0, 0.0, 0.0, 255.0],
        "the finder pattern is {finder:?}"
    );
}

fn assert_near(context: &str, what: &str, got: [f32; 3], want: Rgba) {
    assert_within(TOLERANCE, context, what, got, want);
}

fn assert_within(tolerance: f32, context: &str, what: &str, got: [f32; 3], want: Rgba) {
    let want = [want.r as f32, want.g as f32, want.b as f32];
    let off = (0..3)
        .map(|c| (got[c] - want[c]).abs())
        .fold(0.0f32, f32::max);
    assert!(
        off <= tolerance,
        "{context}: {what} is {:?}, expected {want:?}",
        got.map(|v| v.round() as u8),
    );
}
