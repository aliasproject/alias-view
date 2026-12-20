//! Runs the real binary: `--headless-decode` on a picture of every format, made here
//! with each format's encoder, plus the command line's errors. No window, no display.

use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_alias-view");

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let d = std::env::temp_dir().join(format!("alias-view-cli-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Scratch(d)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A picture with something in it: gradients and a little noise.
fn rgba(w: u32, h: u32, alpha: bool) -> Vec<u8> {
    let mut seed = 7u32;
    let mut v = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let n = seed >> 27;
            v.extend_from_slice(&[(x * 255 / w + n).min(255) as u8, (y * 255 / h) as u8, 128, if alpha { (x * 255 / w) as u8 } else { 255 }]);
        }
    }
    v
}

fn rgb(w: u32, h: u32) -> Vec<u8> {
    rgba(w, h, false).chunks(4).flat_map(|c| [c[0], c[1], c[2]]).collect()
}

#[derive(Debug)]
struct Decoded {
    w: u32,
    h: u32,
    source: (u32, u32),
    format: String,
    rss_kb: u64,
}

fn decode(file: &Path, args: &[&str]) -> Result<Decoded, String> {
    let out = Command::new(BIN).arg("--headless-decode").arg(file).args(args).output().unwrap();
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let field = |k: &str| text.split_whitespace().find_map(|f| f.strip_prefix(k)).unwrap_or_else(|| panic!("no {k} in {text}")).to_string();
    let pair = |v: String| {
        let (a, b) = v.split_once('x').unwrap();
        (a.parse().unwrap(), b.parse().unwrap())
    };
    let (w, h) = pair(field("decoded="));
    let ms: f64 = field("ms=").parse().unwrap();
    assert!(ms >= 0.0);
    Ok(Decoded { w, h, source: pair(field("source=")), format: field("format="), rss_kb: field("rss_kb=").parse().unwrap() })
}

fn write_jpeg(path: &Path, w: u32, h: u32, exif: Option<&[u8]>) {
    let mut out = Vec::new();
    let mut e = jpeg_encoder::Encoder::new(&mut out, 90);
    e.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_2_0);
    if let Some(x) = exif {
        e.add_exif_metadata(x).unwrap();
    }
    e.encode(&rgb(w, h), w as u16, h as u16, jpeg_encoder::ColorType::Rgb).unwrap();
    std::fs::write(path, out).unwrap();
}

/// A PNG all one colour.
fn write_plain_png(path: &Path, w: u32, h: u32, rgb: [u8; 3]) {
    let mut e = png::Encoder::new(std::fs::File::create(path).unwrap(), w, h);
    e.set_color(png::ColorType::Rgb);
    e.write_header().unwrap().write_image_data(&rgb.repeat((w * h) as usize)).unwrap();
}

fn write_png(path: &Path, w: u32, h: u32) {
    let f = std::fs::File::create(path).unwrap();
    let mut e = png::Encoder::new(f, w, h);
    e.set_color(png::ColorType::Rgba);
    e.write_header().unwrap().write_image_data(&rgba(w, h, true)).unwrap();
}

fn write_gif(path: &Path, w: u16, h: u16, frames: usize) {
    let f = std::fs::File::create(path).unwrap();
    let mut e = gif::Encoder::new(f, w, h, &[255, 0, 0, 0, 255, 0, 0, 0, 255]).unwrap();
    e.set_repeat(gif::Repeat::Infinite).unwrap();
    for i in 0..frames {
        let mut frame = gif::Frame::from_indexed_pixels(w, h, vec![(i % 3) as u8; w as usize * h as usize], None);
        frame.delay = 10;
        e.write_frame(&frame).unwrap();
    }
}

fn write_with_image(path: &Path, w: u32, h: u32, format: image::ImageFormat) {
    let img = image::RgbaImage::from_raw(w, h, rgba(w, h, false)).unwrap();
    image::DynamicImage::ImageRgba8(img).save_with_format(path, format).unwrap();
}

