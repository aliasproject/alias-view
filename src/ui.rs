//! The overlays and the grid: their layout, in logical pixels times the window's scale,
//! and their drawing. Everything with text sits on a panel whose colours the theme
//! module holds to WCAG AA.

use crate::canvas::{Canvas, Rect};
use crate::text::Text;
use crate::theme::Colors;
use crate::tokens::{radius, scale, size, spacing};

/// The key list, as `?` shows it and a screen reader reads it.
pub const KEYS: &[(&str, &str)] = &[
    ("Right, PgDn, n", "Next picture"),
    ("Left, PgUp, p", "Previous picture"),
    ("Home, End", "First, last picture"),
    ("+, -, wheel", "Zoom in, out"),
    ("0, 1", "Fit, actual size"),
    ("Arrows, drag", "Move when zoomed"),
    ("Space", "Pause animation"),
    ("g, Enter", "Grid, open from it"),
    ("i", "Picture info"),
    ("Ctrl+C", "Copy the picture"),
    ("Delete, Ctrl+Z", "Trash, put back"),
    ("?", "These keys"),
    ("Esc, q", "Back out, quit"),
];

/// The key list in a video or song (the canvas's "Player · Keys" board).
pub const PLAYER_KEYS: &[(&str, &str)] = &[
    ("Space, k", "Play, pause"),
    ("Left, Right", "Back, forward 5 s"),
    ("Up, Down", "Volume"),
    ("m", "Mute"),
    ("f, double-click", "Full screen"),
    ("n, PgDn / p, PgUp", "Next, previous file"),
    ("Home", "Back to the start"),
    ("t", "Say the position"),
    ("Tab", "The controls"),
    ("?", "These keys"),
    ("Esc, q", "Leave full screen, quit"),
];

/// Sizes in logical pixels, from design/tokens.json (src/tokens.rs).
pub const MARGIN: f64 = spacing::MARGIN as f64;
pub const PAD: f64 = spacing::PAD as f64;
pub const RADIUS: f64 = radius::CORNER as f64;
pub const TILE: f64 = size::TILE as f64;
pub const GAP: f64 = spacing::GRID_GAP as f64;
/// Between a label and its value in a panel of rows; twice this between columns.
pub const ROW_GAP: f64 = spacing::ROW_GAP as f64;
/// A panel's edge.
pub const BORDER: f64 = size::BORDER_WIDTH as f64;
/// The focus ring: 3 px, a little more than WCAG's 2 px minimum, with a 2 px gap
/// between it and the thumbnail.
pub const RING: f64 = size::FOCUS_RING as f64;
pub const RING_GAP: f64 = spacing::RING_GAP as f64;
pub const CAPTION: f64 = size::CAPTION_BAR as f64;
/// Around a thumbnail inside its tile.
pub const THUMB_INSET: f64 = spacing::THUMB_INSET as f64;
/// The smallest thumbnail asked for, in device pixels.
pub const THUMB_MIN: i32 = size::THUMB_MIN as i32;

pub fn px(v: f64, scale: f64) -> i32 {
    (v * scale).round() as i32
}

pub fn line_height(text: &Text) -> i32 {
    (text.line_height() * scale::LINE_HEIGHT).ceil() as i32
}

/// How a panel of rows is arranged: label and value side by side or stacked, in one
/// column or two. The first arrangement that fits the window wins.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Arrangement {
    stacked: bool,
    cols: i32,
    w: i32,
    h: i32,
}

#[allow(clippy::too_many_arguments)]
fn arrange(n: i32, key_w: i32, val_w: i32, title_w: i32, lh: i32, pad: i32, gap: i32, max_w: i32, max_h: i32) -> Arrangement {
    let mut last = None;
    for (stacked, cols) in [(false, 1), (false, 2), (true, 1), (true, 2)] {
        let cell_w = if stacked { key_w.max(val_w) } else { key_w + gap + val_w };
        let per_row = if stacked { 2 } else { 1 };
        let rows = (n + cols - 1) / cols;
        let w = (pad * 2 + cell_w * cols + gap * 2 * (cols - 1)).max(pad * 2 + title_w);
        let h = pad * 2 + lh * (rows * per_row + 1);
        let a = Arrangement { stacked, cols, w, h };
        if w <= max_w && h <= max_h {
            return a;
        }
        last = Some(a);
    }
    let a = last.expect("four arrangements tried");
    Arrangement { w: a.w.min(max_w), h: a.h.min(max_h), ..a }
}

