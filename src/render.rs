//! Drawing the picture into the window's frame for a given view. Shrinking averages the
//! area each screen pixel covers; enlarging is bilinear up to 400% and hard-edged
//! nearest-pixel above, so pixels can be inspected. Everything is premultiplied, laid
//! over the theme's background.

use crate::canvas::Rect;
use crate::pixels::{self, Pixels};
use crate::view::{NEAREST_ABOVE, Placement};

/// A decoded copy of the picture and how it relates to the whole: `scale` of its pixels
/// per picture pixel.
pub struct Level<'a> {
    pub px: &'a Pixels,
    pub scale: f64,
}

#[inline]
fn over(p: u32, bg: u32) -> u32 {
    let a = p >> 24;
    if a == 255 {
        return p & 0xffffff;
    }
    let ia = 255 - a;
    let ch = |s: u32| {
        let (src, dst) = ((p >> s) & 255, (bg >> s) & 255);
        ((src + (dst * ia + 127) / 255).min(255)) << s
    };
    ch(16) | ch(8) | ch(0)
}

/// Draws the picture placed at `at` with `zoom` (screen pixels per picture pixel) into
/// `frame`, only inside `clip`. Outside the picture, the clip is filled with `bg`.
#[allow(clippy::too_many_arguments)]
pub fn draw(frame: &mut [u32], fw: i32, fh: i32, clip: Rect, level: &Level, at: Placement, zoom: f64, bg: u32, threads: usize) {
    let clip = clip.intersect(Rect::new(0, 0, fw, fh));
    if clip.is_empty() {
        return;
    }
    let pic = Rect::new(at.x.clamp(-(1 << 30), 1 << 30) as i32, at.y.clamp(-(1 << 30), 1 << 30) as i32, at.w.round().min((1 << 30) as f64) as i32, at.h.round().min((1 << 30) as f64) as i32);
    let vis = pic.intersect(clip);
    // The background around the picture.
    for y in clip.y..clip.bottom() {
        let row = &mut frame[(y * fw) as usize..((y + 1) * fw) as usize];
        if y < vis.y || y >= vis.bottom() || vis.is_empty() {
            row[clip.x as usize..clip.right() as usize].fill(bg);
        } else {
            row[clip.x as usize..vis.x as usize].fill(bg);
            row[vis.right() as usize..clip.right() as usize].fill(bg);
        }
    }
    if vis.is_empty() || level.px.w == 0 || level.px.h == 0 {
        return;
    }
    let src = level.px;
    // Level pixels per screen pixel.
    let s = level.scale / zoom;
    let lx = |x: f64| (x - at.x as f64) * s;
    let ly = |y: f64| (y - at.y as f64) * s;
    let opaque = src.opaque;
    let put = |p: u32| if opaque { p & 0xffffff } else { over(p, bg) };
    let fwz = fw as usize;
    // Exactly the level's own pixels: the common case of a fitted picture.
    if (s - 1.0).abs() < 1e-9 {
        for y in vis.y..vis.bottom() {
            let sy = (y as i64 - at.y) as u32;
            if sy >= src.h {
                continue;
            }
            let sx = (vis.x as i64 - at.x) as usize;
            let line = &src.row(sy)[sx.min(src.w as usize)..];
            let dst = &mut frame[y as usize * fwz + vis.x as usize..][..vis.w as usize];
            for (d, &p) in dst.iter_mut().zip(line) {
                *d = put(p);
            }
        }
        return;
    }
    if s > 1.0 {
        let region = (lx(vis.x as f64), ly(vis.y as f64), vis.w as f64 * s, vis.h as f64 * s);
        let mut tmp = vec![0u32; vis.w as usize * vis.h as usize];
        pixels::area_into(src, region, &mut tmp, vis.w as u32, vis.h as u32, threads);
        for (j, line) in tmp.chunks_exact(vis.w as usize).enumerate() {
            let dst = &mut frame[(vis.y as usize + j) * fwz + vis.x as usize..][..vis.w as usize];
            for (d, &p) in dst.iter_mut().zip(line) {
                *d = put(p);
            }
        }
        return;
    }
    // Enlarging. Nearest once a picture pixel is more than four screen pixels wide and
    // this is the full-size copy; bilinear otherwise, which also smooths a stand-in.
    let nearest = zoom > NEAREST_ABOVE && (level.scale - 1.0).abs() < 1e-9;
    let (sw, sh) = (src.w as i64, src.h as i64);
    let rows = &mut frame[vis.y as usize * fwz..vis.bottom() as usize * fwz];
    let band = (vis.h as usize).div_ceil(threads.clamp(1, 16));
    std::thread::scope(|sc| {
        for (bi, chunk) in rows.chunks_mut(band * fwz).enumerate() {
            sc.spawn(move || {
                for (j, row) in chunk.chunks_mut(fwz).enumerate() {
                    let y = vis.y as usize + bi * band + j;
                    let fy = ly(y as f64 + 0.5) - 0.5;
                    let dst = &mut row[vis.x as usize..vis.right() as usize];
                    if nearest {
                        let sy = ((fy + 0.5).floor() as i64).clamp(0, sh - 1) as u32;
                        let line = src.row(sy);
                        for (i, d) in dst.iter_mut().enumerate() {
                            let fx = lx((vis.x as usize + i) as f64 + 0.5);
                            *d = put(line[(fx.floor() as i64).clamp(0, sw - 1) as usize]);
                        }
                        continue;
                    }
                    let y0 = fy.floor();
                    let wy = (fy - y0) as f32;
                    let (r0, r1) = (src.row((y0 as i64).clamp(0, sh - 1) as u32), src.row((y0 as i64 + 1).clamp(0, sh - 1) as u32));
                    for (i, d) in dst.iter_mut().enumerate() {
                        let fx = lx((vis.x as usize + i) as f64 + 0.5) - 0.5;
                        let x0 = fx.floor();
                        let wx = (fx - x0) as f32;
                        let (a, b) = ((x0 as i64).clamp(0, sw - 1) as usize, (x0 as i64 + 1).clamp(0, sw - 1) as usize);
                        *d = put(bilinear(r0[a], r0[b], r1[a], r1[b], wx, wy));
                    }
                }
            });
        }
    });
}

