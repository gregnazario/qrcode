use qrkit::content::{Content, Encryption};
use qrkit::style::{Ecc, ModuleShape, Version};
use qrkit_cli::args::{content_from_args, style_from_args, Cli, Commands};

fn cli_for(cmd: Commands) -> Cli {
    Cli {
        command: cmd,
        output: None,
        format: None,
        ecc: None,
        version: None,
        margin: 4,
        shape: None,
        dot_radius: 0.5,
        eye: None,
        fg: None,
        bg: None,
        gradient: None,
        gradient_to: None,
        gradient_angle: 0.0,
        eye_color: None,
        eye_inner_color: None,
        decorative_eyes: false,
        logo: None,
        logo_size: None,
        logo_padding: None,
        px: 24,
        preview: false,
    }
}

#[test]
fn wifi_args_map_to_content() {
    let cli = cli_for(Commands::Wifi {
        ssid: "Cafe Guest".into(),
        password: Some("latte-2026".into()),
        encryption: None,
        hidden: true,
    });
    let c = content_from_args(&cli).unwrap();
    match c {
        Content::Wifi {
            ssid,
            password,
            encryption,
            hidden,
        } => {
            assert_eq!(ssid, "Cafe Guest");
            assert_eq!(password.as_deref(), Some("latte-2026"));
            assert_eq!(encryption, Encryption::Wpa); // default
            assert!(hidden);
        }
        other => panic!("wrong variant: {other:?}"),
    }
}

#[test]
fn url_args_normalize_scheme() {
    let c = content_from_args(&cli_for(Commands::Url {
        url: "example.com/promo".into(),
    }))
    .unwrap();
    assert_eq!(c.payload().unwrap(), "https://example.com/promo");
}

#[test]
fn style_flags_map_to_config() {
    let mut cli = cli_for(Commands::Text { text: "hi".into() });
    cli.fg = Some("#0d47a1".into());
    cli.gradient_to = Some("#42a5f5".into());
    cli.gradient_angle = 45.0;
    cli.shape = Some("dots".into());
    cli.dot_radius = 0.4;
    cli.eye = Some("circle".into());
    cli.ecc = Some("high".into());
    cli.margin = 2;
    cli.version = Some(10);
    let s = style_from_args(&cli).unwrap();
    assert_eq!(s.ecc, Ecc::High);
    assert_eq!(s.margin_modules, 2);
    assert_eq!(s.version, Version::Fixed(10));
    assert_eq!(s.eye_shape, qrkit::style::EyeShape::Circle);
    assert!(matches!(s.shape, ModuleShape::Dots { radius: 0.4 }));
    assert!(matches!(s.fill, qrkit::scene::Fill::LinearGradient { .. }));
}

#[test]
fn bg_transparent_maps_to_none() {
    let mut cli = cli_for(Commands::Text { text: "hi".into() });
    cli.bg = Some("transparent".into());
    let s = style_from_args(&cli).unwrap();
    assert_eq!(s.background, None);
}

#[test]
fn decorative_eyes_flag_maps_to_style() {
    let mut cli = cli_for(Commands::Text { text: "hi".into() });
    cli.decorative_eyes = true;
    let s = style_from_args(&cli).unwrap();
    assert!(s.decorative_eyes);
    assert!(s.validate().iter().any(|w| w.contains("decorative eyes")));
    assert!(
        !style_from_args(&cli_for(Commands::Text { text: "hi".into() }))
            .unwrap()
            .decorative_eyes
    );
}

#[test]
fn completions_and_man_generate() {
    use qrkit_cli::args::{completions_for, man_page};
    let bash = String::from_utf8(completions_for(clap_complete::Shell::Bash)).unwrap();
    assert!(bash.contains("qrkit"), "bash script references the binary");
    let fish = String::from_utf8(completions_for(clap_complete::Shell::Fish)).unwrap();
    assert!(fish.contains("qrkit"));
    let man = String::from_utf8(man_page().unwrap()).unwrap();
    assert!(man.contains(".TH qrkit 1"), "man header");
    // ROFF escapes hyphens in long flags ("decorative\-eyes").
    assert!(man.contains("decorative"), "flags documented");
}

