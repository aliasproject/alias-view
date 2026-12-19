//! The player's controls in the viewer: keys, the pointer, the control bar's showing and
//! hiding, what the screen reader is told, and the overlay the bar is drawn on. The design
//! is the canvas's Player rows and its "Player · Keys, screen reader, questions" board, with
//! Mike's decisions of 2026-12-02.

use std::time::Instant;

use xkbcommon::xkb::keysyms as k;

use super::App;
use crate::a11y::{ControlKind, ControlSnap, PlayerSnap};
use crate::canvas::{Canvas, Rect};
use crate::player::bar::{self, Control, Layout, MusicLayout};
use crate::player::icons::Icon;
use crate::player::{Kind, Phase, clock};
use crate::tokens::{motion, scale};
use crate::ui;
use crate::wl::{Input, Wl};

const BTN_LEFT: u32 = 0x110;

/// The control bar's state.
#[derive(Default)]
pub struct Controls {
    /// Keyboard focus, in the bar. While it's there the bar stays.
    pub focus: Option<Control>,
    pub hover: Option<Control>,
    /// A slider held down with the pointer.
    pub drag: Option<Control>,
    /// The pointer rests over the bar. While it's there the bar stays.
    pub on_bar: bool,
    pub shown: bool,
    pub hide_at: Option<Instant>,
}

/// Whether the bar may hide by itself: only while a video plays, with no keyboard focus or
/// drag in it (Mike, 2026-12-02: paused, ended, music and a focus in the bar keep it) and the
/// pointer not resting on it (Mike, 2026-12-04, ALI-2664).
pub fn may_hide(kind: Kind, phase: &Phase, c: &Controls) -> bool {
    kind == Kind::Video && *phase == Phase::Playing && c.focus.is_none() && c.drag.is_none() && !c.on_bar
}

/// Whether the pointer is hidden: with the bar, once the bar hid by itself over a playing
/// video (Mike, 2026-12-02). What brings the bar back, as any pointer motion, brings it back.
pub fn hides_pointer(kind: Kind, phase: &Phase, shown: bool) -> bool {
    kind == Kind::Video && *phase == Phase::Playing && !shown
}

impl App {
    /// Whether the pointer is hidden over the window now.
    pub fn pointer_hidden(&self) -> bool {
        self.grid.is_none() && self.media.as_ref().is_some_and(|m| hides_pointer(m.kind, &m.phase(), self.controls.shown))
    }

    /// Something happened: show the bar, and hide it `controls-hide` later if it may.
    pub(super) fn poke_controls(&mut self, now: Instant) {
        if self.media.is_none() {
            return;
        }
        if !self.controls.shown {
            self.controls.shown = true;
            // A key can show it under a pointer that hasn't moved since the bar hid.
            self.controls.on_bar = self.bar_under_pointer();
            self.overlay_all();
        }
        let may = self.media.as_ref().is_some_and(|m| may_hide(m.kind, &m.phase(), &self.controls));
        self.controls.hide_at = may.then(|| now + motion::CONTROLS_HIDE);
    }

    /// Whether the pointer is in the window and over the bar's place, shown or not.
    fn bar_under_pointer(&mut self) -> bool {
        let (x, y) = (self.pointer.0 as i32, self.pointer.1 as i32);
        self.pointer_in && self.bar_layout().is_some_and(|l| l.bar.contains(x, y))
    }

    /// The bar's time to hide came: hides it if it still may.
    pub(super) fn expire_controls(&mut self, now: Instant) {
        if self.controls.hide_at.is_some_and(|t| now >= t) {
            self.controls.hide_at = None;
            let may = self.media.as_ref().is_some_and(|m| may_hide(m.kind, &m.phase(), &self.controls));
            if may && self.controls.shown {
                self.controls.shown = false;
                self.controls.hover = None;
                self.overlay_all();
            }
        }
        if self.seek_said_at.is_some_and(|t| now >= t) {
            self.seek_said_at = None;
            if let Some(text) = self.media.as_ref().map(|m| m.position_text()) {
                self.say(text);
            }
        }
    }

    /// The next time the player needs the loop to wake.
    pub(super) fn controls_deadline(&self) -> Option<Instant> {
        [self.controls.hide_at, self.seek_said_at].into_iter().flatten().min()
    }

    /// Tells the screen reader, politely.
    pub(super) fn say(&mut self, text: String) {
        self.announcement = Some(text);
        self.announce_flip = !self.announce_flip;
        self.a11y_dirty = true;
    }

    /// The whole overlay needs drawing again.
    pub(super) fn overlay_all(&mut self) {
        self.overlay_damage = Rect::new(0, 0, self.win.0 as i32, self.win.1 as i32);
    }

    /// Only the bar changed.
    pub(super) fn overlay_bar(&mut self) {
        if let Some(l) = self.bar_layout() {
            self.overlay_damage = self.overlay_damage.union(l.bar);
        }
    }

    /// The bar's layout for this window, for the media open now.
    pub(super) fn bar_layout(&mut self) -> Option<Layout> {
        let m = self.media.as_ref()?;
        let full = m.kind == Kind::Video;
        let template: String = format!("{} / {}", clock(m.state.duration), clock(m.state.duration)).chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
        let (w, h, scale) = (self.win.0 as i32, self.win.1 as i32, self.scale);
        let tw = self.ensure_text().map_or(0, |t| t.measure(&template).ceil() as i32);
        Some(Layout::new(w, h, scale, tw, full))
    }

    /// The music view's layout.
    pub(super) fn music_layout(&mut self) -> MusicLayout {
        let (w, h, scale) = (self.win.0 as i32, self.win.1 as i32, self.scale);
        // Without a font, the line the type tokens give.
        let line = self.ensure_text().map_or(ui::px(crate::text::UI_PX as f64 * scale::LINE_HEIGHT as f64, scale), |t| ui::line_height(t));
        MusicLayout::new(w, h, scale, line)
    }

