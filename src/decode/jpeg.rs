//! Baseline JPEG, decoded on every core at 1/8 to 8/8 scale.
//!
//! The usual decoders read the compressed stream on one thread, and on a big photo that
//! alone takes longer than the window may wait: libjpeg-turbo needs about 59 ms just to
//! read a 24 MP photo here, even at 1/8 scale. So this one splits the stream into a
//! piece per core and starts each piece blind, as if a block began at its first bit.
//! Huffman codes resynchronise within a few blocks, so a blind decoder soon falls into
//! step with the true one. Where it does, they share a bit position and a place in the
//! block pattern, and everything after is the same. A short serial pass walks the true
//! stream across each seam until it meets that point. Only DC prediction differs after
//! the meeting, by a constant per component, which is added back.
//!
//! Scaling happens in the transform: for N/8 scale each 8x8 block becomes NxN pixels
//! from its lowest NxN coefficients, so a quarter-size picture never exists at full size.
//!
//! Anything else (progressive, arithmetic coding, 12-bit, CMYK) goes to `jpeg-decoder`.

use std::ops::Range;

pub const ZIGZAG: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52,
    45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

#[derive(Debug, PartialEq)]
pub enum Error {
    /// Valid, but a kind this decoder leaves to the general one.
    Unsupported(&'static str),
    Invalid(&'static str),
    /// Past `pixels::MAX_PIXELS`, or more memory than the system gives.
    TooBig,
    NoMemory,
}

#[derive(Clone, Copy, Debug)]
struct Comp {
    id: u8,
    h: u32,
    v: u32,
    tq: usize,
}

const LUT_BITS: u32 = 11;

struct Huff {
    /// By the next `LUT_BITS` bits: code length << 8 | symbol, or 0 for a longer code.
    lut: [u16; 1 << LUT_BITS],
    /// For AC tables, the next `LUT_BITS` bits holding a whole code and its value:
    /// value << 8 | run << 4 | bits used. 0 if they don't. A value of 0 is end of block
    /// (run 0) or sixteen zeros (run 15).
    fast_ac: [i16; 1 << LUT_BITS],
    maxcode: [i32; 18],
    valoff: [i32; 17],
    vals: [u8; 256],
}

impl Huff {
    fn new(counts: &[u8; 16], vals: &[u8], ac: bool) -> Result<Huff, Error> {
        let mut h = Huff { lut: [0; 1 << LUT_BITS], fast_ac: [0; 1 << LUT_BITS], maxcode: [-1; 18], valoff: [0; 17], vals: [0; 256] };
        h.vals[..vals.len()].copy_from_slice(vals);
        let mut code: i32 = 0;
        let mut k = 0usize;
        for len in 1..=16usize {
            let n = counts[len - 1] as usize;
            h.valoff[len] = k as i32 - code;
            // More codes of this length than there's room for: the table is
            // over-subscribed, and its codes would run past the lookup table.
            if code + n as i32 > (1 << len) {
                return Err(Error::Invalid("bad Huffman table"));
            }
            for _ in 0..n {
                if len as u32 <= LUT_BITS {
                    let shift = LUT_BITS - len as u32;
                    let base = (code as usize) << shift;
                    for e in &mut h.lut[base..base + (1 << shift)] {
                        *e = ((len as u16) << 8) | vals[k] as u16;
                    }
                }
                code += 1;
                k += 1;
            }
            if n > 0 {
                h.maxcode[len] = code - 1;
            }
            code <<= 1;
        }
        h.maxcode[17] = i32::MAX;
        if ac {
            for peek in 0..(1usize << LUT_BITS) {
                let e = h.lut[peek];
                let len = (e >> 8) as u32;
                if len == 0 {
                    continue;
                }
                let rs = e & 255;
                let (run, size) = ((rs >> 4) as u32, (rs & 15) as u32);
                // End of block and the run of sixteen zeros go in too, with value 0, which
                // no real coefficient has.
                if size == 0 {
                    if run == 0 || run == 15 {
                        h.fast_ac[peek] = (run as i32 * 16 + len as i32) as i16;
                    }
                    continue;
                }
                if len + size > LUT_BITS {
                    continue;
                }
                let m = ((peek as u32) >> (LUT_BITS - len - size)) & ((1 << size) - 1);
                let v = extend(m as i32, size);
                if (-128..=127).contains(&v) {
                    h.fast_ac[peek] = ((v * 256) + (run as i32 * 16) + (len + size) as i32) as i16;
                }
            }
        }
        Ok(h)
    }

    #[inline(always)]
    fn decode(&self, b: &mut Bits) -> u8 {
        let peek = (b.buf >> (64 - LUT_BITS)) as usize;
        let e = self.lut[peek];
        if e != 0 {
            b.consume((e >> 8) as u32);
            return e as u8;
        }
        for len in (LUT_BITS as usize + 1)..=16 {
            let code = (b.buf >> (64 - len)) as i32;
            if code <= self.maxcode[len] {
                b.consume(len as u32);
                return self.vals[((code + self.valoff[len]) as usize) & 255];
            }
        }
        // Not a code: corrupt data, or a blind decoder not yet in step. Move on.
        b.consume(16);
        0
    }
}

#[inline(always)]
fn extend(v: i32, s: u32) -> i32 {
    if v < (1 << (s - 1)) { v - (1 << s) + 1 } else { v }
}

/// Reads bits from the entropy-coded data once byte stuffing is gone. Past the end it
/// reads zeros, which keeps a decoder that runs off the end harmless.
struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u64,
    n: u32,
}

impl<'a> Bits<'a> {
    fn at(data: &'a [u8], bitpos: u64) -> Self {
        let mut b = Bits { data, pos: (bitpos / 8) as usize, buf: 0, n: 0 };
        b.refill();
        b.consume((bitpos % 8) as u32);
        b.refill();
        b
    }

    #[inline(always)]
    fn refill(&mut self) {
        if self.pos + 8 <= self.data.len() {
            let v = u64::from_be_bytes(self.data[self.pos..self.pos + 8].try_into().expect("8 bytes"));
            self.buf |= v >> self.n;
            self.pos += ((63 - self.n) >> 3) as usize;
            self.n |= 56;
        } else {
            while self.n <= 56 {
                let byte = self.data.get(self.pos).copied().unwrap_or(0);
                self.buf |= (byte as u64) << (56 - self.n);
                self.pos += 1;
                self.n += 8;
            }
        }
    }

    /// Consumes bits the caller knows are there: after a refill there are at least 32,
    /// and no code plus value needs more.
    #[inline(always)]
    fn skip(&mut self, k: u32) {
        self.buf <<= k;
        self.n -= k;
    }

    #[inline(always)]
    fn consume(&mut self, k: u32) {
        let k = k.min(self.n);
        self.buf = if k >= 64 { 0 } else { self.buf << k };
        self.n -= k;
    }

    #[inline(always)]
    fn receive_extend(&mut self, s: u32) -> i32 {
        let v = (self.buf >> (64 - s)) as i32;
        self.consume(s);
        extend(v, s)
    }

