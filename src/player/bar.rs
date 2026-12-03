//! The player's control bar and music view, as the design canvas draws them (the Player
//! artboards): an opaque bar of `controls-height` along the window's foot with Previous,
//! Play, Next, the time, the position, Mute, the volume and Full screen, each target 44 px.
//! Every size is a token; colours are the theme's roles.
//!
//! Nothing is told by colour alone: play, pause and replay are different icons, the played
//! part of a slider is thicker than the rest, and hover fills the button behind its icon.

use crate::canvas::{Canvas, Rect};
use crate::player::icons::{Icon, Icons};
use crate::text::Text;
use crate::theme::Colors;
use crate::tokens::{radius, size, spacing};
use crate::ui::{self, px};

/// The bar's controls, in Tab order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Control {
    Previous,
    Play,
    Next,
    Position,
    Mute,
    Volume,
    FullScreen,
}

impl Control {
    pub const ORDER: [Control; 7] = [Control::Previous, Control::Play, Control::Next, Control::Position, Control::Mute, Control::Volume, Control::FullScreen];

    pub fn is_slider(self) -> bool {
        matches!(self, Control::Position | Control::Volume)
    }
}

/// Where everything in the bar is, in physical px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub bar: Rect,
    pub previous: Rect,
    pub play: Rect,
    pub next: Rect,
    /// The time's text box, `time-pad` inside either side.
    pub time: Rect,
    pub position: Rect,
    pub mute: Rect,
    pub volume: Rect,
    /// Not in the music view.
    pub full_screen: Option<Rect>,
}

impl Layout {
    /// The bar across a `w`×`h` window. `time_w` is the time text's width; `full_screen`
    /// whether the Full screen button is there (videos only).
    pub fn new(w: i32, h: i32, scale: f64, time_w: i32, full_screen: bool) -> Layout {
        let bar_h = px(size::CONTROLS_HEIGHT as f64, scale);
        let target = px(size::TOUCH_TARGET as f64, scale);
        let gap = px(spacing::CONTROLS_GAP as f64, scale);
        let group = px(spacing::CONTROLS_GROUP_GAP as f64, scale);
        let margin = px(ui::MARGIN, scale);
        let time_pad = px(spacing::TIME_PAD as f64, scale);
        let bar = Rect::new(0, h - bar_h, w, bar_h);
        let y = bar.y + (bar_h - target) / 2;
        let at = |x: i32| Rect::new(x, y, target, target);
        let previous = at(margin);
        let play = at(previous.right() + gap);
        let next = at(play.right() + gap);
        let time = Rect::new(next.right() + gap + time_pad, y, time_w.max(0), target);
        // From the right: Full screen, Volume, Mute.
        let mut right = w - margin;
        let full_screen = full_screen.then(|| {
            let r = at(right - target);
            right = r.x - group;
            r
        });
        let volume = Rect::new(right - px(size::VOLUME_WIDTH as f64, scale), y, px(size::VOLUME_WIDTH as f64, scale), target);
        let mute = at(volume.x - gap - target);
        let start = time.right() + time_pad + gap;
        let end = mute.x - group;
        let position = Rect::new(start, y, (end - start).max(0), target);
        Layout { bar, previous, play, next, time, position, mute, volume, full_screen }
    }

    pub fn rect(&self, c: Control) -> Option<Rect> {
        match c {
            Control::Previous => Some(self.previous),
            Control::Play => Some(self.play),
            Control::Next => Some(self.next),
            Control::Position => Some(self.position),
            Control::Mute => Some(self.mute),
            Control::Volume => Some(self.volume),
            Control::FullScreen => self.full_screen,
        }
    }

    /// The controls there are, in Tab order.
    pub fn controls(&self) -> impl Iterator<Item = Control> + '_ {
        Control::ORDER.into_iter().filter(|c| self.rect(*c).is_some_and(|r| r.w > 0))
    }

    /// The control under a point, if any.
    pub fn hit(&self, x: i32, y: i32) -> Option<Control> {
        self.controls().find(|c| self.rect(*c).is_some_and(|r| r.contains(x, y)))
    }
}

/// Inside a slider's box, the track runs between the thumb's centres at either end.
fn track(r: Rect, scale: f64) -> (i32, i32) {
    let half = px(size::SEEK_THUMB as f64, scale) / 2;
    (r.x + half, (r.w - half * 2).max(1))
}

