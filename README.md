# aliasview

aliasOS's picture viewer. It replaces `imv` as the default for pictures; video and
audio stay with `mpv`. Rust, drawn on the CPU straight onto Wayland with no toolkit, in
the style of [Gannet](../gannet), aliasOS's file manager.

    aliasview FILE...     # those pictures, in that order
    aliasview FILE        # that picture, then the rest of its folder
    aliasview FOLDER      # the folder, from its first picture

The window floats, sized to the picture within 80% of the screen, and its first frame
already has the picture in it.

## Keys

| Keys | What they do |
| --- | --- |
| Right, Page Down, `n` | Next picture |
| Left, Page Up, `p` | Previous picture |
| Home, End | First, last picture |
| `+`, `-`, wheel, pinch | Zoom in and out about the pointer |
| `0`, `1` | Fit to the window, actual size |
| Arrows, drag | Move around when zoomed |
| Space | Pause or play an animation |
| `g`, then arrows and Enter | Folder grid; Enter opens the focused picture |
| `i` | Picture info: name, size, file size, format, date taken, camera |
| Ctrl+C | Copy the picture (as PNG, and as the file itself for common types) |
| Delete, Ctrl+Z | Move to the Trash, put the last one back |
| `?` | The key list |
| Escape, `q` | Escape closes a panel, leaves zoom or the grid, then quits; `q` quits |

## Formats

JPEG, PNG, WebP (still and animated), GIF (animated), BMP, TIFF, ICO, AVIF, HEIC/HEIF,
JPEG XL and SVG. EXIF orientation is applied for JPEG, WebP and TIFF; for HEIC and AVIF,
libheif applies the file's own rotation and mirroring, which HEIF uses in place of EXIF's.

## How it's fast

Measured with `make startup` in a headless sway (1920x1080, pixman), three runs each, on
the brief's 24 MP plasma JPEG and its HEIC conversion. "Window shown" is spawn to sway
listing the window, which it does on the first committed buffer.

| Case | imv | mpv | aliasview | Target |
| --- | --- | --- | --- | --- |
| JPEG: window shown, picture drawn | 43-78 ms | 248-257 ms | 19-22 ms | <= 50 ms |
| JPEG: RSS after 1 s | 371-377 MB | 280-292 MB | 22 MB | <= 60 MB |
| JPEG: CPU in the first second | 0.51-0.60 s | 0.85-0.87 s | 0.11-0.12 s | <= 0.15 s |
| HEIC: window shown | 635-642 ms | 442-444 ms | 73-85 ms | <= 400 ms |
| HEIC: RSS after 1 s | 468-476 MB | 287-295 MB | 20 MB | <= 80 MB |
| Idle | | | 0 wakeups, 0 CPU in 5 s | 0 CPU, no timers |

- **A JPEG decoder that uses every core.** Every other decoder reads a JPEG's compressed
  stream on one thread, and on a 24 MP photo that alone takes about 55 ms here, even in
  libjpeg-turbo at 1/8 scale. `src/decode/jpeg.rs` splits the stream into a piece per
  core and starts each piece blind. Huffman codes fall back into step within a few
  blocks, so a short serial pass walks the true stream across each seam until it meets
  the blind decoder's path, and DC prediction is corrected by a constant per component.
  The tests check the result is identical whatever the thread count, and within
  rounding of `jpeg-decoder`'s at every scale and chroma sampling.
- **Only the pixels the window needs.** The inverse transform runs at N/8 scale from
  each block's lowest NxN coefficients, so the 6000x4000 photo becomes 1500x1000 without
  ever existing at full size, and colour conversion and area-averaging down to the
  window's 1296x864 happen in one pass. The full-resolution copy is made only when you
  zoom past the screen copy, and dropped when you zoom back.
- **The window and the decode overlap.** The file's headers are read on a thread while
  the Wayland connection comes up; once the size is known the window opens around the
  picture and the decode, already under way, lands before the compositor's configure.
- **Nothing runs when nothing changes.** No timers, no polling: the loop sleeps in
  `poll` with no timeout. Animations use one deadline, only while playing and while the
  compositor is showing frames. Text and fonts load only when an overlay first opens.
- **HEIC and AVIF decode in a helper process** (`aliasview --decode-helper`), with the
  codec's own threads, and come back as YCbCr converted and shrunk a row at a time.
  libheif leaves tens of megabytes in the C allocator after a big picture; the helper
  gives it all back when it exits, and a crash in a C codec can't take the window down.

`make benchmark` (decode alone, 24 MP, median of three; peak includes the helper):