    fn bitpos(&self) -> u64 {
        self.pos as u64 * 8 - self.n as u64
    }
}

/// What a JPEG's headers say, up to its one scan.
pub struct Jpeg {
    pub width: u32,
    pub height: u32,
    comps: Vec<Comp>,
    hmax: u32,
    vmax: u32,
    qt: [[u16; 64]; 4],
    dc: [Option<Box<Huff>>; 4],
    ac: [Option<Box<Huff>>; 4],
    restart: u32,
    /// Per scan component: its frame component and table numbers.
    scan: Vec<(usize, usize, usize)>,
    entropy: usize,
    pub exif: Option<Range<usize>>,
    adobe: Option<u8>,
    jfif: bool,
    progressive: bool,
}

fn be16(d: &[u8], i: usize) -> Result<usize, Error> {
    Ok(u16::from_be_bytes([*d.get(i).ok_or(Error::Invalid("truncated"))?, *d.get(i + 1).ok_or(Error::Invalid("truncated"))?]) as usize)
}

impl Jpeg {
    /// Reads the headers. `Unsupported` still fills in the size and EXIF when it can,
    /// through `header_only`.
    pub fn parse(d: &[u8]) -> Result<Jpeg, Error> {
        let j = Self::read(d)?;
        if j.progressive {
            return Err(Error::Unsupported("progressive"));
        }
        if j.scan.is_empty() {
            return Err(Error::Invalid("no scan"));
        }
        if j.comps.len() == 4 {
            return Err(Error::Unsupported("CMYK"));
        }
        // Colour conversion here knows grey and three components; two is valid but rare.
        if j.comps.len() == 2 {
            return Err(Error::Unsupported("two components"));
        }
        if j.scan.len() != j.comps.len() {
            return Err(Error::Unsupported("several scans"));
        }
        for &(ci, td, ta) in &j.scan {
            if j.dc[td].is_none() || j.ac[ta].is_none() || ci >= j.comps.len() {
                return Err(Error::Invalid("missing table"));
            }
        }
        Ok(j)
    }

    /// The size and EXIF, for any JPEG including the ones `parse` turns away.
    pub fn header_only(d: &[u8]) -> Result<Jpeg, Error> {
        Self::read(d)
    }

    fn read(d: &[u8]) -> Result<Jpeg, Error> {
        if d.len() < 4 || d[0] != 0xFF || d[1] != 0xD8 {
            return Err(Error::Invalid("not a JPEG"));
        }
        let mut j = Jpeg {
            width: 0,
            height: 0,
            comps: Vec::new(),
            hmax: 1,
            vmax: 1,
            qt: [[1; 64]; 4],
            dc: [None, None, None, None],
            ac: [None, None, None, None],
            restart: 0,
            scan: Vec::new(),
            entropy: 0,
            exif: None,
            adobe: None,
            jfif: false,
            progressive: false,
        };
        let mut i = 2;
        loop {
            // Fill bytes before a marker are allowed.
            while i < d.len() && d[i] != 0xFF {
                i += 1;
            }
            while i < d.len() && d[i] == 0xFF {
                i += 1;
            }
            let Some(&m) = d.get(i) else { return Err(Error::Invalid("truncated")) };
            i += 1;
            if m == 0xD8 || (0xD0..=0xD7).contains(&m) || m == 0x01 {
                continue;
            }
            if m == 0xD9 {
                return Err(Error::Invalid("no scan"));
            }
            let len = be16(d, i)?;
            if len < 2 || i + len > d.len() {
                return Err(Error::Invalid("truncated"));
            }
            let seg = &d[i + 2..i + len];
            match m {
                0xC0..=0xC2 => {
                    if seg.len() < 6 {
                        return Err(Error::Invalid("short frame header"));
                    }
                    if seg[0] != 8 {
                        return Err(Error::Unsupported("not 8-bit"));
                    }
                    j.progressive = m == 0xC2;
                    j.height = be16(seg, 1)? as u32;
                    j.width = be16(seg, 3)? as u32;
                    let n = seg[5] as usize;
                    if n == 0 || seg.len() < 6 + n * 3 || n > 4 {
                        return Err(Error::Invalid("bad frame header"));
                    }
                    for c in 0..n {
                        let s = &seg[6 + c * 3..9 + c * 3];
                        let (h, v) = ((s[1] >> 4) as u32, (s[1] & 15) as u32);
                        if !(1..=4).contains(&h) || !(1..=4).contains(&v) || s[2] > 3 {
                            return Err(Error::Invalid("bad sampling"));
                        }
                        j.comps.push(Comp { id: s[0], h, v, tq: s[2] as usize });
                    }
                    j.hmax = j.comps.iter().map(|c| c.h).max().unwrap_or(1);
                    j.vmax = j.comps.iter().map(|c| c.v).max().unwrap_or(1);
                    if j.width == 0 || j.height == 0 {
                        return Err(Error::Unsupported("height set later (DNL)"));
                    }
                }
                0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => return Err(Error::Unsupported("lossless, hierarchical or arithmetic")),
                0xC4 => {
                    let mut p = 0;
                    while p + 17 <= seg.len() {
                        let (tc, th) = (seg[p] >> 4, (seg[p] & 15) as usize);
                        let counts: [u8; 16] = seg[p + 1..p + 17].try_into().expect("16 bytes");
                        let total: usize = counts.iter().map(|&c| c as usize).sum();
                        if th > 3 || tc > 1 || total > 256 || p + 17 + total > seg.len() {
                            return Err(Error::Invalid("bad Huffman table"));
                        }
                        let h = Box::new(Huff::new(&counts, &seg[p + 17..p + 17 + total], tc == 1)?);
                        if tc == 0 {
                            j.dc[th] = Some(h)
                        } else {
                            j.ac[th] = Some(h)
                        }
                        p += 17 + total;
                    }
                }
                0xDB => {
                    let mut p = 0;
                    while p < seg.len() {
                        let (pq, tq) = (seg[p] >> 4, (seg[p] & 15) as usize);
                        let size = if pq == 0 { 64 } else { 128 };
                        if tq > 3 || p + 1 + size > seg.len() {
                            return Err(Error::Invalid("bad quantisation table"));
                        }
                        for k in 0..64 {
                            j.qt[tq][k] = if pq == 0 { seg[p + 1 + k] as u16 } else { u16::from_be_bytes([seg[p + 1 + k * 2], seg[p + 2 + k * 2]]) };
                        }
                        p += 1 + size;
                    }
                }
                0xDD => j.restart = be16(seg, 0)? as u32,
                0xE0 => j.jfif |= seg.starts_with(b"JFIF\0"),
                0xE1 if seg.starts_with(b"Exif\0\0") && j.exif.is_none() => j.exif = Some(i + 8..i + len),
                0xEE if seg.starts_with(b"Adobe") && seg.len() >= 12 => j.adobe = Some(seg[11]),
                0xDA => {
                    if j.comps.is_empty() {
                        return Err(Error::Invalid("scan before frame"));
                    }
                    let n = *seg.first().ok_or(Error::Invalid("short scan header"))? as usize;
                    if seg.len() < 1 + n * 2 + 3 {
                        return Err(Error::Invalid("short scan header"));
                    }
                    for s in 0..n {
                        let (cid, t) = (seg[1 + s * 2], seg[2 + s * 2]);
                        let ci = j.comps.iter().position(|c| c.id == cid).ok_or(Error::Invalid("unknown scan component"))?;
                        j.scan.push((ci, (t >> 4).min(3) as usize, (t & 15).min(3) as usize));
                    }
                    j.entropy = i + len;
                    return Ok(j);
                }
                _ => {}
            }
            i += len;
        }
    }