/// The fraction, 0 to 1, a point `x` sets on a slider in `r`.
pub fn fraction_at(r: Rect, scale: f64, x: i32) -> f64 {
    let (x0, len) = track(r, scale);
    ((x - x0) as f64 / len as f64).clamp(0.0, 1.0)
}

/// What the bar shows now.
pub struct View<'a> {
    pub play_icon: Icon,
    pub muted: bool,
    /// 0 to 1.
    pub position: f64,
    pub volume: f64,
    pub time: &'a str,
    /// " / 4:56", in muted.
    pub total: &'a str,
    pub focus: Option<Control>,
    pub hover: Option<Control>,
}

/// Draws the bar. `colors` are opaque (the overlay's).
pub fn paint(c: &mut Canvas, t: &mut Text, icons: &mut Icons, colors: &Colors, scale: f64, l: &Layout, v: &View) {
    c.fill(l.bar, colors.panel);
    let corner = px(radius::CORNER as f64, scale);
    // The focused control last, so its ring isn't covered by a neighbour's hover.
    let mut order: Vec<Control> = l.controls().filter(|c| Some(*c) != v.focus).collect();
    order.extend(v.focus.filter(|f| l.rect(*f).is_some()));
    for control in order {
        let r = l.rect(control).expect("listed");
        if v.focus == Some(control) {
            ring(c, r, corner, colors, scale);
        }
        match control {
            Control::Position => slider(c, r, v.position, colors, scale),
            Control::Volume => slider(c, r, if v.muted { 0.0 } else { v.volume }, colors, scale),
            _ => {
                if v.hover == Some(control) {
                    c.rrect(r, corner, hover_fill(colors));
                }
                let icon = match control {
                    Control::Previous => Icon::Previous,
                    Control::Play => v.play_icon,
                    Control::Next => Icon::Next,
                    Control::Mute if v.muted => Icon::Muted,
                    Control::Mute => Icon::Sound,
                    _ => Icon::FullScreen,
                };
                let ipx = px(size::CONTROL_ICON as f64, scale);
                let m = icons.mask(icon, ipx);
                c.mask(m, ipx, ipx, r.x + (r.w - ipx) / 2, r.y + (r.h - ipx) / 2, colors.foreground);
            }
        }
    }
    // The time: now in foreground, the total in muted.
    let y = l.time.y + ((l.time.h as f32 + t.ascent - t.descent) / 2.0) as i32;
    let now = t.shape(v.time);
    t.draw(c, &now, l.time.x as f32, y, colors.foreground);
    let total = t.shape(v.total);
    t.draw(c, &total, l.time.x as f32 + now.width, y, colors.muted);
}

/// The fill behind a button under the pointer: `border`, unless a theme's border leaves
/// the icon below 3:1 on it; then moved toward `panel` until it passes. A theme can come
/// from anywhere, so this is held here, not only in the token check.
fn hover_fill(colors: &Colors) -> u32 {
    use crate::theme::{blend, contrast};
    let (fg, border, panel) = (colors.foreground & 0xff_ffff, colors.border & 0xff_ffff, colors.panel & 0xff_ffff);
    let alpha = colors.border & 0xff00_0000;
    (0..=20).map(|i| blend(border, panel, i as f32 / 20.0)).find(|c| contrast(fg, *c) >= 3.0).map_or(colors.panel, |c| c | alpha)
}

/// The focus ring: `focus-ring` thick, `ring-gap` outside the control, rounded like it.
fn ring(c: &mut Canvas, r: Rect, corner: i32, colors: &Colors, scale: f64) {
    let ring = px(ui::RING, scale).max(2);
    let gap = px(ui::RING_GAP, scale).max(1);
    let grow = |r: Rect, by: i32| Rect::new(r.x - by, r.y - by, r.w + by * 2, r.h + by * 2);
    c.rrect(grow(r, gap + ring), corner + gap + ring, colors.accent);
    c.rrect(grow(r, gap), corner + gap, colors.panel);
}

