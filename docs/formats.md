# Output formats

`qrkit` renders one vector scene into any of eight output formats, with
`auto` picking a terminal one. All formats share identical geometry — the
SVG, PDF, and EPS of the same code are pixel-consistent by construction.

Pick a format with `--format <name>` or infer it from the output extension
(`-o qr.svg`, `qr.pdf`, `qr.eps`, `qr.png`, `qr.term`/`.ansi`/`.txt`,
`qr.six`/`.sixel`). Without `-o`, SVG goes to stdout.

## Vector formats

### `svg`

Hand-rolled, dependency-free SVG. Consecutive same-fill modules are grouped
into `<g>` elements; gradients use `userSpaceOnUse` coordinates; logos are
embedded as base64 data URIs. Perfect for browsers, Figma, Illustrator,
Inkscape, and laser/paper workflows. Alpha and transparent backgrounds are
fully supported.

### `pdf`

Single-page PDF 1.7, vector-only. Gradients become shading patterns,
translucency becomes ExtGState alpha (isolated per fill run), PNG logos are
embedded as image XObjects (with an alpha SMask), JPEG logos pass through
as DCTDecode streams. Ideal for print-shop handoffs.

### `eps`

PostScript Language 3 EPS. Gradients use `shfill` with prologue-defined
shading dictionaries; logos embed as ASCIIHex images. **EPS has no alpha**:
a translucent color is pre-blended, before writing, against the background
— white when the background is transparent. Over a gradient background the
blend cannot follow the gradient, so a translucent fill there comes out as
it would on white: the one visual divergence from SVG/PDF, and one that
only the library can produce (neither the CLI nor the web app sets a
gradient background).

## Raster format

### `png`

Truecolor PNG with straight alpha, rendered at `--px` pixels per module
(default 24). `--bg transparent` produces a transparent PNG. Useful as a
fallback anywhere vector isn't accepted, and as the payload for the
terminal protocols below. An image is never larger than 8192 px a side:
`--px` is lowered to the most that fits, with a warning.

## Terminal formats

| Format | Protocol | Terminals |
|---|---|---|
| `term` | ANSI truecolor half-blocks | any terminal |
| `kitty` | [kitty graphics protocol](https://sw.kovidgoyal.net/kitty/graphics-protocol/) | Kitty, Ghostty, WezTerm |
| `iterm` | [iTerm2 inline images](https://iterm2.com/documentation-images.html) | iTerm2, VS Code, Konsole, mintty |
| `sixel` | DEC sixel graphics | xterm (`-ti vt340`), foot, WezTerm, mintty, Windows Terminal 1.22+ |

```console
$ qrkit url "https://example.com" --format auto   # detect the terminal
$ qrkit url "https://example.com" --format kitty  # force a protocol
$ qrkit url "https://example.com" --format sixel --px 16
```

- `auto` reads the environment (`KITTY_WINDOW_ID`, `WEZTERM_EXECUTABLE`,
  `TERM`, `TERM_PROGRAM`, `LC_TERMINAL`) and uses the terminal's image
  protocol when it has one. Otherwise it falls back to `term` half-blocks,
  which work everywhere: inside tmux or GNU screen (it reads `TMUX` and
  `STY` for that), where an image protocol only shows if the multiplexer
  passes it through, and when the output is not a terminal at all (a pipe
  or a redirect). It cannot be combined with `--output`
- An image protocol named explicitly (`--format kitty`, `iterm` or
  `sixel`) is, inside tmux, written in its passthrough form. It shows when
  tmux's `allow-passthrough` is on (tmux 3.3 or later) and is dropped when
  it is off, which a program cannot tell. GNU Screen has no passthrough,
  so nothing can be done for it
- `term` honours [`NO_COLOR`](https://no-color.org/): with it set the
  half-blocks are drawn in the terminal's own colours — on a dark theme
  that is a light code on a dark ground — unless a colour was asked for
  on the command line (`--fg`, `--bg`, `--gradient-to`, `--eye-color`,
  `--eye-inner-color`)
- Image protocols embed a PNG payload (`--px` resolution); colors, eye
  colors, gradients, and logos all carry over — module *shapes* render as
  drawn (they're rasterized, not reduced to a character grid)
- `term` half-blocks pack two module rows per character cell with 24-bit
  color; gradients are sampled per module. Shapes do not apply in a
  character grid — terminal output is always square modules. Sixel has no
  alpha: translucent pixels composite over white

## Format capabilities

| Capability | svg | pdf | eps | png | kitty/iterm | sixel | term |
|---|---|---|---|---|---|---|---|
| Module shapes (dots/rounded/classy) | ✔ | ✔ | ✔ | ✔ | ✔ | ✔ | ✖ (square) |
| Eye shapes + separate colors | ✔ | ✔ | ✔ | ✔ | ✔ | ✔ | ✔ |
| Gradients | ✔ | ✔ | ✔ | ✔ | ✔ | ✔ (quantized) | ✔ (per module) |
| Translucency | ✔ | ✔ | blended | ✔ | ✔ | blended | blended |
| Logo embedding | ✔ | ✔ | ✔ | ✔ | ✔ | ✔ | ✖ |
| Decode-tested | ✔ | ✔ | ✔ | ✔ | ✔ | ✔ | ✔ |

Every format is decode-tested, though not all in the same way. The SVG,
PDF, EPS and PNG files are rendered by software that is not this library
and decoded back to the exact payload. The rasterizer's output is decoded
across all 40 style combinations. The half-block and sixel outputs are
decoded end to end, and the kitty and iTerm2 protocols carry that same
PNG, so they are covered through it (see
[scanner safety](scanner-safety.md)).