    fn is_rgb(&self) -> bool {
        match self.adobe {
            Some(t) => t == 0 && self.comps.len() == 3,
            None => !self.jfif && self.comps.len() == 3 && self.comps.iter().map(|c| c.id).eq(*b"RGB"),
        }
    }

    /// The smallest N (of N/8) whose picture is at least `w`x`h`.
    pub fn scale_for(&self, w: u32, h: u32) -> u32 {
        (1..=8).find(|&n| self.width * n / 8 >= w.min(self.width) && self.height * n / 8 >= h.min(self.height)).unwrap_or(8)
    }

    pub fn scaled_size(&self, n: u32) -> (u32, u32) {
        ((self.width * n).div_ceil(8), (self.height * n).div_ceil(8))
    }

    fn layout(&self) -> Layout {
        if self.scan.len() == 1 {
            // A single component isn't interleaved: its blocks are in plain raster order,
            // with no padding out to a whole MCU.
            let c = self.comps[self.scan[0].0];
            let cw = (self.width * c.h).div_ceil(self.hmax);
            let ch = (self.height * c.v).div_ceil(self.vmax);
            return Layout { mcux: cw.div_ceil(8), mcuy: ch.div_ceil(8), slots: vec![Slot { scan: 0, sub: (0, 0) }], hv: vec![(1, 1)] };
        }
        let mut slots = Vec::new();
        let mut hv = Vec::new();
        for (si, &(ci, _, _)) in self.scan.iter().enumerate() {
            let c = self.comps[ci];
            hv.push((c.h, c.v));
            for by in 0..c.v {
                for bx in 0..c.h {
                    slots.push(Slot { scan: si, sub: (bx, by) });
                }
            }
        }
        Layout { mcux: self.width.div_ceil(8 * self.hmax), mcuy: self.height.div_ceil(8 * self.vmax), slots, hv }
    }

    /// Decodes at N/8 scale into premultiplied ARGB, shrunk the rest of the way to
    /// `target` by area averaging.
    pub fn decode(&self, file: &[u8], n: u32, target: (u32, u32), threads: usize) -> Result<crate::pixels::Pixels, Error> {
        let n = n.clamp(1, 8);
        let lay = self.layout();
        if lay.slots.len() > 10 {
            return Err(Error::Invalid("too many blocks per MCU"));
        }
        let total = lay.mcux as u64 * lay.mcuy as u64 * lay.slots.len() as u64;
        // The samples are a byte each, a block's worth per block: held to the same limit
        // as a decoded picture's bytes, so a header can't ask for gigabytes.
        let nn = (n * n) as u64;
        if total.saturating_mul(nn) > crate::pixels::MAX_BYTES || target.0 as u64 * target.1 as u64 > crate::pixels::MAX_PIXELS {
            return Err(Error::TooBig);
        }
        let ent = Entropy::unstuff(&file[self.entropy.min(file.len())..], threads);
        let tables: Vec<SlotTables> = lay
            .slots
            .iter()
            .map(|s| {
                let (_, td, ta) = self.scan[s.scan];
                SlotTables { dc: self.dc[td].as_deref().expect("checked in parse"), ac: self.ac[ta].as_deref().expect("checked in parse"), comp: s.scan }
            })
            .collect();
        let ctx = Ctx { tables: &tables, data: &ent.data };
        let k = match n {
            1 => 0,
            2 => 4,
            3 => 12,
            4 => 24,
            _ => 63,
        };
        let qt: Vec<&[u16; 64]> = self.scan.iter().map(|&(ci, _, _)| &self.qt[self.comps[ci].tq]).collect();
        let idct = Idct::new(n);
        let samples = if self.restart > 0 && !ent.restarts.is_empty() {
            decode_restarts(&ctx, &ent, self.restart as u64 * lay.slots.len() as u64, total, n, k, &qt, &idct, threads)
        } else {
            decode_blind(&ctx, total, n, k, &qt, &idct, threads)
        }
        .ok_or(Error::NoMemory)?;
        drop(ent);
        let (sw, sh) = self.scaled_size(n);
        let target = if target.0 <= sw && target.1 <= sh && target.0 > 0 && target.1 > 0 { target } else { (sw, sh) };
        self.colour(&lay, &samples, n, target, threads)
    }