#[test]
fn auto_format_follows_the_destination() {
    use qrkit::writers::term_auto::TermImage;
    use qrkit_cli::args::{output_format_for, resolve_auto, Destination};
    let mut cli = cli_for(Commands::Text { text: "hi".into() });

    // A file must not depend on the terminal the command happens to run in.
    cli.format = Some("auto".into());
    cli.output = Some("qr.bin".into());
    let err = output_format_for(&cli, Destination::File)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("--format auto") && err.contains("--output"),
        "{err}"
    );

    // With nowhere to draw an image, auto degrades to half-blocks.
    assert_eq!(output_format_for(&cli, Destination::Pipe).unwrap(), "term");

    // Explicit formats do not depend on the destination.
    cli.format = Some("pdf".into());
    assert_eq!(output_format_for(&cli, Destination::File).unwrap(), "pdf");
    assert_eq!(output_format_for(&cli, Destination::Pipe).unwrap(), "pdf");

    // On a terminal, auto follows what the terminal can display.
    for (detected, expected) in [
        (TermImage::Kitty, "kitty"),
        (TermImage::Iterm, "iterm"),
        (TermImage::AnsiBlocks, "term"),
    ] {
        assert_eq!(
            resolve_auto(Destination::Terminal, detected).unwrap(),
            expected
        );
        assert_eq!(resolve_auto(Destination::Pipe, detected).unwrap(), "term");
        assert!(resolve_auto(Destination::File, detected).is_err());
    }
}

#[test]
fn no_color_is_honoured_unless_colours_were_asked_for() {
    use qrkit_cli::args::{no_color_with, plain_term_with};
    let set = |_: &str| Some("1".to_string());
    assert!(no_color_with(&set));
    assert!(
        !no_color_with(&|k| (k == "NO_COLOR").then(String::new)),
        "an empty NO_COLOR is ignored"
    );
    assert!(!no_color_with(&|_| None), "unset: colours stay on");

    // NO_COLOR with every colour left at its default: plain output.
    assert!(plain_term_with(
        &cli_for(Commands::Text { text: "hi".into() }),
        &set
    ));
    // An explicit colour on the command line wins over the environment
    // (per-instance arguments override NO_COLOR).
    for colored in [
        |c: &mut Cli| c.fg = Some("#0d47a1".into()),
        |c: &mut Cli| c.bg = Some("transparent".into()),
        |c: &mut Cli| c.gradient_to = Some("#42a5f5".into()),
        |c: &mut Cli| c.eye_color = Some("#ff0000".into()),
        |c: &mut Cli| c.eye_inner_color = Some("#ff0000".into()),
    ] {
        let mut cli = cli_for(Commands::Text { text: "hi".into() });
        colored(&mut cli);
        assert!(!plain_term_with(&cli, &set));
    }
    // Without NO_COLOR the terminal output is always coloured.
    assert!(!plain_term_with(
        &cli_for(Commands::Text { text: "hi".into() }),
        &|_| None
    ));
}

#[test]
fn logo_errors_name_the_file_and_the_reason() {
    let mut cli = cli_for(Commands::Text { text: "hi".into() });
    cli.logo = Some("/nonexistent/dir/logo.png".into());
    let err = style_from_args(&cli).unwrap_err().to_string();
    assert!(err.contains("/nonexistent/dir/logo.png"), "{err}");
    assert!(err.contains("No such file"), "{err}");
    assert!(
        !err.contains("content validation failed"),
        "a read failure is not a validation error: {err}"
    );

    let dir = std::env::temp_dir().join(format!("qrkit-cli-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let gif = dir.join("logo.gif");
    std::fs::write(&gif, b"GIF89a\x02\x00\x02\x00").unwrap();
    let mut cli = cli_for(Commands::Text { text: "hi".into() });
    cli.logo = Some(gif.clone());
    let err = style_from_args(&cli).unwrap_err().to_string();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(err.contains("logo.gif"), "{err}");
    assert!(err.contains("unsupported logo image format"), "{err}");
    assert_eq!(
        err.matches("logo decode failed").count(),
        1,
        "nested prefixes: {err}"
    );
}