/// A slider: the track still to come thin in muted, the part played or set thicker in
/// accent, and a round thumb in foreground.
fn slider(c: &mut Canvas, r: Rect, value: f64, colors: &Colors, scale: f64) {
    let (x0, len) = track(r, scale);
    let cy = r.y + r.h / 2;
    let thin = px(size::SEEK_TRACK as f64, scale).max(1);
    let thick = px(size::SEEK_PLAYED as f64, scale).max(thin + 1);
    let thumb = px(size::SEEK_THUMB as f64, scale);
    let at = x0 + (value.clamp(0.0, 1.0) * len as f64).round() as i32;
    c.fill(Rect::new(x0, cy - thin / 2, len, thin), colors.muted);
    c.fill(Rect::new(x0, cy - thick / 2, at - x0, thick), colors.accent);
    c.rrect(Rect::new(at - thumb / 2, cy - thumb / 2, thumb, thumb), thumb / 2, colors.foreground);
}

/// Where the music view's cover and its two lines go, above the bar: a square of at most
/// `cover-art`, `cover-gap` above the title, all centred.
pub struct MusicLayout {
    pub cover: Rect,
    /// Baselines of the title and the "artist · album" line.
    pub title_y: i32,
    pub byline_y: i32,
}

impl MusicLayout {
    pub fn new(w: i32, h: i32, scale: f64, line_h: i32) -> MusicLayout {
        let bar_h = px(size::CONTROLS_HEIGHT as f64, scale);
        let gap = px(spacing::COVER_GAP as f64, scale);
        let margin = px(ui::MARGIN, scale);
        let area = (h - bar_h).max(1);
        let text_h = line_h * 2;
        let side = px(size::COVER_ART as f64, scale).min(w - margin * 2).min(area - text_h - gap - margin * 2).max(0);
        let top = (area - (side + gap + text_h)) / 2;
        let cover = Rect::new((w - side) / 2, top.max(0), side, side);
        let title_y = cover.bottom() + gap + line_h * 3 / 4;
        MusicLayout { cover, title_y, byline_y: title_y + line_h }
    }
}

/// Rounds the cover art's corners, which sit in a subsurface below: paints `color` (the
/// background) outside a quarter circle of `radius` in each corner of `r`, antialiased.
pub fn round_corners(c: &mut Canvas, r: Rect, radius: i32, color: u32) {
    let radius = radius.min(r.w / 2).min(r.h / 2);
    if radius <= 0 {
        return;
    }
    let rf = radius as f32;
    for i in 0..radius {
        for j in 0..radius {
            // Distance of the pixel's centre from the corner circle's centre.
            let (dx, dy) = (rf - i as f32 - 0.5, rf - j as f32 - 0.5);
            let outside = ((dx * dx + dy * dy).sqrt() - rf + 0.5).clamp(0.0, 1.0);
            if outside <= 0.0 {
                continue;
            }
            let a = (outside * 255.0).round() as u32;
            for (x, y) in [(r.x + i, r.y + j), (r.right() - 1 - i, r.y + j), (r.x + i, r.bottom() - 1 - j), (r.right() - 1 - i, r.bottom() - 1 - j)] {
                c.blend_at(x, y, color, a);
            }
        }
    }
}