    /// Turns the decoded blocks into pixels, MCU row by MCU row on every core.
    fn colour(&self, lay: &Layout, samples: &[u8], n: u32, target: (u32, u32), threads: usize) -> Result<crate::pixels::Pixels, Error> {
        let (w, h) = self.scaled_size(n);
        let bpm = lay.slots.len();
        let nn = n as usize * n as usize;
        let nz = n as usize;
        // For each scan component, its first slot in the MCU.
        let mut first = vec![0usize; self.scan.len()];
        for (i, s) in lay.slots.iter().enumerate().rev() {
            first[s.scan] = i;
        }
        let single = self.scan.len() == 1;
        let rgb = self.is_rgb();
        let (hmax, vmax) = if single { (1, 1) } else { (self.hmax as usize, self.vmax as usize) };
        let mcu_size = bpm * nn;
        let mcux = lay.mcux as usize;
        // A sample's place among the blocks splits into a part from its column and a part
        // from its row, so each is worked out once per column and once per row.
        let col_part = |ch: usize, sx: usize| {
            let bx = sx / nz;
            (bx / ch) * mcu_size + (bx % ch) * nn + sx % nz
        };
        let row_part = |c: usize, ch: usize, cv: usize, sy: usize| {
            let by = sy / nz;
            (by / cv) * mcux * mcu_size + (by % cv) * ch * nn + (sy % nz) * nz + first[c] * nn
        };
        // Where each output pixel's samples come from, per component: two columns and the
        // weight of the second, in 256ths. A component at full resolution has one column.
        // Subsampled ones are interpolated between the nearest samples, centred the way
        // JFIF places them, rather than repeated in blocks.
        struct Comp {
            ch: usize,
            cv: usize,
            full: bool,
            cols: Vec<(u32, u32, u16)>,
            rows_len: usize,
        }
        let comps: Vec<Comp> = lay
            .hv
            .iter()
            .map(|&(ch, cv)| {
                let (ch, cv) = (ch as usize, cv as usize);
                let full = ch == hmax && cv == vmax;
                let cw = (w as usize * ch).div_ceil(hmax).max(1);
                let rows_len = (h as usize * cv).div_ceil(vmax).max(1);
                let cols = (0..w as usize)
                    .map(|x| {
                        if full {
                            let c = col_part(ch, x) as u32;
                            return (c, c, 0);
                        }
                        let fx = ((x as f64 + 0.5) * ch as f64 / hmax as f64 - 0.5).max(0.0);
                        let x0 = (fx.floor() as usize).min(cw - 1);
                        let x1 = (x0 + 1).min(cw - 1);
                        (col_part(ch, x0) as u32, col_part(ch, x1) as u32, ((fx - x0 as f64).min(1.0) * 256.0) as u16)
                    })
                    .collect();
                Comp { ch, cv, full, cols, rows_len }
            })
            .collect();
        let all_full = comps.iter().all(|c| c.full);
        let wz = w as usize;
        let at = |i: usize| *samples.get(i).unwrap_or(&128) as u32;
        let row = |y: u32, line: &mut [u32]| {
            let y = y as usize;
            let mut rows = [(0usize, 0usize, 0u32); 3];
            for (ci, c) in comps.iter().enumerate().take(3) {
                rows[ci] = if c.full {
                    let r = row_part(ci, c.ch, c.cv, y);
                    (r, r, 0)
                } else {
                    let fy = ((y as f64 + 0.5) * c.cv as f64 / vmax as f64 - 0.5).max(0.0);
                    let y0 = (fy.floor() as usize).min(c.rows_len - 1);
                    let y1 = (y0 + 1).min(c.rows_len - 1);
                    (row_part(ci, c.ch, c.cv, y0), row_part(ci, c.ch, c.cv, y1), ((fy - y0 as f64).min(1.0) * 256.0) as u32)
                };
            }
            let sample = |ci: usize, x: usize| -> u32 {
                let c = &comps[ci];
                let (c0, c1, wx) = c.cols[x];
                let (r0, r1, wy) = rows[ci];
                if c.full {
                    return at(r0 + c0 as usize);
                }
                let wx = wx as u32;
                let top = at(r0 + c0 as usize) * (256 - wx) + at(r0 + c1 as usize) * wx;
                let bottom = at(r1 + c0 as usize) * (256 - wx) + at(r1 + c1 as usize) * wx;
                (top * (256 - wy) + bottom * wy + 32768) >> 16
            };
            let line = &mut line[..wz];
            match (comps.len(), rgb) {
                (1, _) => {
                    for (x, p) in line.iter_mut().enumerate() {
                        let v = at(rows[0].0 + comps[0].cols[x].0 as usize);
                        *p = crate::pixels::argb(255, v, v, v);
                    }
                }
                _ if all_full => {
                    let (c0, c1, c2) = (&comps[0].cols, &comps[1].cols, &comps[2].cols);
                    let (r0, r1, r2) = (rows[0].0, rows[1].0, rows[2].0);
                    for (x, p) in line.iter_mut().enumerate() {
                        let (a, b, c) = (at(r0 + c0[x].0 as usize), at(r1 + c1[x].0 as usize), at(r2 + c2[x].0 as usize));
                        *p = if rgb { crate::pixels::argb(255, a, b, c) } else { ycc(a as u8, b as u8, c as u8) };
                    }
                }
                _ => {
                    for (x, p) in line.iter_mut().enumerate() {
                        let (a, b, c) = (sample(0, x), sample(1, x), sample(2, x));
                        *p = if rgb { crate::pixels::argb(255, a, b, c) } else { ycc(a as u8, b as u8, c as u8) };
                    }
                }
            }
        };
        let mut out = crate::pixels::Pixels::new(target.0, target.1, true).map_err(|_| Error::NoMemory)?;
        if target == (w, h) {
            let threads = threads.clamp(1, 16).min(h as usize).max(1);
            let per = (h as usize).div_ceil(threads);
            std::thread::scope(|s| {
                for (ti, chunk) in out.px.chunks_mut(per * wz).enumerate() {
                    let row = &row;
                    s.spawn(move || {
                        for (ri, line) in chunk.chunks_mut(wz).enumerate() {
                            row((ti * per + ri) as u32, line);
                        }
                    });
                }
            });
        } else {
            // Colour and shrink in one pass, so the N/8 picture never exists whole.
            crate::pixels::area_from(&row, w, h, (0.0, 0.0, w as f64, h as f64), &mut out.px, target.0, target.1, threads);
        }
        Ok(out)
    }
}

#[inline(always)]
fn ycc(y: u8, cb: u8, cr: u8) -> u32 {
    let y = (y as i32) << 16;
    let (cb, cr) = (cb as i32 - 128, cr as i32 - 128);
    // 16.16 fixed point: 1.402, 0.344136, 0.714136, 1.772.
    let r = (y + 91881 * cr + 32768) >> 16;
    let g = (y - 22554 * cb - 46802 * cr + 32768) >> 16;
    let b = (y + 116130 * cb + 32768) >> 16;
    crate::pixels::argb(255, r.clamp(0, 255) as u32, g.clamp(0, 255) as u32, b.clamp(0, 255) as u32)
}

struct Slot {
    scan: usize,
    /// Which block of its component within the MCU.
    #[allow(dead_code)]
    sub: (u32, u32),
}

struct Layout {
    mcux: u32,
    mcuy: u32,
    slots: Vec<Slot>,
    /// Sampling of each scan component.
    hv: Vec<(u32, u32)>,
}

struct SlotTables<'a> {
    dc: &'a Huff,
    ac: &'a Huff,
    comp: usize,
}

struct Ctx<'a> {
    tables: &'a [SlotTables<'a>],
    data: &'a [u8],
}

/// The entropy-coded data with byte stuffing and restart markers taken out.
struct Entropy {
    data: Vec<u8>,
    /// Where each restart interval after the first begins in `data`.
    restarts: Vec<usize>,
}

