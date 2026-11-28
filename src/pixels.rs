//! A decoded picture in memory, and the resampling that makes every other size of it.

/// Premultiplied ARGB, one `u32` per pixel, the layout `wl_shm`'s ARGB8888 wants.
#[derive(Clone, Debug, Default)]
pub struct Pixels {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
    /// No pixel is see-through, so drawing can copy rather than blend.
    pub opaque: bool,
}

/// The most pixels any decoded copy, or any decoder's whole-picture buffer, may have:
/// 2^28, about 268 megapixels, which is 1 GiB as ARGB. The biggest camera sensors make
/// about 150 MP and WebP can't go past 16384x16384, which is exactly this, so real
/// photos fit with room to spare. A file claiming more is far likelier broken or
/// hostile, and a header costs nothing to write: a 240-byte JPEG can say 65535x65535,
/// which at full size is 17 GB. Past the limit a decode is an error, and at full size
/// the viewer keeps its screen-sized copy and says why.
pub const MAX_PIXELS: u64 = 1 << 28;
/// The same limit in bytes, for buffers that aren't one `u32` per pixel.
pub const MAX_BYTES: u64 = MAX_PIXELS * 4;

pub const NO_MEMORY: &str = "there isn't enough memory for it";

/// Why a picture of `w`x`h` can't be held, if it can't.
pub fn check_size(w: u32, h: u32) -> Result<(), String> {
    if w as u64 * h as u64 > MAX_PIXELS {
        return Err(too_big(w, h));
    }
    Ok(())
}

pub fn too_big(w: u32, h: u32) -> String {
    format!("at {w} \u{d7} {h} it's bigger than Alias View's limit of {} megapixels", MAX_PIXELS / 1_000_000)
}

/// `n` copies of `v`, or an error when the system won't give the memory, where `vec!`
/// would abort. The probe's allocation goes straight back and `vec!` then takes the same
/// size again, so a zero fill still gets the kernel's zeroed pages, which cost nothing
/// until written, rather than writing every byte up front as filling the probe would.
pub fn try_vec<T: Clone>(v: T, n: usize) -> Result<Vec<T>, String> {
    let mut probe: Vec<T> = Vec::new();
    probe.try_reserve_exact(n).map_err(|_| NO_MEMORY.to_string())?;
    drop(probe);
    Ok(vec![v; n])
}

impl Pixels {
    /// A blank picture, or an error past the size limit or when memory runs out.
    pub fn new(w: u32, h: u32, opaque: bool) -> Result<Self, String> {
        check_size(w, h)?;
        Ok(Self { w, h, px: try_vec(0, w as usize * h as usize)?, opaque })
    }

    pub fn row(&self, y: u32) -> &[u32] {
        let w = self.w as usize;
        &self.px[y as usize * w..(y as usize + 1) * w]
    }
}

pub const fn argb(a: u32, r: u32, g: u32, b: u32) -> u32 {
    (a << 24) | (r << 16) | (g << 8) | b
}

/// Straight RGBA bytes to premultiplied ARGB.
pub fn from_rgba(r: u8, g: u8, b: u8, a: u8) -> u32 {
    if a == 255 {
        return argb(255, r as u32, g as u32, b as u32);
    }
    let a32 = a as u32;
    let m = |c: u8| (c as u32 * a32 + 127) / 255;
    argb(a32, m(r), m(g), m(b))
}

/// Premultiplied ARGB back to straight RGBA bytes, for writing a PNG.
pub fn to_rgba(p: u32) -> [u8; 4] {
    let a = p >> 24;
    if a == 255 {
        return [(p >> 16) as u8, (p >> 8) as u8, p as u8, 255];
    }
    if a == 0 {
        return [0, 0, 0, 0];
    }
    let un = |c: u32| ((c * 255 + a / 2) / a).min(255) as u8;
    [un((p >> 16) & 255), un((p >> 8) & 255), un(p & 255), a as u8]
}

/// How one destination pixel along an axis averages the source: the source pixels it
/// covers, from `start`, with a weight each. Weights sum to 1.
#[derive(Clone, Debug)]
struct Span {
    start: u32,
    weights: Vec<f32>,
}

