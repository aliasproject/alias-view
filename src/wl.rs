//! The Wayland connection: one window, input, shared-memory buffers, the clipboard.
//! Gannet's approach, cut down to what a media viewer needs. Painting happens only on
//! request, paced by frame callbacks, and nothing here runs unless the compositor or
//! the app has something to say.
//!
//! Buffers are memfds written with `pwrite` rather than mapped, so this file needs no
//! unsafe code: the copy costs about a millisecond for a full window.
//!
//! A video or a song's cover art is a subsurface above the window, showing the playback
//! helper's dmabufs through `linux-dmabuf` (src/player/gpu.rs): the frames never pass
//! through this process.

use std::collections::VecDeque;
use std::fs::File;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::sync::Arc;

use rustix::fs::{MemfdFlags, ftruncate, memfd_create};
use rustix::time::{Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec, timerfd_create, timerfd_settime};
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer, wl_data_source, wl_keyboard, wl_output, wl_pointer, wl_region, wl_registry, wl_seat, wl_shm,
    wl_shm_pool, wl_subcompositor, wl_subsurface, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, event_created_child};
use wayland_protocols::wp::cursor_shape::v1::client::{wp_cursor_shape_device_v1 as cursor_dev, wp_cursor_shape_manager_v1 as cursor_mgr};
use wayland_protocols::wp::fractional_scale::v1::client::{wp_fractional_scale_manager_v1 as frac_mgr, wp_fractional_scale_v1 as frac};
use wayland_protocols::wp::idle_inhibit::zv1::client::{zwp_idle_inhibit_manager_v1 as idle_mgr, zwp_idle_inhibitor_v1 as idle};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{zwp_linux_buffer_params_v1 as dmabuf_params, zwp_linux_dmabuf_feedback_v1 as dmabuf_feedback, zwp_linux_dmabuf_v1 as dmabuf};
use wayland_protocols::wp::pointer_gestures::zv1::client::{zwp_pointer_gesture_pinch_v1 as pinch, zwp_pointer_gestures_v1 as gestures};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols::xdg::decoration::zv1::client::{zxdg_decoration_manager_v1 as deco_mgr, zxdg_toplevel_decoration_v1 as deco};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1 as xout_mgr, zxdg_output_v1 as xout};
use xkbcommon::xkb;

use crate::canvas::Rect;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub logo: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cursor {
    Default,
    Grab,
    Grabbing,
    Pointer,
}

#[derive(Debug)]
pub enum Input {
    Key {
        keysym: u32,
        utf8: String,
        mods: Mods,
        /// Sent by the key repeat timer, not a new press.
        repeat: bool,
    },
    Move {
        x: f64,
        y: f64,
    },
    Leave,
    /// Linux button code, like BTN_LEFT.
    Button {
        button: u32,
        pressed: bool,
    },
    /// Positive scrolls down. `lines` for a wheel, `pixels` for a touchpad, in logical units.
    Scroll {
        lines: f64,
        pixels: f64,
        dx: f64,
    },
    /// A touchpad pinch: the scale since the last event, about the pointer.
    Pinch {
        factor: f64,
    },
    Resized,
    Close,
    Focus(bool),
    /// The compositor is done with a video buffer: the helper may draw into it again.
    VideoReleased(usize),
}

/// How many video buffers the helper keeps in turn (`gpu_helper::SLOTS`).
pub const VIDEO_SLOTS: usize = alias_playback::gpu_helper::SLOTS;

/// A video buffer's layout, as the helper describes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoBuffer {
    pub width: u32,
    pub height: u32,
    pub fourcc: u32,
    pub modifier: u64,
    pub stride: u32,
    pub offset: u32,
}

/// The subsurface a video or cover art is shown in, above the window's own surface.
struct VideoLayer {
    surface: wl_surface::WlSurface,
    sub: wl_subsurface::WlSubsurface,
    viewport: Option<wp_viewport::WpViewport>,
    buffers: [Option<(wl_buffer::WlBuffer, VideoBuffer)>; VIDEO_SLOTS],
    /// Where it sits, in logical px, and the buffer on it.
    place: Option<(i32, i32, i32, i32)>,
    shown: Option<usize>,
    /// Buffers replaced while on screen, destroyed when let go, or with the layer.
    retired: Vec<wl_buffer::WlBuffer>,
}

/// The player's controls, toasts and panels: a subsurface above the video, in premultiplied
/// ARGB, clear where nothing is drawn, and unmapped when there's nothing to show, so a
/// playing video with the bar hidden is the only thing over the window.
struct Overlay {
    surface: wl_surface::WlSurface,
    sub: wl_subsurface::WlSubsurface,
    viewport: Option<wp_viewport::WpViewport>,
    buffers: Vec<Buffer>,
    pending_damage: Rect,
    mapped: bool,
}

/// A video buffer's slot, as its `wl_buffer`'s data.
pub struct VideoSlot(usize);

/// Makes the clipboard's data when another program asks for it, on a thread of its
/// own: a picture is only encoded as PNG if something pastes it.
pub type Producer = Arc<dyn Fn() -> Option<Arc<Vec<u8>>> + Send + Sync>;

/// What we offer on the clipboard, by MIME type.
pub struct Offer {
    pub mimes: Vec<(String, Producer)>,
}

struct Buffer {
    wl: wl_buffer::WlBuffer,
    file: File,
    w: i32,
    h: i32,
    busy: bool,
    /// Everything changed since this buffer last held the current picture.
    stale: Rect,
    retired: bool,
    id: u32,
}

/// An output as the compositor describes it.
#[derive(Clone, Debug, Default)]
pub struct Output {
    pub name: u32,
    pub mode: (i32, i32),
    pub scale: i32,
    /// Turned a quarter either way, so the mode, which is the panel's own, has width and
    /// height the other way round from the desktop.
    pub turned: bool,
    /// Logical size from xdg-output, which includes fractional scaling and the turn.
    pub logical: Option<(i32, i32)>,
    wl: Option<wl_output::WlOutput>,
    xdg: bool,
}

impl Output {
    /// Logical size and the scale it implies.
    pub fn logical_and_scale(&self) -> ((i32, i32), f64) {
        let mode = if self.turned { (self.mode.1, self.mode.0) } else { self.mode };
        match self.logical {
            Some((w, h)) if w > 0 && h > 0 && mode.0 > 0 => ((w, h), mode.0 as f64 / w as f64),
            _ => {
                let s = self.scale.max(1);
                ((mode.0 / s, mode.1 / s), s as f64)
            }
        }
    }
}