impl Entropy {
    /// Finds where the scan ends and removes stuffing, in parallel pieces.
    fn unstuff(raw: &[u8], threads: usize) -> Entropy {
        let pieces = threads.clamp(1, 64).min(raw.len() / 65536 + 1);
        let mut bounds: Vec<usize> = (0..=pieces).map(|p| raw.len() * p / pieces).collect();
        // A piece never starts on the byte after an 0xFF, so each sees its pairs whole.
        for b in bounds.iter_mut().take(pieces).skip(1) {
            while *b < raw.len() && *b > 0 && raw[*b - 1] == 0xFF {
                *b += 1;
            }
        }
        struct Piece {
            out: Vec<u8>,
            restarts: Vec<usize>,
            ended: bool,
        }
        let results: Vec<Piece> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..pieces)
                .map(|p| {
                    let r = &raw[bounds[p]..bounds[p + 1].max(bounds[p])];
                    s.spawn(move || {
                        let mut out = Vec::with_capacity(r.len());
                        let mut restarts = Vec::new();
                        let mut i = 0;
                        let mut ended = false;
                        while i < r.len() {
                            match r[i..].iter().position(|&b| b == 0xFF) {
                                None => {
                                    out.extend_from_slice(&r[i..]);
                                    break;
                                }
                                Some(k) => {
                                    out.extend_from_slice(&r[i..i + k]);
                                    i += k;
                                    let next = r.get(i + 1).copied().unwrap_or(0);
                                    if next == 0x00 {
                                        out.push(0xFF);
                                        i += 2;
                                    } else if (0xD0..=0xD7).contains(&next) {
                                        restarts.push(out.len());
                                        i += 2;
                                    } else if next == 0xFF {
                                        i += 1;
                                    } else {
                                        ended = true;
                                        break;
                                    }
                                }
                            }
                        }
                        Piece { out, restarts, ended }
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap_or(Piece { out: Vec::new(), restarts: Vec::new(), ended: true })).collect()
        });
        let used = results.iter().position(|p| p.ended).map_or(results.len(), |i| i + 1);
        let size: usize = results[..used].iter().map(|p| p.out.len()).sum();
        let mut data = Vec::with_capacity(size + 16);
        let mut restarts = Vec::new();
        for p in &results[..used] {
            let base = data.len();
            restarts.extend(p.restarts.iter().map(|r| r + base));
            data.extend_from_slice(&p.out);
        }
        drop(results);
        // Room for the fast refill at the very end.
        data.extend_from_slice(&[0; 16]);
        Entropy { data, restarts }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct State {
    bitpos: u64,
    slot: u32,
    preds: [i16; 4],
}

/// Decodes one block's coefficients, keeping those up to zigzag index `K` in `out`.
#[inline(always)]
fn block<const K: usize>(b: &mut Bits, t: &SlotTables, pred: &mut i16, out: &mut [i16; 64]) {
    b.refill();
    let s = (t.dc.decode(b) as u32).min(15);
    let diff = if s == 0 { 0 } else { b.receive_extend(s) };
    *pred = pred.wrapping_add(diff as i16);
    out[0] = *pred;
    let ac = t.ac;
    let fast = &ac.fast_ac;
    let mut k = 1usize;
    while k < 64 {
        if b.n < 32 {
            b.refill();
        }
        let f = fast[(b.buf >> (64 - LUT_BITS)) as usize];
        if f != 0 {
            b.skip((f & 15) as u32);
            let (v, run) = (f >> 8, ((f >> 4) & 15) as usize);
            if v == 0 && run == 0 {
                break;
            }
            k += run;
            if k <= K {
                out[k] = v;
            }
            k += 1;
            continue;
        }
        let rs = ac.decode(b);
        let (r, s) = ((rs >> 4) as usize, (rs & 15) as u32);
        if s == 0 {
            if r == 15 {
                k += 16;
                continue;
            }
            break;
        }
        k += r;
        let v = b.receive_extend(s);
        if k <= K {
            out[k] = v as i16;
        }
        k += 1;
    }
}

/// What a run of decoding does with each block.
trait Sink {
    /// Called before the block at `st` is decoded. False stops the run there.
    fn before(&mut self, _st: &State) -> bool {
        true
    }
    fn block(&mut self, coefs: &[i16; 64]);
}

/// Decodes from `st` until `sink` says stop, `count` blocks are done, or the bit
/// position passes `until`. Leaves `st` at the next block's start.
fn run<const K: usize, S: Sink>(ctx: &Ctx, st: &mut State, until: u64, count: u64, sink: &mut S) -> u64 {
    let mut b = Bits::at(ctx.data, st.bitpos);
    let bpm = ctx.tables.len() as u32;
    let mut coefs = [0i16; 64];
    let mut done = 0;
    let end_bits = ctx.data.len() as u64 * 8;
    while done < count {
        st.bitpos = b.bitpos();
        if st.bitpos >= until || st.bitpos >= end_bits || !sink.before(st) {
            break;
        }
        let t = &ctx.tables[st.slot as usize];
        if K < 63 {
            coefs[..=K].fill(0);
        } else {
            coefs.fill(0);
        }
        block::<K>(&mut b, t, &mut st.preds[t.comp], &mut coefs);
        sink.block(&coefs);
        st.slot += 1;
        if st.slot == bpm {
            st.slot = 0;
        }
        done += 1;
    }
    st.bitpos = b.bitpos();
    done
}

/// Turns blocks into NxN samples, written one block after another.
struct Writer<'a> {
    out: &'a mut [u8],
    idx: usize,
    n: u32,
    slot: u32,
    bpm: u32,
    tables: &'a [SlotTables<'a>],
    qt: &'a [&'a [u16; 64]],
    idct: &'a Idct,
    /// Added to each component's DC, for a blind decoder's offset.
    delta: [i16; 4],
}

impl Sink for Writer<'_> {
    fn block(&mut self, coefs: &[i16; 64]) {
        let nn = (self.n * self.n) as usize;
        let comp = self.tables[self.slot as usize].comp;
        if let Some(dst) = self.out.get_mut(self.idx * nn..(self.idx + 1) * nn) {
            self.idct.run(coefs, self.delta[comp], self.qt[comp], dst);
        }
        self.idx += 1;
        self.slot = (self.slot + 1) % self.bpm;
    }
}

/// Keeps the low coefficients of every block, for transforming once their place is known.
struct Keeper {
    coefs: Vec<i16>,
    keep: usize,
    /// Block starts seen, for finding where the true decoder falls into step.
    marks: Vec<(u64, u32, [i16; 4], u64)>,
    max_marks: usize,
    seen: u64,
}

impl Sink for Keeper {
    fn before(&mut self, st: &State) -> bool {
        if self.marks.len() < self.max_marks {
            self.marks.push((st.bitpos, st.slot, st.preds, self.seen));
        }
        true
    }
    fn block(&mut self, coefs: &[i16; 64]) {
        self.coefs.extend_from_slice(&coefs[..self.keep]);
        self.seen += 1;
    }
}

/// Counts blocks and remembers starts, keeping nothing else.
struct Marker {
    marks: Vec<(u64, u32, [i16; 4], u64)>,
    max_marks: usize,
    seen: u64,
}

impl Sink for Marker {
    fn before(&mut self, st: &State) -> bool {
        if self.marks.len() < self.max_marks {
            self.marks.push((st.bitpos, st.slot, st.preds, self.seen));
        }
        true
    }
    fn block(&mut self, _: &[i16; 64]) {
        self.seen += 1;
    }
}

/// The true decoder stepping across a seam: stops when it reaches a blind decoder's mark.
struct Seam<'a> {
    marks: &'a [(u64, u32, [i16; 4], u64)],
    at: usize,
    found: Option<usize>,
    keep: Option<(&'a mut Vec<i16>, usize)>,
}

impl Sink for Seam<'_> {
    fn before(&mut self, st: &State) -> bool {
        while self.at < self.marks.len() && self.marks[self.at].0 < st.bitpos {
            self.at += 1;
        }
        if self.at < self.marks.len() && self.marks[self.at].0 == st.bitpos && self.marks[self.at].1 == st.slot {
            self.found = Some(self.at);
            return false;
        }
        true
    }
    fn block(&mut self, coefs: &[i16; 64]) {
        if let Some((v, keep)) = &mut self.keep {
            v.extend_from_slice(&coefs[..*keep]);
        }
    }
}

macro_rules! with_k {
    ($k:expr, $f:ident, $($a:expr),*) => {
        match $k {
            0 => $f::<0, _>($($a),*),
            4 => $f::<4, _>($($a),*),
            12 => $f::<12, _>($($a),*),
            24 => $f::<24, _>($($a),*),
            _ => $f::<63, _>($($a),*),
        }
    };
}

/// One piece of the true block sequence, once the seams are resolved.
struct Part {
    /// First block, in the whole picture's numbering.
    start: u64,
    len: u64,
    /// Where it can be decoded from, in two-pass mode.
    from: State,
    /// Its kept coefficients, in keep mode, and what to add to its DC.
    coefs: Option<(usize, usize)>,
    delta: [i16; 4],
}