/// The source interval `[from, from + len)` (in source pixels, fractional) shared out
/// over `out` destination pixels, each averaging the area it covers. A box filter with
/// exact coverage at the edges: the high-quality way down that doesn't blur.
fn spans(from: f64, len: f64, out: u32, src_len: u32) -> Vec<Span> {
    let step = len / out as f64;
    (0..out)
        .map(|i| {
            let a = (from + i as f64 * step).clamp(0.0, src_len as f64);
            let b = (from + (i + 1) as f64 * step).clamp(0.0, src_len as f64);
            let (first, last) = (a.floor() as u32, (b.ceil() as u32).max(a.floor() as u32 + 1).min(src_len));
            let first = first.min(src_len.saturating_sub(1));
            let total = (b - a).max(1e-9);
            let weights = (first..last.max(first + 1))
                .map(|s| {
                    let cover = (b.min(s as f64 + 1.0) - a.max(s as f64)).max(0.0);
                    (cover / total) as f32
                })
                .collect::<Vec<_>>();
            // A sliver too thin to cover anything still shows its one pixel.
            let weights = if weights.iter().all(|w| *w == 0.0) { vec![1.0] } else { weights };
            Span { start: first, weights }
        })
        .collect()
}

/// Shrinks a region of `src` to `dw`x`dh` by area averaging. `region` is in source
/// pixels and may be fractional. Rows are spread over `threads`.
pub fn area(src: &Pixels, region: (f64, f64, f64, f64), dw: u32, dh: u32, threads: usize) -> Result<Pixels, String> {
    let mut out = Pixels::new(dw, dh, src.opaque)?;
    area_into(src, region, &mut out.px, dw, dh, threads);
    Ok(out)
}

/// As `area`, into a buffer that's `dw` wide.
pub fn area_into(src: &Pixels, region: (f64, f64, f64, f64), out: &mut [u32], dw: u32, dh: u32, threads: usize) {
    let copy = |y: u32, buf: &mut [u32]| buf.copy_from_slice(src.row(y));
    area_from(&copy, src.w, src.h, region, out, dw, dh, threads);
}

/// Makes a picture of `target` size from 8-bit samples, 1 to 4 per pixel (grey, grey
/// and alpha, RGB, RGBA), converting a row at a time as it shrinks, so the decoder's
/// buffer is the only full-size copy.
pub fn from_bytes(buf: &[u8], w: u32, h: u32, channels: usize, target: (u32, u32), threads: usize) -> Result<Pixels, String> {
    let stride = w as usize * channels;
    let row = |y: u32, out: &mut [u32]| {
        let line = &buf[y as usize * stride..][..stride];
        match channels {
            1 => out.iter_mut().zip(line).for_each(|(p, &v)| *p = argb(255, v as u32, v as u32, v as u32)),
            2 => out.iter_mut().zip(line.as_chunks::<2>().0).for_each(|(p, c)| *p = from_rgba(c[0], c[0], c[0], c[1])),
            3 => out.iter_mut().zip(line.as_chunks::<3>().0).for_each(|(p, c)| *p = argb(255, c[0] as u32, c[1] as u32, c[2] as u32)),
            _ => out.iter_mut().zip(line.chunks_exact(channels)).for_each(|(p, c)| *p = from_rgba(c[0], c[1], c[2], c[3])),
        }
    };
    let mut out = Pixels::new(target.0, target.1, true)?;
    if target == (w, h) {
        for (y, line) in out.px.chunks_mut(w.max(1) as usize).enumerate() {
            row(y as u32, line);
        }
    } else {
        area_from(&row, w, h, (0.0, 0.0, w as f64, h as f64), &mut out.px, target.0, target.1, threads);
    }
    out.opaque = channels % 2 == 1 || out.px.iter().all(|p| p >> 24 == 255);
    Ok(out)
}

