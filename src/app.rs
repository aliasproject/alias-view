//! The viewer's state and what each key, click and finished decode does to it, and the
//! frame drawn from it. Drawing happens only when something changed, into a frame the
//! size of the window, and only the changed part is sent to the compositor.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use xkbcommon::xkb::keysyms as k;

use crate::a11y::{self, ActionSnap, Do, Snapshot};
use crate::canvas::{Canvas, Rect};
use crate::clock;
use crate::decode::anim::{Next, Player};
use crate::decode::{Info, Want};
use crate::loader::{Done, Job, Kind, Loader};
use crate::pixels::Pixels;
use crate::player::{self, Media, Phase};
use crate::render::{self, Level};
use crate::text::{self, Text};
use crate::theme::Colors;
use crate::trash::{self, Trashed};
use crate::ui::{self, Anchor, GridLayout};
use crate::view::{self, View};
use crate::wl::{Cursor, Input, Mods, Offer, Producer, Wl};

mod player_ui;
use player_ui::Controls;

const BTN_LEFT: u32 = 0x110;
const TOAST_FOR: Duration = crate::tokens::motion::TOAST;

/// What's known about one picture in the list. Only the current one and its
/// neighbours are kept.
#[derive(Default)]
pub struct Picture {
    pub info: Option<Info>,
    /// Fitted to `screen_box`.
    pub screen: Option<Pixels>,
    pub screen_box: (u32, u32),
    /// A full-size copy, only while zoomed past the screen copy.
    pub zoom: Option<Pixels>,
    pub anim: Option<Player>,
    pub error: Option<String>,
    pub asked: bool,
    pub zoom_asked: bool,
}

pub struct Grid {
    pub focus: usize,
    pub scroll: i32,
}

/// The next and previous video or song, and the (place, list length, list) they're for.
type NeighboursCache = ((usize, usize, usize), (Option<usize>, Option<usize>));

pub struct App {
    pub files: Vec<PathBuf>,
    pub cur: usize,
    pub pictures: HashMap<PathBuf, Picture>,
    pub colors: Colors,
    pub view: View,
    /// Physical window size.
    pub win: (u32, u32),
    pub scale: f64,
    pub frame: Vec<u32>,
    pub damage: Rect,
    pub show_info: bool,
    pub show_help: bool,
    pub grid: Option<Grid>,
    pub thumbs: HashMap<PathBuf, (Pixels, u64)>,
    thumbs_asked: std::collections::HashSet<PathBuf>,
    tick: u64,
    pub toast: Option<(String, Instant)>,
    text: Option<Text>,
    font_tried: bool,
    pointer: (f64, f64),
    /// Whether the pointer is over the window, as far as its last event said.
    pointer_in: bool,
    drag: Option<(f64, f64)>,
    pub playing: bool,
    pub anim_due: Option<Instant>,
    /// The frame due isn't decoded yet: no deadline until its arrival wakes the loop.
    anim_waiting: bool,
    trashed: Vec<(Trashed, usize)>,
    pub quit: bool,
    pub loader: Loader,
    pub threads: usize,
    pub a11y_dirty: bool,
    /// The first picture has reached the screen, so neighbours may start loading.
    pub shown: bool,
    /// Placement of the picture in the frame now, for panning by moving pixels.
    drawn: Option<(view::Placement, usize)>,
    overlay_rects: Vec<Rect>,
    pub title: String,
    pub focused: bool,
    pub cache_home: PathBuf,
    /// The video or song open now, if the current file is one.
    pub media: Option<Media>,
    /// Carried from one video or song to the next.
    pub volume: f64,
    pub muted: bool,
    /// Whether the machine runs on battery, once UPower has said (`power`).
    on_battery: Option<bool>,
    /// The player's control bar.
    controls: Controls,
    icons: crate::player::icons::Icons,
    /// The player's overlay, premultiplied ARGB at the window's size, and what changed.
    pub overlay: Vec<u32>,
    overlay_damage: Rect,
    /// What the screen reader is to be told, until the next tree carries it.
    announcement: Option<String>,
    /// Which of the two announcement nodes it goes in, so the same words twice are still
    /// a change, and said again.
    announce_flip: bool,
    /// When to say the position after seeking by key.
    seek_said_at: Option<Instant>,
    last_click: Option<Instant>,
    /// Full screen was asked for where the Wayland connection isn't at hand.
    toggle_fullscreen: bool,
    /// A copy was asked for there too.
    copy_asked: bool,
    /// The video or song the grid closed, where it was, and whether it was playing, to
    /// pick up from there when it opens again.
    resume: Option<(PathBuf, f64, bool)>,
    /// In full screen, as the compositor last said.
    fullscreen: bool,
    /// Counts the videos and songs opened, so MPRIS sees each as a new track.
    track: u64,
    /// The next and previous video or song for MPRIS, by (place, list length, list).
    neighbours_cache: std::cell::Cell<Option<NeighboursCache>>,
}

