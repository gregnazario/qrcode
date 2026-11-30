//! WASM binding: one `generate(config_json, format)` entry point.
//!
//! The config mirrors the library types with camelCase field names; see
//! tests/config.rs for the exact JSON shape.

use base64::Engine as _;
use wasm_bindgen::prelude::*;

#[derive(serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WContent {
    Text {
        text: String,
    },
    Url {
        url: String,
    },
    Email {
        to: String,
        subject: Option<String>,
        body: Option<String>,
    },
    Sms {
        number: String,
        message: Option<String>,
    },
    Phone {
        number: String,
    },
    Wifi {
        ssid: String,
        password: Option<String>,
        encryption: Option<String>,
        hidden: Option<bool>,
    },
    Vcard {
        name: String,
        org: Option<String>,
        title: Option<String>,
        phones: Option<Vec<String>>,
        emails: Option<Vec<String>>,
        url: Option<String>,
        address: Option<String>,
        note: Option<String>,
    },
    Geo {
        lat: f64,
        lon: f64,
    },
    Calendar {
        title: String,
        start_utc: String,
        end_utc: String,
        location: Option<String>,
        description: Option<String>,
    },
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct WLogo {
    data_base64: String,
    size_ratio: Option<f32>,
    padding: Option<f32>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct WStyle {
    ecc: Option<String>,
    margin: Option<u32>,
    version: Option<u8>,
    shape: Option<String>,
    dot_radius: Option<f32>,
    eye: Option<String>,
    fg: Option<String>,
    bg: Option<String>,
    gradient: Option<String>,
    gradient_to: Option<String>,
    gradient_angle: Option<f32>,
    eye_color: Option<String>,
    eye_inner_color: Option<String>,
    decorative_eyes: Option<bool>,
    /// PNG resolution: pixels per module, 1..=256 (default 24).
    px: Option<u32>,
    logo: Option<WLogo>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct WConfig {
    content: WContent,
    style: Option<WStyle>,
}

/// Pure conversion + generation, testable without a browser.
pub fn render_to_bytes(
    config_json: &str,
    format: &str,
) -> Result<(Option<Vec<u8>>, Vec<String>), String> {
    let (img, px, warnings, _) = build(config_json)?;
    let bytes = match format {
        "svg" => qrkit::writers::svg::write(&img.scene),
        "pdf" => qrkit::writers::pdf::write(&img.scene),
        "eps" => qrkit::writers::eps::write(&img.scene),
        "png" => qrkit::writers::png::write(&img.scene, px),
        other => {
            return Err(format!(
                "unknown format '{other}', expected svg|pdf|eps|png"
            ))
        }
    };
    Ok((Some(bytes), warnings))
}

/// Longest side of a PNG the web app will render.
///
/// The resolution and the margin can both arrive through a permalink, so
/// neither can be trusted to be reasonable: this keeps a crafted link from
/// locking up the tab.
pub const MAX_PNG_SIDE_PX: u32 = 4096;

/// The widest margin a configuration may ask for, in modules.
///
/// The web app's control stops at 16. Beyond this the code is a speck in a
/// field of white, and at the lowest resolution the field alone would
/// outgrow [`MAX_PNG_SIDE_PX`].
const MAX_MARGIN_MODULES: u32 = 64;

/// Pixels per module for a PNG of a scene of `scene_size` modules: the
/// resolution asked for, in 1..=256, lowered to the largest whole number
/// that keeps the image within [`MAX_PNG_SIDE_PX`].
pub fn png_px_per_module(scene_size: f32, requested: u32) -> u32 {
    let fits = (MAX_PNG_SIDE_PX as f32 / scene_size).floor();
    requested.clamp(1, 256).min(fits.max(1.0) as u32)
}

/// Build the QrImage (plus png resolution, warnings, and the payload) shared
/// by every entry point.
fn build(config_json: &str) -> Result<(qrkit::builder::QrImage, u32, Vec<String>, String), String> {
    let cfg: WConfig = serde_json::from_str(config_json).map_err(|e| format!("config: {e}"))?;
    // PNG resolution (pixels per module) is a writer param, not part of
    // StyleConfig — read it before the style is consumed.
    let requested_px = cfg.style.as_ref().and_then(|s| s.px).unwrap_or(24);
    let content = to_content(cfg.content)?;
    let payload = content.payload().map_err(|e| e.to_string())?;
    let style = cfg.style.map(to_style).transpose()?.unwrap_or_default();
    let builder = qrkit::builder::QrBuilder::new(content)
        .map_err(|e| e.to_string())?
        .style(style);
    let img = builder.build().map_err(|e| e.to_string())?;
    let px = png_px_per_module(img.scene.size, requested_px);
    let warnings = img.warnings.clone();
    Ok((img, px, warnings, payload))
}

/// Human-readable version/size/ECC summary for the info badge, e.g.
/// "v3 · 29×29 · ECC H".
fn info_line(img: &qrkit::builder::QrImage) -> String {
    let n = img.matrix.size();
    let version = (n - 17) / 4;
    let ecc = img.matrix.ecc_name();
    format!("v{version} · {n}×{n} · ECC {ecc}")
}

/// Pure (non-wasm_bindgen) info lookup so tests and generate() share it.
pub fn info_for(config_json: &str) -> Result<String, String> {
    let (img, _, _, _) = build(config_json)?;
    Ok(info_line(&img))
}

/// Live scannability check: rasterize the scene (8 px/module) and decode
/// with rqrr — the same decoder family that gates the test suite. True only
/// when the rendered code decodes back to the EXACT input payload.
/// Translucent/transparent backgrounds are composited over white first (the
/// badge checks decodability on paper, not on the user's page backdrop).
#[wasm_bindgen]
pub fn verify_scans(config_json: &str) -> Result<bool, JsError> {
    let (img, _, _, payload) = build(config_json).map_err(|e| JsError::new(&e))?;
    let pm = qrkit::writers::raster::rasterize(&img.scene, 8);
    let w = pm.width() as usize;
    let gray: Vec<u8> = pm
        .pixels()
        .iter()
        .map(|p| {
            let c = p.demultiply(); // straight u8 rgba
            let a = c.alpha() as f32 / 255.0;
            // composite over white, then Rec.601 luminance (0..255)
            let over = |v: u8| (v as f32 / 255.0) * a + (1.0 - a);
            let (r, g, b) = (over(c.red()), over(c.green()), over(c.blue()));
            ((0.299 * r + 0.587 * g + 0.114 * b) * 255.0) as u8
        })
        .collect();
    let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(w, w, |x, y| gray[y * w + x]);
    Ok(prepared
        .detect_grids()
        .into_iter()
        .any(|grid| matches!(grid.decode(), Ok((_, ref content)) if *content == payload)))
}

/// Wasm-bindgen result holder.
#[wasm_bindgen]
pub struct Generated {
    svg: Option<Vec<u8>>,
    pdf: Option<Vec<u8>>,
    eps: Option<Vec<u8>>,
    png: Option<Vec<u8>>,
    info: String,
    warnings: Vec<String>,
}

#[wasm_bindgen]
impl Generated {
    #[wasm_bindgen(getter)]
    pub fn svg(&self) -> Option<String> {
        self.svg
            .as_ref()
            .map(|b| String::from_utf8_lossy(b).into_owned())
    }
    #[wasm_bindgen(getter)]
    pub fn pdf(&self) -> Option<Vec<u8>> {
        self.pdf.clone()
    }
    #[wasm_bindgen(getter)]
    pub fn eps(&self) -> Option<Vec<u8>> {
        self.eps.clone()
    }
    #[wasm_bindgen(getter)]
    pub fn png(&self) -> Option<Vec<u8>> {
        self.png.clone()
    }
    /// Version/size/ECC summary, e.g. "v3 · 29×29 · ECC Q".
    #[wasm_bindgen(getter)]
    pub fn info(&self) -> String {
        self.info.clone()
    }
    #[wasm_bindgen(getter)]
    pub fn warnings(&self) -> Vec<JsValue> {
        self.warnings.iter().map(|w| JsValue::from_str(w)).collect()
    }
}

#[wasm_bindgen]
pub fn generate(config_json: &str, format: &str) -> Result<Generated, JsError> {
    let (img, px, warnings, _) = build(config_json).map_err(|e| JsError::new(&e))?;
    let info = info_line(&img);
    let bytes = match format {
        "svg" => qrkit::writers::svg::write(&img.scene),
        "pdf" => qrkit::writers::pdf::write(&img.scene),
        "eps" => qrkit::writers::eps::write(&img.scene),
        "png" => qrkit::writers::png::write(&img.scene, px),
        _ => return Err(JsError::new("unknown format")),
    };
    let mut out = Generated {
        svg: None,
        pdf: None,
        eps: None,
        png: None,
        info,
        warnings,
    };
    match format {
        "svg" => out.svg = Some(bytes),
        "pdf" => out.pdf = Some(bytes),
        "eps" => out.eps = Some(bytes),
        "png" => out.png = Some(bytes),
        _ => unreachable!(),
    }
    Ok(out)
}

fn to_content(c: WContent) -> Result<qrkit::content::Content, String> {
    use qrkit::content::{CalendarEvent, Content, Encryption, VCard};
    Ok(match c {
        WContent::Text { text } => Content::Text(text),
        WContent::Url { url } => {
            // CLI parity: prepend https:// when the scheme is missing. A
            // scheme-less string whose host has no dot (e.g. "nope") is not
            // domain-like, so it passes through raw and the library's URL
            // validation reports it (tests/config.rs requires the error).
            let normalized = if url.contains("://") {
                url
            } else {
                let host = url.split(['/', '?', '#']).next().unwrap_or("");
                if host.contains('.') {
                    format!("https://{url}")
                } else {
                    url
                }
            };
            Content::Url(normalized)
        }
        WContent::Email { to, subject, body } => Content::Email { to, subject, body },
        WContent::Sms { number, message } => Content::Sms { number, message },
        WContent::Phone { number } => Content::Phone(number),
        WContent::Wifi {
            ssid,
            password,
            encryption,
            hidden,
        } => Content::Wifi {
            ssid,
            password,
            encryption: match encryption.as_deref() {
                None | Some("wpa") => Encryption::Wpa,
                Some("wep") => Encryption::Wep,
                Some("nopass") => Encryption::Nopass,
                Some(o) => return Err(format!("encryption: expected wpa|wep|nopass, got '{o}'")),
            },
            hidden: hidden.unwrap_or(false),
        },
        WContent::Vcard {
            name,
            org,
            title,
            phones,
            emails,
            url,
            address,
            note,
        } => Content::VCard(VCard {
            name,
            org,
            title,
            phones: phones.unwrap_or_default(),
            emails: emails.unwrap_or_default(),
            url,
            address,
            note,
        }),
        WContent::Geo { lat, lon } => Content::Geo { lat, lon },
        WContent::Calendar {
            title,
            start_utc,
            end_utc,
            location,
            description,
        } => {
            let ev = CalendarEvent {
                title,
                start_utc,
                end_utc,
                location,
                description,
            };
            qrkit::content::validate_utc_timestamp(&ev.start_utc).map_err(|e| e.to_string())?;
            qrkit::content::validate_utc_timestamp(&ev.end_utc).map_err(|e| e.to_string())?;
            Content::Calendar(ev)
        }
    })
}

fn to_style(s: WStyle) -> Result<qrkit::style::StyleConfig, String> {
    use qrkit::logo::LogoConfig;
    use qrkit::scene::{Fill, Rgba};
    use qrkit::style::{Ecc, EyeShape, ModuleShape, StyleConfig, Version};

    let hex = |v: &str| -> Result<Rgba, String> { Rgba::from_hex(v).map_err(|e| e.to_string()) };
    let fg = hex(s.fg.as_deref().unwrap_or("#000000"))?;

    let fill = match (&s.gradient, &s.gradient_to) {
        (Some(kind), Some(to)) => {
            let to = hex(to)?;
            match kind.as_str() {
                "linear" => Fill::LinearGradient {
                    from: fg,
                    to,
                    angle_deg: s.gradient_angle.unwrap_or(0.0),
                },
                "radial" => Fill::RadialGradient { from: fg, to },
                o => return Err(format!("gradient: expected linear|radial, got '{o}'")),
            }
        }
        (Some(_), None) => return Err("gradientTo is required when gradient is set".into()),
        _ => Fill::Solid(fg),
    };
    let shape = match s.shape.as_deref() {
        None | Some("square") => ModuleShape::Square,
        Some("rounded") => ModuleShape::Rounded,
        Some("dots") => ModuleShape::Dots {
            radius: s.dot_radius.unwrap_or(0.5),
        },
        Some("classy") => ModuleShape::Classy,
        Some(o) => {
            return Err(format!(
                "shape: expected square|rounded|dots|classy, got '{o}'"
            ))
        }
    };
    let eye = match s.eye.as_deref() {
        None | Some("square") => EyeShape::Square,
        Some("rounded") => EyeShape::Rounded,
        Some("circle") => EyeShape::Circle,
        Some("leaf") => EyeShape::Leaf,
        Some(o) => {
            return Err(format!(
                "eye: expected square|rounded|circle|leaf, got '{o}'"
            ))
        }
    };
    let ecc = match s.ecc.as_deref() {
        None => Ecc::Quartile,
        Some("low") | Some("l") => Ecc::Low,
        Some("medium") | Some("m") => Ecc::Medium,
        Some("quartile") | Some("q") => Ecc::Quartile,
        Some("high") | Some("h") => Ecc::High,
        Some(o) => return Err(format!("ecc: expected low|medium|quartile|high, got '{o}'")),
    };
    let bg = match s.bg.as_deref() {
        None => Some(Fill::Solid(Rgba::WHITE)),
        Some("transparent") | Some("none") => None,
        Some(h) => Some(Fill::Solid(hex(h)?)),
    };
    let eye_fill = match &s.eye_color {
        Some(h) => Fill::Solid(hex(h)?),
        None => fill.clone(),
    };
    let eye_inner = match s.eye_inner_color.as_deref() {
        None => None,
        Some(h) => Some(Fill::Solid(hex(h)?)),
    };
    let logo = match s.logo {
        Some(w) => {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(w.data_base64)
                .map_err(|e| format!("logo base64: {e}"))?;
            let mut l = LogoConfig::from_bytes(bytes).map_err(|e| e.to_string())?;
            if let Some(r) = w.size_ratio {
                l.size_ratio = r;
            }
            if let Some(p) = w.padding {
                l.padding = p;
            }
            Some(l)
        }
        None => None,
    };

    Ok(StyleConfig::new()
        .ecc(ecc)
        .version(if let Some(v) = s.version {
            Version::Fixed(v)
        } else {
            Version::Auto
        })
        .margin_modules(s.margin.unwrap_or(4).min(MAX_MARGIN_MODULES))
        .shape(shape)
        .eye_shape(eye)
        .fill(fill)
        .eye_fill(eye_fill)
        .eye_inner_fill(eye_inner)
        .background(bg)
        .decorative_eyes(s.decorative_eyes.unwrap_or(false))
        .logo(logo))
}
