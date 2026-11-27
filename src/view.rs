//! Fit and zoom maths. Zoom is physical screen pixels per picture pixel, so 1.0 is
//! "actual size" whatever the window's scale, and the centre is in picture pixels.

/// The largest size with `w`x`h`'s shape inside `max_w`x`max_h`, never bigger than it is.
pub fn fit_size(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if w == 0 || h == 0 {
        return (0, 0);
    }
    if w <= max_w && h <= max_h {
        return (w, h);
    }
    let s = (max_w as f64 / w as f64).min(max_h as f64 / h as f64);
    (((w as f64 * s).round() as u32).clamp(1, max_w.max(1)), ((h as f64 * s).round() as u32).clamp(1, max_h.max(1)))
}

/// The zoom that fits the picture in the window, never above actual size.
pub fn fit_zoom(img: (u32, u32), win: (u32, u32)) -> f64 {
    if img.0 == 0 || img.1 == 0 {
        return 1.0;
    }
    (win.0 as f64 / img.0 as f64).min(win.1 as f64 / img.1 as f64).min(1.0)
}

pub const MAX_ZOOM: f64 = 32.0;
/// One wheel notch or one `+`.
pub const STEP: f64 = 1.25;
/// Above this the picture is drawn with hard pixel edges, so its pixels can be seen.
pub const NEAREST_ABOVE: f64 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub zoom: f64,
    /// The picture point at the window's centre.
    pub cx: f64,
    pub cy: f64,
    /// Following the window: refit when it changes size.
    pub fit: bool,
}

/// Where the picture lands on screen: its top-left corner, in whole pixels so panning
/// can move what's drawn instead of drawing it again, and its displayed size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub x: i64,
    pub y: i64,
    pub w: f64,
    pub h: f64,
}

impl View {
    pub fn fitted(img: (u32, u32), win: (u32, u32)) -> Self {
        View { zoom: fit_zoom(img, win), cx: img.0 as f64 / 2.0, cy: img.1 as f64 / 2.0, fit: true }
    }

    pub fn placement(&self, img: (u32, u32), win: (u32, u32)) -> Placement {
        let (w, h) = (img.0 as f64 * self.zoom, img.1 as f64 * self.zoom);
        let x = if w <= win.0 as f64 { (win.0 as f64 - w) / 2.0 } else { win.0 as f64 / 2.0 - self.cx * self.zoom };
        let y = if h <= win.1 as f64 { (win.1 as f64 - h) / 2.0 } else { win.1 as f64 / 2.0 - self.cy * self.zoom };
        Placement { x: x.round() as i64, y: y.round() as i64, w, h }
    }

    /// Zoomed in past fitting, so there's something to pan.
    pub fn zoomed(&self, img: (u32, u32), win: (u32, u32)) -> bool {
        self.zoom > fit_zoom(img, win) + 1e-9
    }

    /// Keeps the zoom in range and the picture on screen: no empty margin on a side it
    /// overflows.
    pub fn clamp(&mut self, img: (u32, u32), win: (u32, u32)) {
        self.zoom = self.zoom.clamp(fit_zoom(img, win), MAX_ZOOM);
        let zoom = self.zoom;
        let axis = |c: f64, len: u32, win: u32| {
            let half = win as f64 / 2.0 / zoom;
            if len as f64 * zoom <= win as f64 { len as f64 / 2.0 } else { c.clamp(half, len as f64 - half) }
        };
        self.cx = axis(self.cx, img.0, win.0);
        self.cy = axis(self.cy, img.1, win.1);
    }

    /// Zooms by `factor` keeping the picture point under (`px`, `py`) where it is.
    pub fn zoom_about(&mut self, factor: f64, px: f64, py: f64, img: (u32, u32), win: (u32, u32)) {
        let before = self.placement(img, win);
        let (ix, iy) = ((px - before.x as f64) / self.zoom, (py - before.y as f64) / self.zoom);
        let old = self.zoom;
        self.zoom = (self.zoom * factor).clamp(fit_zoom(img, win), MAX_ZOOM);
        if (self.zoom - old).abs() < 1e-12 {
            return;
        }
        // The new centre puts (ix, iy) back under the pointer.
        self.cx = ix + (win.0 as f64 / 2.0 - px) / self.zoom;
        self.cy = iy + (win.1 as f64 / 2.0 - py) / self.zoom;
        self.clamp(img, win);
        self.fit = (self.zoom - fit_zoom(img, win)).abs() < 1e-9;
    }

