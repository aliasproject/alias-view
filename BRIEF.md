# aliasview: design brief (v0.1)

aliasview is aliasOS's picture viewer (ALI-2258). It replaces `imv` as the
default for pictures. Video and audio stay with `mpv` in v0.1. Rust, drawn on
the CPU straight onto Wayland with no toolkit, in the style of aliasOS's file
manager Gannet (`~/Projects/Rust/gannet`). That's our own code, so read it
freely and reuse its patterns: its Wayland setup, text drawing with swash,
xkbcommon input, theme reading and test layout.

aliasOS's rule: **feels fastest and is fastest.** Every performance claim must
come from a number measured by the repo's own benchmark (`make benchmark`) or
by the startup test described below.

## Baseline to beat

Measured 2026-11-27 in headless sway (1920x1080, software rendering), three
runs each:

| Case | imv 5.0.1 | mpv 0.42 | aliasview target |
| --- | --- | --- | --- |
| 24 MP JPEG (6000x4000, 7.8 MB): window shown | 51 ms | 250 ms | <= 50 ms, with the full picture drawn |
| 24 MP JPEG: RSS after 1 s | 379 MB | 295 MB | <= 60 MB |
| 24 MP JPEG: CPU in first second | 0.5 s | 0.85 s | <= 0.15 s |
| HEIC 24 MP: window shown | ~1015 ms | - | <= 400 ms |
| HEIC 24 MP: RSS | 467 MB | - | <= 80 MB |
| Idle (picture shown, no input) | - | - | 0 CPU, no timers |

The key technique: decode only as many pixels as the window needs. JPEG can
decode at 1/2, 1/4 or 1/8 scale directly from its DCT coefficients. Decode at
full resolution only when the user zooms past the screen-size copy, and only
then.

## v0.1 scope (approved by Mike)

1. **Open** `aliasview FILE...` or `aliasview DIR`. One window, floating
   (`xdg_toplevel` with an app id of `com.aliasproject.Aliasview`), sized to
   the picture within 80% of the output, centred. A folder opens its first
   picture. Several files: those, in order. One file: it and the other
   pictures in its folder, sorted the way Gannet sorts names (natural order).
2. **Formats:** JPEG, PNG, WebP (still and animated), GIF (animated), BMP,
   TIFF, ICO, AVIF, HEIC/HEIF, JPEG XL, SVG. Pure Rust decoders where they
   exist and are fast (`zune-jpeg` or `jpeg-decoder` with scaled decode,
   `png`, `image-webp`, `gif`, `jxl-oxide`, `resvg`); `libheif` (via its C
   library) for HEIC/AVIF is acceptable if pure Rust is too slow; measure and
   say which you chose and why. Decode on a worker thread; the window appears
   at once with the background colour and the picture lands when decoded
   (target: same frame for JPEG at screen size).
3. **EXIF orientation** applied (all 8 orientations), for JPEG, HEIC, AVIF,
   WebP, TIFF.
4. **View:** fit to window (default, never upscale beyond 100% unless the user
   zooms), zoom in/out about the pointer (wheel, `+`/`-`, pinch), `0` fit,
   `1` actual size, drag or arrow keys to pan when zoomed. Smooth, high-quality
   downscaling (box or area-average filter); nearest-neighbour above 400%
   zoom. Animated pictures play; `Space` pauses.
5. **Navigate:** `Right`/`Left`/`PgDn`/`PgUp`/`n`/`p` next and previous,
   `Home`/`End` first and last. Preload the next and previous picture at
   screen size after the current one is shown, within the memory budget.
6. **Folder grid:** `g` toggles a grid of the folder's pictures, thumbnails
   decoded lazily at tile size (scaled JPEG decode), visible tiles first.
   Arrow keys move, `Enter` opens.
7. **Copy** (`Ctrl+C`): copy the picture as PNG to the clipboard
   (`wl_data_device` offer; keep serving until replaced, the way Gannet
   does). **Delete** (`Delete`): move to the freedesktop trash
   (`~/.local/share/Trash`, with `.trashinfo`), show the next picture;
   `Ctrl+Z` restores the last one.
8. **Info** (`i`): file name, size in pixels and bytes, format, date taken,
   camera, as an overlay panel.
9. **Theme:** colours from `~/.local/state/aliasos/current/theme/colors.toml`
   (`background`, `foreground`, `accent`, ...; read it the way Gannet does),
   font from the same source Gannet uses. The picture area's background is the
   theme background.
10. **Quit:** `q`, `Escape` (when not zoomed or in grid), window close.

Out of scope for v0.1 (don't build): video/audio, editing, printing, slideshow,
settings UI, a menu bar. If something else seems needed, write it in
`NOTES.md` under "Questions for Mike" instead of building it.

## Accessibility (WCAG 2.2 AA, required)

- Everything works from the keyboard; `?` shows the key list as an overlay.
- Screen reader: expose the window through AccessKit (`accesskit` +
  `accesskit_unix`, AT-SPI). The picture is an image node named by its file
  name and position ("photo.jpg, 3 of 12"); the info panel and the grid are
  readable; the grid announces the focused tile.
- Visible focus in the grid (a ring at least 2 px in `accent`, 3:1 against
  its neighbours); any text meets 4.5:1 on its background. Check contrast with
  the WCAG formula in a unit test using the theme defaults.
- Any clickable target is at least 44x44 px. Overlays survive 200% scale.

## Wayland and rendering

- Gannet's approach: `wl_shm` buffers, two per window, reused; damage only
  what changed; `wl_surface.frame` pacing; fractional scale with viewporter.
- Draw the scaled picture into the buffer once per view change, not per
  frame. Panning blits; zoom re-samples from the best decoded level.
- Zero CPU and no timers when nothing changes. Animated pictures use one timer
  at their frame rate, only while playing and visible.

## Memory budget

- Keep at most: the current picture at screen size, its full-resolution copy
  only while zoomed past screen size, previous/next at screen size, and grid
  thumbnails for visible tiles plus one screen of slack (LRU).
- Never hold a full-resolution copy of a picture that isn't zoomed.

## Packaging, tests, benchmark

- Repo layout like Gannet's (workspace if it helps). `make`, `make check`
  (`cargo test` + `cargo clippy -- -D warnings`), `make benchmark`,
  `make install PREFIX=...`. `packaging/com.aliasproject.Aliasview.desktop`
  with `MimeType=` for the image formats above and `Icon=` (a placeholder
  icon is fine; label it as one in NOTES.md).
- Unit tests: argument handling, natural sort, EXIF orientation (all 8),
  fit and zoom maths, trash write and restore (in a temp dir), theme parsing,
  contrast check.
- Integration tests run the binary with `--headless-decode FILE --size WxH`
  (a test-only mode that decodes at the size the window would use and prints
  `decoded=WxH ms=... rss_kb=...`) on generated pictures of each format.
- `make benchmark`: for each format at 24 MP (generated), decode time and peak
  memory at 1920x1080 screen size, at full size, and as a 256 px thumbnail;
  print a table and write JSON.
- Edition 2024, `#![forbid(unsafe_code)]` except where an FFI dependency needs
  it (say why). MIT, `Copyright (c) 2026 Alias Project, Inc.`. Minimal
  dependencies, each one's purpose listed in the README.
- Comments explain why, not what. Plain English.

## Don't copy

Don't read or copy code from imv, mpv, Omaview, Loupe, Eye of GNOME, or any
other image viewer. Library docs and Gannet are fine.