    /// After the player said something: what changed is announced, the bar redrawn, a song
    /// that ended goes on to the next song in the folder, and the bar's hiding follows the
    /// new state.
    pub(super) fn after_media_news(&mut self, before: Option<Phase>) {
        // Back from the grid: once loaded, the file picks up where it was.
        if let Some(m) = &mut self.media
            && m.heard
            && let Some((at, play)) = m.resume.take()
        {
            m.seek_to(at);
            if !play {
                // Already asked at open; this covers a helper that took the play first.
                m.send(crate::player::gpu::Command::Pause);
            }
        }
        let Some(m) = &self.media else { return };
        let now = m.phase();
        let (kind, duration, position) = (m.kind, m.state.duration, m.state.position);
        if before.as_ref() != Some(&now) {
            let name = self.name();
            let said = match (&before, &now) {
                (_, Phase::Failed(why)) => Some(format!("Can't play {name}: {why}")),
                (Some(Phase::Opening) | None, Phase::Playing) => Some(format!("Playing {name}, {}", clock(duration))),
                (Some(Phase::Opening) | None, Phase::Paused) => Some(format!("{name}, {}, paused", clock(duration))),
                (_, Phase::Paused) => Some(format!("Paused at {}", clock(position))),
                (_, Phase::Playing) => Some("Playing".to_string()),
                (_, Phase::Ended) if kind == Kind::Video => Some(format!("Ended at {}, on the last frame. Space plays it again.", clock(duration))),
                (_, Phase::Ended) => Some(format!("Ended at {}", clock(duration))),
                (_, Phase::Opening) => None,
            };
            if let Some(s) = said {
                self.say(s);
            }
            self.poke_controls(crate::clock::now());
            self.overlay_bar();
        }
        if now == Phase::Ended && kind == Kind::Music {
            self.next_song();
        }
    }

    /// A song ended: the next song in the folder plays, once; after the last, it stops.
    fn next_song(&mut self) {
        let Some(m) = &mut self.media else { return };
        if m.advanced {
            return;
        }
        m.advanced = true;
        let next = (self.cur + 1..self.files.len()).find(|i| crate::player::kind_of(&self.files[*i]) == Some(Kind::Music));
        if let Some(i) = next {
            self.go(i);
        }
    }

    /// Keys for a video or song. True if the key was the player's.
    pub(super) fn media_key(&mut self, wl: &mut Wl, sym: u32, shift: bool) -> bool {
        if self.media.is_none() || self.grid.is_some() {
            return false;
        }
        self.poke_controls(crate::clock::now());
        let focus = self.controls.focus;
        let step = motion::SEEK_STEP.as_secs_f64();
        let vol = scale::VOLUME_STEP as f64;
        match sym {
            k::KEY_Tab | k::KEY_ISO_Left_Tab => {
                self.move_focus(if shift || sym == k::KEY_ISO_Left_Tab { -1 } else { 1 });
                true
            }
            k::KEY_Return | k::KEY_KP_Enter if focus.is_some_and(|f| !f.is_slider()) => {
                self.activate(focus.expect("checked"));
                true
            }
            k::KEY_space if focus.is_some_and(|f| !f.is_slider()) => {
                self.activate(focus.expect("checked"));
                true
            }
            k::KEY_space | k::KEY_k | k::KEY_XF86AudioPlay => {
                self.toggle_media();
                true
            }
            k::KEY_XF86AudioPause | k::KEY_XF86AudioStop => {
                if self.media.as_ref().is_some_and(|m| m.phase() == Phase::Playing) {
                    self.toggle_media();
                }
                true
            }
            // A file that can't play has nothing to seek: Left and Right change file, as for
            // pictures.
            k::KEY_Left | k::KEY_KP_Left | k::KEY_Right | k::KEY_KP_Right if focus.is_none() && self.media.as_ref().is_some_and(|m| !m.heard || m.error.is_some()) => false,
            k::KEY_Left | k::KEY_KP_Left | k::KEY_Right | k::KEY_KP_Right | k::KEY_Up | k::KEY_KP_Up | k::KEY_Down | k::KEY_KP_Down => {
                let up = matches!(sym, k::KEY_Right | k::KEY_KP_Right | k::KEY_Up | k::KEY_KP_Up);
                let sideways = matches!(sym, k::KEY_Left | k::KEY_KP_Left | k::KEY_Right | k::KEY_KP_Right);
                // Arrows move a focused slider; otherwise Left and Right seek and Up and
                // Down set the volume.
                let volume = match focus {
                    Some(Control::Volume) => true,
                    Some(Control::Position) => false,
                    _ => !sideways,
                };
                if volume {
                    self.nudge_volume(if up { vol } else { -vol });
                } else {
                    self.seek_by_key(if up { step } else { -step });
                }
                true
            }
            k::KEY_XF86AudioRaiseVolume => {
                self.nudge_volume(vol);
                true
            }
            k::KEY_XF86AudioLowerVolume => {
                self.nudge_volume(-vol);
                true
            }
            k::KEY_Home | k::KEY_KP_Home => {
                self.seek_by_key(f64::NEG_INFINITY);
                true
            }
            k::KEY_m | k::KEY_XF86AudioMute => {
                self.toggle_mute();
                true
            }
            k::KEY_f if self.media.as_ref().is_some_and(|m| m.kind == Kind::Video) => {
                wl.set_fullscreen(!wl.state.fullscreen);
                true
            }
            k::KEY_Escape if wl.state.fullscreen && !(self.show_help || self.show_info) => {
                wl.set_fullscreen(false);
                true
            }
            k::KEY_XF86AudioNext => {
                self.step(1, false);
                true
            }
            k::KEY_XF86AudioPrev => {
                self.step(-1, false);
                true
            }
            k::KEY_t => {
                self.say_position();
                true
            }
            // Picture info and zoom don't apply to a video or song.
            k::KEY_i | k::KEY_plus | k::KEY_equal | k::KEY_KP_Add | k::KEY_minus | k::KEY_KP_Subtract | k::KEY_0 | k::KEY_1 => true,
            _ => false,
        }
    }

