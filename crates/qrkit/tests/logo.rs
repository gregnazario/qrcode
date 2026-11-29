use qrkit::logo::{decode_rgba, LogoConfig};
use qrkit::scene::ImageFormat;

const LOGO: &[u8] = include_bytes!("fixtures/logo.png");

#[test]
fn from_bytes_sniffs_png_and_defaults() {
    let cfg = LogoConfig::from_bytes(LOGO.to_vec()).expect("png should be accepted");
    assert_eq!(cfg.format, ImageFormat::Png);
    assert_eq!((cfg.size_ratio, cfg.padding), (0.25, 1.0));
    assert_eq!(cfg.pixel_w, 4); // set by from_bytes
    assert_eq!(cfg.pixel_h, 3);
}

#[test]
fn from_bytes_rejects_unknown_format() {
    assert!(LogoConfig::from_bytes(vec![0u8; 16]).is_err());
    assert!(LogoConfig::from_bytes(b"GIF89a......".to_vec()).is_err());
}

#[test]
fn builder_methods_override_defaults() {
    let cfg = LogoConfig::from_bytes(LOGO.to_vec())
        .unwrap()
        .size_ratio(0.3)
        .padding(0.5);
    assert_eq!((cfg.size_ratio, cfg.padding), (0.3, 0.5));
}

#[test]
fn decode_rgba_returns_raw_pixels() {
    let cfg = LogoConfig::from_bytes(LOGO.to_vec()).unwrap();
    let (w, h, rgba) = decode_rgba(cfg.format, &cfg.data).unwrap();
    assert_eq!((w, h), (4, 3));
    assert_eq!(rgba.len(), 4 * 3 * 4);
    assert_eq!(&rgba[0..4], &[255, 0, 0, 255]); // first pixel red
    assert_eq!(&rgba[4..8], &[0, 255, 0, 128]); // second pixel semi-green
}

#[test]
fn a_png_that_cannot_be_decoded_is_rejected() {
    // Only the header used to be checked, so a truncated file was accepted.
    // The code then shipped with a hole cleared for a logo that no writer
    // could draw: the PNG decoder refuses such a file and every writer
    // skipped the logo without a word.
    let truncated = LOGO[..30].to_vec(); // signature + IHDR, no pixel data
    let err = LogoConfig::from_bytes(truncated)
        .expect_err("a PNG without its pixel data must be rejected");
    assert!(matches!(err, qrkit::Error::LogoDecode(_)), "{err:?}");

    // The intact file is still accepted, with the dimensions from its data.
    let logo = LogoConfig::from_bytes(LOGO.to_vec()).unwrap();
    assert_eq!((logo.pixel_w, logo.pixel_h), (4, 3));
}

#[test]
fn a_truncated_jpeg_decodes_to_the_part_that_is_intact() {
    // The JPEG decoder is deliberately lenient: it returns the rows it could
    // read instead of failing. Unlike a broken PNG this is not a silent
    // failure (the logo comes out visibly cut off), so such files are
    // accepted rather than second-guessed with a byte-scanning rule.
    let jpeg = include_bytes!("fixtures/logo-rgb.jpg");
    let cut = jpeg.len() - 40; // headers intact, scan data truncated
    let logo = LogoConfig::from_bytes(jpeg[..cut].to_vec())
        .expect("a JPEG missing the end of its scan data is accepted");
    assert_eq!((logo.pixel_w, logo.pixel_h), (64, 48));

    // Corruption inside the headers, which no decoder can get past, is an error.
    let err = LogoConfig::from_bytes(jpeg[..20].to_vec())
        .expect_err("a JPEG cut off inside its headers must be rejected");
    assert!(matches!(err, qrkit::Error::LogoDecode(_)), "{err:?}");
}
