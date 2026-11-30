use clap::Parser;
use qrkit::builder::QrBuilder;
use qrkit::writers::term_auto;
use qrkit_cli::args::{
    completions_for, content_from_args, destination, man_page, output_format_for, plain_term_with,
    style_from_args, Cli, Commands, Destination,
};
use qrkit_cli::preview;
use std::io::IsTerminal;

fn main() {
    let cli = Cli::parse();
    if let Err(msg) = run(&cli) {
        eprintln!("error: {msg}");
        std::process::exit(1);
    }
}

/// What the raster writers will do to `--px`, when it is not what was
/// asked for: the resolution is lowered to keep the image within the pixel
/// cap, and a scene too large for even one pixel per module comes out
/// blank.
fn raster_note(img: &qrkit::builder::QrImage, px: u32) -> Option<String> {
    let cap = qrkit::writers::raster::MAX_SIDE_PX;
    let per_module = (cap as f32 / img.scene.size).floor();
    if per_module < 1.0 {
        Some(format!(
            "the image would be wider than {cap} px even at 1 px per module, \
             so it is drawn blank; lower --margin or --version"
        ))
    } else if per_module < px as f32 {
        Some(format!(
            "--px {px} lowered to {per_module:.0}, the most that keeps the image within {cap} px"
        ))
    } else {
        None
    }
}

fn run(cli: &Cli) -> Result<(), String> {
    // Meta subcommands that produce text instead of a QR code.
    match &cli.command {
        Commands::Completions { shell } => {
            use std::io::Write as _;
            std::io::stdout()
                .write_all(&completions_for(*shell))
                .map_err(|e| e.to_string())?;
            return Ok(());
        }
        Commands::Man => {
            use std::io::Write as _;
            std::io::stdout()
                .write_all(&man_page()?)
                .map_err(|e| e.to_string())?;
            return Ok(());
        }
        _ => {}
    }

    let content = content_from_args(cli).map_err(|e| e.to_string())?;
    let style = style_from_args(cli).map_err(|e| e.to_string())?;
    // `auto` needs to know where the output is going: a terminal can show
    // an image, a pipe cannot, and a file must not depend on either.
    let destination = destination(cli, std::io::stdout().is_terminal());
    let format = output_format_for(cli, destination).map_err(|e| e.to_string())?;
    // The term renderer works from the matrix + style (not the scene); the
    // clone can carry logo bytes, so only pay it for that format.
    let style_for_term = if format == "term" {
        style.clone()
    } else {
        Default::default()
    };
    let builder = QrBuilder::new(content)
        .map_err(|e| e.to_string())?
        .style(style);

    // Build once for both the preview and the output so style warnings are
    // always collected (the per-format to_* helpers would silently drop them).
    let img = builder.build().map_err(|e| e.to_string())?;

    if cli.preview {
        // Plain half-block preview from the SAME matrix as the output — a
        // pinned version or custom ECC is reflected accurately.
        eprint!("{}", preview::half_blocks(&img.matrix, 2));
    }
    for w in &img.warnings {
        eprintln!("warning: {w}");
    }

    if matches!(format, "png" | "kitty" | "iterm" | "sixel") {
        if let Some(note) = raster_note(&img, cli.px) {
            eprintln!("warning: {note}");
        }
    }

    let bytes = match format {
        "svg" => qrkit::writers::svg::write(&img.scene),
        "pdf" => qrkit::writers::pdf::write(&img.scene),
        "eps" => qrkit::writers::eps::write(&img.scene),
        "term" => {
            if plain_term_with(cli, &|k| std::env::var(k).ok()) {
                // NO_COLOR: the terminal's own default colours carry the
                // code. Same margin as the coloured term writer.
                preview::half_blocks(&img.matrix, 2).into_bytes()
            } else {
                qrkit::writers::term::render(&img.matrix, &style_for_term)
            }
        }
        "png" => qrkit::writers::png::write(&img.scene, cli.px),
        "kitty" => qrkit::writers::kitty::write(&img.scene, cli.px),
        "iterm" => qrkit::writers::iterm::write(&img.scene, cli.px),
        "sixel" => qrkit::writers::sixel::write(&img.scene, cli.px),
        _ => unreachable!(),
    };
    // An image protocol only reaches the terminal beyond tmux when written
    // in its passthrough form. A file or a pipe is not a terminal and is
    // left exactly as written.
    let bytes = match (destination, format) {
        (Destination::Terminal, "kitty" | "iterm" | "sixel") => {
            term_auto::wrap_for_multiplexer(bytes)
        }
        _ => bytes,
    };

    match &cli.output {
        Some(path) => {
            std::fs::write(path, bytes).map_err(|e| format!("cannot write {path:?}: {e}"))?;
            eprintln!("wrote {path:?} ({format})");
        }
        None => {
            use std::io::Write as _;
            std::io::stdout()
                .write_all(&bytes)
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::raster_note;
    use qrkit::builder::QrBuilder;
    use qrkit::content::Content;
    use qrkit::style::{StyleConfig, Version};

    #[test]
    fn a_resolution_that_fits_is_not_mentioned() {
        let img = QrBuilder::new(Content::Text("x".into()))
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(raster_note(&img, 24), None);
        // Exactly what fits: 8192 px at 24 px per module is 341 modules.
        let img = QrBuilder::new(Content::Text("x".into()))
            .unwrap()
            .style(
                StyleConfig::new()
                    .version(Version::Fixed(40))
                    .margin_modules((341 - 177) / 2),
            )
            .build()
            .unwrap();
        assert_eq!(img.scene.size, 341.0);
        assert_eq!(raster_note(&img, 24), None);
    }

    #[test]
    fn a_lowered_resolution_is_announced_with_its_new_value() {
        // 185 modules: 44 px per module is the most that stays within 8192.
        let img = QrBuilder::new(Content::Text("x".into()))
            .unwrap()
            .style(StyleConfig::new().version(Version::Fixed(40)))
            .build()
            .unwrap();
        assert_eq!(
            raster_note(&img, 256),
            Some("--px 256 lowered to 44, the most that keeps the image within 8192 px".into())
        );
        assert_eq!(raster_note(&img, 44), None, "what fits needs no note");
    }

    #[test]
    fn a_margin_that_leaves_nothing_drawable_is_announced() {
        let img = QrBuilder::new(Content::Text("x".into()))
            .unwrap()
            .style(StyleConfig::new().margin_modules(100_000))
            .build()
            .unwrap();
        assert_eq!(
            raster_note(&img, 1),
            Some(
                "the image would be wider than 8192 px even at 1 px per module, so it is drawn blank; \
                 lower --margin or --version"
                    .into()
            )
        );
    }
}