/// Draws a panel of label/value rows, sized to its text and kept inside the window.
/// Returns where it went, and whether every row fitted.
pub fn draw_rows(c: &mut Canvas, text: &mut Text, colors: &Colors, scale: f64, title: &str, rows: &[(String, String)], anchor: Anchor) -> (Rect, bool) {
    let lh = line_height(text);
    let pad = px(PAD, scale);
    let margin = px(MARGIN, scale);
    let gap = px(ROW_GAP, scale);
    let key_w = rows.iter().map(|(k, _)| text.measure(k)).fold(0.0f32, f32::max).ceil() as i32;
    let val_w = rows.iter().map(|(_, v)| text.measure(v)).fold(0.0f32, f32::max).ceil() as i32;
    let title_w = text.measure(title).ceil() as i32;
    let (max_w, max_h) = ((c.w - margin * 2).max(1), (c.h - margin * 2).max(1));
    let a = arrange(rows.len() as i32, key_w, val_w, title_w, lh, pad, gap, max_w, max_h);
    let (x, y) = match anchor {
        Anchor::TopRight => (c.w - margin - a.w, margin),
        Anchor::Centre => ((c.w - a.w) / 2, (c.h - a.h) / 2),
    };
    let r = Rect::new(x.max(0), y.max(0), a.w, a.h);
    panel(c, r, colors, scale);
    let mid = ((lh as f32 + text.ascent - text.descent) / 2.0) as i32;
    let base = |line: i32| r.y + pad + lh * line + mid;
    text.draw_fitted(c, title, (r.x + pad) as f32, base(0), (a.w - pad * 2) as f32, colors.foreground);
    let per_col = (rows.len() as i32 + a.cols - 1) / a.cols;
    let mut all = true;
    let col_w = (a.w - pad * 2 - gap * 2 * (a.cols - 1)) / a.cols;
    for (i, (k, v)) in rows.iter().enumerate() {
        let (col, row) = (i as i32 / per_col, i as i32 % per_col);
        let x0 = r.x + pad + col * (col_w + gap * 2);
        if a.stacked {
            let y = base(1 + row * 2);
            if base(2 + row * 2) + lh / 2 > r.bottom() {
                all = false;
                continue;
            }
            text.draw_fitted(c, k, x0 as f32, y, col_w as f32, colors.muted);
            text.draw_fitted(c, v, (x0 + pad) as f32, base(2 + row * 2), (col_w - pad).max(0) as f32, colors.foreground);
        } else {
            let y = base(1 + row);
            if y + lh / 2 > r.bottom() {
                all = false;
                continue;
            }
            let kw = key_w.min(col_w / 2);
            text.draw_fitted(c, k, x0 as f32, y, kw as f32, colors.muted);
            let vx = x0 + kw + gap;
            text.draw_fitted(c, v, vx as f32, y, (x0 + col_w - vx).max(0) as f32, colors.foreground);
        }
    }
    (r, all)
}

/// A rounded panel with a one-pixel border that follows the corners.
fn panel(c: &mut Canvas, r: Rect, colors: &Colors, scale: f64) {
    let (radius, b) = (px(RADIUS, scale), px(BORDER, scale).max(1));
    c.rrect(r, radius, colors.border);
    c.rrect(Rect::new(r.x + b, r.y + b, r.w - b * 2, r.h - b * 2), (radius - b).max(0), colors.panel);
}

#[derive(Clone, Copy)]
pub enum Anchor {
    TopRight,
    Centre,
}