pub struct State {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    wm_base: Option<xdg_wm_base::XdgWmBase>,
    seat: Option<wl_seat::WlSeat>,
    viewporter: Option<wp_viewporter::WpViewporter>,
    frac_manager: Option<frac_mgr::WpFractionalScaleManagerV1>,
    cursor_manager: Option<cursor_mgr::WpCursorShapeManagerV1>,
    data_manager: Option<wl_data_device_manager::WlDataDeviceManager>,
    deco_manager: Option<deco_mgr::ZxdgDecorationManagerV1>,
    xout_manager: Option<xout_mgr::ZxdgOutputManagerV1>,
    gestures: Option<gestures::ZwpPointerGesturesV1>,
    subcompositor: Option<wl_subcompositor::WlSubcompositor>,
    dmabuf: Option<dmabuf::ZwpLinuxDmabufV1>,
    idle_manager: Option<idle_mgr::ZwpIdleInhibitManagerV1>,
    /// Held while a video plays, so the screen stays awake (as mpv's does).
    idle_inhibitor: Option<idle::ZwpIdleInhibitorV1>,
    /// The compositor's main graphics device (`dev_t`), from dmabuf feedback.
    main_device: Option<u64>,
    /// The dmabuf formats and modifiers the compositor takes, so a buffer it would refuse
    /// (a protocol error that would close the window) is refused here first.
    dmabuf_formats: std::collections::HashSet<(u32, u64)>,
    video: Option<VideoLayer>,
    overlay: Option<Overlay>,
    /// In full screen, as the compositor last said.
    pub fullscreen: bool,
    pending_fullscreen: bool,
    pub outputs: Vec<Output>,
    /// The output the window is on, once the compositor says.
    pub entered: Option<u32>,

    surface: Option<wl_surface::WlSurface>,
    xdg_surface: Option<xdg_surface::XdgSurface>,
    toplevel: Option<xdg_toplevel::XdgToplevel>,
    viewport: Option<wp_viewport::WpViewport>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    pinch: Option<pinch::ZwpPointerGesturePinchV1>,
    pinch_scale: f64,
    cursor_device: Option<cursor_dev::WpCursorShapeDeviceV1>,
    data_device: Option<wl_data_device::WlDataDevice>,

    /// Logical size.
    pub width: i32,
    pub height: i32,
    pending_size: Option<(i32, i32)>,
    pub configured: bool,
    needs_commit: bool,
    /// In 120ths, as the fractional scale protocol has it.
    pub scale120: u32,
    integer_scale: i32,
    /// The compositor has told us the scale, rather than us guessing from the output.
    pub scale_known: bool,

    buffers: Vec<Buffer>,
    pending_damage: Rect,
    next_buffer_id: u32,
    frame_pending: bool,

    pub inputs: VecDeque<Input>,

    xkb_ctx: xkb::Context,
    xkb_state: Option<xkb::State>,
    repeat_delay: i32,
    repeat_rate: i32,
    repeat_key: Option<u32>,
    repeat_timer: Option<OwnedFd>,

    pointer_serial: u32,
    /// The last input serial, which the clipboard wants as proof of a user action.
    input_serial: u32,
    axis_lines: f64,
    axis_pixels: f64,
    axis_dx: f64,

    source: Option<wl_data_source::WlDataSource>,
    offer: Option<Arc<Offer>>,
    cursor_now: Cursor,
    /// The pointer is hidden over the window (a video playing with its bar hidden).
    cursor_hidden: bool,
}

pub struct Wl {
    pub conn: Connection,
    pub queue: EventQueue<State>,
    pub qh: QueueHandle<State>,
    pub state: State,
}

impl Wl {
    /// Connects and learns the outputs, without a window yet, so the window's size can
    /// come from the output. `Err` has a message for the terminal.
    pub fn connect() -> Result<Self, String> {
        let conn = Connection::connect_to_env().map_err(|e| format!("can't connect to a Wayland compositor: {e}"))?;
        let mut queue = conn.new_event_queue();
        let qh = queue.handle();
        let _registry = conn.display().get_registry(&qh, ());
        let mut state = State {
            compositor: None,
            shm: None,
            wm_base: None,
            seat: None,
            viewporter: None,
            frac_manager: None,
            cursor_manager: None,
            data_manager: None,
            deco_manager: None,
            xout_manager: None,
            gestures: None,
            subcompositor: None,
            dmabuf: None,
            idle_manager: None,
            idle_inhibitor: None,
            main_device: None,
            dmabuf_formats: Default::default(),
            video: None,
            overlay: None,
            fullscreen: false,
            pending_fullscreen: false,
            outputs: Vec::new(),
            entered: None,
            surface: None,
            xdg_surface: None,
            toplevel: None,
            viewport: None,
            keyboard: None,
            pointer: None,
            pinch: None,
            pinch_scale: 1.0,
            cursor_device: None,
            data_device: None,
            width: 0,
            height: 0,
            pending_size: None,
            configured: false,
            needs_commit: false,
            scale120: 120,
            integer_scale: 1,
            scale_known: false,
            buffers: Vec::new(),
            pending_damage: Rect::default(),
            next_buffer_id: 0,
            frame_pending: false,
            inputs: VecDeque::new(),
            xkb_ctx: xkb::Context::new(xkb::CONTEXT_NO_FLAGS),
            xkb_state: None,
            repeat_delay: 400,
            repeat_rate: 30,
            repeat_key: None,
            repeat_timer: timerfd_create(TimerfdClockId::Monotonic, TimerfdFlags::CLOEXEC | TimerfdFlags::NONBLOCK).ok(),
            pointer_serial: 0,
            input_serial: 0,
            axis_lines: 0.0,
            axis_pixels: 0.0,
            axis_dx: 0.0,
            source: None,
            offer: None,
            cursor_now: Cursor::Default,
            cursor_hidden: false,
        };
        // One round trip binds the globals, the second brings the outputs' modes.
        queue.roundtrip(&mut state).map_err(|e| format!("Wayland: {e}"))?;
        state.compositor.as_ref().ok_or("the compositor lacks wl_compositor")?;
        state.wm_base.as_ref().ok_or("the compositor lacks xdg_wm_base")?;
        state.shm.as_ref().ok_or("the compositor lacks wl_shm")?;
        if let Some(m) = state.xout_manager.clone() {
            for o in state.outputs.iter_mut().filter(|o| !o.xdg) {
                if let Some(w) = &o.wl {
                    m.get_xdg_output(w, &qh, o.name);
                    o.xdg = true;
                }
            }
        }
        queue.roundtrip(&mut state).map_err(|e| format!("Wayland: {e}"))?;
        Ok(Self { conn, queue, qh, state })
    }

    /// The output a new window will most likely land on. Compositors put it on the
    /// focused one, which no protocol names, so this is a guess the `enter` event corrects.
    pub fn likely_output(&self) -> Option<Output> {
        let s = &self.state;
        s.entered.and_then(|n| s.outputs.iter().find(|o| o.name == n)).or(s.outputs.first()).cloned()
    }

