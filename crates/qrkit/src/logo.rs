//! Logo sniffing, dimension probing, and decoding to raw RGBA.

use crate::scene::ImageFormat;
use crate::Error;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::JpegDecoder;

/// Configuration for an embedded raster logo.
#[derive(Debug, Clone, PartialEq)]
pub struct LogoConfig {
    pub data: Vec<u8>,
    pub format: ImageFormat,
    pub size_ratio: f32,
    pub padding: f32,
    /// Intrinsic pixel width, probed at construction.
    pub pixel_w: u32,
    /// Intrinsic pixel height, probed at construction.
    pub pixel_h: u32,
}

impl LogoConfig {
    /// Default `size_ratio`: a quarter of the code.
    pub const DEFAULT_SIZE_RATIO: f32 = 0.25;
    /// Default `padding`, in modules.
    pub const DEFAULT_PADDING: f32 = 1.0;

    /// Load a PNG or JPEG logo: identify the format and read its dimensions.
    ///
    /// This stays cheap (it never decodes pixels) because the web app
    /// reloads the logo on every keystroke. A PNG whose pixel data is
    /// evidently missing — cut off, or never present — is rejected here,
    /// where the caller sees the error, since the writers cannot report it
    /// and would otherwise ship a code with a hole cleared for a logo that
    /// never appears.
    pub fn from_bytes(data: Vec<u8>) -> Result<LogoConfig, Error> {
        let format = sniff(&data)?;
        let (pixel_w, pixel_h) = match format {
            ImageFormat::Png => png_dimensions(&data)?,
            ImageFormat::Jpeg => jpeg_dimensions(&data)?,
        };
        Ok(LogoConfig {
            data,
            format,
            size_ratio: Self::DEFAULT_SIZE_RATIO,
            padding: Self::DEFAULT_PADDING,
            pixel_w,
            pixel_h,
        })
    }

    /// Logo box side as a fraction of the matrix size (0.1..=0.33).
    pub fn size_ratio(mut self, r: f32) -> Self {
        self.size_ratio = r;
        self
    }

    /// Empty ring around the logo box, in module units.
    pub fn padding(mut self, p: f32) -> Self {
        self.padding = p;
        self
    }
}

fn sniff(data: &[u8]) -> Result<ImageFormat, Error> {
    if data.len() >= 8 && data[0..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        Ok(ImageFormat::Png)
    } else if data.len() >= 2 && data[0] == 0xFF && data[1] == 0xD8 {
        Ok(ImageFormat::Jpeg)
    } else {
        Err(Error::LogoUnsupportedFormat)
    }
}

/// Dimensions of a PNG, after checking that its pixel data is all there.
///
/// Walks the chunk table only, so it costs nothing regardless of image
/// size. Damage up to and including the pixel data is rejected: a file that
/// stops inside a chunk, that has no image data at all, or whose image data
/// is not in one piece. Damage after the pixel data is not, because the
/// image is complete by then and decoders read no further: a file missing
/// its end marker, or carrying a cut-off trailing chunk, still decodes.
/// Corruption *inside* a chunk's data is not visible here; that is still
/// only caught when the pixels are decoded.
fn png_dimensions(data: &[u8]) -> Result<(u32, u32), Error> {
    let be = |at: usize| -> u32 {
        u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
    };
    let truncated = |why: &str| Error::LogoDecode(format!("png is truncated: {why}"));
    // The signature is followed by an IHDR chunk whose 13 data bytes carry
    // the width and height.
    if data.len() < 33 {
        return Err(truncated("its header is incomplete"));
    }
    if &data[12..16] != b"IHDR" {
        return Err(Error::LogoDecode(
            "png does not start with an IHDR chunk".into(),
        ));
    }
    let (width, height) = (be(16), be(20));
    let mut at = 8;
    // Bytes of image data in the chunks passed so far, and whether the IDAT
    // run has been seen to end (a chunk of another kind follows it).
    let mut image_data = 0u64;
    let mut past_image_data = false;
    let mut seen_idat = false;
    // The outcome once the file turns out to be damaged: harmless after the
    // pixel data, a missing logo before it.
    let damaged = |past_image_data: bool, why: &str| {
        if past_image_data {
            Ok((width, height))
        } else {
            Err(truncated(why))
        }
    };
    loop {
        let rest = &data[at..];
        let Some(header) = rest.get(..8) else {
            // Fewer than eight bytes are left: not a chunk's length and
            // kind together. They could begin another IDAT chunk, so the
            // image data cannot be known to be complete.
            return damaged(past_image_data, "it has no end marker");
        };
        let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
        let kind = &header[4..8];
        if kind == b"IEND" {
            if image_data == 0 {
                return Err(Error::LogoDecode("png has no pixel data".into()));
            }
            return Ok((width, height));
        }
        if kind == b"IDAT" {
            if past_image_data {
                // The image data of a PNG is one unbroken run of IDAT
                // chunks, and a decoder reads the first run alone. With the
                // image split around another chunk it fails, and the logo
                // would be dropped without a word. No encoder writes such a
                // file: it is refused here, where the reason can be given.
                return Err(Error::LogoDecode(
                    "png has image data after other chunks".into(),
                ));
            }
            seen_idat = true;
        } else if seen_idat {
            past_image_data = true;
        }
        // The end is summed without a limit: in `usize`, a corrupt length
        // near u32::MAX would wrap on a 32-bit target (WebAssembly is one)
        // and send the walk back over the same chunk for ever.
        let end = at as u64 + 12 + len as u64;
        if end > data.len() as u64 {
            return damaged(past_image_data, "its data ends inside a chunk");
        }
        if kind == b"IDAT" {
            image_data += len as u64;
        }
        at = end as usize;
    }
}

