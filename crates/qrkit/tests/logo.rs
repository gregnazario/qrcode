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
fn a_truncated_jpeg_still_decodes_its_intact_part() {
    // The JPEG decoder is deliberately lenient: it returns a full-size
    // image whose intact rows are right and whose missing part is whatever
    // it could make of the data that is left. Unlike a broken PNG this is
    // not a silent failure (the logo comes out visibly wrong at the bottom),
    // so such files are accepted rather than second-guessed with a
    // byte-scanning rule.
    let jpeg = include_bytes!("fixtures/logo-rgb.jpg");
    let cut = jpeg.len() - 40; // headers intact, scan data truncated
    let logo = LogoConfig::from_bytes(jpeg[..cut].to_vec())
        .expect("a JPEG missing the end of its scan data is accepted");
    assert_eq!((logo.pixel_w, logo.pixel_h), (64, 48));
    let (w, h, rgba) = decode_rgba(ImageFormat::Jpeg, &jpeg[..cut]).expect("it still decodes");
    assert_eq!((w, h, rgba.len()), (64, 48, 64 * 48 * 4));
    let first = &rgba[..4]; // red, at the top left
    assert!(
        first[0] > 240 && first[1] < 15 && first[2] < 15,
        "{first:?}"
    );

    // Corruption inside the headers, which no decoder can get past, is an error.
    let err = LogoConfig::from_bytes(jpeg[..20].to_vec())
        .expect_err("a JPEG cut off inside its headers must be rejected");
    assert!(matches!(err, qrkit::Error::LogoDecode(_)), "{err:?}");
}

#[test]
fn a_png_with_intact_chunks_but_no_pixel_data_is_rejected() {
    // Signature + IHDR + IEND: a well-formed chunk table with no image in it.
    let mut bytes = LOGO[..33].to_vec(); // signature + complete IHDR chunk
    bytes.extend_from_slice(&[0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82]);
    let err = LogoConfig::from_bytes(bytes).expect_err("a PNG without IDAT must be rejected");
    assert!(matches!(err, qrkit::Error::LogoDecode(_)), "{err:?}");
}

/// The chunk at `at`: its data length and kind.
fn chunk(bytes: &[u8], at: usize) -> (usize, [u8; 4]) {
    let len = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    (len, bytes[at + 4..at + 8].try_into().unwrap())
}

#[test]
fn loading_a_logo_does_not_decode_its_pixels() {
    // The web app reloads the logo on every keystroke, so loading must not
    // scale with the image's pixel count. Shown by construction rather than
    // by the clock: a file whose chunk table is intact but whose pixel data
    // cannot be decoded loads, and fails only once the pixels are wanted.
    let mut bytes = LOGO.to_vec();
    bytes[33 + 12] ^= 0xFF; // the zlib header at the start of the IDAT data
    let logo = LogoConfig::from_bytes(bytes.clone()).expect("the chunk table is intact");
    assert_eq!((logo.pixel_w, logo.pixel_h), (4, 3));
    assert!(
        decode_rgba(ImageFormat::Png, &bytes).is_err(),
        "the damaged pixel data was expected not to decode"
    );
}

#[test]
fn a_png_cut_off_after_its_pixel_data_still_loads() {
    // The image is complete once its IDAT chunks are and a chunk of another
    // kind follows; the decoder goes no further, so these render despite the
    // damage after them. Refusing them would turn away files that work.
    let idat = chunk(LOGO, 33).0;
    let iend_at = 33 + 12 + idat;
    assert_eq!(&chunk(LOGO, iend_at).1, b"IEND");
    let with_trailing_chunk = |len: u32| {
        let mut bytes = LOGO[..iend_at].to_vec();
        bytes.extend_from_slice(&len.to_be_bytes());
        bytes.extend_from_slice(b"tEXtComment\0Cut off here");
        bytes
    };
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("a trailing chunk cut short", with_trailing_chunk(100)),
        (
            "a trailing chunk with an impossible length",
            with_trailing_chunk(0x7FFF_FFFF),
        ),
    ];
    for (what, bytes) in cases {
        let err = LogoConfig::from_bytes(bytes.clone()).err();
        assert!(err.is_none(), "a PNG with {what} was refused: {err:?}");
        assert!(
            decode_rgba(ImageFormat::Png, &bytes).is_ok(),
            "a PNG with {what} does not decode, so it should have been refused"
        );
    }
}

#[test]
fn a_png_cut_off_inside_its_pixel_data_is_rejected() {
    // The commonest damaged file is a download that stopped early, which
    // loses part of an IDAT chunk. Nothing could draw its logo.
    let idat = chunk(LOGO, 33).0;
    let cut = LogoConfig::from_bytes(LOGO[..33 + 12 + idat / 2].to_vec())
        .expect_err("a PNG cut off inside its pixel data must be rejected");
    assert!(
        matches!(cut, qrkit::Error::LogoDecode(ref m) if m.contains("truncated")),
        "{cut:?}"
    );

    // Ending right after a whole IDAT chunk is just as broken, though it
    // looks intact: the decoder cannot know the image is finished without
    // the header of the chunk after it, and fails on such a file too.
    let mut ends_after_idat = LOGO[..33 + 12 + idat / 2].to_vec();
    ends_after_idat[33..37].copy_from_slice(&((idat / 2) as u32).to_be_bytes());
    for (what, bytes) in [
        ("no chunk after its IDAT", ends_after_idat.clone()),
        (
            "five stray bytes after its IDAT",
            [ends_after_idat, vec![0, 0, 0, 4, b't']].concat(),
        ),
    ] {
        let err = LogoConfig::from_bytes(bytes).expect_err("a PNG with {what} must be rejected");
        assert!(
            matches!(err, qrkit::Error::LogoDecode(ref m) if m.contains("truncated")),
            "{what}: {err:?}"
        );
    }
}

#[test]
fn a_png_with_only_empty_idat_chunks_is_rejected() {
    // Signature + IHDR + an IDAT chunk of length zero + IEND: image data is
    // nominally present and no byte of it exists.
    let mut bytes = LOGO[..33].to_vec();
    bytes.extend_from_slice(&[0, 0, 0, 0, b'I', b'D', b'A', b'T', 0, 0, 0, 0]);
    bytes.extend_from_slice(&[0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82]);
    let err = LogoConfig::from_bytes(bytes).expect_err("an empty IDAT chunk is not pixel data");
    assert!(
        matches!(err, qrkit::Error::LogoDecode(ref m) if m.contains("no pixel data")),
        "{err:?}"
    );
}

#[test]
fn a_corrupt_chunk_length_is_refused() {
    // On a 32-bit target (WebAssembly is one) these lengths wrap: the first
    // sends the walk back round the same chunk for ever, and the second
    // lands it on the end marker, so that a file with no image at all looks
    // like a logo.
    let mut loops_back = LOGO.to_vec();
    loops_back[8..12].copy_from_slice(&0xFFFF_FFF4u32.to_be_bytes());
    let mut no_image = LOGO[..33].to_vec(); // signature + IHDR
    no_image.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xF0, b'I', b'D', b'A', b'T', 0, 0, 0, 0]);
    no_image.extend_from_slice(&[0, 0, 0, 0, b'I', b'E', b'N', b'D', 0, 0, 0, 0]);
    for bytes in [loops_back, no_image] {
        let err =
            LogoConfig::from_bytes(bytes).expect_err("an impossible chunk length must be rejected");
        assert!(matches!(err, qrkit::Error::LogoDecode(_)), "{err:?}");
    }
}