impl App {
    pub fn new(files: Vec<PathBuf>, cur: usize, colors: Colors, loader: Loader, threads: usize) -> Self {
        let cache_home =
            std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(".cache"));
        App {
            files,
            cur,
            pictures: HashMap::new(),
            colors,
            view: View::fitted((1, 1), (1, 1)),
            win: (1, 1),
            scale: 1.0,
            frame: Vec::new(),
            damage: Rect::default(),
            show_info: false,
            show_help: false,
            grid: None,
            thumbs: HashMap::new(),
            thumbs_asked: Default::default(),
            tick: 0,
            toast: None,
            text: None,
            font_tried: false,
            pointer: (0.0, 0.0),
            pointer_in: false,
            drag: None,
            playing: true,
            anim_due: None,
            anim_waiting: false,
            trashed: Vec::new(),
            quit: false,
            loader,
            threads,
            a11y_dirty: true,
            shown: false,
            drawn: None,
            overlay_rects: Vec::new(),
            title: String::new(),
            focused: false,
            cache_home,
            media: None,
            volume: 100.0,
            muted: false,
            on_battery: None,
            controls: Controls::default(),
            icons: Default::default(),
            overlay: Vec::new(),
            overlay_damage: Rect::default(),
            announcement: None,
            announce_flip: false,
            seek_said_at: None,
            last_click: None,
            toggle_fullscreen: false,
            copy_asked: false,
            resume: None,
            fullscreen: false,
            track: 0,
            neighbours_cache: std::cell::Cell::new(None),
        }
    }

    pub fn path(&self) -> Option<&Path> {
        self.files.get(self.cur).map(|p| p.as_path())
    }

    pub fn current(&self) -> Option<&Picture> {
        self.path().and_then(|p| self.pictures.get(p))
    }

    fn name_of(p: &Path) -> String {
        p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    pub fn name(&self) -> String {
        self.path().map(Self::name_of).unwrap_or_default()
    }

    /// The picture's size, once known.
    fn img(&self) -> Option<(u32, u32)> {
        self.current().and_then(|p| p.info.as_ref()).map(|i| (i.width, i.height)).filter(|&(w, h)| w > 0 && h > 0)
    }

    pub fn window_title(&self) -> String {
        if self.files.is_empty() {
            return "Alias View".into();
        }
        format!("{} ({} of {})", self.name(), self.cur + 1, self.files.len())
    }

    /// The theme changed: draw everything again in its colours.
    pub fn set_colors(&mut self, colors: Colors) {
        if colors == self.colors {
            return;
        }
        if let Some(t) = &mut self.text
            && colors.dark != self.colors.dark
        {
            t.set_contrast(colors.dark);
        }
        self.colors = colors;
        self.all();
        self.redraw_overlays();
    }

    fn all(&mut self) {
        self.damage = Rect::new(0, 0, self.win.0 as i32, self.win.1 as i32);
        self.drawn = None;
    }

    pub fn resize(&mut self, w: u32, h: u32, scale: f64) {
        let changed = (w, h) != self.win || (scale - self.scale).abs() > 1e-9;
        // The pointer is kept in buffer pixels: the same place at the new scale.
        if self.scale > 0.0 && (scale - self.scale).abs() > 1e-9 {
            let k = scale / self.scale;
            self.pointer = (self.pointer.0 * k, self.pointer.1 * k);
        }
        self.win = (w.max(1), h.max(1));
        self.scale = scale;
        self.frame.resize(self.win.0 as usize * self.win.1 as usize, 0);
        if let Some(t) = &mut self.text {
            t.set_size(text::UI_PX * scale as f32, text::UI_HINTED);
        }
        if let Some(img) = self.img() {
            if self.view.fit {
                self.view = View::fitted(img, self.win);
            } else {
                self.view.clamp(img, self.win);
            }
        }
        if changed {
            self.all();
            self.ask_current();
            self.grid_follow();
        }
        if changed {
            // Where the picture is, and the zoom that fits it.
            self.a11y_dirty = true;
            self.overlay_all();
            // The bar moved; the pointer may be on it now, or no longer.
            self.refresh_hover();
        }
        let size = self.media.as_ref().map(|m| m.kind).map(|k| self.media_box(k));
        if let (Some(m), Some(b)) = (&mut self.media, size) {
            m.resize((b.w.max(1) as u32, b.h.max(1) as u32));
        }
    }

    /// Where a video's frames or a song's cover art go, in physical px.
    fn media_box(&mut self, kind: player::Kind) -> Rect {
        match kind {
            player::Kind::Video => Rect::new(0, 0, self.win.0 as i32, self.win.1 as i32),
            player::Kind::Music => self.music_layout().cover,
        }
    }

    /// Opens the current file in the player if it's a video or song, closes the player if
    /// it isn't, and acts on what the player has said. Called on every turn of the loop.
    pub fn sync_media(&mut self, wl: &mut Wl) {
        let want = if self.grid.is_some() { None } else { self.path().and_then(|p| Some((p.to_path_buf(), player::kind_of(p)?))) };
        // The place kept for the file the grid closed lasts only until the grid closes:
        // onto that file it's used just below; onto any other, it's dropped.
        if self.grid.is_none() && self.resume.as_ref().is_some_and(|(p, ..)| self.path() != Some(p.as_path())) {
            self.resume = None;
        }
        match want {
            Some((path, _)) if self.media.as_ref().is_some_and(|m| m.path == path) => {}
            Some((path, kind)) => {
                // The keyboard focus stays on the same control from one file to the next
                // (Next pressed again goes on), except Full screen, which a song hasn't.
                let focus = self.controls.focus.filter(|f| kind == player::Kind::Video || *f != crate::player::bar::Control::FullScreen);
                self.close_media(wl);
                // Full screen carries from one video to the next; a song has no full screen.
                if kind != player::Kind::Video && wl.state.fullscreen {
                    wl.set_fullscreen(false);
                }
                let b = self.media_box(kind);
                let size = (b.w.max(1) as u32, b.h.max(1) as u32);
                let resume = self.resume.take().filter(|(p, ..)| *p == path).map(|(_, at, play)| (at, play));
                self.media = Some(if wl.can_show_video() {
                    let mut m = Media::open(path, kind, player::gpu::open_node(wl.render_node_path().as_deref()), size, self.volume, self.muted, self.on_battery == Some(true));
                    // Paused before: paused from the start, so nothing plays before the seek.
                    if resume.is_some_and(|(_, play)| !play) {
                        m.pause();
                    }
                    m.resume = resume;
                    m
                } else {
                    Media::failed(path, kind, "this desktop can't show video from another process (it lacks linux-dmabuf or viewporter)".into())
                });
                self.track += 1;
                self.seek_said_at = None;
                let opening = format!("Opening {}", self.name());
                self.say(opening);
                self.reset_controls(focus, clock::now());
                self.after_media_news(None);
                self.all();
                self.a11y_dirty = true;
            }
            None => {
                if self.media.is_some() {
                    self.close_media(wl);
                    if wl.state.fullscreen {
                        wl.set_fullscreen(false);
                    }
                    self.all();
                    self.a11y_dirty = true;
                }
            }
        }
        if std::mem::take(&mut self.toggle_fullscreen) {
            wl.set_fullscreen(!wl.state.fullscreen);
        }
        if wl.state.fullscreen != self.fullscreen {
            self.fullscreen = wl.state.fullscreen;
            self.overlay_all();
            self.a11y_dirty = true;
        }
        let Some(kind) = self.media.as_ref().map(|m| m.kind) else { return };
        let b = self.media_box(kind);
        let scale = self.scale;
        if let Some(m) = &mut self.media {
            m.replace(wl, b, scale);
        }
        let Some(m) = &mut self.media else { return };
        let before = (m.phase(), m.has_picture, m.meta.clone());
        if m.pump(wl, b, scale) {
            let after = (m.phase(), m.has_picture, m.meta.clone());
            // The window under the video, and the overlay's cover corners, change only with
            // these; otherwise only the bar has news.
            if after != before {
                self.all();
                self.overlay_all();
            } else {
                self.overlay_bar();
            }
            self.a11y_dirty = true;
            self.after_media_news(Some(before.0));
        }
    }

    fn close_media(&mut self, wl: &mut Wl) {
        if let Some(old) = self.media.take() {
            if old.heard {
                self.volume = old.state.volume;
                self.muted = old.state.muted;
            }
            // Opening the grid closes the player; back from it, the file picks up here.
            self.resume = (self.grid.is_some() && old.heard && old.error.is_none() && !old.state.ended).then(|| (old.path.clone(), old.state.position, old.phase() == Phase::Playing));
            drop(old);
            wl.video_end();
            wl.overlay_end();
            self.controls = Controls::default();
            self.seek_said_at = None;
        }
    }

    /// The line drawn in the middle of the window for a video or song that isn't showing
    /// a picture yet, or can't.
    fn media_message(&self) -> Option<String> {
        let m = self.media.as_ref()?;
        match m.phase() {
            Phase::Opening => Some(format!("Opening {}", self.name())),
            Phase::Failed(why) => Some(format!("Can't play {}: {why}", self.name())),
            _ => None,
        }
    }

    /// Asks for whatever the current picture still needs: its screen copy, a bigger one
    /// for zoom, and then its neighbours.
    pub fn ask_current(&mut self) {
        let Some(path) = self.path().map(|p| p.to_path_buf()) else { return };
        // Videos and songs play in the player, not the picture decoder.
        if player::kind_of(&path).is_some() {
            return;
        }
        let bx = self.win;
        let entry = self.pictures.entry(path.clone()).or_default();
        let stale = entry.screen.as_ref().is_some_and(|s| {
            // Too small for the window now, and the picture has more to give.
            let info = entry.info.as_ref();
            let (iw, ih) = info.map_or((s.w, s.h), |i| (i.width, i.height));
            let (fw, fh) = view::fit_size(iw, ih, bx.0, bx.1);
            s.w < fw || s.h < fh
        });
        if (entry.screen.is_none() && entry.error.is_none() && !entry.asked) || (stale && entry.screen_box != bx && !entry.asked) {
            entry.asked = true;
            self.loader.urgent(Job { path: path.clone(), kind: Kind::Screen, want: Want::Fit(bx.0, bx.1) });
        }
        // Zoomed past what the screen copy holds: the full-size copy, and only then.
        let need_full = match (&entry.screen, &entry.info) {
            (Some(s), Some(i)) if i.width > 0 => self.view.zoom > s.w as f64 / i.width as f64 + 1e-6,
            _ => false,
        };
        if need_full && entry.zoom.is_none() && !entry.zoom_asked && !entry.info.as_ref().is_some_and(|i| i.animated) {
            entry.zoom_asked = true;
            self.loader.urgent(Job { path: path.clone(), kind: Kind::Zoom, want: Want::Full });
        } else if !need_full && (entry.zoom.is_some() || entry.zoom_asked) {
            entry.zoom = None;
            entry.zoom_asked = false;
            self.loader.forget(|j| !(j.path == path && j.kind == Kind::Zoom));
        }
        if entry.screen.is_some() {
            self.ask_neighbours();
        }
    }

    /// The pictures either side, at screen size, once the current one is showing.
    pub fn ask_neighbours(&mut self) {
        if !self.shown {
            return;
        }
        let bx = self.win;
        for i in self.neighbours() {
            let Some(path) = self.files.get(i).cloned().filter(|p| player::kind_of(p).is_none()) else { continue };
            let e = self.pictures.entry(path.clone()).or_default();
            if e.screen.is_none() && e.error.is_none() && !e.asked {
                e.asked = true;
                self.loader.later(Job { path, kind: Kind::Screen, want: Want::Fit(bx.0, bx.1) });
            }
        }
    }

    /// The pictures either side of the current one. Next and Previous go round at the
    /// ends, so the first and last pictures are each other's neighbours.
    fn neighbours(&self) -> [usize; 2] {
        let n = self.files.len().max(1);
        [(self.cur + 1) % n, (self.cur + n - 1) % n]
    }

    /// Keeps the current picture and its neighbours, and nothing else.
    fn evict(&mut self) {
        let keep: Vec<PathBuf> = std::iter::once(self.cur).chain(self.neighbours()).filter_map(|i| self.files.get(i).cloned()).collect();
        self.pictures.retain(|p, _| keep.contains(p));
        let cur = self.path().map(|p| p.to_path_buf());
        for (p, e) in self.pictures.iter_mut() {
            if Some(p) != cur.as_ref() {
                e.zoom = None;
                e.zoom_asked = false;
            }
        }
        self.loader.forget(|j| keep.contains(&j.path) && (j.kind != Kind::Zoom || Some(&j.path) == cur.as_ref()));
    }

    pub fn go(&mut self, i: usize) {
        if self.files.is_empty() {
            return;
        }
        let i = i.min(self.files.len() - 1);
        if i == self.cur && self.current().is_some_and(|p| p.screen.is_some()) {
            return;
        }
        self.cur = i;
        self.evict();
        self.view = match self.img() {
            Some(img) => View::fitted(img, self.win),
            None => View::fitted((1, 1), self.win),
        };
        self.start_animation();
        self.ask_current();
        self.all();
        self.a11y_dirty = true;
    }

    fn start_animation(&mut self) {
        self.anim_due = self.current().and_then(|p| p.anim.as_ref()).filter(|_| self.playing).map(|a| clock::now() + a.first_delay);
        self.anim_waiting = false;
    }

    /// The list of the folder arrived: put it in, keeping the current picture current.
    pub fn set_files(&mut self, files: Vec<PathBuf>) {
        let Some(cur) = self.path().map(|p| p.to_path_buf()) else { return };
        if files.is_empty() {
            return;
        }
        self.cur = files.iter().position(|f| *f == cur).unwrap_or(0);
        self.files = files;
        self.ask_neighbours();
        self.a11y_dirty = true;
        self.redraw_overlays();
    }

    pub fn done(&mut self, d: Done) {
        let Done { job, result } = d;
        match job.kind {
            Kind::Thumb => {
                self.thumbs_asked.remove(&job.path);
                if let Ok(dec) = result {
                    self.tick += 1;
                    self.thumbs.insert(job.path.clone(), (dec.pixels, self.tick));
                    self.trim_thumbs();
                    if let Some(g) = &self.grid
                        && let Some(i) = self.files.iter().position(|f| *f == job.path)
                    {
                        let layout = self.grid_layout();
                        self.damage = self.damage.union(layout.tile_rect(i, g.scroll));
                    }
                }
            }
            Kind::Screen | Kind::Zoom => {
                let is_current = self.path() == Some(job.path.as_path());
                let Some(e) = self.pictures.get_mut(&job.path) else { return };
                match result {
                    Ok(dec) => {
                        let first_info = e.info.is_none();
                        e.info = Some(dec.info);
                        if job.kind == Kind::Screen {
                            e.asked = false;
                            e.screen_box = match job.want {
                                Want::Fit(w, h) => (w, h),
                                Want::Full => (u32::MAX, u32::MAX),
                            };
                            e.screen = Some(dec.pixels);
                            e.anim = dec.anim;
                        } else if e.zoom_asked {
                            e.zoom = Some(dec.pixels);
                        }
                        if is_current {
                            if first_info && let Some(img) = self.img() {
                                self.view = View::fitted(img, self.win);
                            }
                            if job.kind == Kind::Screen {
                                self.start_animation();
                            }
                            self.all();
                            self.a11y_dirty = true;
                            self.ask_current();
                        }
                    }
                    Err(msg) => {
                        if job.kind == Kind::Screen {
                            e.asked = false;
                            e.zoom_asked = false;
                            e.error = Some(msg);
                        } else if e.zoom_asked {
                            // The screen copy stays, enlarged, and the full-size one isn't
                            // asked for again until the next zoom in from fitting.
                            if is_current {
                                self.toast(format!("Showing the screen-sized copy: {msg}"));
                            }
                            return;
                        }
                        if is_current {
                            self.all();
                            self.a11y_dirty = true;
                        }
                    }
                }
            }
        }
    }

    /// Plays the next frame if it's time. Called when the deadline passes or a frame
    /// arrives; returns false if the frame isn't ready yet.
    pub fn animate(&mut self, now: Instant) {
        let Some(due) = self.anim_due else { return };
        if now < due || !self.playing {
            return;
        }
        let Some(path) = self.path().map(|p| p.to_path_buf()) else { return };
        let Some(e) = self.pictures.get_mut(&path) else { return };
        let Some(next) = e.anim.as_ref().map(|a| a.next()) else { return };
        let frame = match next {
            Next::Frame(f) => f,
            Next::NotYet => {
                // Its arrival wakes the loop and this runs again; meanwhile no deadline,
                // or the loop would spin on one already past.
                self.anim_waiting = true;
                return;
            }
            Next::Ended => {
                // The last frame stays up, and the timer stops for good.
                e.anim = None;
                // Nothing left to play or pause.
                self.a11y_dirty = true;
                self.anim_due = None;
                self.anim_waiting = false;
                return;
            }
        };
        e.screen = Some(frame.pixels);
        self.anim_due = Some(now + frame.delay);
        self.anim_waiting = false;
        // New pixels: what's drawn can't be moved into place.
        self.drawn = None;
        self.damage_picture();
    }

    /// The picture needs drawing again. What's drawn is kept, so a pan can move it.
    fn damage_picture(&mut self) {
        if self.grid.is_some() {
            return;
        }
        self.damage = Rect::new(0, 0, self.win.0 as i32, self.win.1 as i32);
    }

    /// Shows a message, and tells the screen reader. Every press says it again, even
    /// when the words are the same, so a second Ctrl+Z or wrap isn't met with silence.
    pub fn toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), clock::now() + TOAST_FOR));
        self.redraw_overlays();
        self.a11y_dirty = true;
    }

    /// A message from a held key: the same words again only keep it up longer, without
    /// drawing it again or telling the screen reader on every repeat.
    fn toast_held(&mut self, msg: &str) {
        if let Some((shown, t)) = &mut self.toast
            && shown == msg
        {
            *t = clock::now() + TOAST_FOR;
            return;
        }
        self.toast(msg);
    }

    /// Overlays changed: what they covered, and will cover, needs drawing again.
    fn redraw_overlays(&mut self) {
        for r in std::mem::take(&mut self.overlay_rects) {
            self.damage = self.damage.union(r);
        }
        // Their new rects are only known once drawn, so the frame is the upper bound;
        // and an overlay that's gone mustn't be moved along by a pan.
        self.damage = Rect::new(0, 0, self.win.0 as i32, self.win.1 as i32);
        self.drawn = None;
        self.overlay_all();
    }

    pub fn expire(&mut self, now: Instant) {
        self.expire_controls(now);
        if self.toast.as_ref().is_some_and(|(_, until)| now >= *until) {
            self.toast = None;
            self.redraw_overlays();
            self.a11y_dirty = true;
        }
    }

    /// When the loop must wake next, if ever. `shown` is false while the compositor
    /// hasn't shown the last frame, as when the window is hidden: an animation waits for
    /// that instead of decoding frames nobody sees.
    pub fn next_deadline(&self, shown: bool) -> Option<Instant> {
        [self.toast.as_ref().map(|(_, t)| *t), self.anim_due.filter(|_| self.playing && shown && !self.anim_waiting), self.controls_deadline()].into_iter().flatten().min()
    }

    fn ensure_text(&mut self) -> Option<&mut Text> {
        if self.text.is_none() && !self.font_tried {
            self.font_tried = true;
            let mut t = Text::new(text::UI_PX * self.scale as f32, text::UI_HINTED);
            t.set_contrast(self.colors.dark);
            if let Some((path, index)) = text::primary_font(&self.cache_home) {
                t.add_font(&path, index);
            }
            self.text = Some(t);
        }
        self.text.as_mut()
    }

    /// Characters the font lacked, found through fontconfig and added. Synchronous, but
    /// only overlays have text and this runs once per character.
    fn find_fallbacks(&mut self) {
        let Some(t) = &mut self.text else { return };
        let missing = t.take_missing();
        if missing.is_empty() {
            return;
        }
        for ch in missing {
            if let Some((path, index)) = text::fc_match(&format!("{}:charset={:x}", text::UI_FONT, ch as u32)) {
                t.add_font(&path, index);
            }
        }
        self.redraw_overlays();
    }

    fn info_rows(&self) -> Vec<(String, String)> {
        let Some(path) = self.path() else { return Vec::new() };
        let mut rows = vec![("Name".to_string(), Self::name_of(path))];
        let p = self.current();
        let info = p.and_then(|p| p.info.as_ref());
        match info {
            Some(i) => {
                rows.push(("Size".into(), format!("{} \u{d7} {} pixels", i.width, i.height)));
                rows.push(("File size".into(), format!("{} ({} bytes)", human_bytes(i.bytes), group_digits(i.bytes))));
                rows.push(("Format".into(), format!("{}{}", i.format.map_or("Unknown", |f| f.name()), if i.animated { ", animated" } else { "" })));
                rows.push(("Taken".into(), i.taken.clone().unwrap_or_else(|| "Not recorded".into())));
                rows.push(("Camera".into(), i.camera.clone().unwrap_or_else(|| "Not recorded".into())));
            }
            None => rows.push(("Status".into(), p.and_then(|p| p.error.clone()).unwrap_or_else(|| "Loading".into()))),
        }
        rows.push(("Position".into(), format!("{} of {}", self.cur + 1, self.files.len())));
        rows
    }

    // Input.

    /// Takes the pointer's place over the window, and says whether it moved. Hyprland
    /// sends the pointer's place again, unmoved, when what's under it changes: the bar
    /// hiding, or the pointer itself hiding. Taken as motion, that brought both straight
    /// back, so a playing video never lost them. Coming back over the window counts as a
    /// move even at the same place.
    ///
    /// Kept for every view, so a pointer that left over the grid still counts as coming
    /// back once a video shows again. Events that aren't the pointer's count as moved.
    pub(super) fn pointer_moved(&mut self, ev: &Input) -> bool {
        match *ev {
            Input::Move { x, y } => {
                let p = (x * self.scale, y * self.scale);
                let moved = !self.pointer_in || p != self.pointer;
                (self.pointer, self.pointer_in) = (p, true);
                moved
            }
            Input::Leave => {
                self.pointer_in = false;
                true
            }
            _ => true,
        }
    }

    pub fn input(&mut self, wl: &mut Wl, ev: Input) {
        let moved = self.pointer_moved(&ev);
        if self.media.is_some() && self.grid.is_none() {
            if !moved {
                // Not motion, but the bar may have come or gone under the pointer.
                self.refresh_hover();
                return;
            }
            if self.media_pointer(wl, &ev) {
                return;
            }
        }
        match ev {
            Input::Key { keysym, utf8, mods, repeat } => self.key(wl, keysym, &utf8, mods, repeat),
            Input::Move { x, y } => {
                let (x, y) = (x * self.scale, y * self.scale);
                if let (Some((dx0, dy0)), Some(img)) = (self.drag, self.img()) {
                    self.view.pan(x - dx0, y - dy0, img, self.win);
                    self.drag = Some((x, y));
                    self.after_view_change();
                }
                self.pointer = (x, y);
                self.update_cursor(wl);
            }
            Input::Leave => self.drag = None,
            Input::Button { button: BTN_LEFT, pressed } => {
                if !pressed {
                    self.drag = None;
                    self.update_cursor(wl);
                    return;
                }
                if self.grid.is_some() {
                    let layout = self.grid_layout();
                    let scroll = self.grid.as_ref().map_or(0, |g| g.scroll);
                    if let Some(i) = layout.hit(self.pointer.0 as i32, self.pointer.1 as i32, scroll, self.files.len()) {
                        self.open_from_grid(i);
                    }
                    return;
                }
                if self.img().is_some_and(|img| self.view.zoomed(img, self.win)) {
                    self.drag = Some(self.pointer);
                    self.update_cursor(wl);
                }
            }
            Input::Scroll { lines, pixels, dx } => {
                if let Some(g) = &mut self.grid {
                    let layout = GridLayout::new(self.win.0 as i32, self.win.1 as i32, self.scale);
                    let delta = if lines != 0.0 { lines * layout.tile as f64 * 0.5 } else { pixels * self.scale };
                    let max = (layout.content_h(self.files.len()) - layout.view_h).max(0);
                    g.scroll = (g.scroll + delta as i32).clamp(0, max);
                    self.all();
                    self.grid_follow();
                    return;
                }
                if lines != 0.0 {
                    self.zoom_by(view::STEP.powf(-lines), Some(self.pointer));
                } else if let Some(img) = self.img()
                    && self.view.zoomed(img, self.win)
                {
                    self.view.pan(-dx * self.scale, -pixels * self.scale, img, self.win);
                    self.after_view_change();
                }
            }
            Input::Pinch { factor } => self.zoom_by(factor, Some(self.pointer)),
            Input::Focus(f) => {
                self.focused = f;
                self.drag = None;
            }
            Input::Close => self.quit = true,
            Input::VideoReleased(slot) => {
                if let Some(m) = &mut self.media {
                    m.released(slot);
                }
            }
            _ => {}
        }
    }

    fn update_cursor(&self, wl: &mut Wl) {
        let c = if self.drag.is_some() {
            Cursor::Grabbing
        } else if self.grid.is_some() {
            let scroll = self.grid.as_ref().map_or(0, |g| g.scroll);
            if self.grid_layout().hit(self.pointer.0 as i32, self.pointer.1 as i32, scroll, self.files.len()).is_some() { Cursor::Pointer } else { Cursor::Default }
        } else if self.img().is_some_and(|img| self.view.zoomed(img, self.win)) {
            Cursor::Grab
        } else {
            Cursor::Default
        };
        wl.set_cursor(c);
    }

    fn zoom_by(&mut self, factor: f64, about: Option<(f64, f64)>) {
        let Some(img) = self.img() else { return };
        let inside = |p: (f64, f64)| p.0 >= 0.0 && p.1 >= 0.0 && p.0 < self.win.0 as f64 && p.1 < self.win.1 as f64;
        let (px, py) = about.filter(|&p| inside(p)).unwrap_or((self.win.0 as f64 / 2.0, self.win.1 as f64 / 2.0));
        self.view.zoom_about(factor, px, py, img, self.win);
        self.after_view_change();
    }

    fn after_view_change(&mut self) {
        self.ask_current();
        self.damage_picture();
        self.a11y_dirty = true;
    }

    fn key(&mut self, wl: &mut Wl, sym: u32, utf8: &str, mods: Mods, repeat: bool) {
        let ctrl = mods.ctrl;
        if ctrl {
            match sym {
                k::KEY_c | k::KEY_C => self.copy(wl),
                k::KEY_z | k::KEY_Z => self.undo_trash(),
                k::KEY_q | k::KEY_Q | k::KEY_w | k::KEY_W => self.quit = true,
                _ => {}
            }
            return;
        }
        if utf8 == "?" {
            self.toggle_help();
            return;
        }
        if self.grid.is_some() && self.grid_key(sym) {
            return;
        }
        if self.media_key(wl, sym, mods.shift) {
            return;
        }
        let zoomed = self.zoomed();
        match sym {
            k::KEY_Escape => self.back_out(),
            k::KEY_q => self.quit = true,
            k::KEY_Right | k::KEY_Left | k::KEY_Up | k::KEY_Down if zoomed => {
                let (right, down) = match sym {
                    k::KEY_Right => (1.0, 0.0),
                    k::KEY_Left => (-1.0, 0.0),
                    k::KEY_Up => (0.0, -1.0),
                    _ => (0.0, 1.0),
                };
                self.pan_step(right, down);
            }
            k::KEY_Right | k::KEY_Page_Down | k::KEY_n | k::KEY_KP_Page_Down => self.step(1, repeat),
            k::KEY_Left | k::KEY_Page_Up | k::KEY_p | k::KEY_KP_Page_Up => self.step(-1, repeat),
            k::KEY_Home | k::KEY_KP_Home => self.go(0),
            k::KEY_End | k::KEY_KP_End => self.go_last(),
            k::KEY_plus | k::KEY_equal | k::KEY_KP_Add => self.zoom_by(view::STEP, Some(self.pointer)),
            k::KEY_minus | k::KEY_KP_Subtract => self.zoom_by(1.0 / view::STEP, Some(self.pointer)),
            k::KEY_0 | k::KEY_KP_0 => self.fit(),
            k::KEY_1 | k::KEY_KP_1 => self.actual_size(),
            k::KEY_space => self.toggle_play(),
            k::KEY_g => self.toggle_grid(),
            k::KEY_i => self.toggle_info(),
            k::KEY_Delete | k::KEY_KP_Delete => self.trash_current(),
            _ => {}
        }
    }

    fn toggle_info(&mut self) {
        self.show_info = !self.show_info;
        self.redraw_overlays();
        self.a11y_dirty = true;
    }

    fn toggle_help(&mut self) {
        self.show_help = !self.show_help;
        self.redraw_overlays();
        self.a11y_dirty = true;
    }

    /// Escape: closes a panel, leaves zoom, or quits.
    fn back_out(&mut self) {
        if self.show_help || self.show_info {
            self.show_help = false;
            self.show_info = false;
            self.redraw_overlays();
            self.a11y_dirty = true;
        } else if self.zoomed() {
            self.fit();
        } else {
            self.quit = true;
        }
    }

    /// Zoomed in past fitting, so there's something to move around.
    fn zoomed(&self) -> bool {
        self.img().is_some_and(|img| self.view.zoomed(img, self.win))
    }

    /// Moves the view over a zoomed picture by one arrow key's worth.
    fn pan_step(&mut self, right: f64, down: f64) {
        let step = (64.0 * self.scale).max(self.win.0.min(self.win.1) as f64 / 10.0);
        if let Some(img) = self.img() {
            self.view.pan(-right * step, -down * step, img, self.win);
            self.after_view_change();
        }
    }

    fn go_last(&mut self) {
        self.go(self.files.len().saturating_sub(1));
    }

    fn actual_size(&mut self) {
        if let Some(img) = self.img() {
            self.view.set_zoom(1.0, img, self.win);
            self.after_view_change();
        }
    }

    /// Next or previous picture. A press past either end goes round to the other end;
    /// a held key stops at the end, so holding Right doesn't go round and round.
    fn step(&mut self, by: isize, repeat: bool) {
        let n = self.files.len();
        if n == 0 {
            return;
        }
        // "picture" while the list is all pictures, as before; "file" once it has videos or songs.
        let any_media = self.files.iter().any(|f| player::kind_of(f).is_some());
        let word = |picture: &'static str, file: &'static str| if any_media { file } else { picture };
        if n == 1 {
            if repeat {
                self.toast_held(word("This is the only picture", "This is the only file"));
            } else {
                self.toast(word("This is the only picture", "This is the only file"));
            }
            return;
        }
        let next = self.cur as isize + by;
        if (0..n as isize).contains(&next) {
            self.go(next as usize);
        } else if repeat {
            self.toast_held(if next < 0 { word("This is the first picture", "This is the first file") } else { word("This is the last picture", "This is the last file") });
        } else {
            let (to, msg) = if next < 0 { (n - 1, word("Back to the last picture", "Back to the last file")) } else { (0, word("Back to the first picture", "Back to the first file")) };
            self.go(to);
            self.toast(msg);
        }
    }

    fn fit(&mut self) {
        if let Some(img) = self.img() {
            self.view = View::fitted(img, self.win);
            self.after_view_change();
        }
    }

    fn toggle_play(&mut self) {
        let animated = self.current().is_some_and(|p| p.anim.is_some());
        if !animated {
            return;
        }
        self.playing = !self.playing;
        self.anim_due = if self.playing { Some(clock::now()) } else { None };
        self.anim_waiting = false;
        self.toast(if self.playing { "Playing" } else { "Paused" });
    }

    // The grid.

    fn grid_layout(&self) -> GridLayout {
        GridLayout::new(self.win.0 as i32, self.win.1 as i32, self.scale)
    }

    fn toggle_grid(&mut self) {
        if self.grid.is_some() {
            self.grid = None;
            self.thumbs.clear();
            self.thumbs_asked.clear();
            self.loader.thumbnails(Vec::new());
        } else {
            let layout = self.grid_layout();
            let scroll = layout.scroll_to(self.cur, 0, self.files.len());
            self.grid = Some(Grid { focus: self.cur, scroll });
            self.grid_follow();
        }
        self.all();
        self.a11y_dirty = true;
    }

    /// Returns true if the grid used the key.
    fn grid_key(&mut self, sym: u32) -> bool {
        let n = self.files.len();
        let layout = self.grid_layout();
        let Some(g) = &mut self.grid else { return false };
        let cols = layout.cols;
        let page = cols * ((layout.view_h / (layout.tile + layout.gap)).max(1) as usize);
        let old = g.focus;
        match sym {
            k::KEY_Right => g.focus = (g.focus + 1).min(n.saturating_sub(1)),
            k::KEY_Left => g.focus = g.focus.saturating_sub(1),
            k::KEY_Down => g.focus = if g.focus + cols < n { g.focus + cols } else { g.focus },
            k::KEY_Up => g.focus = if g.focus >= cols { g.focus - cols } else { g.focus },
            k::KEY_Page_Down => g.focus = (g.focus + page).min(n.saturating_sub(1)),
            k::KEY_Page_Up => g.focus = g.focus.saturating_sub(page),
            k::KEY_Home => g.focus = 0,
            k::KEY_End => g.focus = n.saturating_sub(1),
            k::KEY_Return | k::KEY_KP_Enter => {
                let f = g.focus;
                self.open_from_grid(f);
                return true;
            }
            k::KEY_Escape | k::KEY_g => {
                self.toggle_grid();
                return true;
            }
            k::KEY_q => return false,
            _ => return true,
        }
        if g.focus != old {
            let new_scroll = layout.scroll_to(g.focus, g.scroll, n);
            if new_scroll != g.scroll {
                g.scroll = new_scroll;
                self.all();
            } else {
                let (a, b) = (layout.tile_rect(old, g.scroll), layout.tile_rect(g.focus, g.scroll));
                let ring = ui::px(ui::RING + ui::RING_GAP, self.scale);
                let grow = |r: Rect| Rect::new(r.x - ring, r.y - ring, r.w + ring * 2, r.h + ring * 2);
                self.damage = self.damage.union(grow(a)).union(grow(b));
                // The caption names the focused tile.
                self.damage = self.damage.union(Rect::new(0, layout.view_h, self.win.0 as i32, self.win.1 as i32 - layout.view_h));
            }
            self.grid_follow();
            self.a11y_dirty = true;
        }
        true
    }

    fn open_from_grid(&mut self, i: usize) {
        self.grid = None;
        self.thumbs.clear();
        self.thumbs_asked.clear();
        self.loader.thumbnails(Vec::new());
        self.go(i);
        self.all();
        self.a11y_dirty = true;
    }

    /// Asks for the thumbnails the grid shows now, visible ones first.
    fn grid_follow(&mut self) {
        let Some(g) = &self.grid else { return };
        let layout = self.grid_layout();
        let (vis, next) = layout.wanted(g.scroll, self.files.len());
        let inner = (layout.tile - ui::px(ui::THUMB_INSET, self.scale) * 2).max(ui::THUMB_MIN) as u32;
        let mut jobs = Vec::new();
        for i in vis.clone().chain(next.clone()) {
            let path = &self.files[i];
            if self.thumbs.contains_key(path) {
                self.tick += 1;
                if let Some(t) = self.thumbs.get_mut(path) {
                    t.1 = self.tick;
                }
                continue;
            }
            // A video or song has no thumbnail yet: its tile stays empty.
            if player::kind_of(path).is_some() {
                continue;
            }
            jobs.push(Job { path: path.clone(), kind: Kind::Thumb, want: Want::Fit(inner, inner) });
        }
        self.thumbs_asked = jobs.iter().map(|j| j.path.clone()).collect();
        self.loader.thumbnails(jobs);
        self.trim_thumbs();
    }

    /// Visible tiles plus a screenful of slack, least recently seen dropped first.
    fn trim_thumbs(&mut self) {
        let layout = self.grid_layout();
        let per_screen = layout.cols * ((layout.view_h / (layout.tile + layout.gap)) as usize + 2);
        let cap = per_screen * 2;
        if self.thumbs.len() <= cap {
            return;
        }
        let mut ages: Vec<(u64, PathBuf)> = self.thumbs.iter().map(|(p, (_, t))| (*t, p.clone())).collect();
        ages.sort_unstable();
        for (_, p) in ages.into_iter().take(self.thumbs.len() - cap) {
            self.thumbs.remove(&p);
        }
    }

    // Copy, Trash and undo.

    fn copy(&mut self, wl: &mut Wl) {
        let Some(path) = self.path().map(|p| p.to_path_buf()) else { return };
        let name = Self::name_of(&path);
        // Opened now, so pasting after Delete or a rename still finds it.
        let copied = match crate::clip::Copied::open(&path) {
            Ok(c) => Arc::new(c),
            Err(e) => {
                self.toast(format!("Can't copy {name}: {}", crate::decode::describe(&e)));
                return;
            }
        };
        let png: Arc<OnceLock<Option<Arc<Vec<u8>>>>> = Arc::new(OnceLock::new());
        let threads = self.threads;
        let c2 = copied.clone();
        let make_png: Producer = Arc::new(move || png.get_or_init(|| c2.png(threads).map(Arc::new)).clone());
        // Past the size limit there's no full-size copy to make a PNG of: only the file goes.
        let whole = self.img().map_or(Ok(()), |(w, h)| crate::pixels::check_size(w, h));
        let mut mimes: Vec<(String, Producer)> = Vec::new();
        // A video or song goes as the file only: no picture to make, and the picture
        // decoders never see it.
        let media = player::kind_of(&path).is_some();
        if whole.is_ok() && !media {
            mimes.push(("image/png".into(), make_png));
        }
        // The file as it is, too, when it's a type other programs commonly take.
        let format = self.current().and_then(|p| p.info.as_ref()).and_then(|i| i.format);
        if let Some(mime) = format.and_then(crate::clip::mime_of).filter(|m| *m != "image/png" || whole.is_err()) {
            if copied.is_gzip() {
                // A gzipped SVG goes out unpacked, made on the clip thread at the first
                // paste and kept for the next. Offered only once the picture has decoded,
                // which took the same capped unpack, so it can be counted on to work.
                if self.current().is_some_and(|p| p.screen.is_some()) {
                    let c3 = copied.clone();
                    let svg: Arc<OnceLock<Option<Arc<Vec<u8>>>>> = Arc::new(OnceLock::new());
                    mimes.push((mime.to_string(), Arc::new(move || svg.get_or_init(|| c3.offered_bytes().map(Arc::new)).clone())));
                }
            } else {
                let c3 = copied.clone();
                mimes.push((mime.to_string(), Arc::new(move || c3.bytes().map(Arc::new))));
            }
        }
        // And the file itself, last, for pasting into a file manager. Targets that want a
        // picture take one of the picture types first. Past the size limit in a type
        // with no other offer, it's the only one.
        if let Some(uris) = crate::clip::uri_list(&path).map(Arc::new) {
            mimes.push(("text/uri-list".into(), Arc::new(move || Some(uris.clone()))));
        }
        if let (true, Err(why)) = (mimes.is_empty(), &whole) {
            self.toast(format!("Can't copy {name}: {why}"));
        } else {
            self.toast(match (wl.set_clipboard(Offer { mimes }), whole) {
                (Err(why), _) => why.into(),
                (Ok(()), Ok(())) => format!("Copied {name}"),
                (Ok(()), Err(why)) => format!("Copied {name} as the file only: {why}"),
            });
        }
    }

    fn trash_current(&mut self) {
        let Some(path) = self.path().map(|p| p.to_path_buf()) else { return };
        let name = Self::name_of(&path);
        match trash::trash(&trash::home_trash(), &path) {
            Ok(t) => {
                let at = self.cur;
                self.trashed.push((t, at));
                self.files.remove(at);
                self.pictures.remove(&path);
                if self.files.is_empty() {
                    self.cur = 0;
                    self.all();
                } else {
                    self.cur = usize::MAX;
                    self.go(at.min(self.files.len() - 1));
                }
                self.toast(format!("Moved {name} to the Trash. Ctrl+Z puts it back."));
            }
            Err(e) => self.toast(format!("Couldn't move {name} to the Trash: {e}")),
        }
    }

    fn undo_trash(&mut self) {
        let Some((t, at)) = self.trashed.pop() else {
            self.toast("Nothing to put back");
            return;
        };
        let name = Self::name_of(&t.original);
        match trash::restore(&t) {
            Ok(()) => {
                let at = at.min(self.files.len());
                self.files.insert(at, trash::restored_path(&t));
                self.cur = usize::MAX;
                self.go(at);
                self.toast(format!("Put back {name}"));
            }
            Err(e) => {
                self.toast(format!("Couldn't put back {name}: {e}"));
            }
        }
    }

    // Drawing.

    /// Draws everything inside the damage, and returns it.
    pub fn paint(&mut self) -> Rect {
        let (w, h) = (self.win.0 as i32, self.win.1 as i32);
        let damage = std::mem::take(&mut self.damage).intersect(Rect::new(0, 0, w, h));
        if damage.is_empty() || self.frame.len() < (w * h) as usize {
            return Rect::default();
        }
        let media_message = if self.grid.is_none() { self.media_message() } else { None };
        let wants_text =
            self.show_info || self.show_help || self.toast.is_some() || self.grid.is_some() || self.current().is_some_and(|p| p.error.is_some()) || self.files.is_empty() || media_message.is_some();
        if wants_text {
            self.ensure_text();
        }
        let mut damage = damage;
        if self.grid.is_some() {
            self.paint_grid(damage);
        } else if self.media.is_some() {
            // The bar, toasts and the key list go on the overlay above the video.
            self.paint_media(damage, media_message.as_deref());
            self.paint_music(damage);
            self.find_fallbacks();
            return damage;
        } else {
            damage = self.paint_picture(damage);
        }
        self.paint_overlays(damage);
        self.find_fallbacks();
        damage
    }

    fn paint_picture(&mut self, damage: Rect) -> Rect {
        let (w, h) = (self.win.0 as i32, self.win.1 as i32);
        let bg = self.colors.base;
        let threads = self.threads;
        // A picture that failed shows why, even when its size was read before it failed.
        let failed = self.current().is_some_and(|p| p.error.is_some() && p.screen.is_none());
        let Some(img) = self.img().filter(|_| !failed) else {
            let mut c = Canvas::new(&mut self.frame, w, h);
            c.set_clip(damage);
            c.fill(damage, bg);
            let msg = if self.files.is_empty() {
                Some("No pictures left. Ctrl+Z puts the last one back.".to_string())
            } else {
                self.current().and_then(|p| p.error.clone()).map(|e| format!("Can't show {}: {e}", self.name()))
            };
            self.drawn = None;
            if let Some(msg) = msg {
                let colors = self.colors;
                let scale = self.scale;
                if let Some(t) = self.text.as_mut() {
                    let mut c = Canvas::new(&mut self.frame, w, h);
                    c.set_clip(damage);
                    let tw = t.measure(&msg);
                    let x = ((w as f32 - tw) / 2.0).max(ui::px(ui::MARGIN, scale) as f32);
                    t.draw_fitted(&mut c, &msg, x, h / 2, (w - ui::px(ui::MARGIN, scale) * 2) as f32, colors.foreground);
                }
            }
            return damage;
        };
        let at = self.view.placement(img, self.win);
        let path = self.files[self.cur].clone();
        let p = self.pictures.get(&path).expect("img implies an entry");
        let level = match (&p.zoom, &p.screen) {
            (Some(z), _) => Some(Level { px: z, scale: z.w as f64 / img.0 as f64 }),
            (None, Some(s)) => Some(Level { px: s, scale: s.w as f64 / img.0 as f64 }),
            _ => None,
        };
        let Some(level) = level else {
            Canvas::new(&mut self.frame, w, h).fill(damage, bg);
            return damage;
        };
        let key = level.px.px.as_ptr() as usize;
        // A pan with nothing else changed: move what's drawn and fill the gap.
        let full = Rect::new(0, 0, w, h);
        let overlays = self.show_info || self.show_help || self.toast.is_some();
        let frame = &mut self.frame;
        if let Some((prev, prev_key)) = self.drawn
            && prev_key == key
            && damage == full
            && !overlays
            && (prev.w - at.w).abs() < 1e-9
            && (prev.h - at.h).abs() < 1e-9
            && (prev.x != at.x || prev.y != at.y)
        {
            let (dx, dy) = ((at.x - prev.x) as i32, (at.y - prev.y) as i32);
            for strip in render::shift(frame, w, h, full, dx, dy) {
                render::draw(frame, w, h, strip, &level, at, self.view.zoom, bg, threads);
            }
        } else {
            render::draw(frame, w, h, damage, &level, at, self.view.zoom, bg, threads);
        }
        self.drawn = Some((at, key));
        damage
    }

    /// The window under a video or song: the background, and the line saying it's opening
    /// or why it can't play. The frames are in the subsurface above.
    fn paint_media(&mut self, damage: Rect, message: Option<&str>) {
        let (w, h) = (self.win.0 as i32, self.win.1 as i32);
        let mut c = Canvas::new(&mut self.frame, w, h);
        c.set_clip(damage);
        c.fill(damage, self.colors.base);
        self.drawn = None;
        let (Some(msg), Some(t)) = (message, self.text.as_mut()) else { return };
        let tw = t.measure(msg);
        let x = ((w as f32 - tw) / 2.0).max(ui::px(ui::MARGIN, self.scale) as f32);
        t.draw_fitted(&mut c, msg, x, h / 2, (w - ui::px(ui::MARGIN, self.scale) * 2) as f32, self.colors.foreground);
    }

    fn paint_grid(&mut self, damage: Rect) {
        let (w, h) = (self.win.0 as i32, self.win.1 as i32);
        let layout = self.grid_layout();
        let Some(g) = &self.grid else { return };
        let (focus, scroll) = (g.focus, g.scroll);
        let colors = self.colors;
        let scale = self.scale;
        let mut c = Canvas::new(&mut self.frame, w, h);
        c.set_clip(damage);
        c.fill(damage, colors.base);
        c.set_clip(damage.intersect(Rect::new(0, 0, w, layout.view_h)));
        let ring = ui::px(ui::RING, scale).max(2);
        let ring_gap = ui::px(ui::RING_GAP, scale).max(1);
        let (vis, _) = layout.wanted(scroll, self.files.len());
        for i in vis {
            let r = layout.tile_rect(i, scroll);
            if !r.intersects(damage) {
                continue;
            }
            c.rrect(r, ui::px(ui::RADIUS, scale), colors.panel);
            if let Some((t, _)) = self.thumbs.get(&self.files[i]) {
                let (tx, ty) = (r.x + (r.w - t.w as i32) / 2, r.y + (r.h - t.h as i32) / 2);
                let at = view::Placement { x: tx as i64, y: ty as i64, w: t.w as f64, h: t.h as f64 };
                let clip = c.clip().intersect(Rect::new(tx, ty, t.w as i32, t.h as i32));
                render::draw(c.px, w, h, clip, &Level { px: t, scale: 1.0 }, at, 1.0, colors.panel, 1);
            }
            if i == focus {
                let o = ring + ring_gap;
                c.frame(Rect::new(r.x - o, r.y - o, r.w + o * 2, r.h + o * 2), ring, colors.accent);
            }
        }
        // The caption bar: the focused tile's name, which the ring alone wouldn't say.
        let bar = Rect::new(0, layout.view_h, w, h - layout.view_h);
        c.set_clip(damage);
        c.fill(bar, colors.panel);
        let caption = format!("{} ({} of {})", self.files.get(focus).map(|p| Self::name_of(p)).unwrap_or_default(), focus + 1, self.files.len());
        if let Some(t) = self.text.as_mut() {
            let y = bar.y + ((bar.h as f32 + t.ascent - t.descent) / 2.0) as i32;
            let m = ui::px(ui::MARGIN, scale);
            t.draw_fitted(&mut c, &caption, m as f32, y, (w - m * 2) as f32, colors.foreground);
        }
    }

    fn paint_overlays(&mut self, damage: Rect) {
        let (w, h) = (self.win.0 as i32, self.win.1 as i32);
        let colors = self.colors;
        let scale = self.scale;
        let info = self.show_info.then(|| self.info_rows());
        let help: Option<Vec<(String, String)>> = self.show_help.then(|| ui::KEYS.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect());
        let toast = self.toast.as_ref().map(|(m, _)| m.clone());
        let grid = self.grid.is_some();
        let Some(t) = self.text.as_mut() else { return };
        let mut c = Canvas::new(&mut self.frame, w, h);
        c.set_clip(damage);
        let mut rects = Vec::new();
        if let Some(rows) = info {
            rects.push(ui::draw_rows(&mut c, t, &colors, scale, "Picture info", &rows, Anchor::TopRight).0);
        }
        if let Some(rows) = help {
            rects.push(ui::draw_rows(&mut c, t, &colors, scale, "Keys", &rows, Anchor::Centre).0);
        }
        if let Some(msg) = toast {
            // Above the grid's caption bar when the grid is open.
            let above = if grid { GridLayout::new(w, h, scale).view_h } else { h };
            rects.push(ui::draw_toast(&mut c, t, &colors, scale, &msg, above));
        }
        self.overlay_rects = rects;
    }

    // Accessibility.

    pub fn snapshot_tree(&mut self) -> accesskit::TreeUpdate {
        let title = self.window_title();
        let picture = match self.current() {
            _ if self.files.is_empty() => "No pictures left".to_string(),
            _ if self.media.is_some() => self.media_label().unwrap_or_default(),
            Some(p) if p.error.is_some() => format!("{}, {} of {}, can't be shown: {}", self.name(), self.cur + 1, self.files.len(), p.error.as_deref().unwrap_or("")),
            Some(p) if p.screen.is_none() => format!("{}, {} of {}, loading", self.name(), self.cur + 1, self.files.len()),
            _ => format!("{}, {} of {}", self.name(), self.cur + 1, self.files.len()),
        };
        let s = self.scale.max(1e-6);
        let bounds = match self.img() {
            Some(img) => {
                let at = self.view.placement(img, self.win);
                accesskit::Rect::new(at.x as f64 / s, at.y as f64 / s, (at.x as f64 + at.w) / s, (at.y as f64 + at.h) / s)
            }
            None => accesskit::Rect::new(0.0, 0.0, self.win.0 as f64 / s, self.win.1 as f64 / s),
        };
        let player = if self.grid.is_none() { self.player_snap() } else { None };
        let video = self.media.as_ref().is_some_and(|m| m.kind == player::Kind::Video);
        let keys = if self.media.is_some() { ui::PLAYER_KEYS } else { ui::KEYS };
        let snap = Snapshot {
            title: &title,
            picture,
            bounds,
            zoom: self.zoom_text(),
            actions: self.viewer_actions(),
            info: self.show_info.then(|| self.info_rows()),
            help: self.show_help.then(|| keys.to_vec()),
            grid: self.grid.as_ref().map(|g| (self.files.iter().map(|p| Self::name_of(p)).collect(), g.focus)),
            status: self.toast.as_ref().map(|(m, _)| m.as_str()),
            // Said once: published in this tree, then gone from the next.
            announce: self.announcement.take().map(|a| (a, self.announce_flip)),
            player,
            video,
            clock: clock::advanced(),
        };
        a11y::tree(&snap)
    }

    /// What the picture node says of the zoom, once the picture shows.
    fn zoom_text(&self) -> Option<String> {
        if self.grid.is_some() || self.media.is_some() || self.current()?.screen.is_none() {
            return None;
        }
        self.img()?;
        Some(format!("Zoom {:.0}%, {}", self.view.zoom * 100.0, if self.zoomed() { "zoomed in" } else { "fitted to the window" }))
    }

    /// The keys with no control of their own, as buttons for a screen reader or an agent:
    /// those the view open now takes. The grid's tiles and the player's bar are controls
    /// already.
    fn viewer_actions(&self) -> Vec<ActionSnap> {
        let (grid, media) = (self.grid.is_some(), self.media.is_some());
        let (files, img) = (!self.files.is_empty(), self.img().is_some());
        let picture = !grid && !media;
        let list = Do::ALL.into_iter().filter_map(|what| {
            let (here, enabled, on) = match what {
                Do::Next | Do::Previous | Do::First | Do::Last => (picture, files, None),
                Do::ZoomIn | Do::ZoomOut | Do::Fit | Do::ActualSize => (picture, img, None),
                Do::MoveLeft | Do::MoveRight | Do::MoveUp | Do::MoveDown => (picture, self.zoomed(), None),
                Do::PlayAnimation => {
                    let moves = self.current().is_some_and(|p| p.anim.is_some());
                    (picture, moves, Some(moves && self.playing))
                }
                Do::Grid => (true, true, Some(grid)),
                Do::Info => (picture, true, Some(self.show_info)),
                Do::Copy => (true, files, None),
                Do::Trash => (!grid, files, None),
                Do::PutBack => (true, !self.trashed.is_empty(), None),
                Do::SayPosition => (media && !grid, true, None),
                Do::Keys => (true, true, Some(self.show_help)),
                Do::Back | Do::Quit => (true, true, None),
            };
            here.then_some(ActionSnap { what, enabled, on })
        });
        list.collect()
    }

    /// Does what the key does.
    fn perform(&mut self, what: Do) {
        // As any key does over a video.
        self.poke_controls(clock::now());
        match what {
            Do::Next => self.step(1, false),
            Do::Previous => self.step(-1, false),
            Do::First => self.go(0),
            Do::Last => self.go_last(),
            // About the middle: the pointer has no part in this.
            Do::ZoomIn => self.zoom_by(view::STEP, None),
            Do::ZoomOut => self.zoom_by(1.0 / view::STEP, None),
            Do::Fit => self.fit(),
            Do::ActualSize => self.actual_size(),
            Do::MoveLeft => self.pan_step(-1.0, 0.0),
            Do::MoveRight => self.pan_step(1.0, 0.0),
            Do::MoveUp => self.pan_step(0.0, -1.0),
            Do::MoveDown => self.pan_step(0.0, 1.0),
            Do::PlayAnimation => self.toggle_play(),
            Do::Grid => self.toggle_grid(),
            Do::Info => self.toggle_info(),
            Do::Copy => self.copy_asked = true,
            Do::Trash => self.trash_current(),
            Do::PutBack => self.undo_trash(),
            Do::SayPosition => self.say_position(),
            Do::Keys => self.toggle_help(),
            Do::Back if self.grid.is_some() => self.toggle_grid(),
            Do::Back if self.fullscreen && !(self.show_help || self.show_info) => self.toggle_fullscreen = true,
            Do::Back => self.back_out(),
            Do::Quit => self.quit = true,
        }
    }

    /// Copies if an action asked for it: `copy` needs the Wayland connection.
    pub fn copy_if_asked(&mut self, wl: &mut Wl) {
        if std::mem::take(&mut self.copy_asked) {
            self.copy(wl);
        }
    }

    pub fn a11y_action(&mut self, req: accesskit::ActionRequest) {
        if self.player_action(&req) {
            return;
        }
        if req.target_node == a11y::CLOCK {
            if let (accesskit::Action::SetValue, Some(accesskit::ActionData::NumericValue(secs))) = (req.action, &req.data) {
                clock::advance_to(*secs);
                self.a11y_dirty = true;
            }
            return;
        }
        if let Some(what) = Do::from_id(req.target_node) {
            // Only what's offered now: a press can come just after the view changed.
            if req.action == accesskit::Action::Click && self.viewer_actions().iter().any(|a| a.what == what && a.enabled) {
                self.perform(what);
            }
            return;
        }
        let Some(i) = a11y::tile_index(req.target_node) else { return };
        if i >= self.files.len() {
            return;
        }
        match req.action {
            accesskit::Action::Click => self.open_from_grid(i),
            accesskit::Action::Focus => {
                if let Some(g) = &mut self.grid {
                    g.focus = i;
                    let layout = GridLayout::new(self.win.0 as i32, self.win.1 as i32, self.scale);
                    g.scroll = layout.scroll_to(i, g.scroll, self.files.len());
                    self.all();
                    self.a11y_dirty = true;
                }
            }
            _ => {}
        }
    }
}