| Format | 1920x1080 screen | full size | 256 px thumbnail |
| --- | --- | --- | --- |
| see `target/benchmark.json` after a run | | | |

## Building

    make                    # cargo build --release
    make check              # cargo test, then clippy with warnings as errors
    make benchmark          # needs ImageMagick (magick) and heif-enc
    make startup            # needs Docker; see below
    make install PREFIX=/usr DESTDIR=...

Needs Rust 1.88 or later (edition 2024), and libheif and libxkbcommon at run time.

`make startup` and the screenshots in development run in a throwaway container with its
own headless sway (`bench/sway.sh`), never on the session you're in.

## Dependencies

Each is here for one job, and the crate itself has no unsafe code
(`#![forbid(unsafe_code)]`): the FFI that needs `unsafe` lives inside `libheif-rs`,
`xkbcommon` and `wayland-client`.

| Crate | Why |
| --- | --- |
| `wayland-client`, `wayland-protocols` | The window: xdg-shell, viewporter, fractional scale, cursor shape, xdg-decoration, xdg-output for the screen size, pointer gestures for pinch |
| `xkbcommon` | Keymaps, through the system's libxkbcommon, as Gannet does |
| `rustix` | memfd, poll, eventfd, timerfd and clocks, without unsafe code |
| `bytemuck` | Pixels as bytes, for writing `wl_shm` buffers with `pwrite` and for the helper's pipe, without unsafe code |
| `swash` | Text for the overlays, as Gannet does |
| `jpeg-decoder` | JPEGs the fast decoder leaves alone: progressive, CMYK, 12-bit, arithmetic coding. It can still decode at reduced scale. |
| `png` | PNG, read a row at a time so a big one never sits in memory at full size; also writes the PNG that Ctrl+C offers |
| `gif` | GIF frames |
| `image-webp` | WebP, still and animated |
| `image` (BMP, ICO and TIFF only) | BMP, ICO and TIFF, and TIFF's orientation |
| `jxl-oxide` | JPEG XL, pure Rust |
| `resvg` | SVG, drawn at the window's size |
| `libheif-rs` | HEIC and AVIF through libheif. No pure Rust HEVC decoder exists, and libheif with its codec threads decodes the 24 MP HEIC in about 100 ms. |
| `accesskit`, `accesskit_unix` | Screen readers, over AT-SPI |
| `blocking` | Not used directly; pinned to 1.6.2 for zbus under accesskit_unix, because 1.7.0's last pool thread never exits and wakes twice a second |

Test-only: `jpeg-encoder` and `zune-jpegxl` make test pictures; `zune-core` is the
latter's options.

## Accessibility

- Everything works from the keyboard; `?` lists the keys.
- Screen readers see the window through AccessKit: the picture is an image named by
  file and position ("photo.jpg, 3 of 12", or "loading", or why it can't be shown); the
  info panel and the key list are read as lines; the grid is a list whose focused tile
  carries the focus, so it's announced as it moves; messages go to a status node.
  Checked with libatspi in the container (`bench/` has the scripts used).
- The grid's focus ring is 3 px in the theme's accent, held to 3:1 against the
  background and the tiles; all text is held to 4.5:1 on what it sits on. A theme whose
  colours fall short is pulled up to those ratios, and a unit test checks the built-in
  palettes with the WCAG formula.
- Grid tiles are 168 px; nothing clickable is smaller than 44x44. Overlays rearrange
  themselves to fit (two columns, or label above value), and a test checks the key list
  fits the smallest window at 100%, 125% and 200%.

## Layout

    src/main.rs            startup, the event loop, --headless-decode
    src/app.rs             state, keys, pointer, drawing the frame
    src/wl.rs              Wayland: window, input, buffers, clipboard (from Gannet)
    src/decode/jpeg.rs     the parallel baseline JPEG decoder
    src/decode/heif.rs     HEIC and AVIF through libheif, in a helper process
    src/decode/anim.rs     GIF and WebP, still and moving
    src/decode/mod.rs      format detection and the other formats
    src/pixels.rs          premultiplied pixels and area-average resampling
    src/render.rs          the picture into the window at any zoom
    src/view.rs            fit and zoom maths
    src/ui.rs              overlays and the grid's layout
    src/a11y.rs            the AccessKit tree
    src/exif.rs            orientation, date and camera
    src/trash.rs           the freedesktop Trash, and putting things back
    src/theme.rs, text.rs, canvas.rs, sort.rs   Gannet's, trimmed
    bench/                 make benchmark, make startup and their helpers
    tests/cli.rs           --headless-decode on every format

## Licence

MIT. Copyright (c) 2026 Alias Project, Inc.
