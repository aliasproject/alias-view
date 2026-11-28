//! Opening pictures: finding the format from the first bytes, reading the size before
//! the pixels, and decoding only as many pixels as will be shown.

pub mod anim;
pub mod heif;
pub mod jpeg;

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use crate::exif::{self, Exif};
use crate::pixels::{self, Pixels, RowShrinker};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Jpeg,
    Png,
    Gif,
    WebP,
    Bmp,
    Tiff,
    Ico,
    Avif,
    Heic,
    Jxl,
    Svg,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Format::Jpeg => "JPEG",
            Format::Png => "PNG",
            Format::Gif => "GIF",
            Format::WebP => "WebP",
            Format::Bmp => "BMP",
            Format::Tiff => "TIFF",
            Format::Ico => "ICO",
            Format::Avif => "AVIF",
            Format::Heic => "HEIC",
            Format::Jxl => "JPEG XL",
            Format::Svg => "SVG",
        }
    }

    /// Recognises a picture by its first bytes. `name` breaks the tie for SVG, which is
    /// text and has no fixed signature.
    pub fn sniff(head: &[u8], name: &str) -> Option<Format> {
        let lower = name.to_ascii_lowercase();
        Some(match head {
            [0xFF, 0xD8, 0xFF, ..] => Format::Jpeg,
            [0x89, b'P', b'N', b'G', ..] => Format::Png,
            [b'G', b'I', b'F', b'8', ..] => Format::Gif,
            [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Format::WebP,
            [b'B', b'M', ..] => Format::Bmp,
            [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] => Format::Tiff,
            [0, 0, 1, 0, ..] => Format::Ico,
            [0xFF, 0x0A, ..] | [0, 0, 0, 0x0C, b'J', b'X', b'L', b' ', ..] => Format::Jxl,
            [_, _, _, _, b'f', b't', b'y', b'p', rest @ ..] => {
                let brands: Vec<&[u8]> = rest.chunks(4).take(8).collect();
                if brands.iter().any(|b| matches!(*b, b"avif" | b"avis")) {
                    Format::Avif
                } else if brands.iter().any(|b| matches!(*b, b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis" | b"mif1" | b"msf1")) {
                    Format::Heic
                } else {
                    return None;
                }
            }
            _ if lower.ends_with(".svgz") && head.starts_with(&[0x1f, 0x8b]) => Format::Svg,
            _ if lower.ends_with(".svg") || looks_like_svg(head) => Format::Svg,
            _ => return None,
        })
    }
}

fn looks_like_svg(head: &[u8]) -> bool {
    let text = String::from_utf8_lossy(&head[..head.len().min(1024)]);
    text.contains("<svg")
}

/// Every extension the folder listing treats as a picture. Opening a file by name
/// sniffs its bytes instead, so a wrong extension still opens.
pub const EXTENSIONS: &[&str] = &["jpg", "jpeg", "jpe", "jfif", "png", "gif", "webp", "bmp", "dib", "tif", "tiff", "ico", "avif", "heic", "heif", "hif", "jxl", "svg", "svgz"];

pub fn is_picture_name(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && EXTENSIONS.iter().any(|e| ext.eq_ignore_ascii_case(e)))
}

/// How big a copy to make.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Want {
    /// Fit inside this box, in displayed (oriented) pixels, never bigger than the picture.
    Fit(u32, u32),
    /// Every pixel the picture has.
    Full,
}

/// What the info panel shows.
#[derive(Clone, Debug, Default)]
pub struct Info {
    pub format: Option<Format>,
    /// As displayed, so after orientation.
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    pub taken: Option<String>,
    pub camera: Option<String>,
    pub animated: bool,
}

pub struct Decoded {
    pub info: Info,
    pub pixels: Pixels,
    /// For a moving picture, what plays the frames after the first.
    pub anim: Option<anim::Player>,
}

/// Decodes `path` in one go at the size `want` asks for.
pub fn decode(path: &Path, want: Want, threads: usize) -> Result<Decoded, String> {
    decode_with(path, threads, |_| want)
}