    /// Said each time, even unchanged: each announcement goes in the other node.
    pub(super) fn say_position(&mut self) {
        if let Some(text) = self.media.as_ref().map(|m| m.position_text()) {
            self.say(text);
        }
    }

    fn move_focus(&mut self, by: i32) {
        let Some(l) = self.bar_layout() else { return };
        let order: Vec<Control> = l.controls().collect();
        if order.is_empty() {
            return;
        }
        // Past either end, focus leaves the bar, so it can hide again.
        let next = match self.controls.focus.and_then(|f| order.iter().position(|c| *c == f)) {
            None if by > 0 => Some(order[0]),
            None => order.last().copied(),
            Some(i) => {
                let j = i as i32 + by;
                (0..order.len() as i32).contains(&j).then(|| order[j as usize])
            }
        };
        self.controls.focus = next;
        self.poke_controls(crate::clock::now());
        self.overlay_bar();
        self.a11y_dirty = true;
    }

    /// Presses a button.
    pub(super) fn activate(&mut self, c: Control) {
        match c {
            Control::Previous => self.step(-1, false),
            Control::Play => self.toggle_media(),
            Control::Next => self.step(1, false),
            Control::Mute => self.toggle_mute(),
            // Done in sync_media, which has the Wayland connection.
            Control::FullScreen => self.toggle_fullscreen = true,
            Control::Position | Control::Volume => {}
        }
    }

    fn toggle_media(&mut self) {
        if let Some(m) = &mut self.media {
            m.toggle();
        }
    }

    fn toggle_mute(&mut self) {
        let Some(m) = &mut self.media else { return };
        let on = !m.state.muted;
        m.set_muted(on);
        let text = if on { "Muted".to_string() } else { format!("Volume {:.0}%", m.state.volume) };
        self.say(text);
        self.overlay_bar();
        self.a11y_dirty = true;
    }

    fn nudge_volume(&mut self, by: f64) {
        let Some(m) = &mut self.media else { return };
        let v = (m.state.volume + by).clamp(0.0, 100.0);
        m.set_volume(v);
        self.say(format!("Volume {v:.0}%"));
        self.overlay_bar();
    }

    /// Seeks by a key: the position is said once the keys stop (`seek-announce`).
    fn seek_by_key(&mut self, by: f64) {
        let Some(m) = &mut self.media else { return };
        if by == f64::NEG_INFINITY {
            m.seek_to(0.0);
        } else {
            m.seek_by(by);
        }
        self.seek_said_at = Some(crate::clock::now() + motion::SEEK_ANNOUNCE);
        self.overlay_bar();
        self.a11y_dirty = true;
    }

    /// Highlights the control under the pointer and notes whether it rests on the bar, if the
    /// bar is shown, without counting as motion: for when the bar came, went or moved while the
    /// pointer stayed put. Coming onto or off the bar stops or restarts the time to hide.
    pub(super) fn refresh_hover(&mut self) {
        let (x, y) = (self.pointer.0 as i32, self.pointer.1 as i32);
        // Outside the window, the last place it was isn't where it is.
        let l = self.bar_layout().filter(|_| self.pointer_in);
        let hover = if self.controls.shown { l.and_then(|l| l.hit(x, y)) } else { None };
        if hover != self.controls.hover {
            self.controls.hover = hover;
            self.overlay_bar();
        }
        // The bar can move from under a still pointer, or come under it: a resize, new media.
        let on_bar = self.controls.shown && self.bar_under_pointer();
        self.set_on_bar(on_bar, crate::clock::now());
    }

    /// Whether the pointer rests on the bar. Coming onto it stops the time to hide; coming off
    /// it starts it again.
    pub(super) fn set_on_bar(&mut self, on_bar: bool, now: Instant) {
        if std::mem::replace(&mut self.controls.on_bar, on_bar) != on_bar && self.controls.shown {
            self.poke_controls(now);
        }
    }

    /// New media opened: a fresh bar, keeping the keyboard focus, and the pointer's place on it.
    pub(super) fn reset_controls(&mut self, focus: Option<Control>, now: Instant) {
        self.controls = Controls { focus, ..Controls::default() };
        self.poke_controls(now);
        self.refresh_hover();
    }

    /// The pointer, over a video or song. True if it was the player's.
    pub(super) fn media_pointer(&mut self, wl: &mut Wl, ev: &Input) -> bool {
        if self.media.is_none() || self.grid.is_some() {
            return false;
        }
        let now = crate::clock::now();
        let (x, y) = (self.pointer.0 as i32, self.pointer.1 as i32);
        match *ev {
            Input::Move { .. } => {
                self.pointer_motion(now);
                true
            }
            Input::Leave => {
                self.pointer_left(now);
                false
            }
            Input::Button { button: BTN_LEFT, pressed } => {
                if !pressed {
                    if self.controls.drag.take().is_some() {
                        self.poke_controls(now);
                    }
                    return true;
                }
                // A click on a hidden bar only shows it.
                let hit = if self.controls.shown { self.bar_layout().and_then(|l| l.hit(x, y)) } else { None };
                self.poke_controls(now);
                match hit {
                    Some(c) if c.is_slider() => {
                        self.controls.drag = Some(c);
                        if let Some(l) = self.bar_layout() {
                            self.slide(c, l, x);
                        }
                    }
                    Some(c) => self.activate(c),
                    None => {
                        let inside_bar = self.bar_layout().is_some_and(|l| l.bar.contains(x, y));
                        let double = self.last_click.is_some_and(|t| now.duration_since(t) <= motion::DOUBLE_CLICK);
                        if double && !inside_bar && self.media.as_ref().is_some_and(|m| m.kind == Kind::Video) {
                            wl.set_fullscreen(!wl.state.fullscreen);
                            self.last_click = None;
                        } else {
                            self.last_click = Some(now);
                        }
                    }
                }
                true
            }
            _ => false,
        }
    }