/// Keep mode holds the needed coefficients of every block from the first pass. Past a
/// quarter of the picture's size, that's more memory than decoding twice is time, so
/// bigger scales decode the stream again from the resolved seams instead.
fn decode_blind(ctx: &Ctx, total: u64, n: u32, k: usize, qt: &[&[u16; 64]], idct: &Idct, threads: usize) -> Option<Vec<u8>> {
    let keep = if k <= 24 { Some(k + 1) } else { None };
    let data_bits = (ctx.data.len() as u64 - 16) * 8;
    let pieces = threads.clamp(1, 64).min((ctx.data.len() / 32768).max(1));
    let cut = |p: usize| data_bits / 8 * p as u64 / pieces as u64 * 8;
    const MAX_MARKS: usize = 4096;
    let bpm = ctx.tables.len() as u64;
    // Blocks a piece will likely hold, for sizing its buffers. A block takes two bits at
    // the least, so a small file claiming a huge picture can't make them huge.
    let est = |p: usize| ((((total as f64) * ((cut(p + 1) - cut(p)) as f64 / data_bits as f64) * 1.05) as u64).min((cut(p + 1) - cut(p)) / 2) + 64) as usize;

    // Pass one: every piece decoded blind, the first one for real.
    struct Blind {
        end: State,
        count: u64,
        marks: Vec<(u64, u32, [i16; 4], u64)>,
        coefs: Vec<i16>,
    }
    let blind: Vec<Blind> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..pieces)
            .map(|p| {
                s.spawn(move || {
                    let mut st = State { bitpos: cut(p), slot: 0, preds: [0; 4] };
                    let until = if p + 1 == pieces { u64::MAX } else { cut(p + 1) };
                    let limit = if p + 1 == pieces { total } else { u64::MAX };
                    if let Some(keep) = keep {
                        let mut sink = Keeper { coefs: Vec::with_capacity(est(p) * keep), keep, marks: Vec::new(), max_marks: if p == 0 { 0 } else { MAX_MARKS }, seen: 0 };
                        let count = with_k!(k, run, ctx, &mut st, until, limit, &mut sink);
                        Blind { end: st, count, marks: sink.marks, coefs: sink.coefs }
                    } else {
                        let mut sink = Marker { marks: Vec::new(), max_marks: if p == 0 { 0 } else { MAX_MARKS }, seen: 0 };
                        let count = with_k!(k, run, ctx, &mut st, until, limit, &mut sink);
                        Blind { end: st, count, marks: sink.marks, coefs: Vec::new() }
                    }
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().expect("decoder thread")).collect()
    });

    // Pass two, serial and short: the true decoder steps over each seam until it falls
    // into step with the blind decoder on the other side.
    let mut parts: Vec<Part> = Vec::new();
    let mut seam_coefs: Vec<Vec<i16>> = Vec::new();
    let first = &blind[0];
    parts.push(Part { start: 0, len: first.count.min(total), from: State { bitpos: 0, slot: 0, preds: [0; 4] }, coefs: keep.map(|_| (0, 0)), delta: [0; 4] });
    let mut cur = first.end;
    let mut g = first.count;
    for (p, piece) in blind.iter().enumerate().skip(1) {
        if g >= total {
            break;
        }
        let until = if p + 1 == pieces { u64::MAX } else { cut(p + 1) };
        let mut kept = Vec::new();
        let start_state = cur;
        let mut seam = Seam { marks: &piece.marks, at: 0, found: None, keep: keep.map(|kk| (&mut kept, kk)) };
        let stepped = with_k!(k, run, ctx, &mut cur, until, total - g, &mut seam);
        let found = seam.found;
        if stepped > 0 {
            if keep.is_some() {
                seam_coefs.push(kept);
                parts.push(Part { start: g, len: stepped, from: start_state, coefs: Some((usize::MAX, seam_coefs.len() - 1)), delta: [0; 4] });
            } else {
                parts.push(Part { start: g, len: stepped, from: start_state, coefs: None, delta: [0; 4] });
            }
            g += stepped;
        }
        if let Some(mi) = found {
            let (_, _, preds, local) = piece.marks[mi];
            let delta: [i16; 4] = std::array::from_fn(|c| cur.preds[c].wrapping_sub(preds[c]));
            let len = (piece.count - local).min(total - g);
            parts.push(Part { start: g, len, from: cur, coefs: keep.map(|_| (p, local as usize)), delta });
            g += len;
            cur = piece.end;
            for (p, d) in cur.preds.iter_mut().zip(delta) {
                *p = p.wrapping_add(d);
            }
        }
    }
    let nn = (n * n) as usize;
    let mut samples = crate::pixels::try_vec(128u8, total as usize * nn).ok()?;
    // Pass three: each part transformed, or decoded again, into its own stretch.
    let mut outs: Vec<(&Part, &mut [u8])> = Vec::new();
    let mut remaining: &mut [u8] = &mut samples;
    let mut at = 0u64;
    for part in &parts {
        let gap = (part.start.saturating_sub(at) as usize) * nn;
        let tmp = std::mem::take(&mut remaining);
        let (_, tail) = tmp.split_at_mut(gap.min(tmp.len()));
        let (mine, tail) = tail.split_at_mut((part.len as usize * nn).min(tail.len()));
        outs.push((part, mine));
        remaining = tail;
        at = part.start + part.len;
    }
    // Long parts are split again so every core has work. Decoding again can't start
    // mid-part, so there a part is one job.
    let per = (total / threads.max(1) as u64).max(1024) as usize;
    std::thread::scope(|s| {
        for (part, out) in outs {
            let (Some(kk), Some((src, local))) = (keep, part.coefs) else {
                s.spawn(move || redecode(ctx, part, out, n, k, qt, idct, bpm));
                continue;
            };
            let coefs: &[i16] = if src == usize::MAX { &seam_coefs[local] } else { blind[src].coefs.get(local * kk..).unwrap_or(&[]) };
            for (ci, chunk) in out.chunks_mut(per * nn).enumerate() {
                s.spawn(move || {
                    let mut block = [0i16; 64];
                    for (i, dst) in chunk.chunks_exact_mut(nn).enumerate() {
                        let li = ci * per + i;
                        let Some(c) = coefs.get(li * kk..(li + 1) * kk) else { break };
                        block[..kk].copy_from_slice(c);
                        let comp = ctx.tables[((part.start + li as u64) % bpm) as usize].comp;
                        idct.run(&block, part.delta[comp], qt[comp], dst);
                    }
                });
            }
        }
    });
    Some(samples)
}

/// Decodes a part again from its resolved start, straight into its samples. The start
/// state already carries the true DC predictors.
#[allow(clippy::too_many_arguments)]
fn redecode(ctx: &Ctx, part: &Part, out: &mut [u8], n: u32, k: usize, qt: &[&[u16; 64]], idct: &Idct, bpm: u64) {
    let nn = (n * n) as usize;
    let mut st = part.from;
    let count = (out.len() / nn) as u64;
    let slot = (part.start % bpm) as u32;
    st.slot = slot;
    let mut w = Writer { out, idx: 0, n, slot, bpm: bpm as u32, tables: ctx.tables, qt, idct, delta: [0; 4] };
    with_k!(k, run, ctx, &mut st, u64::MAX, count, &mut w);
}