/// Decodes `path`. Once the headers are read, `want` is told what they said and gives
/// the size to decode at: the window opens meanwhile, and its size comes from them.
pub fn decode_with(path: &Path, threads: usize, want: impl FnOnce(&Info) -> Want) -> Result<Decoded, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    decode_as(path, &name, threads, want)
}

/// Decodes `path` as a file called `name`, which tells an SVG by its extension: for a
/// path that doesn't carry the name, like `/proc`'s link to an open file.
pub fn decode_named(path: &Path, name: &str, want: Want, threads: usize) -> Result<Decoded, String> {
    decode_as(path, name, threads, |_| want)
}

fn decode_as(path: &Path, name: &str, threads: usize, want: impl FnOnce(&Info) -> Want) -> Result<Decoded, String> {
    let mut file = File::open(path).map_err(|e| describe(&e))?;
    let bytes = file.metadata().map_err(|e| describe(&e))?.len();
    let mut head = [0u8; 64];
    let n = read_up_to(&mut file, &mut head).map_err(|e| describe(&e))?;
    let format = Format::sniff(&head[..n], name).ok_or("not a picture Alias View knows")?;
    drop(file);
    let mut info = Info { format: Some(format), bytes, ..Default::default() };
    let mut d = match format {
        Format::Jpeg => decode_jpeg(path, &mut info, threads, want)?,
        Format::Png => decode_png(path, &mut info, threads, want)?,
        Format::Gif => anim::decode_gif(path, &mut info, threads, want)?,
        Format::WebP => anim::decode_webp(path, &mut info, threads, want)?,
        Format::Bmp | Format::Tiff | Format::Ico => decode_image_crate(path, format, &mut info, threads, want)?,
        Format::Heic | Format::Avif => heif::decode(path, &mut info, threads, want)?,
        Format::Jxl => decode_jxl(path, &mut info, threads, want)?,
        Format::Svg => decode_svg(path, &mut info, want)?,
    };
    d.info = info;
    Ok(d)
}

/// An empty buffer with room for `n` pixels, or an error where `with_capacity` would abort.
fn reserved(n: usize) -> Result<Vec<u32>, String> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| pixels::NO_MEMORY.to_string())?;
    Ok(v)
}

fn read_up_to(f: &mut File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

pub fn describe(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => "it isn't there any more".into(),
        std::io::ErrorKind::PermissionDenied => "permission denied".into(),
        _ => e.to_string(),
    }
}

/// The box in stored (unoriented) pixels that `want` means for a picture `w`x`h` as
/// stored, shown with orientation `o`.
pub fn stored_box(want: Want, w: u32, h: u32, o: u8) -> (u32, u32) {
    match want {
        Want::Full => (w, h),
        Want::Fit(bw, bh) => {
            let (bw, bh) = if exif::transposes(o) { (bh, bw) } else { (bw, bh) };
            crate::view::fit_size(w, h, bw, bh)
        }
    }
}

/// Sets the displayed size from the stored one.
fn set_size(info: &mut Info, w: u32, h: u32, o: u8) {
    (info.width, info.height) = if exif::transposes(o) { (h, w) } else { (w, h) };
}

fn apply_exif(info: &mut Info, e: &Exif) {
    info.taken = e.taken.clone();
    info.camera = e.camera.clone();
}

/// Brings a decoded picture to exactly the size wanted, then upright.
fn finish(p: Pixels, target: (u32, u32), o: u8, threads: usize) -> Result<Pixels, String> {
    let p = if (p.w, p.h) != target && target.0 <= p.w && target.1 <= p.h { pixels::area(&p, (0.0, 0.0, p.w as f64, p.h as f64), target.0, target.1, threads)? } else { p };
    exif::orient(p, o)
}

fn still(pixels: Pixels) -> Decoded {
    Decoded { info: Info::default(), pixels, anim: None }
}