fn write_webp(path: &Path, w: u32, h: u32) {
    let f = std::fs::File::create(path).unwrap();
    image_webp::WebPEncoder::new(f).encode(&rgba(w, h, true), w, h, image_webp::ColorType::Rgba8).unwrap();
}

fn write_jxl(path: &Path, w: u32, h: u32) {
    let data = rgb(w, h);
    let opts = zune_core::options::EncoderOptions::new(w as usize, h as usize, zune_core::colorspace::ColorSpace::RGB, zune_core::bit_depth::BitDepth::Eight);
    let mut out = Vec::new();
    zune_jpegxl::JxlSimpleEncoder::new(&data, opts).encode(&mut out).unwrap();
    std::fs::write(path, out).unwrap();
}

/// HEIC or AVIF through libheif's own encoders. `None` if this system has no encoder for it.
fn write_heif(path: &Path, w: u32, h: u32, format: libheif_rs::CompressionFormat) -> Option<()> {
    use libheif_rs::{Channel, ColorSpace, HeifContext, Image, LibHeif, RgbChroma};
    let lib = LibHeif::new();
    let mut enc = lib.encoder_for_format(format).ok()?;
    let mut img = Image::new(w, h, ColorSpace::Rgb(RgbChroma::Rgb)).ok()?;
    img.create_plane(Channel::Interleaved, w, h, 8).ok()?;
    {
        let planes = img.planes_mut();
        let p = planes.interleaved?;
        let src = rgb(w, h);
        for y in 0..h as usize {
            p.data[y * p.stride..y * p.stride + w as usize * 3].copy_from_slice(&src[y * w as usize * 3..(y + 1) * w as usize * 3]);
        }
    }
    let mut ctx = HeifContext::new().ok()?;
    ctx.encode_image(&img, &mut enc, None).ok()?;
    ctx.write_to_file(path.to_str()?).ok()
}

/// An EXIF block that says "turn this a quarter clockwise to show it".
fn exif_orientation(o: u16) -> Vec<u8> {
    let mut d = b"MM\0\x2a\0\0\0\x08\0\x01".to_vec();
    d.extend_from_slice(&[0x01, 0x12, 0, 3, 0, 0, 0, 1]);
    d.extend_from_slice(&o.to_be_bytes());
    d.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    d
}

#[test]
fn every_format_decodes_at_window_size_full_size_and_as_a_thumbnail() {
    let s = Scratch::new("formats");
    let (w, h) = (2400, 1600);
    write_jpeg(&s.path("a.jpg"), w, h, None);
    write_png(&s.path("a.png"), w, h);
    write_gif(&s.path("a.gif"), w as u16, h as u16, 1);
    write_webp(&s.path("a.webp"), w, h);
    write_with_image(&s.path("a.bmp"), w, h, image::ImageFormat::Bmp);
    write_with_image(&s.path("a.tiff"), w, h, image::ImageFormat::Tiff);
    write_with_image(&s.path("a.ico"), 256, 256, image::ImageFormat::Ico);
    write_jxl(&s.path("a.jxl"), w, h);
    std::fs::write(
        s.path("a.svg"),
        format!("<svg xmlns='http://www.w3.org/2000/svg' width='{w}' height='{h}'><rect width='100%' height='100%' fill='#36c'/><circle cx='50%' cy='50%' r='400' fill='#fc0'/></svg>"),
    )
    .unwrap();
    let mut files = vec![("a.jpg", "JPEG"), ("a.png", "PNG"), ("a.gif", "GIF"), ("a.webp", "WebP"), ("a.bmp", "BMP"), ("a.tiff", "TIFF"), ("a.jxl", "JPEG_XL"), ("a.svg", "SVG")];
    for (name, format, label) in [("a.heic", libheif_rs::CompressionFormat::Hevc, "HEIC"), ("a.avif", libheif_rs::CompressionFormat::Av1, "AVIF")] {
        match write_heif(&s.path(name), w, h, format) {
            Some(()) => files.push((name, label)),
            None => eprintln!("no {label} encoder here, so {label} isn't tested"),
        }
    }
    for (name, format) in files {
        let p = s.path(name);
        // A 1920x1080 screen gives a window of at most 1536x864: this picture fits at 1296x864.
        let d = decode(&p, &["--size", "1920x1080"]).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!((d.w, d.h, d.source, d.format.as_str()), (1296, 864, (w, h), format), "{name} at window size");
        let d = decode(&p, &["--size", "full"]).unwrap();
        assert_eq!((d.w, d.h), (w, h), "{name} at full size");
        let d = decode(&p, &["--thumbnail", "256"]).unwrap();
        assert_eq!((d.w, d.h), (256, 171), "{name} as a thumbnail");
    }
    let d = decode(&s.path("a.ico"), &["--size", "1920x1080"]).unwrap();
    assert_eq!((d.w, d.h, d.format.as_str()), (256, 256, "ICO"), "a small picture is never enlarged");
}