    /// Opens the window at a logical size. `fixed` asks for a floating window, the way
    /// compositors read a window whose minimum and maximum sizes match; `unfix` lifts it.
    pub fn open(&mut self, title: &str, app_id: &str, w: i32, h: i32, scale_guess: f64) {
        let qh = self.qh.clone();
        let s = &mut self.state;
        let compositor = s.compositor.clone().expect("checked in connect");
        let wm_base = s.wm_base.clone().expect("checked in connect");
        let surface = compositor.create_surface(&qh, ());
        let xs = wm_base.get_xdg_surface(&surface, &qh, ());
        let top = xs.get_toplevel(&qh, ());
        top.set_title(title.to_string());
        top.set_app_id(app_id.to_string());
        top.set_min_size(w, h);
        top.set_max_size(w, h);
        if let Some(m) = &s.deco_manager {
            m.get_toplevel_decoration(&top, &qh, ()).set_mode(deco::Mode::ServerSide);
        }
        if let (Some(v), Some(f)) = (&s.viewporter, &s.frac_manager) {
            s.viewport = Some(v.get_viewport(&surface, &qh, ()));
            f.get_fractional_scale(&surface, &qh, ());
            s.scale120 = (scale_guess * 120.0).round().max(120.0) as u32;
        } else {
            s.integer_scale = scale_guess.ceil().max(1.0) as i32;
        }
        s.width = w;
        s.height = h;
        surface.commit();
        s.surface = Some(surface);
        s.toplevel = Some(top);
        s.xdg_surface = Some(xs);
        let _ = self.conn.flush();
    }

    /// After the window has mapped: lets the user resize it.
    pub fn unfix_size(&self, min_w: i32, min_h: i32) {
        if let Some(t) = &self.state.toplevel {
            t.set_max_size(0, 0);
            t.set_min_size(min_w, min_h);
        }
    }

    /// Keeps the screen from idling (the screensaver, the lock, the display going off) while
    /// `on`, for as long as the window is visible: the compositor ignores it for a window
    /// out of sight. Without the protocol, idling goes on as before.
    pub fn keep_awake(&mut self, on: bool) {
        if on == self.state.idle_inhibitor.is_some() {
            return;
        }
        if !on {
            if let Some(i) = self.state.idle_inhibitor.take() {
                i.destroy();
            }
        } else if let (Some(m), Some(surface)) = (&self.state.idle_manager, &self.state.surface) {
            self.state.idle_inhibitor = Some(m.create_inhibitor(surface, &self.qh, ()));
        }
    }

    /// Asks for full screen, or back to a window. The compositor's configure says what it did.
    pub fn set_fullscreen(&self, on: bool) {
        if let Some(t) = &self.state.toplevel {
            if on {
                t.set_fullscreen(None);
            } else {
                t.unset_fullscreen();
            }
        }
    }

    /// Whether video can be shown: the compositor takes dmabufs and subsurfaces, and can
    /// scale a surface (viewporter), which places a frame at any window scale.
    pub fn can_show_video(&self) -> bool {
        self.state.dmabuf.is_some() && self.state.subcompositor.is_some() && self.state.viewporter.is_some()
    }

    /// The render node of the card the compositor draws with, when it said which. The
    /// playback helper draws there, so its buffers need no copy to be shown.
    pub fn render_node_path(&self) -> Option<PathBuf> {
        render_node_for(self.state.main_device?)
    }

    /// Makes the video subsurface, above the window and below nothing yet, if there isn't
    /// one. It shows nothing until a frame arrives.
    pub fn video_begin(&mut self) {
        let s = &mut self.state;
        if s.video.is_some() {
            return;
        }
        let (Some(compositor), Some(subs), Some(parent)) = (&s.compositor, &s.subcompositor, &s.surface) else { return };
        let surface = compositor.create_surface(&self.qh, ());
        let sub = subs.get_subsurface(&surface, parent, &self.qh, ());
        // Frames arrive at the video's own pace, not the window's.
        sub.set_desync();
        // Always under the player's controls.
        if let Some(o) = &s.overlay {
            sub.place_below(&o.surface);
        }
        // No input: the window beneath takes the pointer, as it does for a picture.
        let empty = compositor.create_region(&self.qh, ());
        surface.set_input_region(Some(&empty));
        empty.destroy();
        let viewport = s.viewporter.as_ref().map(|v| v.get_viewport(&surface, &self.qh, ()));
        s.video = Some(VideoLayer { surface, sub, viewport, buffers: Default::default(), place: None, shown: None, retired: Vec::new() });
    }

    /// The helper described a buffer and sent its dmabuf: makes the `wl_buffer` for it.
    /// `Err` says why it can't be shown. The helper isn't trusted, and a buffer the
    /// compositor refuses would be a protocol error, closing the window: the format must be
    /// one the compositor listed, and the planes must fit in the dmabuf.
    pub fn video_buffer(&mut self, slot: usize, fd: OwnedFd, b: VideoBuffer) -> Result<(), String> {
        let formats = &self.state.dmabuf_formats;
        let (Some(d), Some(v)) = (&self.state.dmabuf, &mut self.state.video) else { return Err("there's no video surface".into()) };
        if slot >= VIDEO_SLOTS {
            return Err("the player sent a buffer it shouldn't have".into());
        }
        // Only a format and modifier the compositor listed for each other; with no list
        // (it couldn't be read), nothing is taken on trust.
        if !formats.contains(&(b.fourcc, b.modifier)) {
            return Err("the desktop can't show frames in the form the player made them".into());
        }
        let len = rustix::fs::seek(&fd, rustix::fs::SeekFrom::End(0)).unwrap_or(0);
        let needs = u64::from(b.offset) + u64::from(b.stride) * u64::from(b.height);
        if needs > len {
            return Err("the player sent a frame smaller than it said".into());
        }
        let params = d.create_params(&self.qh, ());
        params.add(fd.as_fd(), 0, b.offset, b.stride, (b.modifier >> 32) as u32, b.modifier as u32);
        let wl = params.create_immed(b.width as i32, b.height as i32, b.fourcc, dmabuf_params::Flags::empty(), &self.qh, VideoSlot(slot));
        params.destroy();
        if let Some((old, _)) = v.buffers[slot].replace((wl, b)) {
            // Still on screen: destroyed when the compositor lets it go (see the release).
            if v.shown == Some(slot) {
                v.retired.push(old);
            } else {
                old.destroy();
            }
        }
        if v.shown == Some(slot) {
            v.shown = None;
        }
        Ok(())
    }

    /// Moves the frame on screen to `place`, as when the window changes size while paused.
    pub fn video_place(&mut self, place: (i32, i32, i32, i32)) {
        let Some(v) = &mut self.state.video else { return };
        if v.shown.is_none() || v.place == Some(place) {
            return;
        }
        v.sub.set_position(place.0, place.1);
        if let Some(vp) = &v.viewport {
            vp.set_destination(place.2.max(1), place.3.max(1));
        }
        v.place = Some(place);
        v.surface.commit();
        if let Some(p) = &self.state.surface {
            p.commit();
        }
    }