/// A one-line message along the bottom.
pub fn draw_toast(c: &mut Canvas, text: &mut Text, colors: &Colors, scale: f64, msg: &str, above: i32) -> Rect {
    let r = toast_rect(c.w, above, text, scale, msg);
    panel(c, r, colors, scale);
    let pad = px(PAD, scale);
    let y = r.y + ((r.h as f32 + text.ascent - text.descent) / 2.0) as i32;
    text.draw_fitted(c, msg, (r.x + pad) as f32, y, (r.w - pad * 2) as f32, colors.foreground);
    r
}

pub fn toast_rect(w: i32, h: i32, text: &mut Text, scale: f64, msg: &str) -> Rect {
    let pad = px(PAD, scale);
    let margin = px(MARGIN, scale);
    let tw = (text.measure(msg).ceil() as i32 + pad * 2).min(w - margin * 2).max(1);
    let th = line_height(text) + pad;
    Rect::new((w - tw) / 2, h - margin - th, tw, th)
}

/// Where the grid's tiles go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridLayout {
    pub cols: usize,
    pub tile: i32,
    pub gap: i32,
    pub left: i32,
    pub top: i32,
    /// Height of the visible tile area, above the caption bar.
    pub view_h: i32,
}

impl GridLayout {
    pub fn new(w: i32, h: i32, scale: f64) -> Self {
        let (tile, gap, margin) = (px(TILE, scale), px(GAP, scale), px(MARGIN, scale));
        let cols = (((w - margin * 2 + gap) / (tile + gap)).max(1)) as usize;
        let used = cols as i32 * (tile + gap) - gap;
        GridLayout { cols, tile, gap, left: ((w - used) / 2).max(0), top: margin, view_h: (h - px(CAPTION, scale)).max(tile) }
    }

    pub fn rows(&self, n: usize) -> usize {
        n.div_ceil(self.cols)
    }

    pub fn tile_rect(&self, i: usize, scroll: i32) -> Rect {
        let (row, col) = ((i / self.cols) as i32, (i % self.cols) as i32);
        Rect::new(self.left + col * (self.tile + self.gap), self.top + row * (self.tile + self.gap) - scroll, self.tile, self.tile)
    }

    pub fn content_h(&self, n: usize) -> i32 {
        self.top * 2 + self.rows(n) as i32 * (self.tile + self.gap) - self.gap
    }

    /// The scroll that keeps tile `i` in view, changing `scroll` as little as possible.
    pub fn scroll_to(&self, i: usize, scroll: i32, n: usize) -> i32 {
        let r = self.tile_rect(i, 0);
        let mut s = scroll;
        if r.y - self.top < s {
            s = r.y - self.top;
        }
        if r.bottom() + self.top > s + self.view_h {
            s = r.bottom() + self.top - self.view_h;
        }
        s.clamp(0, (self.content_h(n) - self.view_h).max(0))
    }

    /// Tiles at least partly on screen, then the next screenful, for loading in order.
    pub fn wanted(&self, scroll: i32, n: usize) -> (std::ops::Range<usize>, std::ops::Range<usize>) {
        let row_h = self.tile + self.gap;
        let first = ((scroll - self.top).max(0) / row_h) as usize;
        let last = ((scroll + self.view_h - self.top).max(0) / row_h) as usize + 1;
        let per_screen = last - first;
        let vis = (first * self.cols).min(n)..(last * self.cols).min(n);
        let next = vis.end..((last + per_screen) * self.cols).min(n);
        (vis, next)
    }