/// `--render`, with scratch folders and nothing to draw on but the file.
fn render(s: &Scratch, args: &[&str]) -> (Option<i32>, String) {
    let mut c = Command::new(BIN);
    c.arg("--render").args(args).current_dir(&s.0).env_remove("WAYLAND_DISPLAY").env_remove("WAYLAND_SOCKET").env("XDG_RUNTIME_DIR", &s.0);
    c.env("HOME", &s.0).env_remove("XDG_CONFIG_HOME").env_remove("XDG_STATE_HOME").env("XDG_CACHE_HOME", s.path("cache"));
    let out = c.output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
}

fn read_png(path: &Path) -> (u32, u32, Vec<[u8; 3]>) {
    let mut r = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap())).read_info().unwrap();
    let mut buf = vec![0; r.output_buffer_size().unwrap()];
    let i = r.next_frame(&mut buf).unwrap();
    assert_eq!(i.color_type, png::ColorType::Rgb);
    (i.width, i.height, buf.chunks(3).map(|c| [c[0], c[1], c[2]]).collect())
}

#[test]
fn render_draws_the_window_to_a_png_with_no_display() {
    let s = Scratch::new("render");
    // Twice as wide as high, plain blue: the light theme's background shows above and below.
    write_plain_png(&s.path("blue.png"), 200, 100, [0, 0, 255]);
    assert_eq!(render(&s, &["out.png", "--size", "100x100", "blue.png"]), (Some(0), String::new()));
    let (w, h, px) = read_png(&s.path("out.png"));
    let at = |x: usize, y: usize| px[y * 100 + x];
    assert_eq!((w, h), (100, 100));
    assert_eq!((at(50, 50), at(0, 30), at(99, 70)), ([0, 0, 255], [0, 0, 255], [0, 0, 255]), "the picture, as wide as the window");
    assert_eq!((at(50, 5), at(50, 95)), ([0xfa; 3], [0xfa; 3]), "the window around it");
    // With no size, the window it would open: no smaller than the smallest.
    assert_eq!(render(&s, &["out.png", "blue.png"]).0, Some(0));
    assert_eq!((read_png(&s.path("out.png")).0, read_png(&s.path("out.png")).1), (560, 420));
    // The size the app starts at, before it has a window.
    assert_eq!(render(&s, &["out.png", "--size", "1x1", "blue.png"]).0, Some(0));
    // The theme in use.
    std::fs::create_dir_all(s.path(".local/state/aliasos/current/theme")).unwrap();
    std::fs::write(s.path(".local/state/aliasos/current/theme/colors.toml"), "background = \"#102030\"\nforeground = \"#ffffff\"\n").unwrap();
    assert_eq!(render(&s, &["out.png", "--size", "100x100", "blue.png"]).0, Some(0));
    assert_eq!(read_png(&s.path("out.png")).2[0], [0x10, 0x20, 0x30]);
}