/// The panel square a song with no cover art shows, with a note in muted.
pub fn paint_no_art(c: &mut Canvas, icons: &mut Icons, colors: &Colors, scale: f64, r: Rect) {
    c.rrect(r, px(radius::CORNER as f64, scale), colors.panel);
    let ipx = px(size::COVER_ICON as f64, scale).min(r.w);
    let m = icons.mask(Icon::Note, ipx);
    c.mask(m, ipx, ipx, r.x + (r.w - ipx) / 2, r.y + (r.h - ipx) / 2, colors.muted);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_matches_the_canvas_at_1296_by_864() {
        let l = Layout::new(1296, 864, 1.0, 92, true);
        assert_eq!(l.bar, Rect::new(0, 800, 1296, 64));
        assert_eq!(l.previous, Rect::new(16, 810, 44, 44));
        assert_eq!(l.play.x, 64);
        assert_eq!(l.next.x, 112);
        assert_eq!(l.time.x, 112 + 44 + 4 + 12);
        assert_eq!(l.full_screen, Some(Rect::new(1296 - 16 - 44, 810, 44, 44)));
        assert_eq!(l.volume, Rect::new(1296 - 16 - 44 - 8 - 96, 810, 96, 44));
        assert_eq!(l.mute.right() + 4, l.volume.x);
        assert_eq!(l.position.right() + 8, l.mute.x);
        assert!(l.position.w > 600);
    }

    #[test]
    fn every_target_is_at_least_44_px_and_none_overlap() {
        for (w, scale) in [(560, 1.0), (1296, 1.0), (560, 2.0), (1120, 2.0)] {
            let l = Layout::new(w * scale as i32, 420 * scale as i32, scale, (92.0 * scale) as i32, true);
            let rects: Vec<Rect> = l.controls().map(|c| l.rect(c).unwrap()).collect();
            assert_eq!(rects.len(), 7, "every control fits at {w} px, x{scale}");
            for (i, a) in rects.iter().enumerate() {
                assert!(a.h >= (44.0 * scale) as i32 && (a.w >= (44.0 * scale) as i32), "{a:?} at {w}, x{scale}");
                for b in &rects[i + 1..] {
                    assert!(!a.intersects(*b), "{a:?} and {b:?}");
                }
            }
        }
    }

    #[test]
    fn the_music_view_has_no_full_screen_and_tab_order_follows_the_bar() {
        let l = Layout::new(1296, 864, 1.0, 92, false);
        let order: Vec<Control> = l.controls().collect();
        assert_eq!(order, [Control::Previous, Control::Play, Control::Next, Control::Position, Control::Mute, Control::Volume]);
        assert_eq!(l.hit(20, 820), Some(Control::Previous));
        assert_eq!(l.hit(20, 700), None);
    }

    #[test]
    fn a_slider_reads_from_thumb_centre_to_thumb_centre() {
        let r = Rect::new(100, 0, 214, 44);
        assert_eq!(fraction_at(r, 1.0, 107), 0.0);
        assert_eq!(fraction_at(r, 1.0, 307), 1.0);
        assert_eq!(fraction_at(r, 1.0, 207), 0.5);
        assert_eq!(fraction_at(r, 1.0, 0), 0.0);
    }

    #[test]
    fn the_cover_is_at_most_320_and_shrinks_in_a_small_window() {
        let big = MusicLayout::new(1296, 864, 1.0, 25);
        assert_eq!((big.cover.w, big.cover.h), (320, 320));
        assert_eq!(big.cover.x, (1296 - 320) / 2);
        let small = MusicLayout::new(560, 420, 1.0, 25);
        assert!(small.cover.w < 320 && small.cover.w > 100, "{:?}", small.cover);
        assert!(small.byline_y < 420 - 64, "the lines stay above the bar");
    }

    #[test]
    fn cover_corners_are_rounded_and_the_middle_left_alone() {
        let mut px = vec![0u32; 40 * 40];
        let mut c = Canvas::new(&mut px, 40, 40);
        round_corners(&mut c, Rect::new(0, 0, 40, 40), 8, 0xff00_0009);
        assert_eq!(px[0], 0xff00_0009, "the very corner is background");
        assert_eq!(px[39 * 40 + 39], 0xff00_0009);
        assert_eq!(px[20 * 40 + 20], 0, "the middle is clear, so the art shows");
        assert_eq!(px[7 * 40 + 7], 0, "inside the curve is clear");
    }

    #[test]
    fn hover_keeps_the_icon_at_3_to_1_in_any_theme() {
        use crate::theme::contrast;
        let shipped = crate::theme::builtin(true).opaque();
        assert_eq!(hover_fill(&shipped), shipped.border, "a theme that passes keeps its border");
        // A theme whose border is nearly its text colour.
        let poor = Colors { dark: true, base: 0x101010, panel: 0x202020, border: 0xb8b8b8, foreground: 0xd0d0d0, muted: 0x909090, accent: 0x6080ff, danger: 0xff6060 };
        assert!(contrast(poor.foreground, poor.border) < 3.0);
        let fill = hover_fill(&poor);
        assert!(contrast(poor.foreground, fill & 0xff_ffff) >= 3.0, "{fill:06x}");
    }

    #[test]
    fn played_is_thicker_than_the_rest() {
        let colors = Colors { dark: true, base: 1, panel: 2, border: 3, foreground: 4, muted: 5, accent: 6, danger: 7 };
        let mut px = vec![0u32; 200 * 44];
        let mut c = Canvas::new(&mut px, 200, 44);
        slider(&mut c, Rect::new(0, 0, 200, 44), 0.25, &colors, 1.0);
        let column = |x: usize, colour: u32| (0..44).filter(|y| px[y * 200 + x] == colour).count();
        assert_eq!(column(30, 6), 4, "played: 4 px of accent");
        assert_eq!(column(150, 5), 2, "to come: 2 px of muted");
    }
}