fn decode_jpeg(path: &Path, info: &mut Info, threads: usize, want: impl FnOnce(&Info) -> Want) -> Result<Decoded, String> {
    let data = std::fs::read(path).map_err(|e| describe(&e))?;
    let head = jpeg::Jpeg::header_only(&data).map_err(|e| format!("broken JPEG ({e:?})"))?;
    let ex = head.exif.clone().map(|r| exif::parse(&data[r])).unwrap_or(Exif { orientation: 1, ..Default::default() });
    apply_exif(info, &ex);
    set_size(info, head.width, head.height, ex.orientation);
    let target = stored_box(want(info), head.width, head.height, ex.orientation);
    pixels::check_size(target.0, target.1)?;
    match jpeg::Jpeg::parse(&data) {
        Ok(j) => {
            let n = j.scale_for(target.0, target.1);
            let p = j.decode(&data, n, target, threads).map_err(|e| match e {
                jpeg::Error::TooBig => pixels::too_big(head.width, head.height),
                jpeg::Error::NoMemory => pixels::NO_MEMORY.to_string(),
                e => format!("broken JPEG ({e:?})"),
            })?;
            drop(data);
            Ok(still(finish(p, target, ex.orientation, threads)?))
        }
        Err(_) => {
            // Progressive, CMYK and the rest: the general decoder, which can still scale.
            // It holds every coefficient at full size, so the whole picture must fit.
            pixels::check_size(head.width, head.height)?;
            let mut d = jpeg_decoder::Decoder::new(std::io::Cursor::new(&data));
            // Its coefficient buffers take 2 bytes a sample for each of up to 4
            // components, so its own cap allows that much for a picture at the limit.
            d.set_max_decoding_buffer_size(pixels::MAX_PIXELS as usize * 2 * 4);
            d.read_info().map_err(|e| format!("broken JPEG ({e})"))?;
            let _ = d.scale(target.0.min(u16::MAX as u32) as u16, target.1.min(u16::MAX as u32) as u16);
            let raw = d.decode().map_err(|e| format!("broken JPEG ({e})"))?;
            let i = d.info().ok_or("broken JPEG")?;
            let (w, h) = (i.width as u32, i.height as u32);
            let px: Vec<u32> = match i.pixel_format {
                jpeg_decoder::PixelFormat::L8 => raw.iter().map(|&v| pixels::argb(255, v as u32, v as u32, v as u32)).collect(),
                jpeg_decoder::PixelFormat::L16 => raw.as_chunks::<2>().0.iter().map(|c| pixels::argb(255, c[0] as u32, c[0] as u32, c[0] as u32)).collect(),
                jpeg_decoder::PixelFormat::RGB24 => raw.as_chunks::<3>().0.iter().map(|c| pixels::argb(255, c[0] as u32, c[1] as u32, c[2] as u32)).collect(),
                // Adobe's CMYK is stored inverted.
                jpeg_decoder::PixelFormat::CMYK32 => raw
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| {
                        let k = c[3] as u32;
                        pixels::argb(255, c[0] as u32 * k / 255, c[1] as u32 * k / 255, c[2] as u32 * k / 255)
                    })
                    .collect(),
            };
            drop(raw);
            drop(data);
            Ok(still(finish(Pixels { w, h, px, opaque: true }, target, ex.orientation, threads)?))
        }
    }
}