    pub fn hit(&self, x: i32, y: i32, scroll: i32, n: usize) -> Option<usize> {
        if y >= self.view_h {
            return None;
        }
        let row_h = self.tile + self.gap;
        let (cx, cy) = (x - self.left, y + scroll - self.top);
        if cx < 0 || cy < 0 || cx % row_h >= self.tile || cy % row_h >= self.tile {
            return None;
        }
        let (col, row) = ((cx / row_h) as usize, (cy / row_h) as usize);
        let i = row * self.cols + col;
        (col < self.cols && i < n).then_some(i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_fill_the_width_and_are_big_enough_to_hit() {
        for scale in [1.0, 1.25, 2.0] {
            let g = GridLayout::new(px(1296.0, scale), px(864.0, scale), scale);
            // WCAG 2.2's target size, and our 44 px rule, in logical pixels.
            assert!(g.tile as f64 / scale >= size::TOUCH_TARGET as f64);
            assert_eq!(g.cols, 7, "scale {scale}");
            assert!(g.left >= 0);
        }
        assert_eq!(GridLayout::new(100, 400, 1.0).cols, 1, "a narrow window still has a column");
    }

    #[test]
    fn hit_testing_matches_tile_rects() {
        let g = GridLayout::new(1296, 864, 1.0);
        for i in [0, 5, 6, 17] {
            let r = g.tile_rect(i, 40);
            assert_eq!(g.hit(r.x + 3, r.y + 3, 40, 30), Some(i));
        }
        let r = g.tile_rect(0, 0);
        assert_eq!(g.hit(r.right() + 2, r.y + 3, 0, 30), None, "the gap between tiles");
        assert_eq!(g.hit(r.x + 3, r.y + 3, 0, 0), None, "no pictures");
    }

    #[test]
    fn scrolling_follows_the_focus_both_ways() {
        let g = GridLayout::new(1296, 864, 1.0);
        let s = g.scroll_to(59, 0, 60);
        let r = g.tile_rect(59, s);
        assert!(r.bottom() <= g.view_h && r.y >= 0);
        assert_eq!(g.scroll_to(0, s, 60), 0);
    }

    #[test]
    fn visible_tiles_come_first_then_one_screen_more() {
        let g = GridLayout::new(1296, 864, 1.0);
        let (vis, next) = g.wanted(0, 100);
        assert_eq!(vis.start, 0);
        assert!(vis.end >= 6 * 4, "{vis:?}");
        assert_eq!(next.start, vis.end);
        assert!(next.end <= 100);
    }

    #[test]
    fn a_panel_too_tall_for_one_column_takes_two_or_stacks() {
        let one = arrange(16, 100, 200, 40, 20, 10, 10, 1000, 1000);
        assert_eq!((one.stacked, one.cols), (false, 1));
        let two = arrange(16, 100, 200, 40, 20, 10, 10, 1000, 250);
        assert_eq!((two.stacked, two.cols), (false, 2));
        let stacked = arrange(16, 100, 200, 40, 20, 10, 10, 260, 1000);
        assert!(stacked.stacked && stacked.w <= 260);
        let squeezed = arrange(16, 100, 200, 40, 20, 10, 10, 50, 50);
        assert!(squeezed.w <= 50 && squeezed.h <= 50);
    }

    #[test]
    fn the_key_list_fits_the_smallest_window_at_double_scale() {
        // The smallest window is 560x420 logical, so 1120x840 pixels at 200%. With the
        // system's own font, as the app uses; without one there's nothing to measure.
        let Some((path, index)) = crate::text::fc_match(crate::text::UI_FONT) else { return };
        for scale in [1.0, 1.25, 2.0] {
            let (w, h) = (px(size::MIN_WINDOW_WIDTH as f64, scale), px(size::MIN_WINDOW_HEIGHT as f64, scale));
            let mut px_buf = vec![0u32; (w * h) as usize];
            let mut c = Canvas::new(&mut px_buf, w, h);
            let mut text = Text::new(crate::text::UI_PX * scale as f32, false);
            assert!(text.add_font(&path, index));
            let colors = crate::theme::builtin(true);
            // The pictures' list and the player's.
            for list in [KEYS, PLAYER_KEYS] {
                let rows: Vec<(String, String)> = list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
                let (r, all) = draw_rows(&mut c, &mut text, &colors, scale, "Keys", &rows, Anchor::Centre);
                assert!(r.x >= 0 && r.y >= 0 && r.right() <= w && r.bottom() <= h, "{r:?}");
                assert!(all, "at {scale}x some keys were cut off");
            }
        }
    }
}