    /// Shows the frame in `slot` at `place`: x, y, width and height in logical px. Returns
    /// false if the slot has no buffer, so the caller gives it straight back.
    pub fn video_frame(&mut self, slot: usize, place: (i32, i32, i32, i32)) -> bool {
        let Some(v) = &mut self.state.video else { return false };
        let Some((wl, b)) = v.buffers.get(slot).and_then(|b| b.as_ref()) else { return false };
        let moved = v.place != Some(place);
        if moved {
            v.sub.set_position(place.0, place.1);
            if let Some(vp) = &v.viewport {
                vp.set_destination(place.2.max(1), place.3.max(1));
            }
            v.place = Some(place);
        }
        v.surface.attach(Some(wl), 0, 0);
        v.surface.damage_buffer(0, 0, b.width as i32, b.height as i32);
        v.surface.commit();
        v.shown = Some(slot);
        // A subsurface's position takes effect with its parent's next commit.
        if moved && let Some(p) = &self.state.surface {
            p.commit();
        }
        true
    }

    /// Shows the overlay: `frame` is premultiplied ARGB at the window's physical size, and
    /// `damage` what changed since the last call. Maps it if it wasn't.
    pub fn overlay_present(&mut self, frame: &[u32], damage: Rect) {
        let (w, h) = self.physical_size();
        if w <= 0 || h <= 0 || frame.len() < (w * h) as usize {
            return;
        }
        let qh = self.qh.clone();
        if self.state.overlay.is_none() {
            let s = &mut self.state;
            let (Some(compositor), Some(subs), Some(parent)) = (&s.compositor, &s.subcompositor, &s.surface) else { return };
            let surface = compositor.create_surface(&qh, ());
            let sub = subs.get_subsurface(&surface, parent, &qh, ());
            sub.set_desync();
            // Above the video, which was made, or will be, as the parent's other child.
            if let Some(v) = &s.video {
                sub.place_above(&v.surface);
            }
            // The order takes effect with the parent's next commit.
            parent.commit();
            let empty = compositor.create_region(&qh, ());
            surface.set_input_region(Some(&empty));
            empty.destroy();
            let viewport = s.viewporter.as_ref().map(|v| v.get_viewport(&surface, &qh, ()));
            s.overlay = Some(Overlay { surface, sub, viewport, buffers: Vec::new(), pending_damage: Rect::default(), mapped: false });
        }
        let full = Rect::new(0, 0, w, h);
        // A buffer from the overlay's own list: taken out and put back, so the shared
        // buffer code can run with the state borrowed.
        let mut o = self.state.overlay.take().expect("made above");
        std::mem::swap(&mut o.buffers, &mut self.state.buffers);
        let got = self.state.acquire_buffer_as(w, h, wl_shm::Format::Argb8888, &qh);
        std::mem::swap(&mut o.buffers, &mut self.state.buffers);
        let Some(i) = got else {
            self.state.overlay = Some(o);
            return;
        };
        let damage = if o.mapped { std::mem::take(&mut o.pending_damage).union(damage).intersect(full) } else { full };
        o.pending_damage = Rect::default();
        for b in o.buffers.iter_mut() {
            b.stale = b.stale.union(damage);
        }
        let b = &mut o.buffers[i];
        let clip = b.stale.intersect(full);
        let wz = w as usize;
        for y in clip.y..clip.bottom() {
            let start = y as usize * wz + clip.x as usize;
            let _ = b.file.write_all_at(bytemuck::cast_slice(&frame[start..start + clip.w as usize]), (start * 4) as u64);
        }
        b.stale = Rect::default();
        b.busy = true;
        o.surface.attach(Some(&b.wl), 0, 0);
        o.surface.damage_buffer(damage.x, damage.y, damage.w, damage.h);
        if let Some(v) = &o.viewport {
            v.set_destination(self.state.width, self.state.height);
        } else {
            o.surface.set_buffer_scale(self.state.integer_scale);
        }
        o.surface.commit();
        o.mapped = true;
        self.state.overlay = Some(o);
    }

    /// Takes the overlay off the screen, keeping its buffers for next time.
    pub fn overlay_hide(&mut self) {
        let Some(o) = &mut self.state.overlay else { return };
        if o.mapped {
            o.surface.attach(None, 0, 0);
            o.surface.commit();
            o.mapped = false;
        }
    }

    /// Ends the overlay, as when the window shows a picture again.
    pub fn overlay_end(&mut self) {
        let Some(o) = self.state.overlay.take() else { return };
        for b in o.buffers {
            b.wl.destroy();
        }
        if let Some(v) = o.viewport {
            v.destroy();
        }
        o.sub.destroy();
        o.surface.destroy();
    }

    /// Ends the video: the subsurface and its buffers go.
    pub fn video_end(&mut self) {
        let Some(v) = self.state.video.take() else { return };
        for (wl, _) in v.buffers.into_iter().flatten() {
            wl.destroy();
        }
        for wl in v.retired {
            wl.destroy();
        }
        if let Some(vp) = v.viewport {
            vp.destroy();
        }
        v.sub.destroy();
        v.surface.destroy();
        if let Some(p) = &self.state.surface {
            p.commit();
        }
    }

    pub fn set_title(&self, title: &str) {
        if let Some(t) = &self.state.toplevel {
            t.set_title(title.to_string());
        }
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.conn.as_fd()
    }