fn decode_png(path: &Path, info: &mut Info, threads: usize, want: impl FnOnce(&Info) -> Want) -> Result<Decoded, String> {
    let file = File::open(path).map_err(|e| describe(&e))?;
    let mut dec = png::Decoder::new(BufReader::with_capacity(256 * 1024, file));
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = dec.read_info().map_err(|e| format!("broken PNG ({e})"))?;
    let (w, h, interlaced) = {
        let i = reader.info();
        (i.width, i.height, i.interlaced)
    };
    let ex = reader.info().exif_metadata.as_ref().map(|e| exif::parse(e)).unwrap_or(Exif { orientation: 1, ..Default::default() });
    apply_exif(info, &ex);
    set_size(info, w, h, ex.orientation);
    let target = stored_box(want(info), w, h, ex.orientation);
    let (color, _) = reader.output_color_type();
    let to_px = move |row: &[u8], out: &mut Vec<u32>| {
        out.clear();
        match color {
            png::ColorType::Grayscale => out.extend(row.iter().map(|&v| pixels::argb(255, v as u32, v as u32, v as u32))),
            png::ColorType::GrayscaleAlpha => out.extend(row.as_chunks::<2>().0.iter().map(|c| pixels::from_rgba(c[0], c[0], c[0], c[1]))),
            png::ColorType::Rgb => out.extend(row.as_chunks::<3>().0.iter().map(|c| pixels::argb(255, c[0] as u32, c[1] as u32, c[2] as u32))),
            _ => out.extend(row.as_chunks::<4>().0.iter().map(|c| pixels::from_rgba(c[0], c[1], c[2], c[3]))),
        }
    };
    let mut line = Vec::with_capacity(w as usize);
    if interlaced {
        // Interlaced rows arrive out of order, so the whole picture has to be read first.
        pixels::check_size(w, h)?;
        let mut buf = pixels::try_vec(0, reader.output_buffer_size().ok_or("PNG too big")?)?;
        let fi = reader.next_frame(&mut buf).map_err(|e| format!("broken PNG ({e})"))?;
        let mut px = reserved(w as usize * h as usize)?;
        for row in buf[..fi.buffer_size()].chunks_exact(fi.line_size) {
            to_px(row, &mut line);
            px.extend_from_slice(&line);
        }
        let opaque = px.iter().all(|p| p >> 24 == 255);
        return Ok(still(finish(Pixels { w, h, px, opaque }, target, ex.orientation, threads)?));
    }
    // Row by row into the shrinker: a big PNG is never in memory at full size.
    if target == (w, h) {
        pixels::check_size(w, h)?;
        let mut px = reserved(w as usize * h as usize)?;
        while let Some(row) = reader.next_row().map_err(|e| format!("broken PNG ({e})"))? {
            to_px(row.data(), &mut line);
            px.extend_from_slice(&line);
        }
        px.resize(w as usize * h as usize, 0);
        let opaque = px.iter().all(|p| p >> 24 == 255);
        return Ok(still(exif::orient(Pixels { w, h, px, opaque }, ex.orientation)?));
    }
    let mut shrink = RowShrinker::new(w, h, target.0, target.1)?;
    while let Some(row) = reader.next_row().map_err(|e| format!("broken PNG ({e})"))? {
        to_px(row.data(), &mut line);
        shrink.push(&line);
    }
    Ok(still(exif::orient(shrink.finish(), ex.orientation)?))
}

fn decode_image_crate(path: &Path, format: Format, info: &mut Info, threads: usize, want: impl FnOnce(&Info) -> Want) -> Result<Decoded, String> {
    use image::ImageDecoder;
    let file = BufReader::with_capacity(256 * 1024, File::open(path).map_err(|e| describe(&e))?);
    let fmt = match format {
        Format::Bmp => image::ImageFormat::Bmp,
        Format::Tiff => image::ImageFormat::Tiff,
        _ => image::ImageFormat::Ico,
    };
    let mut reader = image::ImageReader::with_format(file, fmt);
    reader.no_limits();
    let mut dec = reader.into_decoder().map_err(|e| format!("broken {} ({e})", format.name()))?;
    let o = match dec.orientation() {
        Ok(o) => orientation_number(o),
        Err(_) => 1,
    };
    if let Ok(Some(raw)) = dec.exif_metadata() {
        apply_exif(info, &exif::parse(&raw));
    }
    let (w, h) = dec.dimensions();
    set_size(info, w, h, o);
    let target = stored_box(want(info), w, h, o);
    // The image crate decodes the whole picture before anything shrinks it.
    pixels::check_size(w, h)?;
    let img = image::DynamicImage::from_decoder(dec).map_err(|e| format!("broken {} ({e})", format.name()))?;
    // Straight from the decoder's own layout where it's 8-bit; anything else converts.
    let p = match &img {
        image::DynamicImage::ImageLuma8(b) => pixels::from_bytes(b.as_raw(), w, h, 1, target, threads),
        image::DynamicImage::ImageLumaA8(b) => pixels::from_bytes(b.as_raw(), w, h, 2, target, threads),
        image::DynamicImage::ImageRgb8(b) => pixels::from_bytes(b.as_raw(), w, h, 3, target, threads),
        image::DynamicImage::ImageRgba8(b) => pixels::from_bytes(b.as_raw(), w, h, 4, target, threads),
        other => pixels::from_bytes(other.to_rgba8().as_raw(), w, h, 4, target, threads),
    }?;
    drop(img);
    Ok(still(exif::orient(p, o)?))
}

