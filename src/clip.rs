//! What Ctrl+C puts on the clipboard: the picture as PNG, made at full size only when
//! another program pastes it, and the file's own bytes for formats others take as is.

use std::path::Path;

use crate::decode::{self, Format, Want};
use crate::pixels;

pub fn mime_of(f: Format) -> Option<&'static str> {
    Some(match f {
        Format::Jpeg => "image/jpeg",
        Format::Png => "image/png",
        Format::Gif => "image/gif",
        Format::WebP => "image/webp",
        Format::Bmp => "image/bmp",
        Format::Tiff => "image/tiff",
        Format::Avif => "image/avif",
        Format::Heic => "image/heic",
        Format::Jxl => "image/jxl",
        Format::Svg => "image/svg+xml",
        Format::Ico => return None,
    })
}

/// The picture at full size as a PNG file's bytes.
pub fn png_of(path: &Path, threads: usize) -> Option<Vec<u8>> {
    let d = decode::decode(path, Want::Full, threads).ok()?;
    encode_png(&d.pixels)
}

pub fn encode_png(p: &pixels::Pixels) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, p.w, p.h);
        enc.set_color(if p.opaque { png::ColorType::Rgb } else { png::ColorType::Rgba });
        enc.set_depth(png::BitDepth::Eight);
        // Pasting is waited on; the fast setting is a small price in size.
        enc.set_compression(png::Compression::Fast);
        let mut w = enc.write_header().ok()?;
        let data: Vec<u8> = if p.opaque { p.px.iter().flat_map(|&v| [(v >> 16) as u8, (v >> 8) as u8, v as u8]).collect() } else { p.px.iter().flat_map(|&v| pixels::to_rgba(v)).collect() };
        w.write_image_data(&data).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copied_picture_reads_back_the_same() {
        let p = pixels::Pixels { w: 2, h: 1, px: vec![pixels::argb(255, 10, 20, 30), pixels::argb(255, 200, 100, 0)], opaque: true };
        let bytes = encode_png(&p).unwrap();
        let mut r = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().unwrap();
        let mut buf = vec![0; r.output_buffer_size().unwrap()];
        let info = r.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (2, 1));
        assert_eq!(&buf[..6], &[10, 20, 30, 200, 100, 0]);
    }
}