#[test]
fn render_says_what_it_cant_draw_and_never_writes_over_the_picture() {
    let s = Scratch::new("render-errors");
    std::fs::write(s.path("broken.png"), b"\x89PNG\r\n\x1a\nnope").unwrap();
    let (code, err) = render(&s, &["out.png", "--size", "300x200", "broken.png"]);
    assert!(code == Some(1) && err.contains("broken.png"), "{code:?} {err}");
    assert_eq!(read_png(&s.path("out.png")).0, 300, "the window saying why");
    write_png(&s.path("a.png"), 8, 8);
    let before = std::fs::read(s.path("a.png")).unwrap();
    std::os::unix::fs::symlink(s.path("a.png"), s.path("link.png")).unwrap();
    std::fs::hard_link(s.path("a.png"), s.path("hard.png")).unwrap();
    for out in ["a.png", "./a.png", "link.png", "hard.png"] {
        let (code, err) = render(&s, &[out, "a.png"]);
        assert!(code == Some(1) && err.contains("the picture itself"), "{code:?} {err}");
        assert_eq!(std::fs::read(s.path("a.png")).unwrap(), before);
    }
    std::fs::write(s.path("clip.mp4"), b"x").unwrap();
    assert!(render(&s, &["out2.png", "clip.mp4"]).1.contains("need a window"));
    let (code, err) = render(&s, &["out2.png", "--size", "100000x100000", "a.png"]);
    assert!(code == Some(1) && err.contains("limit"), "{err}");
    assert!(!s.path("out2.png").exists());
    assert_eq!(render(&s, &["no/such/folder/out.png", "a.png"]).0, Some(1));
}