    /// Sets an exact zoom about the window's centre, as `0` and `1` do.
    pub fn set_zoom(&mut self, zoom: f64, img: (u32, u32), win: (u32, u32)) {
        let factor = zoom / self.zoom;
        self.zoom_about(factor, win.0 as f64 / 2.0, win.1 as f64 / 2.0, img, win);
    }

    /// Moves the picture by screen pixels, as dragging does.
    pub fn pan(&mut self, dx: f64, dy: f64, img: (u32, u32), win: (u32, u32)) {
        self.cx -= dx / self.zoom;
        self.cy -= dy / self.zoom;
        self.clamp(img, win);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMG: (u32, u32) = (6000, 4000);
    const WIN: (u32, u32) = (1296, 864);

    #[test]
    fn fitting_keeps_the_shape_and_never_enlarges() {
        assert_eq!(fit_size(6000, 4000, 1536, 864), (1296, 864));
        assert_eq!(fit_size(4000, 6000, 1536, 864), (576, 864));
        assert_eq!(fit_size(300, 200, 1536, 864), (300, 200));
        assert_eq!(fit_size(10000, 1, 100, 100), (100, 1));
        assert_eq!(fit_size(0, 5, 100, 100), (0, 0));
        assert!((fit_zoom(IMG, WIN) - 0.216).abs() < 1e-9);
        assert_eq!(fit_zoom((300, 200), WIN), 1.0);
    }

    #[test]
    fn a_fitted_picture_is_centred() {
        let v = View::fitted((300, 200), WIN);
        assert_eq!(v.placement((300, 200), WIN), Placement { x: 498, y: 332, w: 300.0, h: 200.0 });
        assert!(!v.zoomed((300, 200), WIN));
    }

    #[test]
    fn zooming_about_the_pointer_keeps_that_point_still() {
        let mut v = View::fitted(IMG, WIN);
        let (px, py) = (900.0, 300.0);
        let before = v.placement(IMG, WIN);
        let under = ((px - before.x as f64) / v.zoom, (py - before.y as f64) / v.zoom);
        v.zoom_about(STEP * STEP * STEP, px, py, IMG, WIN);
        let after = v.placement(IMG, WIN);
        let now = ((px - after.x as f64) / v.zoom, (py - after.y as f64) / v.zoom);
        assert!((under.0 - now.0).abs() < 1.0 / v.zoom + 1e-6 && (under.1 - now.1).abs() < 1.0 / v.zoom + 1e-6, "{under:?} vs {now:?}");
        assert!(v.zoomed(IMG, WIN) && !v.fit);
    }

    #[test]
    fn zoom_stays_between_fit_and_the_maximum() {
        let mut v = View::fitted(IMG, WIN);
        v.zoom_about(0.01, 10.0, 10.0, IMG, WIN);
        assert!((v.zoom - fit_zoom(IMG, WIN)).abs() < 1e-12 && v.fit);
        for _ in 0..100 {
            v.zoom_about(STEP, 10.0, 10.0, IMG, WIN);
        }
        assert_eq!(v.zoom, MAX_ZOOM);
    }

    #[test]
    fn actual_size_then_fit() {
        let mut v = View::fitted(IMG, WIN);
        v.set_zoom(1.0, IMG, WIN);
        assert!((v.zoom - 1.0).abs() < 1e-12);
        assert!(!v.fit);
        assert_eq!(v.placement(IMG, WIN), Placement { x: 648 - 3000, y: 432 - 2000, w: 6000.0, h: 4000.0 });
        v.set_zoom(fit_zoom(IMG, WIN), IMG, WIN);
        assert!(v.fit);
    }

    #[test]
    fn panning_stops_at_the_edges() {
        let mut v = View::fitted(IMG, WIN);
        v.set_zoom(1.0, IMG, WIN);
        v.pan(1e6, 1e6, IMG, WIN);
        let p = v.placement(IMG, WIN);
        assert_eq!((p.x, p.y), (0, 0), "dragged right and down as far as it goes, the top-left corner shows");
        v.pan(-1e6, -1e6, IMG, WIN);
        let p = v.placement(IMG, WIN);
        assert_eq!((p.x + 6000, p.y + 4000), (1296, 864));
    }

    #[test]
    fn a_small_picture_can_still_be_zoomed_past_actual_size() {
        let mut v = View::fitted((300, 200), WIN);
        v.zoom_about(2.0, 648.0, 432.0, (300, 200), WIN);
        assert_eq!(v.zoom, 2.0);
        // 600x400 still fits, so it stays centred and there's nothing to pan.
        assert_eq!(v.placement((300, 200), WIN).x, 348);
        assert!(v.zoomed((300, 200), WIN), "but it is zoomed: Escape goes back to fit");
    }
}