    pub fn repeat_fd(&self) -> Option<BorrowedFd<'_>> {
        self.state.repeat_timer.as_ref().map(|f| f.as_fd())
    }

    /// Call when the repeat timer's fd is readable.
    pub fn on_repeat_timer(&mut self) {
        let mut buf = [0u8; 8];
        if let Some(fd) = &self.state.repeat_timer {
            let _ = rustix::io::read(fd, &mut buf);
        }
        if let Some(code) = self.state.repeat_key {
            self.state.key_event(code, true);
        }
    }

    /// Physical pixels for the window.
    pub fn physical_size(&self) -> (i32, i32) {
        let s = &self.state;
        if s.viewport.is_some() {
            let scale = |v: i32| ((v as i64 * s.scale120 as i64 + 60) / 120) as i32;
            (scale(s.width), scale(s.height))
        } else {
            (s.width * s.integer_scale, s.height * s.integer_scale)
        }
    }

    /// Physical pixels per logical pixel.
    pub fn scale(&self) -> f64 {
        if self.state.viewport.is_some() { self.state.scale120 as f64 / 120.0 } else { self.state.integer_scale as f64 }
    }

    /// True if a paint now would reach the screen soon. A pending frame means wait.
    pub fn can_paint(&self) -> bool {
        self.state.configured && !self.state.frame_pending
    }

    /// True if the compositor is waiting on a commit, so we must paint regardless of pacing.
    pub fn must_paint(&self) -> bool {
        self.state.needs_commit
    }

    /// Sends a frame: the parts of `frame` (physical size, row-major) that changed since
    /// the buffer used last held it. `damage` is what changed since the last frame.
    pub fn present(&mut self, frame: &[u32], damage: Rect) {
        self.state.pending_damage = self.state.pending_damage.union(damage);
        let (w, h) = self.physical_size();
        if w <= 0 || h <= 0 || frame.len() < (w * h) as usize {
            return;
        }
        let qh = self.qh.clone();
        let Some(i) = self.state.acquire_buffer(w, h, &qh) else { return };
        let full = Rect::new(0, 0, w, h);
        let damage = std::mem::take(&mut self.state.pending_damage).intersect(full);
        for b in self.state.buffers.iter_mut() {
            b.stale = b.stale.union(damage);
        }
        let surface = self.state.surface.clone().expect("surface exists once open");
        let b = &mut self.state.buffers[i];
        let clip = b.stale.intersect(full);
        if !clip.is_empty() {
            let wz = w as usize;
            if clip.x == 0 && clip.w == w {
                let rows = &frame[clip.y as usize * wz..clip.bottom() as usize * wz];
                let _ = b.file.write_all_at(bytemuck::cast_slice(rows), (clip.y as usize * wz * 4) as u64);
            } else {
                for y in clip.y..clip.bottom() {
                    let start = y as usize * wz + clip.x as usize;
                    let row = &frame[start..start + clip.w as usize];
                    let _ = b.file.write_all_at(bytemuck::cast_slice(row), (start * 4) as u64);
                }
            }
        }
        b.stale = Rect::default();
        b.busy = true;
        surface.attach(Some(&b.wl), 0, 0);
        surface.damage_buffer(damage.x, damage.y, damage.w, damage.h);
        if let Some(v) = &self.state.viewport {
            v.set_destination(self.state.width, self.state.height);
        } else {
            surface.set_buffer_scale(self.state.integer_scale);
        }
        // A paint forced by a configure can land while a frame is pending. Two callbacks
        // would end the wait early.
        if !self.state.frame_pending {
            surface.frame(&qh, ());
        }
        self.state.frame_pending = true;
        self.state.needs_commit = false;
        surface.commit();
    }

    pub fn set_cursor(&mut self, c: Cursor) {
        if self.state.cursor_now == c {
            return;
        }
        self.state.cursor_now = c;
        if !self.state.cursor_hidden {
            self.state.show_cursor();
        }
    }

    /// Hides the pointer over the window, or shows it again with the shape it would have.
    /// Only where the shape can be set again (cursor-shape-v1): without it, a pointer once
    /// hidden couldn't be brought back, so it stays.
    pub fn hide_cursor(&mut self, hide: bool) {
        let hide = hide && self.state.cursor_device.is_some();
        if self.state.cursor_hidden == hide {
            return;
        }
        self.state.cursor_hidden = hide;
        if hide {
            if let Some(p) = &self.state.pointer {
                p.set_cursor(self.state.pointer_serial, None, 0, 0);
            }
        } else {
            self.state.show_cursor();
        }
    }

    /// Puts data on the clipboard and serves it until another program takes over.
    /// Needs a recent input serial, which it has after a key press, or once the window has
    /// had the keyboard. Without one the compositor would drop the offer without a word.
    /// An error says why it couldn't.
    pub fn set_clipboard(&mut self, offer: Offer) -> Result<(), &'static str> {
        let (Some(m), Some(d)) = (&self.state.data_manager, &self.state.data_device) else {
            return Err("This desktop has no clipboard for Alias View to use");
        };
        if self.state.input_serial == 0 {
            return Err("Can't copy until this window has had the keyboard");
        }
        let source = m.create_data_source(&self.qh, ());
        for (mime, _) in &offer.mimes {
            source.offer(mime.clone());
        }
        d.set_selection(Some(&source), self.state.input_serial);
        if let Some(old) = self.state.source.replace(source) {
            old.destroy();
        }
        self.state.offer = Some(Arc::new(offer));
        Ok(())
    }
}

/// The render node (`/dev/dri/renderD*`) of the graphics device `dev`, which may be its
/// primary node: both list the render node in /sys.
fn render_node_for(dev: u64) -> Option<PathBuf> {
    let (major, minor) = (rustix::fs::major(dev), rustix::fs::minor(dev));
    let drm = PathBuf::from(format!("/sys/dev/char/{major}:{minor}/device/drm"));
    let mut names: Vec<String> = std::fs::read_dir(drm).ok()?.filter_map(|e| e.ok()?.file_name().into_string().ok()).filter(|n| n.starts_with("renderD")).collect();
    names.sort();
    names.into_iter().next().map(|n| PathBuf::from("/dev/dri").join(n))
}

fn shape_of(c: Cursor) -> cursor_dev::Shape {
    match c {
        Cursor::Default => cursor_dev::Shape::Default,
        Cursor::Grab => cursor_dev::Shape::Grab,
        Cursor::Grabbing => cursor_dev::Shape::Grabbing,
        Cursor::Pointer => cursor_dev::Shape::Pointer,
    }
}

impl State {
    /// Sets the pointer's shape, as of the last time it entered the window.
    fn show_cursor(&self) {
        if let Some(d) = &self.cursor_device {
            d.set_shape(self.pointer_serial, shape_of(self.cursor_now));
        }
    }

    /// The first free buffer of the right size, making one if none is free.
    fn acquire_buffer(&mut self, w: i32, h: i32, qh: &QueueHandle<State>) -> Option<usize> {
        self.acquire_buffer_as(w, h, wl_shm::Format::Xrgb8888, qh)
    }

    fn acquire_buffer_as(&mut self, w: i32, h: i32, format: wl_shm::Format, qh: &QueueHandle<State>) -> Option<usize> {
        let mut i = 0;
        while i < self.buffers.len() {
            if self.buffers[i].w != w || self.buffers[i].h != h {
                if self.buffers[i].busy {
                    self.buffers[i].retired = true;
                    i += 1;
                } else {
                    self.buffers.swap_remove(i).wl.destroy();
                }
            } else {
                i += 1;
            }
        }
        if let Some(i) = self.buffers.iter().position(|b| !b.busy && !b.retired) {
            return Some(i);
        }
        let b = self.new_buffer(w, h, format, qh)?;
        self.buffers.push(b);
        Some(self.buffers.len() - 1)
    }

    fn new_buffer(&mut self, w: i32, h: i32, format: wl_shm::Format, qh: &QueueHandle<State>) -> Option<Buffer> {
        let size = (w as usize) * (h as usize) * 4;
        if size > i32::MAX as usize {
            return None;
        }
        let fd = memfd_create("alias-view", MemfdFlags::CLOEXEC).ok()?;
        ftruncate(&fd, size as u64).ok()?;
        let pool = self.shm.as_ref()?.create_pool(fd.as_fd(), size as i32, qh, ());
        let id = self.next_buffer_id;
        self.next_buffer_id = id.wrapping_add(1);
        let wl = pool.create_buffer(0, w, h, w * 4, format, qh, id);
        pool.destroy();
        Some(Buffer { wl, file: File::from(fd), w, h, busy: false, stale: Rect::new(0, 0, w, h), retired: false, id })
    }

    fn mods(&self) -> Mods {
        let Some(s) = &self.xkb_state else { return Mods::default() };
        let on = |name: &str| s.mod_name_is_active(name, xkb::STATE_MODS_EFFECTIVE);
        Mods { ctrl: on(xkb::MOD_NAME_CTRL), shift: on(xkb::MOD_NAME_SHIFT), alt: on(xkb::MOD_NAME_ALT), logo: on(xkb::MOD_NAME_LOGO) }
    }