    /// The pointer moved to `self.pointer`, over a video or song.
    fn pointer_motion(&mut self, now: Instant) {
        let (x, y) = (self.pointer.0 as i32, self.pointer.1 as i32);
        let was_shown = self.controls.shown;
        // Before the poke, so a pointer on the bar keeps it from timing out.
        self.controls.on_bar = self.bar_under_pointer();
        self.poke_controls(now);
        let l = self.bar_layout();
        if let (Some(c), Some(l)) = (self.controls.drag, l) {
            self.slide(c, l, x);
        }
        let hover = if was_shown { l.and_then(|l| l.hit(x, y)) } else { None };
        if hover != self.controls.hover {
            self.controls.hover = hover;
            self.overlay_bar();
        }
    }

    /// The pointer left the window.
    fn pointer_left(&mut self, now: Instant) {
        if self.controls.hover.take().is_some() {
            self.overlay_bar();
        }
        self.set_on_bar(false, now);
    }

    /// The pointer at `x` on a slider sets its value.
    fn slide(&mut self, c: Control, l: Layout, x: i32) {
        let Some(r) = l.rect(c) else { return };
        let f = bar::fraction_at(r, self.scale, x);
        let Some(m) = &mut self.media else { return };
        match c {
            Control::Position => m.seek_to(f * m.state.duration),
            Control::Volume => m.set_volume(f * 100.0),
            _ => {}
        }
        self.overlay_bar();
        self.a11y_dirty = true;
    }

    /// Draws the overlay where it changed: the bar if it's shown, a toast, the key list.
    /// Returns what changed, or `None` if nothing is to be shown at all.
    pub fn paint_overlay(&mut self) -> Option<Rect> {
        let (w, h) = (self.win.0 as i32, self.win.1 as i32);
        let damage = std::mem::take(&mut self.overlay_damage).intersect(Rect::new(0, 0, w, h));
        let failed = self.media.as_ref().is_some_and(|m| matches!(m.phase(), Phase::Failed(_)));
        let anything = (self.controls.shown && !failed) || self.toast.is_some() || self.show_help;
        if !anything {
            return None;
        }
        if damage.is_empty() {
            return Some(damage);
        }
        self.overlay.resize((w * h) as usize, 0);
        let layout = self.bar_layout();
        let colors = self.colors.opaque();
        let scale = self.scale;
        let toast = self.toast.as_ref().map(|(m, _)| m.clone());
        let help = self.show_help;
        let m = self.media.as_ref()?;
        // Different shapes for each state, not colour: replay at the end, pause while playing.
        let play_icon = match m.phase() {
            Phase::Ended => Icon::Replay,
            Phase::Playing => Icon::Pause,
            _ => Icon::Play,
        };
        let d = m.state.duration.max(0.0);
        let position = if m.state.ended {
            1.0
        } else if d > 0.0 {
            m.state.position / d
        } else {
            0.0
        };
        let (time, total) = (clock(if m.state.ended { d } else { m.state.position }), if m.heard { format!(" / {}", clock(d)) } else { " / -:--".to_string() });
        let (muted, volume) = (m.state.muted, m.state.volume / 100.0);
        // A file that can't play shows its reason alone, as the canvas has it.
        let failed = matches!(m.phase(), Phase::Failed(_));
        let cover = (m.kind == Kind::Music && m.has_picture == Some(true)).then_some(());
        let (focus, hover, shown) = (self.controls.focus, self.controls.hover, self.controls.shown && !failed);
        let cover = cover.map(|()| self.music_layout().cover);
        let t = self.text.as_mut()?;
        let mut c = Canvas::new(&mut self.overlay, w, h);
        c.set_clip(damage);
        c.fill(damage, 0);
        if let Some(r) = cover {
            bar::round_corners(&mut c, r, ui::px(ui::RADIUS, scale), colors.base);
        }
        if shown && let Some(l) = layout {
            let v = bar::View { play_icon, muted, position, volume, time: &time, total: &total, focus, hover };
            bar::paint(&mut c, t, &mut self.icons, &colors, scale, &l, &v);
        }
        if help {
            let rows: Vec<(String, String)> = ui::PLAYER_KEYS.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            ui::draw_rows(&mut c, t, &colors, scale, "Keys", &rows, ui::Anchor::Centre);
        }
        if let Some(msg) = toast {
            let above = if shown { layout.map_or(h, |l| l.bar.y) } else { h };
            ui::draw_toast(&mut c, t, &colors, scale, &msg, above);
        }
        Some(damage)
    }