/// With restart markers the seams are given: each interval starts fresh at a known byte.
#[allow(clippy::too_many_arguments)]
fn decode_restarts(ctx: &Ctx, ent: &Entropy, per_interval: u64, total: u64, n: u32, k: usize, qt: &[&[u16; 64]], idct: &Idct, threads: usize) -> Option<Vec<u8>> {
    let nn = (n * n) as usize;
    let mut samples = crate::pixels::try_vec(128u8, total as usize * nn).ok()?;
    let mut starts = vec![0usize];
    starts.extend_from_slice(&ent.restarts);
    let intervals = starts.len();
    let groups = threads.clamp(1, 64).min(intervals);
    let per_group = intervals.div_ceil(groups);
    let bpm = ctx.tables.len() as u64;
    std::thread::scope(|s| {
        let mut rem: &mut [u8] = &mut samples;
        for gi in 0..groups {
            let (i0, i1) = (gi * per_group, ((gi + 1) * per_group).min(intervals));
            if i0 >= i1 {
                break;
            }
            let blocks = ((i1 as u64 * per_interval).min(total) - (i0 as u64 * per_interval).min(total)) as usize;
            let tmp = std::mem::take(&mut rem);
            let (mine, tail) = tmp.split_at_mut((blocks * nn).min(tmp.len()));
            rem = tail;
            let starts = &starts;
            s.spawn(move || {
                let mut done = 0usize;
                for (i, &start) in starts.iter().enumerate().take(i1).skip(i0) {
                    let count = (per_interval.min(total.saturating_sub(i as u64 * per_interval))) as usize;
                    let len = mine.len();
                    let out = &mut mine[(done * nn).min(len)..((done + count) * nn).min(len)];
                    let mut st = State { bitpos: start as u64 * 8, slot: 0, preds: [0; 4] };
                    let until = starts.get(i + 1).map_or(u64::MAX, |&e| e as u64 * 8);
                    let mut w = Writer { out, idx: 0, n, slot: 0, bpm: bpm as u32, tables: ctx.tables, qt, idct, delta: [0; 4] };
                    with_k!(k, run, ctx, &mut st, until, count as u64, &mut w);
                    done += count;
                }
            });
        }
    });
    Some(samples)
}

/// The inverse DCT at N/8 scale: the lowest NxN coefficients through an N-point
/// transform, which is what a box-filtered full decode would give.
pub struct Idct {
    n: u32,
    /// `m[x * 8 + u]`, with the 1/2 and the DC's 1/sqrt(2) folded in.
    m: [f32; 64],
    /// Natural positions of the coefficients kept for this N, as (zigzag index, u, v).
    used: Vec<(usize, usize, usize)>,
}

impl Idct {
    pub fn new(n: u32) -> Self {
        let mut m = [0f32; 64];
        for x in 0..n as usize {
            for u in 0..n as usize {
                let c = if u == 0 { std::f32::consts::FRAC_1_SQRT_2 } else { 1.0 };
                m[x * 8 + u] = c / 2.0 * (((2 * x + 1) * u) as f32 * std::f32::consts::PI / (2 * n) as f32).cos();
            }
        }
        let used = (0..64usize)
            .filter_map(|k| {
                let nat = ZIGZAG[k] as usize;
                let (v, u) = (nat / 8, nat % 8);
                (u < n as usize && v < n as usize).then_some((k, u, v))
            })
            .collect();
        Self { n, m, used }
    }