/// Area averaging from a picture that's made a row at a time by `row(y, buf)`, so a
/// decoder's own layout (YCbCr planes, say) never has to become a whole RGB picture.
#[allow(clippy::too_many_arguments)]
pub fn area_from(row: &(dyn Fn(u32, &mut [u32]) + Sync), sw: u32, sh: u32, region: (f64, f64, f64, f64), out: &mut [u32], dw: u32, dh: u32, threads: usize) {
    if dw == 0 || dh == 0 || sw == 0 || sh == 0 {
        return;
    }
    let (rx, ry, rw, rh) = region;
    let xs = spans(rx, rw, dw, sw);
    let ys = spans(ry, rh, dh, sh);
    let threads = threads.clamp(1, 32).min(dh as usize).max(1);
    let band = (dh as usize).div_ceil(threads);
    std::thread::scope(|s| {
        for (bi, chunk) in out.chunks_mut(band * dw as usize).enumerate() {
            let (xs, ys) = (&xs, &ys);
            let mut work = move || {
                let mut acc = vec![0f32; dw as usize * 4];
                let mut hrow = vec![0f32; dw as usize * 4];
                let mut line_in = vec![0u32; sw as usize];
                // Neighbouring output rows share source rows; this keeps the last one.
                let mut have: Option<u32> = None;
                for (j, line) in chunk.chunks_mut(dw as usize).enumerate() {
                    let y = &ys[bi * band + j];
                    acc.fill(0.0);
                    for (k, wy) in y.weights.iter().enumerate() {
                        if *wy == 0.0 {
                            continue;
                        }
                        let sy = y.start + k as u32;
                        if have != Some(sy) {
                            row(sy, &mut line_in);
                            horizontal(&line_in, xs, &mut hrow);
                            have = Some(sy);
                        }
                        for (a, h) in acc.iter_mut().zip(&hrow) {
                            *a += h * wy;
                        }
                    }
                    for (p, c) in line.iter_mut().zip(acc.as_chunks::<4>().0.iter()) {
                        let q = |v: f32| (v + 0.5).clamp(0.0, 255.0) as u32;
                        *p = argb(q(c[0]), q(c[1]), q(c[2]), q(c[3]));
                    }
                }
            };
            if threads == 1 {
                work();
            } else {
                s.spawn(work);
            }
        }
    });
}

fn horizontal(row: &[u32], xs: &[Span], out: &mut [f32]) {
    for (x, o) in xs.iter().zip(out.as_chunks_mut::<4>().0.iter_mut()) {
        let (mut a, mut r, mut g, mut b) = (0f32, 0f32, 0f32, 0f32);
        for (k, w) in x.weights.iter().enumerate() {
            let p = row[(x.start as usize + k).min(row.len() - 1)];
            a += ((p >> 24) & 255) as f32 * w;
            r += ((p >> 16) & 255) as f32 * w;
            g += ((p >> 8) & 255) as f32 * w;
            b += (p & 255) as f32 * w;
        }
        o.copy_from_slice(&[a, r, g, b]);
    }
}

/// Builds a picture row by row as a decoder hands rows over, shrinking as it goes, so a
/// big picture never has to be in memory at full size.
pub struct RowShrinker {
    sw: u32,
    xs: Vec<Span>,
    ys: Vec<Span>,
    out: Pixels,
    /// One sum per destination row still open, the first for row `dy`.
    open: std::collections::VecDeque<Vec<f32>>,
    spare: Vec<Vec<f32>>,
    hrow: Vec<f32>,
    dy: usize,
    sy: u32,
}

impl RowShrinker {
    pub fn new(sw: u32, sh: u32, dw: u32, dh: u32) -> Result<Self, String> {
        let out = Pixels::new(dw, dh, true)?;
        let xs = spans(0.0, sw as f64, dw, sw);
        let ys = spans(0.0, sh as f64, dh, sh);
        Ok(Self { sw, xs, ys, out, open: Default::default(), spare: Vec::new(), hrow: vec![0.0; dw as usize * 4], dy: 0, sy: 0 })
    }

    /// Takes the next source row. Rows must come in order.
    pub fn push(&mut self, row: &[u32]) {
        let sy = self.sy;
        self.sy += 1;
        if row.len() < self.sw as usize || self.dy >= self.ys.len() {
            return;
        }
        horizontal(row, &self.xs, &mut self.hrow);
        let mut dy = self.dy;
        while dy < self.ys.len() && self.ys[dy].start <= sy {
            let span = &self.ys[dy];
            let k = (sy - span.start) as usize;
            if k < span.weights.len() {
                let i = dy - self.dy;
                while self.open.len() <= i {
                    let mut v = self.spare.pop().unwrap_or_else(|| vec![0.0; self.hrow.len()]);
                    v.fill(0.0);
                    self.open.push_back(v);
                }
                let w = span.weights[k];
                for (a, h) in self.open[i].iter_mut().zip(&self.hrow) {
                    *a += h * w;
                }
            }
            dy += 1;
        }
        while self.dy < self.ys.len() && self.ys[self.dy].start + self.ys[self.dy].weights.len() as u32 <= sy + 1 {
            self.finish_row();
        }
    }