#[inline]
fn bilinear(p00: u32, p10: u32, p01: u32, p11: u32, wx: f32, wy: f32) -> u32 {
    let ch = |s: u32| {
        let f = |p: u32| ((p >> s) & 255) as f32;
        let top = f(p00) + (f(p10) - f(p00)) * wx;
        let bottom = f(p01) + (f(p11) - f(p01)) * wx;
        ((top + (bottom - top) * wy + 0.5) as u32).min(255) << s
    };
    ch(24) | ch(16) | ch(8) | ch(0)
}

/// Moves what's in `frame` by (`dx`, `dy`) pixels, as a pan does, so only the strips it
/// uncovers need drawing. Returns those strips.
pub fn shift(frame: &mut [u32], fw: i32, fh: i32, area: Rect, dx: i32, dy: i32) -> Vec<Rect> {
    if dx.abs() >= area.w || dy.abs() >= area.h {
        return vec![area];
    }
    let fwz = fw as usize;
    let _ = fh;
    let (w, x) = ((area.w - dx.abs()) as usize, area.x as usize);
    let (src_x, dst_x) = if dx >= 0 { (x, x + dx as usize) } else { (x + (-dx) as usize, x) };
    let rows: Vec<i32> = if dy > 0 { (area.y..area.bottom() - dy).rev().collect() } else { (area.y - dy..area.bottom()).collect() };
    for sy in rows {
        let ty = sy + dy;
        let (s, t) = (sy as usize * fwz, ty as usize * fwz);
        frame.copy_within(s + src_x..s + src_x + w, t + dst_x);
    }
    let mut strips = Vec::new();
    if dx > 0 {
        strips.push(Rect::new(area.x, area.y, dx, area.h));
    } else if dx < 0 {
        strips.push(Rect::new(area.right() + dx, area.y, -dx, area.h));
    }
    if dy > 0 {
        strips.push(Rect::new(area.x, area.y, area.w, dy));
    } else if dy < 0 {
        strips.push(Rect::new(area.x, area.bottom() + dy, area.w, -dy));
    }
    strips
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level(w: u32, h: u32, f: impl Fn(u32, u32) -> u32) -> Pixels {
        let mut p = Pixels::new(w, h, true).unwrap();
        for y in 0..h {
            for x in 0..w {
                p.px[(y * w + x) as usize] = f(x, y);
            }
        }
        p
    }

    #[test]
    fn a_fitted_copy_draws_as_is_with_background_around() {
        let src = level(4, 2, |x, y| pixels::argb(255, x * 10, y * 10, 0));
        let mut frame = vec![0u32; 8 * 4];
        let at = Placement { x: 2, y: 1, w: 4.0, h: 2.0 };
        draw(&mut frame, 8, 4, Rect::new(0, 0, 8, 4), &Level { px: &src, scale: 1.0 }, at, 1.0, 0x123456, 1);
        assert_eq!(frame[0], 0x123456);
        assert_eq!(frame[8 + 2], 0x000000);
        assert_eq!(frame[8 + 5], 0x1e0000);
        assert_eq!(frame[2 * 8 + 3], 0x0a0a00);
        assert_eq!(frame[3 * 8 + 3], 0x123456);
    }

    #[test]
    fn see_through_pixels_show_the_background() {
        let src = Pixels { w: 1, h: 1, px: vec![0], opaque: false };
        let mut frame = vec![0u32; 1];
        draw(&mut frame, 1, 1, Rect::new(0, 0, 1, 1), &Level { px: &src, scale: 1.0 }, Placement { x: 0, y: 0, w: 1.0, h: 1.0 }, 1.0, 0xabcdef, 1);
        assert_eq!(frame[0], 0xabcdef);
    }

    #[test]
    fn far_zoom_shows_hard_pixel_edges() {
        let src = level(2, 1, |x, _| if x == 0 { pixels::argb(255, 0, 0, 0) } else { pixels::argb(255, 255, 255, 255) });
        let mut frame = vec![0u32; 16];
        draw(&mut frame, 16, 1, Rect::new(0, 0, 16, 1), &Level { px: &src, scale: 1.0 }, Placement { x: 0, y: 0, w: 16.0, h: 8.0 }, 8.0, 0, 2);
        assert!(frame[..8].iter().all(|&p| p == 0) && frame[8..].iter().all(|&p| p == 0xffffff), "{frame:x?}");
    }

    #[test]
    fn shifting_moves_pixels_and_names_the_gap() {
        let mut frame: Vec<u32> = (0..16).collect();
        let strips = shift(&mut frame, 4, 4, Rect::new(0, 0, 4, 4), 1, 1);
        assert_eq!(frame[5], 0);
        assert_eq!(frame[15], 10);
        assert_eq!(strips, [Rect::new(0, 0, 1, 4), Rect::new(0, 0, 4, 1)]);
        let mut frame: Vec<u32> = (0..16).collect();
        shift(&mut frame, 4, 4, Rect::new(0, 0, 4, 4), -2, -1);
        assert_eq!(frame[0], 6);
    }
}