/// Whether holding a key repeats it: moving between pictures, zooming and panning do.
/// Everything else acts once per press, Delete and the Ctrl keys above all, and the
/// toggles, which would flicker.
pub fn key_repeats(sym: u32, mods: Mods) -> bool {
    if mods.ctrl || mods.alt || mods.logo {
        return false;
    }
    matches!(
        sym,
        k::KEY_Right
            | k::KEY_Left
            | k::KEY_Up
            | k::KEY_Down
            | k::KEY_Page_Down
            | k::KEY_Page_Up
            | k::KEY_KP_Page_Down
            | k::KEY_KP_Page_Up
            | k::KEY_n
            | k::KEY_p
            | k::KEY_plus
            | k::KEY_equal
            | k::KEY_KP_Add
            | k::KEY_minus
            | k::KEY_KP_Subtract
    )
}

pub fn human_bytes(b: u64) -> String {
    let units = ["bytes", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut u = 0;
    while v >= 1000.0 && u < units.len() - 1 {
        v /= 1000.0;
        u += 1;
    }
    if u == 0 { format!("{b} bytes") } else { format!("{v:.1} {}", units[u]) }
}

pub fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(files: &[&str]) -> App {
        let files: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
        let mut a = App::new(files, 0, crate::theme::builtin(true), Loader::new(1), 1);
        a.resize(400, 300, 1.0);
        a
    }

    #[test]
    fn a_full_size_copy_too_big_keeps_the_screen_copy_and_says_why() {
        let mut a = app(&["/nowhere/huge.jpg"]);
        let path = PathBuf::from("/nowhere/huge.jpg");
        let e = a.pictures.entry(path.clone()).or_default();
        e.info = Some(Info { width: 65535, height: 65535, ..Default::default() });
        e.screen = Some(Pixels::new(300, 300, true).unwrap());
        e.zoom_asked = true;
        a.view.set_zoom(1.0, (65535, 65535), a.win);
        let msg = "at 65535 \u{d7} 65535 it's bigger than Alias View's limit of 268 megapixels".to_string();
        a.done(Done { job: Job { path: path.clone(), kind: Kind::Zoom, want: Want::Full }, result: Err(msg) });
        let e = &a.pictures[&path];
        assert!(e.screen.is_some() && e.error.is_none(), "the screen copy stays");
        assert!(a.toast.as_ref().is_some_and(|(t, _)| t.contains("limit")), "{:?}", a.toast);
        // Still zoomed in, so it isn't asked for again over and over.
        a.ask_current();
        assert!(a.pictures[&path].zoom_asked && a.pictures[&path].zoom.is_none());
    }

    #[test]
    fn an_animation_waiting_for_a_frame_or_ended_sets_no_deadline() {
        let mut a = app(&["/nowhere/moving.gif"]);
        let path = PathBuf::from("/nowhere/moving.gif");
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let e = a.pictures.entry(path.clone()).or_default();
        e.info = Some(Info { width: 10, height: 10, animated: true, ..Default::default() });
        e.screen = Some(Pixels::new(10, 10, true).unwrap());
        e.anim = Some(Player::from_channel(rx, Duration::from_millis(10)));
        let t0 = Instant::now();
        a.anim_due = Some(t0);
        // Due, but the frame isn't decoded: a deadline in the past would spin the loop.
        a.animate(t0);
        assert_eq!(a.next_deadline(true), None);
        tx.send(crate::decode::anim::Frame { pixels: Pixels::new(10, 10, true).unwrap(), delay: Duration::from_millis(50) }).unwrap();
        a.animate(t0);
        assert_eq!(a.next_deadline(true), Some(t0 + Duration::from_millis(50)));
        // The frame thread has finished: the timer stops instead of firing forever.
        drop(tx);
        let later = t0 + Duration::from_millis(60);
        a.animate(later);
        assert_eq!(a.next_deadline(true), None);
        assert!(a.pictures[&path].anim.is_none() && a.pictures[&path].screen.is_some());
    }

    #[test]
    fn a_pan_moves_what_is_drawn_and_matches_drawing_it_all() {
        let mut a = app(&["/nowhere/big.jpg"]);
        let path = PathBuf::from("/nowhere/big.jpg");
        let mut screen = Pixels::new(300, 300, true).unwrap();
        for (i, p) in screen.px.iter_mut().enumerate() {
            *p = crate::pixels::argb(255, (i % 300) as u32 * 255 / 300, (i / 300) as u32 * 255 / 300, (i * 7 % 256) as u32);
        }
        let e = a.pictures.entry(path.clone()).or_default();
        e.info = Some(Info { width: 600, height: 600, ..Default::default() });
        e.screen = Some(screen);
        // Zoomed in on the screen copy, enlarged: a pan has room to move.
        e.zoom_asked = true;
        a.view.set_zoom(1.0, (600, 600), a.win);
        a.all();
        a.paint();
        a.view.pan(-37.0, 21.0, (600, 600), a.win);
        a.after_view_change();
        assert!(a.drawn.is_some(), "the pan keeps what's drawn, for moving");
        a.paint();
        let moved = a.frame.clone();
        a.all();
        a.paint();
        assert!(moved == a.frame, "moving and filling in differs from drawing it all");
        // A toast that goes as the picture pans isn't moved along with it.
        if a.ensure_text().is_some() {
            a.toast("Copied big.jpg");
            a.paint();
            let gone = a.toast.as_ref().unwrap().1;
            a.expire(gone);
            a.view.pan(25.0, -13.0, (600, 600), a.win);
            a.after_view_change();
            a.paint();
            let moved = a.frame.clone();
            a.all();
            a.paint();
            assert!(moved == a.frame, "a toast's pixels were left behind");
        }
    }

    #[test]
    fn next_and_previous_go_round_on_a_press_and_stop_when_held() {
        let mut a = app(&["/nowhere/a.jpg", "/nowhere/b.jpg", "/nowhere/c.jpg"]);
        let toast = |a: &App| a.toast.as_ref().map(|(t, _)| t.clone());
        a.step(-1, true);
        assert_eq!((a.cur, toast(&a).as_deref()), (0, Some("This is the first picture")), "held Left stops at the first picture");
        a.step(-1, false);
        assert_eq!((a.cur, toast(&a).as_deref()), (2, Some("Back to the last picture")));
        a.step(1, true);
        assert_eq!((a.cur, toast(&a).as_deref()), (2, Some("This is the last picture")), "held Right stops at the last picture");
        a.step(1, false);
        assert_eq!((a.cur, toast(&a).as_deref()), (0, Some("Back to the first picture")));
        // The last picture is the first one's neighbour, so going round doesn't wait.
        assert!(a.neighbours().contains(&2) && a.neighbours().contains(&1));
        // Held there, the same toast is kept up, not drawn again each repeat.
        a.toast = Some(("Back to the first picture".into(), Instant::now()));
        a.step(-1, true);
        a.damage = Rect::default();
        a.a11y_dirty = false;
        a.step(-1, true);
        assert!(a.damage.is_empty() && !a.a11y_dirty, "a repeated toast redrew the window");
        let mut one = app(&["/nowhere/only.jpg"]);
        one.step(1, false);
        assert_eq!((one.cur, toast(&one).as_deref()), (0, Some("This is the only picture")), "one picture has nowhere to go");
        // A second press with the same words is said again: two wraps in a two-picture
        // folder, or a second Right on the only picture, aren't met with silence.
        one.a11y_dirty = false;
        one.step(1, false);
        assert!(one.a11y_dirty, "a second press wasn't announced");
        let mut two = app(&["/nowhere/a.jpg", "/nowhere/b.jpg"]);
        two.step(1, false);
        two.step(1, false);
        assert_eq!((two.cur, toast(&two).as_deref()), (0, Some("Back to the first picture")));
        two.a11y_dirty = false;
        two.step(1, false);
        two.step(1, false);
        assert!(two.a11y_dirty, "the second wrap wasn't announced");
    }

    /// Presses a node as a screen reader or an agent does.
    fn press(a: &mut App, id: accesskit::NodeId) {
        a.a11y_action(accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: id, data: None });
    }

    /// What the tree offers: each button that can be pressed, by name.
    fn offered(a: &mut App) -> Vec<(String, accesskit::NodeId)> {
        let t = a.snapshot_tree();
        t.nodes.iter().filter(|(_, n)| n.supports_action(accesskit::Action::Click) && !n.is_disabled()).filter_map(|(id, n)| Some((n.label()?.to_string(), *id))).collect()
    }

    /// A viewer on the first of three pictures, 600x600 in a 400x300 window, shown.
    fn showing() -> App {
        let mut a = app(&["/nowhere/a.png", "/nowhere/b.png", "/nowhere/c.png"]);
        for f in a.files.clone() {
            let e = a.pictures.entry(f).or_default();
            e.info = Some(Info { width: 600, height: 600, ..Default::default() });
            e.screen = Some(Pixels::new(300, 300, true).unwrap());
            e.zoom_asked = true;
        }
        a.fit();
        a
    }

    /// Every row of both key lists, with what in the tree does the same. A new key fails
    /// this until it's here, and what's here has to be in the tree.
    #[test]
    fn every_key_in_the_lists_has_an_action_in_the_tree() {
        let picture: &[(&str, &[&str])] = &[
            ("Right, PgDn, n", &["Next picture"]),
            ("Left, PgUp, p", &["Previous picture"]),
            ("Home, End", &["First picture", "Last picture"]),
            ("+, -, wheel", &["Zoom in", "Zoom out"]),
            ("0, 1", &["Fit to the window", "Actual size"]),
            ("Arrows, drag", &["Move left", "Move right", "Move up", "Move down"]),
            ("Space", &["Play animation"]),
            ("g, Enter", &["Folder grid"]),
            ("i", &["Picture info"]),
            ("Ctrl+C", &["Copy"]),
            ("Delete, Ctrl+Z", &["Move to the Trash", "Put back from the Trash"]),
            ("?", &["Keys"]),
            ("Esc, q", &["Back out", "Quit"]),
        ];
        assert_eq!(picture.iter().map(|r| r.0).collect::<Vec<_>>(), ui::KEYS.iter().map(|r| r.0).collect::<Vec<_>>());
        let mut a = showing();
        // Everything applies: zoomed in, animated, and something trashed.
        a.actual_size();
        let (_tx, rx) = std::sync::mpsc::sync_channel(1);
        a.pictures.get_mut(Path::new("/nowhere/a.png")).unwrap().anim = Some(Player::from_channel(rx, Duration::from_millis(10)));
        let gone = PathBuf::from("/nowhere/gone.png");
        a.trashed.push((Trashed { original: gone.clone(), back_to: gone.clone(), file: gone.clone(), info: gone }, 0));
        let names: Vec<_> = offered(&mut a).into_iter().map(|(n, _)| n).collect();
        for (key, actions) in picture {
            for want in *actions {
                assert!(names.iter().any(|n| n == want), "{key}: no {want} in {names:?}");
            }
        }
        // Enter, in the grid: each tile opens.
        press(&mut a, Do::Grid.id());
        assert!(offered(&mut a).iter().any(|(_, id)| *id == a11y::tile_id(2)));

        // A slider's value does what its keys do.
        let player: &[(&str, &[&str])] = &[
            ("Space, k", &["Play"]),
            ("Left, Right", &["Position"]),
            ("Up, Down", &["Volume"]),
            ("m", &["Mute"]),
            ("f, double-click", &["Full screen"]),
            ("n, PgDn / p, PgUp", &["Next: b.mp4", "Previous: b.mp4"]),
            ("Home", &["Position"]),
            ("t", &["Say the position"]),
            ("Tab", &["Play", "Position"]),
            ("?", &["Keys"]),
            ("Esc, q", &["Back out", "Quit"]),
        ];
        assert_eq!(player.iter().map(|r| r.0).collect::<Vec<_>>(), ui::PLAYER_KEYS.iter().map(|r| r.0).collect::<Vec<_>>());
        let mut a = app(&["/nowhere/a.mp4", "/nowhere/b.mp4"]);
        // The smallest window: the whole bar still fits it.
        a.resize(crate::tokens::size::MIN_WINDOW_WIDTH as u32, crate::tokens::size::MIN_WINDOW_HEIGHT as u32, 1.0);
        a.media = Some(Media::failed("/nowhere/a.mp4".into(), player::Kind::Video, String::new()));
        let t = a.snapshot_tree();
        for (key, actions) in player {
            for want in *actions {
                let n = t.nodes.iter().map(|(_, n)| n).find(|n| n.label() == Some(want)).unwrap_or_else(|| panic!("{key}: no {want}"));
                let does = if n.role() == accesskit::Role::Slider { accesskit::Action::SetValue } else { accesskit::Action::Click };
                assert!(n.supports_action(does) && !n.is_disabled(), "{key}: {want} can't be pressed");
                assert!(*key != "Tab" || n.supports_action(accesskit::Action::Focus));
            }
        }
    }

    #[test]
    fn each_action_does_what_its_key_does() {
        let mut a = showing();
        let mut go = |what: Do, cur: usize| {
            press(&mut a, what.id());
            assert_eq!(a.cur, cur, "{what:?}");
        };
        go(Do::Next, 1);
        go(Do::Previous, 0);
        go(Do::Last, 2);
        go(Do::First, 0);
        let mut a = showing();
        press(&mut a, Do::ZoomIn.id());
        assert!((a.view.zoom - 0.5 * view::STEP).abs() < 1e-9, "{}", a.view.zoom);
        press(&mut a, Do::ZoomOut.id());
        assert!(a.view.fit);
        press(&mut a, Do::ActualSize.id());
        assert_eq!(a.view.zoom, 1.0);
        for (what, back, dx, dy) in [(Do::MoveRight, Do::MoveLeft, 1.0, 0.0), (Do::MoveDown, Do::MoveUp, 0.0, 1.0)] {
            press(&mut a, what.id());
            assert_eq!((a.view.cx > 300.0, a.view.cy > 300.0), (dx > 0.0, dy > 0.0), "{what:?}");
            press(&mut a, back.id());
            assert_eq!((a.view.cx, a.view.cy), (300.0, 300.0), "{back:?}");
        }
        press(&mut a, Do::Fit.id());
        assert!(a.view.fit);
        for panel in [Do::Info, Do::Keys] {
            let on = |a: &mut App| a.snapshot_tree().nodes.iter().find(|(id, _)| *id == panel.id()).unwrap().1.toggled();
            let open = |a: &App| if panel == Do::Info { a.show_info } else { a.show_help };
            press(&mut a, panel.id());
            assert!(open(&a) && on(&mut a) == Some(accesskit::Toggled::True), "{panel:?}");
            press(&mut a, panel.id());
            assert!(!open(&a) && on(&mut a) == Some(accesskit::Toggled::False), "{panel:?}");
        }
        press(&mut a, Do::Copy.id());
        assert!(a.copy_asked, "the loop copies next, with the Wayland connection");
        // Back out closes a panel, then the zoom, then the viewer, and in the grid the grid.
        press(&mut a, Do::Keys.id());
        press(&mut a, Do::ActualSize.id());
        press(&mut a, Do::Back.id());
        assert!(!a.show_help && a.view.zoom == 1.0);
        press(&mut a, Do::Back.id());
        assert!(a.view.fit && !a.quit);
        press(&mut a, Do::Grid.id());
        assert!(a.grid.is_some());
        press(&mut a, Do::Back.id());
        assert!(a.grid.is_none() && !a.quit);
        press(&mut a, Do::Back.id());
        assert!(a.quit);
        let mut a = showing();
        press(&mut a, Do::Quit.id());
        assert!(a.quit);
    }

    #[test]
    fn an_action_that_would_do_nothing_is_there_but_disabled() {
        let mut a = showing();
        let names = |a: &mut App| offered(a).into_iter().map(|(n, _)| n).collect::<Vec<_>>();
        for off in ["Move left", "Play animation", "Put back from the Trash"] {
            assert!(!names(&mut a).iter().any(|n| n == off), "{off}");
        }
        let t = a.snapshot_tree();
        assert!(t.nodes.iter().any(|(id, n)| *id == Do::MoveLeft.id() && n.is_disabled() && n.supports_action(accesskit::Action::Click)));
        // Nor does a press that arrives anyway do anything.
        press(&mut a, Do::Grid.id());
        press(&mut a, Do::Next.id());
        press(&mut a, Do::Trash.id());
        assert!(a.cur == 0 && a.files.len() == 3 && a.grid.is_some(), "the grid doesn't take those keys");
        // Nothing left: only what still makes sense.
        let mut a = app(&[]);
        assert_eq!(names(&mut a), ["Folder grid", "Picture info", "Keys", "Back out", "Quit"]);
    }

    #[test]
    fn the_picture_says_how_far_its_zoomed() {
        let mut a = showing();
        let says = |a: &mut App| a.snapshot_tree().nodes.iter().find(|(id, _)| *id == a11y::PICTURE).unwrap().1.description().map(str::to_string);
        assert_eq!(says(&mut a).as_deref(), Some("Zoom 50%, fitted to the window"));
        a.actual_size();
        assert_eq!(says(&mut a).as_deref(), Some("Zoom 100%, zoomed in"));
        a.fit();
        a.a11y_dirty = false;
        a.resize(200, 150, 1.0);
        assert!(a.a11y_dirty, "a new size is a new zoom");
        assert_eq!(says(&mut a).as_deref(), Some("Zoom 25%, fitted to the window"));
        let mut loading = app(&["/nowhere/a.png"]);
        assert_eq!(says(&mut loading), None);
    }

    #[test]
    fn only_moving_zooming_and_panning_repeat() {
        let none = Mods::default();
        let ctrl = Mods { ctrl: true, ..Default::default() };
        for sym in [k::KEY_Right, k::KEY_Left, k::KEY_Up, k::KEY_Down, k::KEY_Page_Down, k::KEY_n, k::KEY_plus, k::KEY_minus, k::KEY_KP_Add] {
            assert!(key_repeats(sym, none), "{sym:#x}");
        }
        for sym in [k::KEY_Delete, k::KEY_KP_Delete, k::KEY_g, k::KEY_i, k::KEY_space, k::KEY_question, k::KEY_Escape, k::KEY_q, k::KEY_Return, k::KEY_0, k::KEY_1] {
            assert!(!key_repeats(sym, none), "{sym:#x}");
        }
        for sym in [k::KEY_z, k::KEY_c, k::KEY_Right] {
            assert!(!key_repeats(sym, ctrl), "Ctrl {sym:#x}");
        }
    }

    #[test]
    fn sizes_read_like_a_file_manager() {
        assert_eq!(human_bytes(7_731_556), "7.7 MB");
        assert_eq!(human_bytes(999), "999 bytes");
        assert_eq!(group_digits(7_731_556), "7,731,556");
        assert_eq!(group_digits(12), "12");
    }
}