    /// The window under a song: the panel for no cover art, the title and the byline.
    pub(super) fn paint_music(&mut self, c_damage: Rect) {
        let Some(m) = &self.media else { return };
        if m.kind != Kind::Music || m.has_picture.is_none() && m.error.is_none() && !m.heard {
            return;
        }
        let (title, byline, no_art) = (m.title(), m.byline(" · "), m.has_picture == Some(false));
        let l = self.music_layout();
        let (w, h) = (self.win.0 as i32, self.win.1 as i32);
        let colors = self.colors;
        let scale = self.scale;
        let Some(t) = self.text.as_mut() else { return };
        let mut c = Canvas::new(&mut self.frame, w, h);
        c.set_clip(c_damage);
        if no_art {
            bar::paint_no_art(&mut c, &mut self.icons, &colors, scale, l.cover);
        }
        let margin = ui::px(ui::MARGIN, scale);
        let max = (w - margin * 2) as f32;
        let tw = t.measure(&title).min(max);
        t.draw_fitted(&mut c, &title, (w as f32 - tw) / 2.0, l.title_y, max, colors.foreground);
        if let Some(b) = byline {
            let bw = t.measure(&b).min(max);
            t.draw_fitted(&mut c, &b, (w as f32 - bw) / 2.0, l.byline_y, max, colors.muted);
        }
    }
}

impl App {
    /// The player as the screen reader finds it, with the controls in Tab order.
    pub(super) fn player_snap(&mut self) -> Option<PlayerSnap> {
        let l = self.bar_layout()?;
        let fullscreen = self.fullscreen;
        let s = self.scale.max(1e-6);
        let n = self.files.len().max(1);
        let name_at = |i: usize| self.files.get(i % n).and_then(|p| p.file_name()).map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        let (prev, next) = (name_at(self.cur + n - 1), name_at(self.cur + 1));
        let m = self.media.as_ref()?;
        let phase = m.phase();
        let step = motion::SEEK_STEP.as_secs_f64();
        let mut controls = Vec::new();
        for c in l.controls() {
            let r = l.rect(c).expect("listed");
            let bounds = accesskit::Rect::new(r.x as f64 / s, r.y as f64 / s, r.right() as f64 / s, r.bottom() as f64 / s);
            let (name, kind) = match c {
                Control::Previous => (format!("Previous: {prev}"), ControlKind::Button),
                Control::Next => (format!("Next: {next}"), ControlKind::Button),
                Control::Play if phase == Phase::Ended => ("Play again from the start".into(), ControlKind::Button),
                Control::Play => ("Play".into(), ControlKind::Toggle(phase == Phase::Playing)),
                Control::Position => {
                    let d = m.state.duration.max(0.0);
                    let value = if m.state.ended { d } else { m.state.position.clamp(0.0, d) };
                    ("Position".into(), ControlKind::Slider { min: 0.0, max: d, value, step, text: m.position_text() })
                }
                Control::Mute => ("Mute".into(), ControlKind::Toggle(m.state.muted)),
                Control::Volume => {
                    let value = if m.state.muted { 0.0 } else { m.state.volume };
                    ("Volume".into(), ControlKind::Slider { min: 0.0, max: 100.0, value, step: scale::VOLUME_STEP as f64, text: m.volume_text() })
                }
                Control::FullScreen => ("Full screen".into(), ControlKind::Toggle(fullscreen)),
            };
            controls.push(ControlSnap { name, kind, bounds });
        }
        let focus = self.controls.focus.and_then(|f| l.controls().position(|c| c == f));
        let song = (m.kind == Kind::Music).then(|| (m.title(), m.byline(", ")));
        Some(PlayerSnap { controls, focus, song })
    }

    /// What the picture node says for a video or song.
    pub(super) fn media_label(&self) -> Option<String> {
        let m = self.media.as_ref()?;
        let place = format!("{}, {} of {}", self.name(), self.cur + 1, self.files.len());
        Some(match (m.kind, m.phase(), m.has_picture) {
            (_, Phase::Failed(why), _) => format!("{place}, can't be played: {why}"),
            (_, Phase::Opening, _) => format!("{place}, opening"),
            (Kind::Music, _, Some(true)) => format!("Cover art of {}", m.title()),
            (Kind::Music, _, _) => "No cover art".into(),
            (Kind::Video, Phase::Playing, _) => format!("{place}, playing"),
            (Kind::Video, Phase::Paused, _) => format!("{place}, paused"),
            (Kind::Video, Phase::Ended, _) => format!("{place}, ended"),
        })
    }

    /// A screen reader acted on a player control. True if it was one.
    pub(super) fn player_action(&mut self, req: &accesskit::ActionRequest) -> bool {
        let Some(i) = crate::a11y::control_index(req.target_node) else { return false };
        let Some(l) = self.bar_layout() else { return false };
        let Some(c) = l.controls().nth(i) else { return true };
        self.poke_controls(crate::clock::now());
        match req.action {
            accesskit::Action::Click => self.activate(c),
            accesskit::Action::Focus => {
                self.controls.focus = Some(c);
                self.overlay_bar();
            }
            accesskit::Action::Increment | accesskit::Action::Decrement => {
                let up = req.action == accesskit::Action::Increment;
                match c {
                    Control::Position => self.seek_by_key(if up { motion::SEEK_STEP.as_secs_f64() } else { -motion::SEEK_STEP.as_secs_f64() }),
                    Control::Volume => self.nudge_volume(if up { scale::VOLUME_STEP as f64 } else { -(scale::VOLUME_STEP as f64) }),
                    _ => {}
                }
            }
            accesskit::Action::SetValue => {
                if let Some(accesskit::ActionData::NumericValue(v)) = req.data
                    && v.is_finite()
                    && let Some(m) = &mut self.media
                {
                    match c {
                        Control::Position => m.seek_to(v),
                        Control::Volume => m.set_volume(v),
                        _ => {}
                    }
                    self.overlay_bar();
                }
            }
            _ => {}
        }
        self.a11y_dirty = true;
        true
    }
}