    fn key_event(&mut self, code: u32, repeat: bool) {
        let Some(s) = &self.xkb_state else { return };
        let kc = xkb::Keycode::new(code + 8);
        let keysym = s.key_get_one_sym(kc).raw();
        let utf8 = s.key_get_utf8(kc);
        let mods = self.mods();
        self.inputs.push_back(Input::Key { keysym, utf8, mods, repeat });
    }

    fn arm_repeat(&self, on: bool) {
        let Some(fd) = &self.repeat_timer else { return };
        let (first, every) = if on && self.repeat_rate > 0 { ((self.repeat_delay as i64).max(1) * 1_000_000, 1_000_000_000 / self.repeat_rate as i64) } else { (0, 0) };
        let split = |ns: i64| Timespec { tv_sec: ns / 1_000_000_000, tv_nsec: ns % 1_000_000_000 };
        let _ = timerfd_settime(fd, TimerfdTimerFlags::empty(), &Itimerspec { it_interval: split(every), it_value: split(first) });
    }

    fn apply_size(&mut self) {
        if self.pending_fullscreen != self.fullscreen {
            self.fullscreen = self.pending_fullscreen;
            self.inputs.push_back(Input::Resized);
        }
        if let Some((w, h)) = self.pending_size.take()
            && w > 0
            && h > 0
            && (w != self.width || h != self.height)
        {
            self.width = w;
            self.height = h;
            self.inputs.push_back(Input::Resized);
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(s: &mut State, r: &wl_registry::WlRegistry, e: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<State>) {
        match e {
            wl_registry::Event::Global { name, interface, version } => {
                match interface.as_str() {
                    "wl_compositor" => s.compositor = Some(r.bind(name, version.min(6), qh, ())),
                    "wl_shm" => s.shm = Some(r.bind(name, 1, qh, ())),
                    "xdg_wm_base" => s.wm_base = Some(r.bind(name, 1, qh, ())),
                    "wl_seat" => s.seat = Some(r.bind(name, version.min(8), qh, ())),
                    "wp_viewporter" => s.viewporter = Some(r.bind(name, 1, qh, ())),
                    "wp_fractional_scale_manager_v1" => s.frac_manager = Some(r.bind(name, 1, qh, ())),
                    "wp_cursor_shape_manager_v1" => s.cursor_manager = Some(r.bind(name, 1, qh, ())),
                    "wl_data_device_manager" => s.data_manager = Some(r.bind(name, version.min(3), qh, ())),
                    "zxdg_decoration_manager_v1" => s.deco_manager = Some(r.bind(name, 1, qh, ())),
                    "zxdg_output_manager_v1" => s.xout_manager = Some(r.bind(name, version.min(3), qh, ())),
                    "zwp_pointer_gestures_v1" => s.gestures = Some(r.bind(name, version.min(3), qh, ())),
                    "wl_subcompositor" => s.subcompositor = Some(r.bind(name, 1, qh, ())),
                    "zwp_idle_inhibit_manager_v1" => s.idle_manager = Some(r.bind(name, 1, qh, ())),
                    "zwp_linux_dmabuf_v1" if version >= 3 => {
                        let d: dmabuf::ZwpLinuxDmabufV1 = r.bind(name, version.min(4), qh, ());
                        // Which card the compositor draws with: the helper draws on the same.
                        if version >= 4 {
                            d.get_default_feedback(qh, ());
                        }
                        s.dmabuf = Some(d);
                    }
                    "wl_output" => {
                        let o: wl_output::WlOutput = r.bind(name, version.min(4), qh, name);
                        let xdg = s.xout_manager.as_ref().map(|m| m.get_xdg_output(&o, qh, name)).is_some();
                        s.outputs.push(Output { name, scale: 1, wl: Some(o), xdg, ..Default::default() });
                    }
                    _ => {}
                }
                if let (Some(seat), Some(m), None) = (&s.seat, &s.data_manager, &s.data_device) {
                    s.data_device = Some(m.get_data_device(seat, qh, ()));
                }
            }
            wl_registry::Event::GlobalRemove { name } => s.outputs.retain(|o| o.name != name),
            _ => {}
        }
    }
}

macro_rules! ignore_events {
    ($($t:ty),* $(,)?) => { $(
        impl Dispatch<$t, ()> for State {
            fn event(_: &mut State, _: &$t, _: <$t as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {}
        }
    )* };
}

ignore_events!(
    wl_compositor::WlCompositor,
    wl_shm::WlShm,
    wl_shm_pool::WlShmPool,
    wp_viewporter::WpViewporter,
    wp_viewport::WpViewport,
    frac_mgr::WpFractionalScaleManagerV1,
    cursor_mgr::WpCursorShapeManagerV1,
    cursor_dev::WpCursorShapeDeviceV1,
    deco_mgr::ZxdgDecorationManagerV1,
    deco::ZxdgToplevelDecorationV1,
    wl_data_device_manager::WlDataDeviceManager,
    xout_mgr::ZxdgOutputManagerV1,
    gestures::ZwpPointerGesturesV1,
    wl_subcompositor::WlSubcompositor,
    wl_subsurface::WlSubsurface,
    wl_region::WlRegion,
    dmabuf_params::ZwpLinuxBufferParamsV1,
    idle_mgr::ZwpIdleInhibitManagerV1,
    idle::ZwpIdleInhibitorV1,
);

impl Dispatch<dmabuf::ZwpLinuxDmabufV1, ()> for State {
    fn event(s: &mut State, _: &dmabuf::ZwpLinuxDmabufV1, e: dmabuf::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        // Version 3 lists formats as events; version 4 sends the table instead.
        if let dmabuf::Event::Modifier { format, modifier_hi, modifier_lo } = e {
            s.dmabuf_formats.insert((format, (u64::from(modifier_hi) << 32) | u64::from(modifier_lo)));
        }
    }
}

impl Dispatch<dmabuf_feedback::ZwpLinuxDmabufFeedbackV1, ()> for State {
    fn event(s: &mut State, _: &dmabuf_feedback::ZwpLinuxDmabufFeedbackV1, e: dmabuf_feedback::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        // The main device says which card to draw on; the format table which buffers the
        // compositor takes, so a bad one from the helper is refused before it's sent.
        match e {
            dmabuf_feedback::Event::MainDevice { device } => {
                if let Ok(bytes) = <[u8; 8]>::try_from(device.as_slice()) {
                    s.main_device = Some(u64::from_ne_bytes(bytes));
                }
            }
            // Read rather than mapped, as this file has no unsafe code: 16 bytes an entry,
            // the format (u32), padding, then the modifier (u64).
            dmabuf_feedback::Event::FormatTable { fd, size } => {
                let mut table = vec![0u8; (size as usize).min(1 << 20)];
                if File::from(fd).read_exact_at(&mut table, 0).is_ok() {
                    for e in table.as_chunks::<16>().0 {
                        let format = u32::from_ne_bytes([e[0], e[1], e[2], e[3]]);
                        let modifier = u64::from_ne_bytes([e[8], e[9], e[10], e[11], e[12], e[13], e[14], e[15]]);
                        s.dmabuf_formats.insert((format, modifier));
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, VideoSlot> for State {
    fn event(s: &mut State, b: &wl_buffer::WlBuffer, e: wl_buffer::Event, slot: &VideoSlot, _: &Connection, _: &QueueHandle<State>) {
        if let wl_buffer::Event::Release = e {
            // A buffer replaced since it was attached is destroyed once let go; the helper
            // isn't told, as it holds a new one in that slot.
            let current = s.video.as_ref().and_then(|v| v.buffers.get(slot.0)?.as_ref()).is_some_and(|(wl, _)| wl == b);
            if current {
                s.inputs.push_back(Input::VideoReleased(slot.0));
            } else {
                if let Some(v) = &mut s.video {
                    v.retired.retain(|r| r != b);
                }
                b.destroy();
            }
        }
    }
}

impl Dispatch<wl_output::WlOutput, u32> for State {
    fn event(s: &mut State, _: &wl_output::WlOutput, e: wl_output::Event, name: &u32, _: &Connection, _: &QueueHandle<State>) {
        let Some(o) = s.outputs.iter_mut().find(|o| o.name == *name) else { return };
        match e {
            wl_output::Event::Mode { flags: WEnum::Value(f), width, height, .. } if f.contains(wl_output::Mode::Current) => o.mode = (width, height),
            wl_output::Event::Scale { factor } => o.scale = factor,
            wl_output::Event::Geometry { transform: WEnum::Value(t), .. } => {
                use wl_output::Transform as T;
                o.turned = matches!(t, T::_90 | T::_270 | T::Flipped90 | T::Flipped270);
            }
            _ => {}
        }
    }
}

impl Dispatch<xout::ZxdgOutputV1, u32> for State {
    fn event(s: &mut State, _: &xout::ZxdgOutputV1, e: xout::Event, name: &u32, _: &Connection, _: &QueueHandle<State>) {
        if let xout::Event::LogicalSize { width, height } = e
            && let Some(o) = s.outputs.iter_mut().find(|o| o.name == *name)
        {
            o.logical = Some((width, height));
        }
    }
}

impl Dispatch<wl_surface::WlSurface, ()> for State {
    fn event(s: &mut State, surface: &wl_surface::WlSurface, e: wl_surface::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        // The window's own surface speaks for the window; the video's follows it.
        if s.surface.as_ref() != Some(surface) {
            return;
        }
        match e {
            wl_surface::Event::PreferredBufferScale { factor } if s.viewport.is_none() => {
                s.scale_known = true;
                if factor != s.integer_scale {
                    s.integer_scale = factor;
                    s.inputs.push_back(Input::Resized);
                }
            }
            wl_surface::Event::Enter { output } => {
                if let Some(&name) = output.data::<u32>() {
                    s.entered = Some(name);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<frac::WpFractionalScaleV1, ()> for State {
    fn event(s: &mut State, _: &frac::WpFractionalScaleV1, e: frac::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        if let frac::Event::PreferredScale { scale } = e {
            s.scale_known = true;
            if scale != s.scale120 {
                s.scale120 = scale;
                s.inputs.push_back(Input::Resized);
            }
        }
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for State {
    fn event(_: &mut State, b: &xdg_wm_base::XdgWmBase, e: xdg_wm_base::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        if let xdg_wm_base::Event::Ping { serial } = e {
            b.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for State {
    fn event(s: &mut State, x: &xdg_surface::XdgSurface, e: xdg_surface::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        if let xdg_surface::Event::Configure { serial } = e {
            x.ack_configure(serial);
            s.apply_size();
            s.configured = true;
            s.needs_commit = true;
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for State {
    fn event(s: &mut State, _: &xdg_toplevel::XdgToplevel, e: xdg_toplevel::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        match e {
            xdg_toplevel::Event::Configure { width, height, states } => {
                if width > 0 && height > 0 {
                    s.pending_size = Some((width, height));
                }
                let fullscreen = xdg_toplevel::State::Fullscreen as u32;
                s.pending_fullscreen = states.as_chunks::<4>().0.iter().any(|c| u32::from_ne_bytes(*c) == fullscreen);
            }
            xdg_toplevel::Event::Close => s.inputs.push_back(Input::Close),
            _ => {}
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for State {
    fn event(s: &mut State, _: &wl_callback::WlCallback, e: wl_callback::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        if let wl_callback::Event::Done { .. } = e {
            s.frame_pending = false;
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, u32> for State {
    fn event(s: &mut State, _: &wl_buffer::WlBuffer, e: wl_buffer::Event, id: &u32, _: &Connection, _: &QueueHandle<State>) {
        if let wl_buffer::Event::Release = e {
            let list = if s.buffers.iter().any(|b| b.id == *id) { Some(&mut s.buffers) } else { s.overlay.as_mut().map(|o| &mut o.buffers) };
            if let Some(list) = list
                && let Some(i) = list.iter().position(|b| b.id == *id)
            {
                if list[i].retired {
                    list.swap_remove(i).wl.destroy();
                } else {
                    list[i].busy = false;
                }
            }
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(s: &mut State, seat: &wl_seat::WlSeat, e: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<State>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(c) } = e {
            // Devices come and go, say with a KVM switch. The old objects stop working
            // when they do, so each return needs fresh ones.
            if c.contains(wl_seat::Capability::Keyboard) {
                if s.keyboard.is_none() {
                    s.keyboard = Some(seat.get_keyboard(qh, ()));
                }
            } else if let Some(k) = s.keyboard.take() {
                k.release();
                s.repeat_key = None;
                s.arm_repeat(false);
            }
            if c.contains(wl_seat::Capability::Pointer) {
                if s.pointer.is_none() {
                    let p = seat.get_pointer(qh, ());
                    if let Some(m) = &s.cursor_manager {
                        s.cursor_device = Some(m.get_pointer(&p, qh, ()));
                    }
                    if let Some(g) = &s.gestures {
                        s.pinch = Some(g.get_pinch_gesture(&p, qh, ()));
                    }
                    s.pointer = Some(p);
                }
            } else if let Some(p) = s.pointer.take() {
                if let Some(d) = s.cursor_device.take() {
                    d.destroy();
                }
                if let Some(g) = s.pinch.take() {
                    g.destroy();
                }
                p.release();
            }
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(s: &mut State, _: &wl_keyboard::WlKeyboard, e: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        match e {
            wl_keyboard::Event::Keymap { format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1), fd, size } => {
                // Read by position: the fd's shared offset isn't ours to move.
                let mut bytes = vec![0u8; size as usize];
                if File::from(fd).read_exact_at(&mut bytes, 0).is_err() {
                    return;
                }
                while bytes.last() == Some(&0) {
                    bytes.pop();
                }
                let Ok(text) = String::from_utf8(bytes) else { return };
                if let Some(map) = xkb::Keymap::new_from_string(&s.xkb_ctx, text, xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS) {
                    s.xkb_state = Some(xkb::State::new(&map));
                }
            }
            wl_keyboard::Event::Enter { serial, .. } => {
                s.input_serial = serial;
                s.inputs.push_back(Input::Focus(true));
            }
            wl_keyboard::Event::Leave { .. } => {
                s.repeat_key = None;
                s.arm_repeat(false);
                s.inputs.push_back(Input::Focus(false));
            }
            wl_keyboard::Event::Modifiers { serial, mods_depressed, mods_latched, mods_locked, group } => {
                s.input_serial = serial;
                if let Some(st) = &mut s.xkb_state {
                    st.update_mask(mods_depressed, mods_latched, mods_locked, 0, 0, group);
                }
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => {
                s.repeat_rate = rate;
                s.repeat_delay = delay;
            }
            wl_keyboard::Event::Key { serial, key, state: WEnum::Value(st), .. } => {
                s.input_serial = serial;
                match st {
                    wl_keyboard::KeyState::Pressed => {
                        s.key_event(key, false);
                        // Only keys that move, zoom or pan repeat: holding Delete must
                        // trash one picture, not one after another.
                        let mods = s.mods();
                        let (keymap_repeats, repeats) = s.xkb_state.as_ref().map_or((false, false), |x| {
                            let kc = xkb::Keycode::new(key + 8);
                            let k = x.get_keymap().key_repeats(kc);
                            (k, k && crate::app::key_repeats(x.key_get_one_sym(kc).raw(), mods))
                        });
                        // A new press takes over from the key repeating before it, as xkb's
                        // own repeat does: hold Right, tap Delete, and Right stops. Keys the
                        // keymap never repeats (Shift, Ctrl and the other modifiers) leave
                        // it running.
                        if keymap_repeats {
                            s.repeat_key = repeats.then_some(key);
                            s.arm_repeat(repeats);
                        }
                    }
                    wl_keyboard::KeyState::Released if s.repeat_key == Some(key) => {
                        s.repeat_key = None;
                        s.arm_repeat(false);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(s: &mut State, _: &wl_pointer::WlPointer, e: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        match e {
            wl_pointer::Event::Enter { serial, surface_x, surface_y, .. } => {
                s.pointer_serial = serial;
                // Back over the window while hidden, it stays hidden until the viewer shows it.
                match &s.pointer {
                    Some(p) if s.cursor_hidden => p.set_cursor(serial, None, 0, 0),
                    _ => s.show_cursor(),
                }
                s.inputs.push_back(Input::Move { x: surface_x, y: surface_y });
            }
            wl_pointer::Event::Leave { .. } => s.inputs.push_back(Input::Leave),
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => s.inputs.push_back(Input::Move { x: surface_x, y: surface_y }),
            wl_pointer::Event::Button { serial, button, state: WEnum::Value(st), .. } => {
                s.input_serial = serial;
                s.inputs.push_back(Input::Button { button, pressed: st == wl_pointer::ButtonState::Pressed });
            }
            wl_pointer::Event::Axis { axis: WEnum::Value(wl_pointer::Axis::VerticalScroll), value, .. } => s.axis_pixels += value,
            wl_pointer::Event::Axis { axis: WEnum::Value(wl_pointer::Axis::HorizontalScroll), value, .. } => s.axis_dx += value,
            wl_pointer::Event::AxisValue120 { axis: WEnum::Value(wl_pointer::Axis::VerticalScroll), value120 } => s.axis_lines += value120 as f64 / 120.0,
            wl_pointer::Event::Frame if s.axis_lines != 0.0 || s.axis_pixels != 0.0 || s.axis_dx != 0.0 => {
                let (lines, pixels, dx) = (std::mem::take(&mut s.axis_lines), std::mem::take(&mut s.axis_pixels), std::mem::take(&mut s.axis_dx));
                s.inputs.push_back(if lines != 0.0 { Input::Scroll { lines, pixels: 0.0, dx } } else { Input::Scroll { lines: 0.0, pixels, dx } });
            }
            _ => {}
        }
    }
}

impl Dispatch<pinch::ZwpPointerGesturePinchV1, ()> for State {
    fn event(s: &mut State, _: &pinch::ZwpPointerGesturePinchV1, e: pinch::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        match e {
            pinch::Event::Begin { .. } => s.pinch_scale = 1.0,
            // Each update gives the scale since the gesture began; the app wants steps.
            pinch::Event::Update { scale, .. } if scale > 0.0 && s.pinch_scale > 0.0 => {
                s.inputs.push_back(Input::Pinch { factor: scale / s.pinch_scale });
                s.pinch_scale = scale;
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_data_device::WlDataDevice, ()> for State {
    fn event(_: &mut State, _: &wl_data_device::WlDataDevice, e: wl_data_device::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        // Offers from others arrive here; a viewer never reads the clipboard.
        if let wl_data_device::Event::Selection { id: Some(offer) } = e {
            offer.destroy();
        }
    }

    event_created_child!(State, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, ()),
    ]);
}

impl Dispatch<wl_data_offer::WlDataOffer, ()> for State {
    fn event(_: &mut State, _: &wl_data_offer::WlDataOffer, _: wl_data_offer::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {}
}

impl Dispatch<wl_data_source::WlDataSource, ()> for State {
    fn event(s: &mut State, src: &wl_data_source::WlDataSource, e: wl_data_source::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        match e {
            wl_data_source::Event::Send { mime_type, fd } => {
                let Some(make) = s.offer.as_ref().and_then(|o| o.mimes.iter().find(|(m, _)| *m == mime_type).map(|(_, d)| d.clone())) else { return };
                // A separate thread: making the data takes time, and a reader that stalls
                // mustn't stall the window.
                let _ = std::thread::Builder::new().name("alias-view-clip".into()).spawn(move || {
                    if let Some(data) = make() {
                        let mut f = File::from(fd);
                        let _ = std::io::Write::write_all(&mut f, &data);
                    }
                });
            }
            wl_data_source::Event::Cancelled => {
                src.destroy();
                if s.source.as_ref() == Some(src) {
                    s.source = None;
                    s.offer = None;
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turned_screen_has_its_mode_the_other_way_round() {
        // A 3840x2160 panel at scale 1.5, stood on its side.
        let o = Output { mode: (3840, 2160), scale: 2, turned: true, logical: Some((1440, 2560)), ..Default::default() };
        assert_eq!(o.logical_and_scale(), ((1440, 2560), 1.5));
        let flat = Output { mode: (3840, 2160), scale: 2, logical: Some((2560, 1440)), ..Default::default() };
        assert_eq!(flat.logical_and_scale(), ((2560, 1440), 1.5));
        // Without xdg-output: the integer scale, and still the right way up.
        let bare = Output { mode: (1920, 1080), scale: 1, turned: true, ..Default::default() };
        assert_eq!(bare.logical_and_scale(), ((1080, 1920), 1.0));
    }
}