#[test]
fn a_decode_can_be_told_as_json() {
    let s = Scratch::new("json");
    write_png(&s.path("a \"b\".png"), 40, 20);
    std::fs::write(s.path("broken.png"), b"nope").unwrap();
    let run = |name: &str| {
        let out = Command::new(BIN).arg("--headless-decode").arg(s.path(name)).args(["--size", "full", "--json"]).output().unwrap();
        (out.status.code(), String::from_utf8(out.stdout).unwrap())
    };
    let (code, text) = run("a \"b\".png");
    assert_eq!(code, Some(0));
    let start = format!(r#"{{"file":"{}/a \"b\".png","ok":true,"format":"PNG","animated":false,"source":{{"width":40,"height":20}},"decoded":{{"width":40,"height":20}},"ms":"#, s.0.display());
    assert!(text.starts_with(&start) && text.ends_with("}\n") && text.contains(r#","rss_kb":"#) && text.contains(r#","peak_kb":"#), "{text}");
    let (code, text) = run("broken.png");
    assert_eq!(code, Some(1));
    assert!(text.contains(r#"broken.png","ok":false,"error":""#), "{text}");
}

#[test]
fn heic_still_decodes_after_the_binary_is_replaced_or_removed() {
    use std::os::fd::AsRawFd;
    let s = Scratch::new("upgrade");
    if write_heif(&s.path("a.heic"), 64, 48, libheif_rs::CompressionFormat::Hevc).is_none() {
        eprintln!("no HEIC encoder here; skipped");
        return;
    }
    for replaced in [false, true] {
        // Running from a file that's since been deleted, as after a package upgrade: the
        // kernel then names this program ".../alias-view (deleted)".
        let exe = s.path("alias-view");
        std::fs::copy(BIN, &exe).unwrap();
        let running = std::fs::File::open(&exe).unwrap();
        std::fs::remove_file(&exe).unwrap();
        if replaced {
            std::fs::copy(BIN, &exe).unwrap();
        }
        let via = format!("/proc/{}/fd/{}", std::process::id(), running.as_raw_fd());
        let out = Command::new(&via).arg("--headless-decode").arg(s.path("a.heic")).output().unwrap();
        assert!(out.status.success(), "replaced={replaced}: {}", String::from_utf8_lossy(&out.stderr));
        let _ = std::fs::remove_file(&exe);
    }
}

#[test]
fn exif_orientation_turns_the_picture() {
    let s = Scratch::new("orient");
    for o in 1..=8u16 {
        let p = s.path(&format!("o{o}.jpg"));
        write_jpeg(&p, 400, 200, Some(&exif_orientation(o)));
        let d = decode(&p, &["--size", "full"]).unwrap();
        let expect = if o >= 5 { (200, 400) } else { (400, 200) };
        assert_eq!((d.w, d.h), expect, "orientation {o}");
        assert_eq!(d.source, expect, "orientation {o}: the size reported is the size shown");
    }
}

#[test]
fn an_animated_gif_reports_its_first_frame() {
    let s = Scratch::new("anim");
    write_gif(&s.path("m.gif"), 64, 48, 4);
    let d = decode(&s.path("m.gif"), &["--size", "1920x1080"]).unwrap();
    assert_eq!((d.w, d.h), (64, 48));
}

#[test]
fn a_big_jpeg_at_window_size_stays_small_in_memory() {
    let s = Scratch::new("memory");
    write_jpeg(&s.path("big.jpg"), 6000, 4000, None);
    let d = decode(&s.path("big.jpg"), &["--size", "1920x1080"]).unwrap();
    assert_eq!((d.w, d.h), (1296, 864));
    // The full picture would be 96 MB as pixels; the window's copy is 4.5 MB.
    assert!(d.rss_kb < 60 * 1024, "RSS {} KB", d.rss_kb);
}

#[test]
fn not_a_picture_and_bad_arguments_fail_cleanly() {
    let s = Scratch::new("errors");
    std::fs::write(s.path("notes.txt"), "hello").unwrap();
    assert!(decode(&s.path("notes.txt"), &["--size", "1920x1080"]).unwrap_err().contains("not a picture"));
    std::fs::write(s.path("broken.jpg"), [0xFF, 0xD8, 0xFF, 0xE0, 0, 4]).unwrap();
    assert!(decode(&s.path("broken.jpg"), &["--size", "1920x1080"]).is_err());
    let out = Command::new(BIN).arg("--bogus").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let out = Command::new(BIN).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("Usage"));
    let out = Command::new(BIN).arg("--help").output().unwrap();
    assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("Ctrl+C"));
    let out = Command::new(BIN).arg(s.path("missing.jpg")).env_remove("WAYLAND_DISPLAY").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
}

/// A run that should stop before any window. If it didn't, there's no display for it.
fn refused(file: &Path, s: &Scratch, env: &[(&str, &str)]) -> (Option<i32>, String) {
    let mut c = Command::new(BIN);
    c.arg(file).env_clear().env("HOME", &s.0).env("XDG_RUNTIME_DIR", &s.0).env("WAYLAND_DISPLAY", "nowhere").env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent");
    let out = c.envs(env.iter().copied()).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn a_test_session_starts_only_with_a_scratch_data_folder_and_a_time_it_can_read() {
    let s = Scratch::new("session");
    write_png(&s.path("a.png"), 4, 4);
    let (file, data) = (s.path("a.png"), s.path("data"));
    let data = data.to_str().unwrap();
    let on = ("ALIAS_VIEW_TEST_SESSION", "1");
    let (code, err) = refused(&file, &s, &[on]);
    assert!(code == Some(2) && err.contains("XDG_DATA_HOME"), "{code:?} {err}");
    let (code, err) = refused(&file, &s, &[on, ("XDG_DATA_HOME", data), ("ALIAS_FAKE_NOW", "yesterday")]);
    assert!(code == Some(2) && err.contains("ALIAS_FAKE_NOW"), "{code:?} {err}");
    // With both right it gets as far as looking for a display; so does an ordinary run,
    // whatever ALIAS_FAKE_NOW says.
    for env in [&[on, ("XDG_DATA_HOME", data), ("ALIAS_FAKE_NOW", "2026-12-08T09:00:00-07:00")][..], &[("ALIAS_FAKE_NOW", "yesterday")]] {
        let (code, err) = refused(&file, &s, env);
        assert!(code == Some(1) && !err.contains("test session") && !err.contains("ALIAS_FAKE_NOW"), "{code:?} {err}");
    }
}