    /// `coefs` in zigzag order, DC first; writes NxN samples.
    pub fn run(&self, coefs: &[i16; 64], dc_delta: i16, q: &[u16; 64], out: &mut [u8]) {
        let n = self.n as usize;
        let px = |v: i32| ((v + 4) >> 3).wrapping_add(128).clamp(0, 255) as u8;
        let dci = coefs[0].wrapping_add(dc_delta) as i32 * q[0] as i32;
        if n == 1 {
            out[0] = px(dci);
            return;
        }
        if n == 2 {
            // At quarter scale every basis value is +-1/(2*sqrt 2), so the transform is
            // sums and differences over 8.
            let (f01, f10, f11) = (coefs[1] as i32 * q[1] as i32, coefs[2] as i32 * q[2] as i32, coefs[4] as i32 * q[4] as i32);
            out[0] = px(dci + f01 + f10 + f11);
            out[1] = px(dci - f01 + f10 - f11);
            out[2] = px(dci + f01 - f10 - f11);
            out[3] = px(dci - f01 - f10 + f11);
            return;
        }
        let dc = dci as f32;
        let mut f = [0f32; 64];
        let mut ac = false;
        for &(k, u, v) in &self.used[1..] {
            let c = coefs[k];
            if c != 0 {
                f[v * 8 + u] = c as f32 * q[k] as f32;
                ac = true;
            }
        }
        if !ac {
            // Flat block: the common case.
            let v = (dc / 8.0 + 128.5).clamp(0.0, 255.0) as u8;
            out[..n * n].fill(v);
            return;
        }
        f[0] = dc;
        // Rows of coefficients into rows of samples, then down the columns.
        let mut t = [0f32; 64];
        for v in 0..n {
            let row = &f[v * 8..v * 8 + 8];
            if row[..n].iter().all(|&c| c == 0.0) {
                continue;
            }
            for x in 0..n {
                t[v * 8 + x] = self.m[x * 8..x * 8 + n].iter().zip(&row[..n]).map(|(m, c)| m * c).sum();
            }
        }
        for y in 0..n {
            for x in 0..n {
                let mut s = 0.0;
                for v in 0..n {
                    s += self.m[y * 8 + v] * t[v * 8 + x];
                }
                out[y * n + x] = (s + 128.5).clamp(0.0, 255.0) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jpeg_encoder::{ColorType, Encoder, SamplingFactor};

    /// A picture with detail everywhere, so every block has coefficients to get wrong.
    fn picture(w: u32, h: u32) -> Vec<u8> {
        let mut seed = 0x2545_f491_u32;
        let mut v = Vec::with_capacity((w * h * 3) as usize);
        for y in 0..h {
            for x in 0..w {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let n = seed & 31;
                v.extend_from_slice(&[((x * 255 / w) + n).min(255) as u8, ((y * 255 / h) + n).min(255) as u8, (((x + y) * 3) % 256) as u8]);
            }
        }
        v
    }

    fn encode(w: u32, h: u32, sampling: SamplingFactor, restart: Option<u16>, gray: bool) -> Vec<u8> {
        let rgb = picture(w, h);
        let mut out = Vec::new();
        let mut e = Encoder::new(&mut out, 90);
        e.set_sampling_factor(sampling);
        if let Some(r) = restart {
            e.set_restart_interval(r);
        }
        if gray {
            let luma: Vec<u8> = rgb.chunks(3).map(|c| c[1]).collect();
            e.encode(&luma, w as u16, h as u16, ColorType::Luma).unwrap();
        } else {
            e.encode(&rgb, w as u16, h as u16, ColorType::Rgb).unwrap();
        }
        out
    }

    fn reference(data: &[u8], w: u32, h: u32) -> Vec<[u8; 3]> {
        let mut d = jpeg_decoder::Decoder::new(data);
        d.read_info().unwrap();
        d.scale(w as u16, h as u16).unwrap();
        let px = d.decode().unwrap();
        let info = d.info().unwrap();
        assert_eq!((info.width as u32, info.height as u32), (w, h));
        match info.pixel_format {
            jpeg_decoder::PixelFormat::L8 => px.iter().map(|&v| [v, v, v]).collect(),
            _ => px.chunks(3).map(|c| [c[0], c[1], c[2]]).collect(),
        }
    }

    fn psnr(mine: &crate::pixels::Pixels, theirs: &[[u8; 3]]) -> f64 {
        let mut se = 0f64;
        for (p, t) in mine.px.iter().zip(theirs) {
            for (c, shift) in [16, 8, 0].iter().enumerate() {
                let d = ((p >> shift) & 255) as f64 - t[c] as f64;
                se += d * d;
            }
        }
        let mse = se / (theirs.len() as f64 * 3.0);
        10.0 * (255.0 * 255.0 / mse.max(1e-9)).log10()
    }

    #[test]
    fn matches_the_reference_decoder_at_every_scale_and_sampling() {
        let samplings = [SamplingFactor::R_4_4_4, SamplingFactor::R_4_2_0, SamplingFactor::R_4_2_2, SamplingFactor::R_4_4_0];
        for (si, sampling) in samplings.into_iter().enumerate() {
            for restart in [None, Some(5)] {
                for (w, h) in [(333, 217), (64, 48)] {
                    let data = encode(w, h, sampling, restart, false);
                    let j = Jpeg::parse(&data).unwrap();
                    for n in [1, 2, 4, 8] {
                        let size = j.scaled_size(n);
                        let mine = j.decode(&data, n, size, 4).unwrap();
                        assert_eq!((mine.w, mine.h), size);
                        let p = psnr(&mine, &reference(&data, size.0, size.1));
                        // Rounding differs a little from the reference; anything misplaced
                        // would be far below this.
                        let floor = 40.0;
                        assert!(p > floor, "sampling {si} restart {restart:?} {w}x{h} n={n}: {p:.1} dB");
                    }
                }
            }
        }
    }

    #[test]
    fn grey_and_odd_sizes_decode() {
        let data = encode(97, 31, SamplingFactor::R_4_4_4, None, true);
        let j = Jpeg::parse(&data).unwrap();
        let mine = j.decode(&data, 8, (97, 31), 2).unwrap();
        assert!(psnr(&mine, &reference(&data, 97, 31)) > 40.0);
    }

    #[test]
    fn the_seams_between_blind_pieces_join_exactly() {
        // Big and noisy enough for many pieces: every thread count must agree to the byte.
        let data = encode(1200, 900, SamplingFactor::R_4_2_0, None, false);
        assert!(data.len() > 64 * 32768 / 8, "{} bytes is too few pieces", data.len());
        let j = Jpeg::parse(&data).unwrap();
        for n in [2, 8] {
            let one = j.decode(&data, n, j.scaled_size(n), 1).unwrap();
            for threads in [3, 8, 32] {
                let many = j.decode(&data, n, j.scaled_size(n), threads).unwrap();
                assert!(one.px == many.px, "n={n}, {threads} threads differ from one");
            }
        }
    }

    #[test]
    fn progressive_goes_to_the_general_decoder() {
        let rgb = picture(64, 64);
        let mut out = Vec::new();
        let mut e = Encoder::new(&mut out, 90);
        e.set_progressive(true);
        e.encode(&rgb, 64, 64, ColorType::Rgb).unwrap();
        assert_eq!(Jpeg::parse(&out).err(), Some(Error::Unsupported("progressive")));
        assert_eq!(Jpeg::header_only(&out).unwrap().width, 64);
    }

    #[test]
    fn broken_files_fail_or_decode_garbage_without_panicking() {
        let data = encode(200, 150, SamplingFactor::R_4_2_0, None, false);
        for cut in [3, 50, 300, data.len() / 2, data.len() - 3] {
            if let Ok(j) = Jpeg::parse(&data[..cut]) {
                let _ = j.decode(&data[..cut], 2, (50, 38), 4);
            }
        }
        let mut flipped = data.clone();
        for i in (700..flipped.len() - 2).step_by(97) {
            flipped[i] ^= 0x5a;
        }
        if let Ok(j) = Jpeg::parse(&flipped) {
            let _ = j.decode(&flipped, 8, (200, 150), 4);
        }
        assert!(Jpeg::parse(b"not a jpeg").is_err());
    }

    /// Where the first segment with `marker` starts: its 0xFF.
    fn find_marker(data: &[u8], marker: u8) -> usize {
        data.windows(2).position(|w| w == [0xFF, marker]).expect("marker")
    }

    #[test]
    fn an_over_subscribed_huffman_table_is_an_error() {
        // Three one-bit codes can't exist; the total stays the same so only the shape is
        // wrong. Filling the lookup table for them used to run off its end.
        let mut data = encode(64, 48, SamplingFactor::R_4_2_0, None, false);
        let counts = find_marker(&data, 0xC4) + 5;
        let from = (1..16).find(|&i| data[counts + i] >= 3).expect("a length with three codes");
        data[counts + from] -= 3;
        data[counts] += 3;
        assert_eq!(Jpeg::parse(&data).err(), Some(Error::Invalid("bad Huffman table")));
        assert!(Jpeg::header_only(&data).is_err());
    }

    #[test]
    fn two_components_go_to_the_general_decoder() {
        // A grey JPEG given a second component in its frame and scan headers.
        let grey = encode(64, 48, SamplingFactor::R_4_4_4, None, true);
        let (sof, sos) = (find_marker(&grey, 0xC0), find_marker(&grey, 0xDA));
        let mut two = grey[..sof].to_vec();
        let sof_len = u16::from_be_bytes([grey[sof + 2], grey[sof + 3]]) as usize;
        let mut seg = grey[sof + 4..sof + 2 + sof_len].to_vec();
        seg[5] = 2;
        seg.extend_from_slice(&[9, 0x11, 0]);
        two.extend_from_slice(&[0xFF, 0xC0]);
        two.extend_from_slice(&((seg.len() + 2) as u16).to_be_bytes());
        two.extend_from_slice(&seg);
        two.extend_from_slice(&grey[sof + 2 + sof_len..sos]);
        let sos_len = u16::from_be_bytes([grey[sos + 2], grey[sos + 3]]) as usize;
        let old = &grey[sos + 4..sos + 2 + sos_len];
        let mut seg = vec![2, old[1], old[2], 9, 0x00];
        seg.extend_from_slice(&old[3..]);
        two.extend_from_slice(&[0xFF, 0xDA]);
        two.extend_from_slice(&((seg.len() + 2) as u16).to_be_bytes());
        two.extend_from_slice(&seg);
        two.extend_from_slice(&grey[sos + 2 + sos_len..]);
        match Jpeg::parse(&two) {
            Ok(j) => {
                let _ = j.decode(&two, 8, (64, 48), 2);
                panic!("two components should be left to jpeg-decoder");
            }
            Err(e) => assert_eq!(e, Error::Unsupported("two components")),
        }
    }

    #[test]
    fn scale_picks_the_smallest_big_enough() {
        let data = encode(64, 48, SamplingFactor::R_4_4_4, None, false);
        let j = Jpeg::parse(&data).unwrap();
        assert_eq!(j.scale_for(8, 6), 1);
        assert_eq!(j.scale_for(16, 12), 2);
        assert_eq!(j.scale_for(17, 12), 3);
        assert_eq!(j.scale_for(64, 48), 8);
        assert_eq!(j.scale_for(1000, 1000), 8);
    }
}