    fn finish_row(&mut self) {
        let w = self.out.w as usize;
        let acc = self.open.pop_front().unwrap_or_else(|| vec![0.0; self.hrow.len()]);
        let line = &mut self.out.px[self.dy * w..(self.dy + 1) * w];
        let mut opaque = true;
        for (p, c) in line.iter_mut().zip(acc.as_chunks::<4>().0.iter()) {
            let q = |v: f32| (v + 0.5).clamp(0.0, 255.0) as u32;
            *p = argb(q(c[0]), q(c[1]), q(c[2]), q(c[3]));
            opaque &= (*p >> 24) == 255;
        }
        self.out.opaque &= opaque;
        self.spare.push(acc);
        self.dy += 1;
    }

    pub fn finish(mut self) -> Pixels {
        while self.dy < self.ys.len() {
            self.finish_row();
        }
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, c: u32) -> Pixels {
        Pixels { w, h, px: vec![c; (w * h) as usize], opaque: true }
    }

    #[test]
    fn area_keeps_a_flat_colour_flat() {
        let src = solid(97, 61, argb(255, 10, 200, 30));
        let out = area(&src, (0.0, 0.0, 97.0, 61.0), 13, 7, 4).unwrap();
        assert!(out.px.iter().all(|&p| p == argb(255, 10, 200, 30)));
    }

    #[test]
    fn area_averages_a_checkerboard_to_grey() {
        let mut src = solid(64, 64, 0);
        for y in 0..64 {
            for x in 0..64 {
                src.px[y * 64 + x] = if (x + y) % 2 == 0 { argb(255, 255, 255, 255) } else { argb(255, 0, 0, 0) };
            }
        }
        let out = area(&src, (0.0, 0.0, 64.0, 64.0), 8, 8, 2).unwrap();
        for p in out.px {
            let g = (p >> 8) & 255;
            assert!((127..=128).contains(&g), "{g}");
        }
    }

    #[test]
    fn row_shrinker_matches_the_whole_picture_version() {
        let mut src = solid(50, 37, 0);
        for (i, p) in src.px.iter_mut().enumerate() {
            *p = argb(255, (i * 7 % 256) as u32, (i * 13 % 256) as u32, (i % 256) as u32);
        }
        let whole = area(&src, (0.0, 0.0, 50.0, 37.0), 17, 11, 1).unwrap();
        let mut rows = RowShrinker::new(50, 37, 17, 11).unwrap();
        for y in 0..37 {
            rows.push(src.row(y));
        }
        let streamed = rows.finish();
        for (a, b) in whole.px.iter().zip(&streamed.px) {
            for shift in [0, 8, 16, 24] {
                let (x, y) = ((a >> shift) & 255, (b >> shift) & 255);
                assert!(x.abs_diff(y) <= 1, "{a:08x} vs {b:08x}");
            }
        }
    }

    #[test]
    fn pictures_past_the_limit_are_an_error_not_an_abort() {
        // 65535x65535 is 17 GB as ARGB: refused before anything is allocated.
        assert!(Pixels::new(65535, 65535, true).unwrap_err().contains("limit"));
        assert!(RowShrinker::new(70000, 70000, 65535, 65535).is_err());
        assert!(check_size(16384, 16384).is_ok() && check_size(16385, 16384).is_err());
        // More than any address space can hold: the allocation fails, and says so.
        assert_eq!(try_vec(0u32, usize::MAX / 4).unwrap_err(), NO_MEMORY);
        assert_eq!(try_vec(7u8, 3).unwrap(), [7, 7, 7]);
    }

    #[test]
    fn premultiplying_round_trips() {
        for a in [0u8, 1, 77, 128, 254, 255] {
            let p = from_rgba(200, 100, 50, a);
            let back = to_rgba(p);
            assert_eq!(back[3], a);
            if a > 100 {
                assert!(back[0].abs_diff(200) <= 2 && back[1].abs_diff(100) <= 2 && back[2].abs_diff(50) <= 2, "{back:?}");
            }
        }
    }
}