fn orientation_number(o: image::metadata::Orientation) -> u8 {
    use image::metadata::Orientation::*;
    match o {
        NoTransforms => 1,
        FlipHorizontal => 2,
        Rotate180 => 3,
        FlipVertical => 4,
        Rotate90FlipH => 5,
        Rotate90 => 6,
        Rotate270FlipH => 7,
        Rotate270 => 8,
    }
}

fn decode_jxl(path: &Path, info: &mut Info, threads: usize, want: impl FnOnce(&Info) -> Want) -> Result<Decoded, String> {
    let image = jxl_oxide::JxlImage::builder().open(path).map_err(|e| format!("broken JPEG XL ({e})"))?;
    // jxl-oxide applies the orientation itself, and reports the size with it applied.
    let (w, h) = (image.width(), image.height());
    set_size(info, w, h, 1);
    let target = stored_box(want(info), w, h, 1);
    // jxl-oxide renders the whole frame before a row of it is read.
    pixels::check_size(w, h)?;
    let render = image.render_frame(0).map_err(|e| format!("broken JPEG XL ({e})"))?;
    let mut stream = render.stream();
    let channels = stream.channels() as usize;
    // A row at a time from jxl-oxide's own buffers into the shrinker: no 8-bit copy of
    // the whole picture is made on top of its own.
    let mut line = vec![0u8; w as usize * channels];
    let mut px = vec![0u32; w as usize];
    let mut shrink = if target != (w, h) { Some(RowShrinker::new(w, h, target.0, target.1)?) } else { None };
    let mut full = if shrink.is_none() { reserved(w as usize * h as usize)? } else { Vec::new() };
    for _ in 0..h {
        if stream.write_to_buffer(&mut line) < line.len() {
            break;
        }
        let row = pixels::from_bytes(&line, w, 1, channels, (w, 1), 1)?;
        px.copy_from_slice(&row.px);
        match &mut shrink {
            Some(s) => s.push(&px),
            None => full.extend_from_slice(&px),
        }
    }
    drop(render);
    let mut p = match shrink {
        Some(s) => s.finish(),
        None => {
            full.resize(w as usize * h as usize, 0);
            Pixels { w, h, px: full, opaque: true }
        }
    };
    p.opaque = channels % 2 == 1 || p.px.iter().all(|v| v >> 24 == 255);
    let _ = threads;
    Ok(still(p))
}

/// The most an .svgz may unpack to. A few kilobytes of gzip can hold gigabytes, and this
/// runs for neighbours and grid thumbnails too, so the cap keeps one hostile file from
/// taking the viewer's memory. Real SVGs are far smaller.
const MAX_SVGZ: u64 = 64 << 20;

pub fn unpack_svgz(data: &[u8]) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut out = Vec::with_capacity(data.len().saturating_mul(4).min(MAX_SVGZ as usize));
    flate2::read::GzDecoder::new(data).take(MAX_SVGZ + 1).read_to_end(&mut out).map_err(|e| format!("broken SVG ({e})"))?;
    if out.len() as u64 > MAX_SVGZ {
        return Err(format!("it unpacks to more than Alias View's limit of {} MB for an .svgz", MAX_SVGZ >> 20));
    }
    Ok(out)
}