impl App {
    /// What MPRIS would be told, cheaply: when this is unchanged, so is what it says.
    pub fn mpris_key(&self) -> Option<(u64, u8, i64, i64, bool, bool, u64)> {
        let m = self.media.as_ref()?;
        let phase = match m.phase() {
            Phase::Opening if m.opening_paused() => 5,
            Phase::Opening => 0,
            Phase::Playing => 1,
            Phase::Paused => 2,
            Phase::Ended => 3,
            Phase::Failed(_) => 4,
        };
        let (next, previous) = self.media_neighbours();
        // The tags themselves, as they arrive one by one: each one is news.
        let tags = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            m.meta.hash(&mut h);
            h.finish()
        };
        Some((self.track, phase, (m.state.duration * 10.0) as i64, if m.state.muted { -1 } else { m.state.volume as i64 }, next.is_some(), previous.is_some(), tags))
    }

    /// The next and previous video or song in the list, going round, if any other. Kept
    /// while the list and the place in it are the same, so a long folder isn't walked on
    /// every wake.
    fn media_neighbours(&self) -> (Option<usize>, Option<usize>) {
        let key = (self.cur, self.files.len(), self.files.as_ptr() as usize);
        if let Some((k, v)) = self.neighbours_cache.get()
            && k == key
        {
            return v;
        }
        let v = self.find_media_neighbours();
        self.neighbours_cache.set(Some((key, v)));
        v
    }

    fn find_media_neighbours(&self) -> (Option<usize>, Option<usize>) {
        let n = self.files.len();
        let is_media = |i: usize| crate::player::kind_of(&self.files[i]).is_some();
        let next = (1..n).map(|d| (self.cur + d) % n).find(|i| is_media(*i));
        let previous = (1..n).map(|d| (self.cur + n - d) % n).find(|i| is_media(*i));
        (next, previous)
    }

    /// Where playback is, for MPRIS's Position.
    pub fn mpris_position(&self) -> Option<f64> {
        let m = self.media.as_ref()?;
        Some(if m.state.ended { m.state.duration } else { m.state.position })
    }

    /// Where the last seek went, for MPRIS's Seeked signal.
    pub fn take_seeked(&mut self) -> Option<f64> {
        self.media.as_mut()?.take_seeked()
    }

    /// What's playing, for MPRIS.
    pub fn mpris_now(&self) -> crate::mpris::Now {
        let Some(m) = &self.media else { return crate::mpris::Now { status: "Stopped", ..Default::default() } };
        let (next, previous) = self.media_neighbours();
        let status = match m.phase() {
            // Opening plays once loaded, unless paused meanwhile.
            Phase::Opening if m.opening_paused() => "Paused",
            Phase::Playing | Phase::Opening => "Playing",
            Phase::Failed(_) => "Stopped",
            Phase::Paused | Phase::Ended => "Paused",
        };
        crate::mpris::Now {
            status,
            track: self.track,
            path: Some(m.path.clone()),
            title: Some(m.title()),
            artist: m.meta.artist.clone(),
            album: m.meta.album.clone(),
            length: m.state.duration.max(0.0),
            position: if m.state.ended { m.state.duration } else { m.state.position },
            volume: if m.state.muted { 0.0 } else { m.state.volume },
            can_go_next: next.is_some(),
            can_go_previous: previous.is_some(),
        }
    }

    /// UPower said whether the machine runs on battery: the open video's helper hears of a
    /// change, and the next one starts knowing it.
    pub fn set_on_battery(&mut self, on_battery: bool) {
        if self.on_battery == Some(on_battery) {
            return;
        }
        // Not told before: each helper starts as on mains.
        let told = self.on_battery.is_some() || on_battery;
        self.on_battery = Some(on_battery);
        if let Some(m) = self.media.as_ref().filter(|_| told) {
            m.set_on_battery(on_battery);
        }
    }

    /// A media controller (the bar, playerctl, the screensaver) asked for something. Next
    /// and Previous go to the next video or song, past any pictures between.
    pub fn mpris_request(&mut self, r: crate::mpris::Request) {
        use crate::mpris::Request;
        if r == Request::Quit {
            self.quit = true;
            return;
        }
        if self.media.is_none() {
            return;
        }
        match r {
            Request::PlayPause => self.toggle_media(),
            Request::Play => {
                if let Some(m) = &mut self.media {
                    m.play();
                }
            }
            Request::Pause => {
                if let Some(m) = &mut self.media {
                    m.pause();
                }
            }
            Request::Next | Request::Previous => {
                let (next, previous) = self.media_neighbours();
                if let Some(i) = if r == Request::Next { next } else { previous } {
                    self.go(i);
                }
            }
            Request::SeekTo(s) => {
                // Nothing to seek while it opens, so nothing to say either.
                if let Some(m) = self.media.as_mut().filter(|m| m.heard) {
                    m.seek_to(s);
                    self.seek_said_at = Some(crate::clock::now() + motion::SEEK_ANNOUNCE);
                }
            }
            Request::Volume(v) => {
                let Some(m) = &mut self.media else { return };
                m.set_volume(v);
                let said = format!("Volume {:.0}%", m.state.volume);
                self.say(said);
            }
            Request::Quit => {}
        }
        self.overlay_bar();
        self.a11y_dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_hides_only_while_a_video_plays_with_no_focus_or_pointer_in_it() {
        let free = Controls::default();
        assert!(may_hide(Kind::Video, &Phase::Playing, &free));
        assert!(!may_hide(Kind::Video, &Phase::Paused, &free));
        assert!(!may_hide(Kind::Video, &Phase::Ended, &free));
        assert!(!may_hide(Kind::Video, &Phase::Opening, &free));
        assert!(!may_hide(Kind::Video, &Phase::Failed("x".into()), &free));
        assert!(!may_hide(Kind::Music, &Phase::Playing, &free));
        assert!(!may_hide(Kind::Video, &Phase::Playing, &Controls { focus: Some(Control::Play), ..Controls::default() }));
        assert!(!may_hide(Kind::Video, &Phase::Playing, &Controls { drag: Some(Control::Position), ..Controls::default() }));
        assert!(!may_hide(Kind::Video, &Phase::Playing, &Controls { on_bar: true, ..Controls::default() }));
    }

    #[test]
    fn media_controllers_skip_pictures_and_go_round() {
        let files: Vec<std::path::PathBuf> = ["a.mp4", "b.jpg", "c.flac", "d.png"].iter().map(|f| std::path::PathBuf::from(format!("/m/{f}"))).collect();
        let mut app = App::new(files, 2, crate::theme::builtin(true), crate::loader::Loader::new(1), 1);
        assert_eq!(app.media_neighbours(), (Some(0), Some(0)), "from the song, the video either way");
        app.cur = 0;
        assert_eq!(app.media_neighbours(), (Some(2), Some(2)));
        app.files = vec!["/m/only.mp4".into(), "/m/x.jpg".into()];
        assert_eq!(app.media_neighbours(), (None, None), "no other video or song");
    }

    /// A viewer with `name` open in the player, as the helper said it: playing, paused or
    /// ended. No helper runs: the file can't be opened, and then is told it was.
    fn playing(name: &str, paused: bool, ended: bool) -> App {
        let path = std::path::PathBuf::from(format!("/nowhere/{name}"));
        let kind = crate::player::kind_of(&path).expect("a video or song");
        let mut a = App::new(vec![path.clone()], 0, crate::theme::builtin(true), crate::loader::Loader::new(1), 1);
        a.resize(400, 300, 1.0);
        let mut m = crate::player::Media::failed(path, kind, String::new());
        (m.error, m.heard) = (None, true);
        (m.state.paused, m.state.ended, m.state.duration) = (paused, ended, 60.0);
        a.media = Some(m);
        a
    }

    #[test]
    fn the_pointer_coming_again_to_the_same_place_is_not_motion() {
        let t = Instant::now();
        let mut a = playing("clip.mp4", false, false);
        a.scale = 2.0;
        let at = |x, y| Input::Move { x, y };
        assert!(a.pointer_moved(&at(50.0, 40.0)), "coming over the window counts");
        assert_eq!(a.pointer, (100.0, 80.0), "kept in buffer pixels");
        a.poke_controls(t);
        a.expire_controls(t + motion::CONTROLS_HIDE);
        assert!(a.pointer_hidden(), "hidden with the bar");
        // Hyprland repeats the place when the bar or the pointer hides.
        assert!(!a.pointer_moved(&at(50.0, 40.0)), "the same place again isn't a move");
        a.refresh_hover();
        assert!(a.pointer_hidden() && !a.controls.shown, "so both stay hidden");
        assert!(a.pointer_moved(&at(50.5, 40.0)), "a real move is");
        assert!(a.pointer_moved(&Input::Leave));
        assert!(a.pointer_moved(&at(50.5, 40.0)), "back over the window counts, even at the same place");
    }

    #[test]
    fn the_bar_stays_while_the_pointer_rests_on_it_and_times_out_once_it_leaves() {
        let t = Instant::now();
        let mut a = playing("clip.mp4", false, false);
        a.scale = 2.0;
        let bar = a.bar_layout().expect("a bar").bar;
        // In surface pixels, as the compositor sends them: the bar's middle, and the video above.
        let cx = (bar.x + bar.w / 2) as f64 / 2.0;
        let on = || Input::Move { x: cx, y: (bar.y + bar.h / 2) as f64 / 2.0 };
        // Just above the bar's top edge.
        let off = || Input::Move { x: cx, y: (bar.y - 1) as f64 / 2.0 };
        let feed = |a: &mut App, ev: Input, now: Instant| {
            assert!(a.pointer_moved(&ev), "{ev:?} is motion");
            match ev {
                Input::Leave => a.pointer_left(now),
                _ => a.pointer_motion(now),
            }
        };
        feed(&mut a, on(), t);
        assert!(a.controls.shown && a.controls.on_bar, "on the bar");
        a.expire_controls(t + motion::CONTROLS_HIDE * 10);
        assert!(a.controls.shown && !a.pointer_hidden(), "resting on the bar keeps it and the pointer");
        // Hyprland repeating the place doesn't change that.
        assert!(!a.pointer_moved(&on()));
        a.refresh_hover();
        a.expire_controls(t + motion::CONTROLS_HIDE * 11);
        assert!(a.controls.shown && a.controls.on_bar, "still on the bar");
        let t2 = t + motion::CONTROLS_HIDE * 12;
        feed(&mut a, off(), t2);
        assert!(!a.controls.on_bar && a.controls.hide_at.is_some(), "back over the video, the time to hide starts again");
        a.expire_controls(t2 + motion::CONTROLS_HIDE);
        assert!(!a.controls.shown && a.pointer_hidden(), "and then both hide");
        // Leaving the window from the bar starts the time to hide too.
        let t3 = t2 + motion::CONTROLS_HIDE * 2;
        feed(&mut a, on(), t3);
        a.expire_controls(t3 + motion::CONTROLS_HIDE);
        assert!(a.controls.shown, "kept while on the bar");
        let t4 = t3 + motion::CONTROLS_HIDE * 2;
        feed(&mut a, Input::Leave, t4);
        assert!(!a.controls.on_bar && a.controls.hide_at.is_some(), "leaving starts the time to hide");
        a.expire_controls(t4 + motion::CONTROLS_HIDE);
        assert!(!a.controls.shown, "so the bar still hides once the pointer has gone");
    }

    #[test]
    fn the_bar_stays_under_a_resting_pointer_when_new_media_opens_or_the_window_resizes() {
        let t = Instant::now();
        let mut a = playing("clip.mp4", false, false);
        let bar = a.bar_layout().expect("a bar").bar;
        let on_bar = Input::Move { x: (bar.x + bar.w / 2) as f64, y: (bar.y + bar.h / 2) as f64 };
        assert!(a.pointer_moved(&on_bar));
        a.pointer_motion(t);
        assert!(a.controls.on_bar);
        // As sync_media does for the next video, opened with Next or a key.
        a.reset_controls(None, t);
        assert!(a.controls.on_bar && a.controls.hide_at.is_none(), "the pointer is still on the new bar");
        a.expire_controls(t + motion::CONTROLS_HIDE * 2);
        assert!(a.controls.shown, "so it stays");
        // Taller: the bar moves down from under the still pointer.
        a.resize(400, 600, 1.0);
        assert!(!a.controls.on_bar && a.controls.hide_at.is_some(), "off the bar after the resize");
        a.expire_controls(Instant::now() + motion::CONTROLS_HIDE);
        assert!(!a.controls.shown && a.pointer_hidden(), "so it hides");
        // Back: the bar comes under the pointer again; shown on motion, it then stays.
        a.resize(400, 300, 1.0);
        a.pointer_motion(Instant::now());
        assert!(a.controls.on_bar && a.controls.hide_at.is_none());
        // Gone from the window: its last place doesn't count.
        assert!(a.pointer_moved(&Input::Leave));
        a.pointer_left(Instant::now());
        a.refresh_hover();
        assert!(!a.controls.on_bar, "not on the bar from outside the window");
    }

    #[test]
    fn a_key_showing_the_bar_under_a_still_pointer_keeps_it() {
        let t = Instant::now();
        let mut a = playing("clip.mp4", false, false);
        // Rest on the video, 10 px above the bar, and let both hide.
        let bar = a.bar_layout().expect("a bar").bar;
        assert!(a.pointer_moved(&Input::Move { x: (bar.x + bar.w / 2) as f64, y: (bar.y - 10) as f64 }));
        a.pointer_motion(t);
        a.expire_controls(t + motion::CONTROLS_HIDE);
        assert!(!a.controls.shown && a.pointer_hidden());
        // Shorter: the hidden bar's place comes under the still pointer.
        a.resize(400, 280, 1.0);
        assert!(!a.controls.shown && !a.controls.on_bar, "still hidden, so not on it");
        // A key shows it, as Space or an arrow does.
        a.poke_controls(t + motion::CONTROLS_HIDE * 2);
        assert!(a.controls.shown && a.controls.on_bar && a.controls.hide_at.is_none(), "shown under the pointer, it stays");
    }

    #[test]
    fn a_new_scale_keeps_the_pointer_where_it_is() {
        let t = Instant::now();
        let mut a = playing("clip.mp4", false, false);
        let bar = a.bar_layout().expect("a bar").bar;
        assert!(a.pointer_moved(&Input::Move { x: (bar.x + bar.w - 4) as f64, y: (bar.y + bar.h - 2) as f64 }));
        a.pointer_motion(t);
        assert!(a.controls.on_bar);
        // To a monitor at scale 2: the same surface, twice the buffer pixels.
        a.resize(800, 600, 2.0);
        assert!(a.controls.on_bar && a.controls.hide_at.is_none(), "still on the bar at the new scale");
    }

    #[test]
    fn the_pointer_hides_with_the_bar_while_a_video_plays_and_motion_brings_it_back() {
        let t = Instant::now();
        let mut a = playing("clip.mp4", false, false);
        a.poke_controls(t);
        assert!(!a.pointer_hidden(), "shown with the bar");
        a.expire_controls(t + motion::CONTROLS_HIDE - std::time::Duration::from_millis(1));
        assert!(a.controls.shown && !a.pointer_hidden(), "not before the bar hides");
        a.expire_controls(t + motion::CONTROLS_HIDE);
        assert!(!a.controls.shown && a.pointer_hidden(), "hidden with the bar");
        // Motion over the window pokes the bar, as media_pointer does.
        a.poke_controls(t + motion::CONTROLS_HIDE * 2);
        assert!(a.controls.shown && !a.pointer_hidden(), "back on motion");
        // A pause while hidden brings it back too.
        a.expire_controls(t + motion::CONTROLS_HIDE * 3);
        assert!(a.pointer_hidden());
        a.media.as_mut().expect("open").state.paused = true;
        assert!(!a.pointer_hidden(), "shown once paused");
        // The grid over it shows it.
        a.media.as_mut().expect("open").state.paused = false;
        a.grid = Some(super::super::Grid { focus: 0, scroll: 0 });
        assert!(!a.pointer_hidden(), "shown in the grid");
    }

    #[test]
    fn the_pointer_never_hides_for_music_or_a_paused_or_ended_video_or_with_focus_in_the_bar() {
        let t = Instant::now();
        let later = t + motion::CONTROLS_HIDE * 2;
        for (name, paused, ended) in [("song.mp3", false, false), ("clip.mp4", true, false), ("clip.mp4", false, true)] {
            let mut a = playing(name, paused, ended);
            a.poke_controls(t);
            a.expire_controls(later);
            assert!(a.controls.shown && !a.pointer_hidden(), "{name} paused {paused} ended {ended}");
        }
        let mut a = playing("clip.mp4", false, false);
        a.controls.focus = Some(Control::Play);
        a.poke_controls(t);
        a.expire_controls(later);
        assert!(a.controls.shown && !a.pointer_hidden(), "keyboard focus keeps the bar and the pointer");
        assert!(!hides_pointer(Kind::Video, &Phase::Opening, false));
        assert!(!hides_pointer(Kind::Video, &Phase::Failed("x".into()), false));
        assert!(!hides_pointer(Kind::Music, &Phase::Playing, false));
        assert!(hides_pointer(Kind::Video, &Phase::Playing, false));
    }
}
