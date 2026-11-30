//! Kitty graphics protocol output (<https://sw.kovidgoyal.net/kitty/graphics-protocol/>).
//!
//! Transmits a PNG payload via APC escape sequences and displays it inline.
//! The payload is base64 (no escape handling needed) and chunked to 4096
//! bytes per APC — the protocol's recommended chunk size. A delete action
//! for the image id runs first so repeated invocations replace, not stack.
//! Terminals: Kitty, Ghostty, WezTerm.

use super::png;
use crate::scene::VectorScene;
use base64::Engine as _;
use std::fmt::Write as _;

/// Image id used for placements; deleting it first keeps re-runs clean.
const IMAGE_ID: u32 = 31;
/// Maximum base64 payload bytes per APC chunk (protocol recommendation).
const CHUNK: usize = 4096;

/// Render a scene as a kitty-graphics inline image at `px_per_module`.
pub fn write(scene: &VectorScene, px_per_module: u32) -> Vec<u8> {
    write_png(&png::write(scene, px_per_module))
}

/// Transmit an encoded PNG as a kitty-graphics inline image.
pub fn write_png(png: &[u8]) -> Vec<u8> {
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);

    let mut out = String::new();
    // Delete any prior placement of this id. q=2 suppresses ALL responses —
    // including the "failure" reply for a first run with nothing to delete,
    // which would otherwise land on the tty input queue.
    let _ = write!(out, "\x1b_Ga=d,d=i,i={IMAGE_ID},q=2\x1b\\");

    let mut chunks = b64.as_bytes().chunks(CHUNK).peekable();
    if chunks.peek().is_none() {
        return out.into_bytes();
    }
    // The first chunk carries the control keys. Its m flag must reflect
    // whether more data follows: the transmission only completes (and the
    // image displays) on a final chunk with m=0 — a lone m=1 chunk would
    // buffer forever and never render.
    let first = chunks.next().unwrap();
    let more = chunks.peek().is_some();
    let _ = write!(
        out,
        "\x1b_Ga=T,f=100,i={IMAGE_ID},q=2,m={};{}\x1b\\",
        if more { 1 } else { 0 },
        String::from_utf8_lossy(first)
    );
    while let Some(chunk) = chunks.next() {
        let m = if chunks.peek().is_some() { 1 } else { 0 };
        let _ = write!(out, "\x1b_Gm={m};{}\x1b\\", String::from_utf8_lossy(chunk));
    }
    // newline after the image so the shell prompt lands below it
    out.push('\n');
    out.into_bytes()
}