fn decode_svg(path: &Path, info: &mut Info, want: impl FnOnce(&Info) -> Want) -> Result<Decoded, String> {
    use resvg::{tiny_skia, usvg};
    let data = std::fs::read(path).map_err(|e| describe(&e))?;
    // An .svgz is unpacked first, so the check for text below reads the SVG itself.
    let data = if data.starts_with(&[0x1f, 0x8b]) { unpack_svgz(&data)? } else { data };
    let mut opt = usvg::Options { resources_dir: path.parent().map(|p| p.to_path_buf()), ..Default::default() };
    // Most SVGs have no text. For those that do, loading every font on the system takes
    // a quarter of a second, so only fontconfig's choice for each generic family loads.
    if has_text(&data) {
        let db = opt.fontdb_mut();
        for generic in ["sans-serif", "serif", "monospace"] {
            let Some((file, _)) = crate::text::fc_match(generic) else { continue };
            let before = db.len();
            if db.load_font_file(&file).is_err() || db.len() == before {
                continue;
            }
            let Some(family) = db.faces().last().and_then(|f| f.families.first()).map(|f| f.0.clone()) else { continue };
            match generic {
                "sans-serif" => db.set_sans_serif_family(family),
                "serif" => db.set_serif_family(family),
                _ => db.set_monospace_family(family),
            }
        }
    }
    let tree = usvg::Tree::from_data(&data, &opt).map_err(|e| format!("broken SVG ({e})"))?;
    let size = tree.size();
    let (w, h) = (size.width().ceil().max(1.0) as u32, size.height().ceil().max(1.0) as u32);
    set_size(info, w, h, 1);
    // A drawing has no natural pixel count: "full" means its own size, and fitting may
    // draw it larger than that when the window is.
    let (tw, th) = match want(info) {
        Want::Full => (w, h),
        Want::Fit(bw, bh) => {
            let s = (bw as f32 / size.width()).min(bh as f32 / size.height());
            ((size.width() * s).round().max(1.0) as u32, (size.height() * s).round().max(1.0) as u32)
        }
    };
    pixels::check_size(tw, th)?;
    let mut pixmap = tiny_skia::Pixmap::new(tw, th).ok_or("SVG too big")?;
    let t = tiny_skia::Transform::from_scale(tw as f32 / size.width(), th as f32 / size.height());
    resvg::render(&tree, t, &mut pixmap.as_mut());
    // tiny-skia is premultiplied RGBA already.
    let mut opaque = true;
    let px = pixmap
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| {
            opaque &= c[3] == 255;
            pixels::argb(c[3] as u32, c[0] as u32, c[1] as u32, c[2] as u32)
        })
        .collect();
    Ok(still(Pixels { w: tw, h: th, px, opaque }))
}

