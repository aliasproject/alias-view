//! The few EXIF fields a viewer shows or obeys: orientation, date taken and camera.
//! Read straight from the TIFF structure, which is small and well specified, so no
//! dependency is needed.

use crate::pixels::Pixels;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Exif {
    /// 1 to 8, as EXIF numbers them. 1 is upright.
    pub orientation: u8,
    pub taken: Option<String>,
    pub camera: Option<String>,
}

/// Parses an EXIF block: the TIFF header and what follows, with or without the
/// `Exif\0\0` prefix JPEG and WebP put before it.
pub fn parse(data: &[u8]) -> Exif {
    let d = data.strip_prefix(b"Exif\0\0").unwrap_or(data);
    let mut out = Exif { orientation: 1, ..Default::default() };
    let le = match d.get(..4) {
        Some([b'I', b'I', 42, 0]) => true,
        Some([b'M', b'M', 0, 42]) => false,
        _ => return out,
    };
    let u16_at = |i: usize| d.get(i..i + 2).map(|b| if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) });
    let u32_at = |i: usize| d.get(i..i + 4).map(|b| if le { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) });
    // An ASCII value: inline when four bytes or fewer, else at an offset.
    let ascii = |entry: usize| -> Option<String> {
        let count = u32_at(entry + 4)? as usize;
        let start = if count <= 4 { entry + 8 } else { u32_at(entry + 8)? as usize };
        let raw = d.get(start..start.checked_add(count)?)?;
        let s = String::from_utf8_lossy(raw.split(|&b| b == 0).next().unwrap_or(&[])).trim().to_string();
        (!s.is_empty()).then_some(s)
    };
    let entries = |ifd: usize| -> Vec<(u16, usize)> {
        let Some(n) = u16_at(ifd) else { return Vec::new() };
        (0..n.min(512) as usize).filter_map(|i| Some((u16_at(ifd + 2 + i * 12)?, ifd + 2 + i * 12))).collect()
    };
    let Some(ifd0) = u32_at(4) else { return out };
    let (mut make, mut model, mut date, mut original) = (None, None, None, None);
    for (tag, e) in entries(ifd0 as usize) {
        match tag {
            0x0112 => {
                if let Some(v) = u16_at(e + 8).filter(|v| (1..=8).contains(v)) {
                    out.orientation = v as u8;
                }
            }
            0x010F => make = ascii(e),
            0x0110 => model = ascii(e),
            0x0132 => date = ascii(e),
            0x8769 => {
                if let Some(sub) = u32_at(e + 8) {
                    for (tag, e) in entries(sub as usize) {
                        if tag == 0x9003 {
                            original = ascii(e);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out.taken = original.or(date).and_then(|d| pretty_date(&d));
    out.camera = match (make, model) {
        // Most models already start with the make, as "Canon EOS R5" does.
        (Some(make), Some(model)) if model.to_lowercase().starts_with(&make.to_lowercase().split_whitespace().next().unwrap_or("").to_string()) => Some(model),
        (Some(make), Some(model)) => Some(format!("{make} {model}")),
        (a, b) => a.or(b),
    };
    out
}

/// EXIF's "2026:11:27 12:34:56" as "2026-11-27 12:34". Anything else, such as the
/// blanks a camera without a clock writes, is no date. Checked byte by byte: the text
/// came through a lossy conversion, so slicing it by position could split a character.
fn pretty_date(d: &str) -> Option<String> {
    let b = d.as_bytes().get(..16)?;
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    let shape = b[4] == b':' && b[7] == b':' && b[10] == b' ' && b[13] == b':';
    if !(shape && digits(0..4) && digits(5..7) && digits(8..10) && digits(11..13) && digits(14..16)) {
        return None;
    }
    // All ASCII now, so these are whole characters.
    Some(format!("{}-{}-{} {}", &d[0..4], &d[5..7], &d[8..10], &d[11..16]))
}

/// Whether an orientation swaps width and height.
pub fn transposes(o: u8) -> bool {
    matches!(o, 5..=8)
}

/// Turns a picture as stored into the picture as meant to be seen.
pub fn orient(p: Pixels, o: u8) -> Result<Pixels, String> {
    if o <= 1 || o > 8 {
        return Ok(p);
    }
    let (w, h) = (p.w as usize, p.h as usize);
    let (dw, dh) = if transposes(o) { (h, w) } else { (w, h) };
    let mut out = crate::pixels::try_vec(0u32, w * h)?;
    for y in 0..dh {
        for x in 0..dw {
            // Where this displayed pixel was in the stored picture.
            let (sx, sy) = match o {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                _ => (w - 1 - y, x),
            };
            out[y * dw + x] = p.px[sy * w + sx];
        }
    }
    Ok(Pixels { w: dw as u32, h: dh as u32, px: out, opaque: p.opaque })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A little TIFF block with the given entries, big- or little-endian.
    fn tiff(le: bool, orientation: u16, make: &str, model: &str, taken: &str) -> Vec<u8> {
        let p16 = |v: u16| if le { v.to_le_bytes() } else { v.to_be_bytes() };
        let p32 = |v: u32| if le { v.to_le_bytes() } else { v.to_be_bytes() };
        let mut d = Vec::new();
        d.extend_from_slice(if le { b"II" } else { b"MM" });
        d.extend_from_slice(&p16(42));
        d.extend_from_slice(&p32(8));
        // IFD0: orientation, make, model, Exif pointer. Strings go after both IFDs.
        let ifd0_len = 2 + 4 * 12 + 4;
        let sub = 8 + ifd0_len;
        let sub_len = 2 + 12 + 4;
        let strings = sub + sub_len;
        let (mk, md, tk) = (format!("{make}\0"), format!("{model}\0"), format!("{taken}\0"));
        let entry = |d: &mut Vec<u8>, tag: u16, typ: u16, count: u32, value: [u8; 4]| {
            d.extend_from_slice(&p16(tag));
            d.extend_from_slice(&p16(typ));
            d.extend_from_slice(&p32(count));
            d.extend_from_slice(&value);
        };
        d.extend_from_slice(&p16(4));
        let mut ov = [0u8; 4];
        ov[..2].copy_from_slice(&p16(orientation));
        entry(&mut d, 0x0112, 3, 1, ov);
        entry(&mut d, 0x010F, 2, mk.len() as u32, p32(strings as u32));
        entry(&mut d, 0x0110, 2, md.len() as u32, p32((strings + mk.len()) as u32));
        entry(&mut d, 0x8769, 4, 1, p32(sub as u32));
        d.extend_from_slice(&p32(0));
        d.extend_from_slice(&p16(1));
        entry(&mut d, 0x9003, 2, tk.len() as u32, p32((strings + mk.len() + md.len()) as u32));
        d.extend_from_slice(&p32(0));
        d.extend_from_slice(mk.as_bytes());
        d.extend_from_slice(md.as_bytes());
        d.extend_from_slice(tk.as_bytes());
        d
    }

    #[test]
    fn reads_orientation_date_and_camera_in_both_byte_orders() {
        for le in [true, false] {
            let mut block = b"Exif\0\0".to_vec();
            block.extend(tiff(le, 6, "FUJIFILM", "X-T5", "2026:11:27 09:15:42"));
            let e = parse(&block);
            assert_eq!(e.orientation, 6);
            assert_eq!(e.taken.as_deref(), Some("2026-11-27 09:15"));
            assert_eq!(e.camera.as_deref(), Some("FUJIFILM X-T5"));
        }
        let e = parse(&tiff(true, 1, "Canon", "Canon EOS R5", "2020:01:02 03:04:05"));
        assert_eq!(e.camera.as_deref(), Some("Canon EOS R5"), "a model that names the make isn't doubled");
    }

    #[test]
    fn junk_and_truncation_give_upright_and_nothing_else() {
        assert_eq!(parse(b""), Exif { orientation: 1, ..Default::default() });
        assert_eq!(parse(b"MM\0*\xff\xff\xff\xff").orientation, 1);
        let mut t = tiff(true, 9, "a", "b", "c");
        assert_eq!(parse(&t).orientation, 1, "9 isn't an orientation");
        t.truncate(30);
        let _ = parse(&t);
        for n in 0..t.len() {
            let _ = parse(&t[..n]);
        }
    }

    #[test]
    fn dates_are_read_only_in_exifs_own_shape() {
        assert_eq!(pretty_date("2026:11:27 09:15:42").as_deref(), Some("2026-11-27 09:15"));
        assert_eq!(pretty_date("2026:11:27 09:15").as_deref(), Some("2026-11-27 09:15"));
        assert_eq!(pretty_date("    :  :     :  :  "), None, "a camera without a clock");
        assert_eq!(pretty_date("2026:11"), None);
        assert_eq!(pretty_date("2026-11-27 09:15:42"), None);
        // A replacement character from a bad byte straddling the cut at 16 used to panic.
        assert_eq!(pretty_date("2026:11:27 09:1\u{fffd}"), None);
        let mut block = tiff(true, 1, "a", "b", "2026:11:27 09:15:42");
        let at = block.len() - 5;
        block[at] = 0xff;
        assert_eq!(parse(&block).taken, None);
    }

    /// A 3x2 picture whose pixels name their own stored position.
    fn sample() -> Pixels {
        Pixels { w: 3, h: 2, px: vec![0, 1, 2, 10, 11, 12], opaque: true }
    }

    #[test]
    fn all_eight_orientations() {
        // What each orientation shows, read row by row, worked out by hand from the EXIF
        // definitions: the stored rows are 0 1 2 / 10 11 12.
        let expect: [(u8, u32, &[u32]); 8] = [
            (1, 3, &[0, 1, 2, 10, 11, 12]),
            (2, 3, &[2, 1, 0, 12, 11, 10]),
            (3, 3, &[12, 11, 10, 2, 1, 0]),
            (4, 3, &[10, 11, 12, 0, 1, 2]),
            (5, 2, &[0, 10, 1, 11, 2, 12]),
            (6, 2, &[10, 0, 11, 1, 12, 2]),
            (7, 2, &[12, 2, 11, 1, 10, 0]),
            (8, 2, &[2, 12, 1, 11, 0, 10]),
        ];
        for (o, w, px) in expect {
            let out = orient(sample(), o).unwrap();
            assert_eq!((out.w, out.px.as_slice()), (w, px), "orientation {o}");
            assert_eq!(transposes(o), w == 2);
        }
    }

    #[test]
    fn orientations_six_and_eight_undo_each_other() {
        let there = orient(sample(), 6).unwrap();
        // 6 turns clockwise; turning that anticlockwise is 8.
        assert_eq!(orient(there, 8).unwrap().px, sample().px);
    }
}
