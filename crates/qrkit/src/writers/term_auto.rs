//! Terminal capability auto-detection for `--format auto`.
//!
//! Env-var heuristics only (no DA1 round-trips — those need a raw tty and
//! risk hangs in pipes). Falls back to plain ANSI half-blocks, which every
//! terminal can show.

/// The detected inline-image strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermImage {
    /// Kitty graphics protocol (Kitty, Ghostty, WezTerm).
    Kitty,
    /// iTerm2 OSC 1337 inline images (iTerm2, Konsole, mintty).
    Iterm,
    /// Plain ANSI half-blocks — universal fallback.
    AnsiBlocks,
}

/// An image protocol's output as it must be written to the terminal: when
/// it goes through tmux, wrapped for tmux's passthrough.
pub fn wrap_for_multiplexer(sequence: Vec<u8>) -> Vec<u8> {
    wrap_for_multiplexer_with(sequence, &|| goes_through_tmux(&|k| std::env::var(k).ok()))
}

/// Whether this program's output goes through tmux.
///
/// `TMUX` is set inside tmux, but it also survives in the environment of
/// anything started from a tmux pane: a terminal emulator launched from
/// tmux and later used on its own still carries it, and wrapping for a
/// tmux that is not there would cost it its images. A pane is recognisable
/// by its `TERM`, which tmux always sets to a name of its own terminal,
/// `screen` or `tmux`; such a terminal emulator has one of its own.
pub fn goes_through_tmux(env: &dyn Fn(&str) -> Option<String>) -> bool {
    let term_is = |prefix: &str| env("TERM").is_some_and(|term| term.starts_with(prefix));
    env("TMUX").is_some() && (term_is("screen") || term_is("tmux"))
}

/// Testable core of [`wrap_for_multiplexer`]: `env` says whether a variable
/// is set.
///
/// tmux passes an escape sequence on to the terminal it runs in only inside
/// a `tmux;` device-control string, with every escape doubled — and only
/// when `allow-passthrough` is on (tmux 3.3 or later). With it off, tmux
/// drops the whole block silently, which is no worse than the unwrapped
/// sequence, which never got through either. GNU Screen has no such
/// mechanism, so nothing is wrapped for it. `in_tmux` says whether the
/// output goes through tmux; see [`goes_through_tmux`].
pub fn wrap_for_multiplexer_with(sequence: Vec<u8>, in_tmux: &dyn Fn() -> bool) -> Vec<u8> {
    if !in_tmux() {
        return sequence;
    }
    // A trailing line break is text that moves the cursor, not part of the
    // sequence: it follows the block instead of travelling inside it.
    let (sequence, tail) = match sequence.split_last() {
        Some((b'\n', rest)) => (rest, b"\n".as_slice()),
        _ => (sequence.as_slice(), b"".as_slice()),
    };
    const ESC: u8 = 0x1B;
    let mut out = Vec::with_capacity(sequence.len() + 16);
    out.extend_from_slice(b"\x1bPtmux;");
    for &b in sequence {
        if b == ESC {
            out.push(ESC);
        }
        out.push(b);
    }
    out.extend_from_slice(b"\x1b\\");
    out.extend_from_slice(tail);
    out
}

/// Detect the best supported strategy from the environment.
pub fn detect() -> TermImage {
    detect_with(&|k| std::env::var(k).ok())
}

/// Testable core: `env` abstracts the environment lookup.
pub fn detect_with(env: &dyn Fn(&str) -> Option<String>) -> TermImage {
    // Screen multiplexers inherit the outer terminal's variables but read
    // the byte stream themselves. They swallow image data unless it is
    // wrapped for passthrough — and whether that is allowed is not
    // something a program can see — so detecting the outer terminal printed
    // nothing at all. Half-blocks always get through; an image protocol
    // asked for by name is wrapped for tmux (see [`wrap_for_multiplexer`]).
    if env("TMUX").is_some() || env("STY").is_some() {
        return TermImage::AnsiBlocks;
    }
    // Kitty sets KITTY_WINDOW_ID; Ghostty advertises in TERM; WezTerm sets
    // WEZTERM_EXECUTABLE (and speaks the kitty protocol).
    if env("KITTY_WINDOW_ID").is_some() || env("WEZTERM_EXECUTABLE").is_some() {
        return TermImage::Kitty;
    }
    if let Some(term) = env("TERM") {
        if term.contains("kitty") || term.contains("ghostty") {
            return TermImage::Kitty;
        }
    }
    if let Some(tp) = env("TERM_PROGRAM") {
        if tp == "iTerm.app" || tp == "vscode" {
            return TermImage::Iterm;
        }
    }
    if env("LC_TERMINAL").is_some_and(|v| v.starts_with("iTerm")) {
        return TermImage::Iterm;
    }
    TermImage::AnsiBlocks
}