/// Whether an SVG might have text, so needs fonts.
fn has_text(data: &[u8]) -> bool {
    data.windows(5).any(|w| w == b"<text")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_are_known_by_their_first_bytes() {
        let cases: [(&[u8], &str, Format); 12] = [
            (&[0xFF, 0xD8, 0xFF, 0xE0], "x", Format::Jpeg),
            (b"\x89PNG\r\n", "x.jpg", Format::Png),
            (b"GIF89a", "x", Format::Gif),
            (b"RIFF\0\0\0\0WEBPVP8 ", "x", Format::WebP),
            (b"BM\0\0", "x", Format::Bmp),
            (b"II*\0", "x", Format::Tiff),
            (b"MM\0*", "x", Format::Tiff),
            (&[0, 0, 1, 0, 1, 0], "x", Format::Ico),
            (b"\0\0\0\x1cftypavif\0\0\0\0avifmif1", "x", Format::Avif),
            (b"\0\0\0\x18ftypheic\0\0\0\0mif1heic", "x", Format::Heic),
            (&[0xFF, 0x0A, 0], "x", Format::Jxl),
            (b"<?xml version=\"1.0\"?><svg", "x", Format::Svg),
        ];
        for (head, name, f) in cases {
            assert_eq!(Format::sniff(head, name), Some(f), "{f:?}");
        }
        assert_eq!(Format::sniff(b"hello", "notes.txt"), None);
        assert_eq!(Format::sniff(b"\0\0\0\x18ftypisom", "clip.mp4"), None);
    }

    #[test]
    fn picture_names_by_extension() {
        assert!(is_picture_name("a.JPG") && is_picture_name("b.heic") && is_picture_name("c.svgz"));
        assert!(!is_picture_name("notes.txt") && !is_picture_name(".jpg") && !is_picture_name("jpg"));
    }

    /// A JPEG of a few hundred bytes whose frame header says it's `w`x`h`.
    fn claiming(w: u16, h: u16, grey: bool) -> Vec<u8> {
        let mut data = Vec::new();
        let mut e = jpeg_encoder::Encoder::new(&mut data, 90);
        e.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_2_0);
        let (px, ty) = if grey { (vec![90u8; 16 * 16], jpeg_encoder::ColorType::Luma) } else { (vec![90u8; 16 * 16 * 3], jpeg_encoder::ColorType::Rgb) };
        e.encode(&px, 16, 16, ty).unwrap();
        let sof = data.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
        data[sof + 5..sof + 7].copy_from_slice(&h.to_be_bytes());
        data[sof + 7..sof + 9].copy_from_slice(&w.to_be_bytes());
        data
    }

    #[test]
    fn a_huge_declared_size_is_an_error_at_full_size_and_fine_on_screen() {
        let dir = std::env::temp_dir().join(format!("alias-view-huge-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for grey in [true, false] {
            let path = dir.join(if grey { "grey.jpg" } else { "rgb.jpg" });
            std::fs::write(&path, claiming(65535, 65535, grey)).unwrap();
            // 17 GB at full size used to be asked for, and the allocation aborted.
            let err = decode(&path, Want::Full, 4).err().expect("too big at full size");
            assert!(err.contains("limit"), "{err}");
            // The screen copy is decoded at 1/8 scale and stays small.
            let d = decode(&path, Want::Fit(864, 864), 4).unwrap();
            assert_eq!((d.pixels.w, d.pixels.h, d.info.width), (864, 864, 65535));
        }
        std::fs::write(dir.join("ok.jpg"), claiming(4000, 3000, true)).unwrap();
        assert_eq!(decode(&dir.join("ok.jpg"), Want::Full, 4).unwrap().pixels.w, 4000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `data` gzipped, with stored (uncompressed) deflate blocks: no encoder needed.
    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
        let chunks: Vec<&[u8]> = data.chunks(65535).collect();
        for (i, c) in chunks.iter().enumerate() {
            out.push((i + 1 == chunks.len()) as u8);
            out.extend_from_slice(&(c.len() as u16).to_le_bytes());
            out.extend_from_slice(&(!(c.len() as u16)).to_le_bytes());
            out.extend_from_slice(c);
        }
        let mut crc = !0u32;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        out.extend_from_slice(&(!crc).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out
    }

    #[test]
    fn text_in_an_svgz_gets_its_fonts() {
        if crate::text::fc_match("sans-serif").is_none() {
            eprintln!("no fontconfig here; skipped");
            return;
        }
        let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='200' height='60'><rect width='200' height='60' fill='white'/><text x='10' y='45' font-family='sans-serif' font-size='40' fill='black'>Hello</text></svg>";
        let dir = std::env::temp_dir().join(format!("alias-view-svgz-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("words.svgz");
        std::fs::write(&path, gzip(svg.as_bytes())).unwrap();
        let d = decode(&path, Want::Full, 1).unwrap();
        // Text with no fonts loaded draws nothing, leaving only the white.
        let dark = d.pixels.px.iter().filter(|&&p| (p >> 8) & 255 < 100).count();
        assert!(dark > 100, "{dark} dark pixels: the text wasn't drawn");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_svgz_that_unpacks_past_the_limit_is_refused() {
        use std::io::Write;
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(b"<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'>").unwrap();
        let pad = vec![b' '; 1 << 20];
        for _ in 0..(MAX_SVGZ >> 20) {
            enc.write_all(&pad).unwrap();
        }
        enc.write_all(b"</svg>").unwrap();
        let bomb = enc.finish().unwrap();
        assert!(bomb.len() < 1 << 20, "{} bytes", bomb.len());
        let e = unpack_svgz(&bomb).unwrap_err();
        assert!(e.contains("limit"), "{e}");
        assert!(unpack_svgz(&gzip(b"<svg/>")).unwrap() == b"<svg/>");
    }

    #[test]
    fn the_fit_box_turns_with_the_picture() {
        // A 4000x3000 photo stored sideways shows as 3000x4000; fitting it in 1000x1000
        // means 750x1000 shown, so 1000x750 stored.
        assert_eq!(stored_box(Want::Fit(1000, 1000), 4000, 3000, 6), (1000, 750));
        assert_eq!(stored_box(Want::Fit(1000, 500), 4000, 3000, 1), (667, 500));
        assert_eq!(stored_box(Want::Full, 4000, 3000, 8), (4000, 3000));
    }
}