/// Dimensions of a JPEG, from its frame header.
fn jpeg_dimensions(data: &[u8]) -> Result<(u32, u32), Error> {
    let mut dec = jpeg_decoder(data);
    dec.decode_headers()
        .map_err(|e| Error::LogoDecode(e.to_string()))?;
    let info = dec
        .info()
        .ok_or_else(|| Error::LogoDecode("jpeg dimensions unavailable".into()))?;
    Ok((u32::from(info.width), u32::from(info.height)))
}

/// A decoder over the bytes of a JPEG already in memory.
fn jpeg_decoder(data: &[u8]) -> JpegDecoder<ZCursor<&[u8]>> {
    JpegDecoder::new(ZCursor::new(data))
}

/// How a JPEG stores its samples, as far as a writer that passes the bytes
/// through untouched is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JpegSamples {
    /// One component per pixel.
    Gray,
    /// Three YCbCr components: what PDF's `/DeviceRGB` with `/DCTDecode`
    /// decodes by default.
    YCbCr,
    /// Anything else (RGB-, CMYK- or YCCK-coded): the bytes cannot be
    /// handed to another format as-is and must be decoded to RGB first.
    NeedsConversion,
}

/// Classify a JPEG by the colour space its samples are stored in.
pub(crate) fn jpeg_samples(data: &[u8]) -> Result<JpegSamples, Error> {
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    let mut dec = jpeg_decoder(data);
    dec.decode_headers()
        .map_err(|e| Error::LogoDecode(e.to_string()))?;
    Ok(match dec.input_colorspace() {
        Some(ColorSpace::Luma) => JpegSamples::Gray,
        Some(ColorSpace::YCbCr) => JpegSamples::YCbCr,
        _ => JpegSamples::NeedsConversion,
    })
}

/// Fully decode to interleaved RGBA8.
pub fn decode_rgba(format: ImageFormat, data: &[u8]) -> Result<(u32, u32, Vec<u8>), Error> {
    match format {
        ImageFormat::Png => {
            let mut decoder = png::Decoder::new(std::io::Cursor::new(data));
            decoder.set_transformations(png::Transformations::normalize_to_color8());
            let mut reader = decoder
                .read_info()
                .map_err(|e| Error::LogoDecode(e.to_string()))?;
            let size = reader
                .output_buffer_size()
                .ok_or_else(|| Error::LogoDecode("png is too large to decode".into()))?;
            let mut buf = vec![0u8; size];
            let info = reader
                .next_frame(&mut buf)
                .map_err(|e| Error::LogoDecode(e.to_string()))?;
            let (w, h) = (info.width, info.height);
            let px = &buf[..info.buffer_size()];
            let rgba = match info.color_type {
                png::ColorType::Rgba => px.to_vec(),
                png::ColorType::Rgb => to_rgba(px, 3),
                png::ColorType::Grayscale => to_rgba(px, 1),
                png::ColorType::GrayscaleAlpha => to_rgba(px, 2),
                _ => return Err(Error::LogoDecode("unsupported png color type".into())),
            };
            Ok((w, h, rgba))
        }
        ImageFormat::Jpeg => {
            let mut dec = jpeg_decoder(data);
            dec.decode_headers()
                .map_err(|e| Error::LogoDecode(e.to_string()))?;
            let info = dec
                .info()
                .ok_or_else(|| Error::LogoDecode("jpeg dimensions unavailable".into()))?;
            let (w, h) = (usize::from(info.width), usize::from(info.height));
            let raw = dec.decode().map_err(|e| Error::LogoDecode(e.to_string()))?;
            let rgba = match raw.len() / (w * h).max(1) {
                4 => raw,
                3 => to_rgba(&raw, 3),
                1 => to_rgba(&raw, 1),
                n => {
                    return Err(Error::LogoDecode(format!(
                        "unexpected jpeg channel count {n}"
                    )))
                }
            };
            Ok((w as u32, h as u32, rgba))
        }
    }
}

/// Expand interleaved samples (1=gray, 2=gray+alpha, 3=rgb) to RGBA.
fn to_rgba(px: &[u8], channels: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(px.len() / channels * 4);
    for p in px.chunks(channels) {
        let (r, g, b, a) = match channels {
            1 => (p[0], p[0], p[0], 255),
            2 => (p[0], p[0], p[0], p[1]),
            _ => (p[0], p[1], p[2], 255),
        };
        out.extend_from_slice(&[r, g, b, a]);
    }
    out
}
