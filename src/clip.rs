//! What Ctrl+C puts on the clipboard: the picture as PNG, made at full size only when
//! another program pastes it, the file's own bytes for formats others take as is, and
//! the file itself as a `text/uri-list`, which file managers such as Gannet paste.
//!
//! Both are read from the file opened at copy time, not from its path at paste time:
//! Delete moves the file into the Trash and a rename moves it elsewhere, and either
//! keeps the inode the open file points at, so a later paste still has the picture.

use std::fs::File;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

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

/// A copied picture: its file, held open until the clipboard lets it go.
pub struct Copied {
    file: File,
    /// Its name when copied, which tells an SVG by its extension.
    name: String,
    path: PathBuf,
}

impl Copied {
    pub fn open(path: &Path) -> std::io::Result<Copied> {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Ok(Copied { file: File::open(path)?, name, path: path.to_path_buf() })
    }

    /// The file's bytes, read by position so the open file's offset doesn't matter.
    pub fn bytes(&self) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(self.file.metadata().map_or(0, |m| m.len() as usize));
        let mut buf = vec![0u8; 1 << 20];
        loop {
            match self.file.read_at(&mut buf, out.len() as u64) {
                Ok(0) => return Some(out),
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return None,
            }
        }
    }

    /// Whether the file is gzipped, as an .svgz (or an .svg saved gzipped) is.
    pub fn is_gzip(&self) -> bool {
        let mut head = [0u8; 2];
        self.file.read_exact_at(&mut head, 0).is_ok() && head == [0x1f, 0x8b]
    }

    /// The file's bytes as its own type: a gzipped SVG unpacked, as the
    /// `image/svg+xml` a paste expects, whatever its name. `None` if that fails.
    pub fn offered_bytes(&self) -> Option<Vec<u8>> {
        let b = self.bytes()?;
        if b.starts_with(&[0x1f, 0x8b]) { decode::unpack_svgz(&b).ok() } else { Some(b) }
    }

    /// The picture at full size as a PNG file's bytes. Decoded from its path while that
    /// still names the copied file, so an SVG finds the files it links beside it and the
    /// HEIC helper sees the extension. Once the file has moved or gone, decoded through
    /// `/proc`'s link to the open file, which also works from the HEIC helper's process.
    pub fn png(&self, threads: usize) -> Option<Vec<u8>> {
        let link = || PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), self.file.as_raw_fd()));
        // If the file moves between the check and the decode, the decode fails on the
        // path; the open file still has the picture.
        let d = if self.path_is_still_the_file() {
            decode::decode_named(&self.path, &self.name, Want::Full, threads).or_else(|_| decode::decode_named(&link(), &self.name, Want::Full, threads))
        } else {
            decode::decode_named(&link(), &self.name, Want::Full, threads)
        }
        .ok()?;
        encode_png(&d.pixels)
    }

    fn path_is_still_the_file(&self) -> bool {
        use std::os::unix::fs::MetadataExt;
        match (std::fs::metadata(&self.path), self.file.metadata()) {
            (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
            _ => false,
        }
    }
}

/// The file as a `text/uri-list`: one `file://` URI, ended with CRLF as RFC 2483 asks.
/// It names the path at copy time, so it's the one offer a later Delete or rename
/// leaves pointing at nothing.
pub fn uri_list(path: &Path) -> Option<Vec<u8>> {
    let abs = std::path::absolute(path).ok()?;
    Some(format!("file://{}\r\n", crate::trash::encode_path(&abs)).into_bytes())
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
    fn a_copied_svgz_is_offered_as_svg() {
        let dir = std::env::temp_dir().join(format!("alias-view-clip-svgz-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("logo.svgz");
        let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='4' height='4'/>";
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut enc, svg).unwrap();
        std::fs::write(&path, enc.finish().unwrap()).unwrap();
        let c = Copied::open(&path).unwrap();
        assert!(c.is_gzip());
        assert_eq!(c.offered_bytes().unwrap(), svg);
        // Saved gzipped under a plain .svg name, it's unpacked all the same.
        let plain = dir.join("drawing.svg");
        std::fs::copy(&path, &plain).unwrap();
        assert_eq!(Copied::open(&plain).unwrap().offered_bytes().unwrap(), svg);
        // One that won't unpack offers nothing as SVG, so copy leaves that type out.
        let broken = dir.join("broken.svgz");
        std::fs::write(&broken, [0x1f, 0x8b, 8, 0, 1, 2, 3]).unwrap();
        assert!(Copied::open(&broken).unwrap().offered_bytes().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_file_is_offered_as_a_file_uri() {
        assert_eq!(uri_list(Path::new("/home/me/My Photos/été #2.jpg")).unwrap(), b"file:///home/me/My%20Photos/%C3%A9t%C3%A9%20%232.jpg\r\n");
        let rel = String::from_utf8(uri_list(Path::new("a.jpg")).unwrap()).unwrap();
        assert!(rel.starts_with("file:///") && rel.ends_with("/a.jpg\r\n"), "a relative path is made absolute: {rel}");
    }

    #[test]
    fn a_paste_after_delete_or_rename_still_has_the_picture() {
        let dir = std::env::temp_dir().join(format!("alias-view-clip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Trash")).unwrap();
        // An SVG whose tag is past the bytes sniffed, so only its name says what it is.
        let svg = format!(
            "<?xml version=\"1.0\"?>\n<!-- {} -->\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"30\" height=\"20\"><rect width=\"30\" height=\"20\" fill=\"red\"/></svg>\n",
            "x".repeat(80)
        );
        let path = dir.join("drawing.svg");
        std::fs::write(&path, &svg).unwrap();
        let c = Copied::open(&path).unwrap();
        // Delete moves it into the Trash; then it's gone from there too.
        std::fs::rename(&path, dir.join("Trash/drawing.svg")).unwrap();
        assert_eq!(c.bytes().unwrap(), svg.as_bytes());
        std::fs::remove_file(dir.join("Trash/drawing.svg")).unwrap();
        let png = c.png(2).expect("a PNG after the file has gone");
        let r = png::Decoder::new(std::io::Cursor::new(png)).read_info().unwrap();
        assert_eq!((r.info().width, r.info().height), (30, 20));
        assert_eq!(c.bytes().unwrap(), svg.as_bytes());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_copied_svg_still_finds_the_files_it_links() {
        let dir = std::env::temp_dir().join(format!("alias-view-clip-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("part.svg"), "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"30\" height=\"20\"><rect width=\"30\" height=\"20\" fill=\"#ff0000\"/></svg>").unwrap();
        let path = dir.join("drawing.svg");
        std::fs::write(&path, "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"30\" height=\"20\"><image href=\"part.svg\" width=\"30\" height=\"20\"/></svg>").unwrap();
        let c = Copied::open(&path).unwrap();
        let png = c.png(2).expect("a PNG");
        let mut r = png::Decoder::new(std::io::Cursor::new(png)).read_info().unwrap();
        let mut buf = vec![0; r.output_buffer_size().unwrap()];
        let info = r.next_frame(&mut buf).unwrap();
        // The middle pixel is the linked picture's red, not see-through.
        let bpp = info.line_size / info.width as usize;
        let mid = 10 * info.line_size + 15 * bpp;
        assert_eq!(&buf[mid..mid + 3], &[255, 0, 0], "the linked part.svg is drawn");
        let _ = std::fs::remove_dir_all(&dir);
    }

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
