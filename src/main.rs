//! Alias View: aliasOS's picture viewer.
//!
//! Startup is the point: the first picture is read on its own thread while the Wayland
//! connection comes up, and once its size is known the window opens around it. A JPEG
//! is decoded at the size the window needs, on every core, so the first frame the
//! compositor gets already has the picture in it.

#![forbid(unsafe_code)]

mod a11y;
mod app;
mod args;
mod canvas;
mod clip;
mod decode;
mod exif;
mod loader;
mod pixels;
mod render;
mod sort;
mod text;
mod theme;
mod trash;
mod ui;
mod view;
mod wake;
mod wl;

use std::os::fd::AsFd;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};

use crate::app::App;
use crate::args::{Command, Opening};
use crate::decode::{Info, Want};
use crate::loader::{Done, Job, Kind, Loader};

pub const APP_ID: &str = "com.aliasproject.view";
/// The smallest window, in logical pixels: room for the key list.
const MIN_SIZE: (f64, f64) = (560.0, 420.0);
/// The share of the screen a window may take at most.
const SCREEN_SHARE: f64 = 0.8;
/// How long the first frame waits for the picture before showing just the background.
const FIRST_FRAME_WAIT: Duration = Duration::from_millis(60);

/// glibc raises its mmap threshold each time a big buffer is freed, so the next decode's
/// big buffers come from the heap and stay resident after they're freed: with two
/// neighbours preloaded that's 30 MB held for nothing. A fixed threshold keeps every big
/// buffer an mmap that goes back to the system when freed. Setting it from inside means
/// mallopt, an unsafe call into the C library; glibc also reads it from GLIBC_TUNABLES at
/// startup, so the first run sets that and starts again, which costs about a millisecond.
const TUNABLE: &str = "glibc.malloc.mmap_threshold=131072";

fn restart_with_fixed_mmap_threshold() {
    use std::os::unix::process::CommandExt;
    let current = std::env::var("GLIBC_TUNABLES").unwrap_or_default();
    if current.contains("mmap_threshold") {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let value = if current.is_empty() { TUNABLE.to_string() } else { format!("{current}:{TUNABLE}") };
    // Only returns if the exec failed, and then this run carries on as it is.
    let _ = std::process::Command::new(exe).args(std::env::args_os().skip(1)).env("GLIBC_TUNABLES", value).exec();
}

fn main() {
    restart_with_fixed_mmap_threshold();
    let argv: Vec<_> = std::env::args_os().skip(1).collect();
    if argv.len() == 2 && argv[0] == decode::heif::HELPER_ARG {
        std::process::exit(decode::heif::helper_main(std::path::Path::new(&argv[1])));
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| "/".into());
    let code = match args::parse(argv, &cwd) {
        Ok(Command::Help) => {
            print!("{}\nKeys:\n", args::USAGE);
            for (k, v) in ui::KEYS {
                println!("  {k:<22} {v}");
            }
            0
        }
        Ok(Command::Version) => {
            println!("alias-view {}", env!("CARGO_PKG_VERSION"));
            0
        }
        Ok(Command::HeadlessDecode { file, size, full, thumbnail }) => headless(&file, size, full, thumbnail),
        Ok(Command::View(o)) => run(o),
        Err(msg) => {
            eprintln!("alias-view: {}", msg.trim_end());
            2
        }
    };
    std::process::exit(code);
}

fn threads() -> usize {
    if let Some(n) = std::env::var("ALIAS_VIEW_THREADS").ok().and_then(|v| v.parse::<usize>().ok()).filter(|n| *n > 0) {
        return n;
    }
    // Past 16 threads a decode gets barely faster here and costs more CPU: the extra
    // threads land on hyperthread siblings and efficiency cores.
    std::thread::available_parallelism().map_or(1, |n| n.get()).min(16)
}

/// The window for a picture, in logical pixels: the picture at actual size, shrunk to
/// fit the share of the screen, and no smaller than the minimum.
pub fn window_for(img: (u32, u32), screen: (i32, i32), scale: f64) -> (i32, i32) {
    let max = ((screen.0 as f64 * SCREEN_SHARE).floor().max(1.0), (screen.1 as f64 * SCREEN_SHARE).floor().max(1.0));
    let (pw, ph) = (img.0 as f64 / scale, img.1 as f64 / scale);
    let s = if pw <= 0.0 || ph <= 0.0 { 1.0 } else { (max.0 / pw).min(max.1 / ph).min(1.0) };
    let (w, h) = ((pw * s).round(), (ph * s).round());
    (w.max(MIN_SIZE.0.min(max.0)) as i32, h.max(MIN_SIZE.1.min(max.1)) as i32)
}

/// `--headless-decode`: decodes as the window would on a screen of `size`, and says how
/// long it took and how much memory it used.
fn headless(file: &std::path::Path, size: Option<(u32, u32)>, full: bool, thumbnail: Option<u32>) -> i32 {
    let t = Instant::now();
    let result = decode::decode_with(file, threads(), |info| {
        if full {
            return Want::Full;
        }
        if let Some(n) = thumbnail {
            return Want::Fit(n, n);
        }
        let screen = size.unwrap_or((1920, 1080));
        let (w, h) = window_for((info.width, info.height), (screen.0 as i32, screen.1 as i32), 1.0);
        Want::Fit(w as u32, h as u32)
    });
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    match result {
        Ok(d) => {
            let (rss, peak) = memory();
            // A helper process's peak, for the formats decoded in one.
            let helper = decode::heif::HELPER_PEAK_KB.load(std::sync::atomic::Ordering::Relaxed);
            println!(
                "decoded={}x{} ms={ms:.1} rss_kb={rss} peak_kb={} format={} source={}x{}",
                d.pixels.w,
                d.pixels.h,
                peak.max(helper),
                d.info.format.map_or("?", |f| f.name()).replace(' ', "_"),
                d.info.width,
                d.info.height
            );
            0
        }
        Err(e) => {
            eprintln!("alias-view: can't decode {}: {e}", file.display());
            1
        }
    }
}

/// Resident and peak memory, in KB, from the kernel's own count.
fn memory() -> (u64, u64) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let field = |name: &str| status.lines().find_map(|l| l.strip_prefix(name)).and_then(|v| v.split_whitespace().next()).and_then(|v| v.parse().ok()).unwrap_or(0);
    (field("VmRSS:"), field("VmHWM:"))
}

fn run(o: Opening) -> i32 {
    let stamp = std::env::var_os("ALIAS_VIEW_STAMP").is_some();
    let _ = START_MS.set(monotonic_ns() as f64 / 1e6);
    let threads = threads();
    let first = o.files[o.start].clone();
    let loader = Loader::new(threads);
    let wake_fd = wake::init();

    // The first picture starts now, and pauses after its headers until the window's
    // size is known.
    let (info_tx, info_rx) = channel::<Info>();
    let (box_tx, box_rx) = channel::<Want>();
    let asked: Arc<Mutex<Want>> = Arc::new(Mutex::new(Want::Fit(1920, 1080)));
    {
        let (done, asked, first) = (loader.sender(), asked.clone(), first.clone());
        let _ = std::thread::Builder::new().name("alias-view-open".into()).spawn(move || {
            let result = decode::decode_with(&first, threads, |info| {
                let _ = info_tx.send(info.clone());
                let w = box_rx.recv().unwrap_or(Want::Fit(1920, 1080));
                if let Ok(mut a) = asked.lock() {
                    *a = w;
                }
                w
            });
            let want = asked.lock().map(|a| *a).unwrap_or(Want::Full);
            let _ = done.send(Done { job: Job { path: first, kind: Kind::Screen, want }, result });
            wake::wake();
        });
    }

    let theme_paths = theme::Paths::from_env();
    let colors = theme::load(&theme_paths);
    mark(stamp, "theme read");
    let mut wl = match wl::Wl::connect() {
        Ok(w) => w,
        Err(e) => {
            eprintln!("alias-view: {e}");
            return 1;
        }
    };
    mark(stamp, "connected");
    let (screen, scale) = wl.likely_output().map(|o| o.logical_and_scale()).unwrap_or(((1920, 1080), 1.0));
    // A broken file says nothing here and closes the channel; the window still opens
    // to say what's wrong.
    let info = info_rx.recv_timeout(Duration::from_secs(5)).ok();
    let img = info.as_ref().map(|i| (i.width, i.height)).filter(|&(w, h)| w > 0 && h > 0).unwrap_or((1, 1));
    let (lw, lh) = window_for(img, screen, scale);
    let phys = ((lw as f64 * scale).round() as u32, (lh as f64 * scale).round() as u32);
    let _ = box_tx.send(Want::Fit(phys.0, phys.1));
    mark(stamp, "headers read");

    let mut app = App::new(o.files, o.start, colors, loader, threads);
    let entry = app.pictures.entry(first.clone()).or_default();
    entry.asked = true;
    entry.info = info;
    app.title = app.window_title();
    wl.open(&app.title, APP_ID, lw, lh, scale);
    let (pw, ph) = wl.physical_size();
    app.resize(pw as u32, ph as u32, wl.scale());

    let mut folder: Option<Receiver<Vec<PathBuf>>> = None;
    let mut folder_of = o.folder_of;
    let mut a11y: Option<a11y::A11y> = None;
    let mut first_frame = true;
    let mut configured_at: Option<Instant> = None;
    // Recolours when aliasOS's theme changes. Started after the first frame, as nothing
    // before it needs it, and only on aliasOS.
    let mut theme_paths = Some(theme_paths);
    let mut theme_watch: Option<theme::Watch> = None;
    let mut theme_due: Option<Instant> = None;
    mark(stamp, "window opened");

    loop {
        if let Err(e) = wl.queue.dispatch_pending(&mut wl.state) {
            eprintln!("alias-view: Wayland: {e}");
            return 1;
        }
        while let Some(ev) = wl.state.inputs.pop_front() {
            match ev {
                wl::Input::Resized => {
                    let (w, h) = wl.physical_size();
                    app.resize(w as u32, h as u32, wl.scale());
                }
                wl::Input::Focus(f) => {
                    if let Some(a) = &mut a11y {
                        a.focus(f);
                    }
                    app.input(&mut wl, wl::Input::Focus(f));
                }
                ev => app.input(&mut wl, ev),
            }
        }
        wake::drain();
        while let Ok(d) = app.loader.done.try_recv() {
            mark(stamp, "decoded");
            app.done(d);
        }
        if let Some(rx) = &folder
            && let Ok(files) = rx.try_recv()
        {
            app.set_files(files);
            folder = None;
        }
        if let Some(a) = &a11y {
            let reqs: Vec<_> = a.actions.try_iter().collect();
            for r in reqs {
                app.a11y_action(r);
            }
        }
        let now = Instant::now();
        if theme_due.is_some_and(|t| t <= now) {
            theme_due = None;
            if let Some(c) = theme_watch.as_ref().and_then(|w| theme::reload(w.paths())) {
                app.set_colors(c);
            }
        }
        app.expire(now);
        if wl.can_paint() {
            app.animate(now);
        }
        if app.quit {
            return 0;
        }
        let title = app.window_title();
        if title != app.title {
            wl.set_title(&title);
            app.title = title;
        }

        if wl.state.configured && configured_at.is_none() {
            configured_at = Some(now);
        }
        let waiting_for_first = first_frame && app.current().is_some_and(|p| p.screen.is_none() && p.error.is_none()) && configured_at.is_some_and(|t| now < t + FIRST_FRAME_WAIT);
        if wl.state.configured && !waiting_for_first && (wl.must_paint() || (wl.can_paint() && !app.damage.is_empty())) {
            if wl.must_paint() || first_frame {
                app.damage = canvas::Rect::new(0, 0, app.win.0 as i32, app.win.1 as i32);
            }
            let (w, h) = wl.physical_size();
            if (w as u32, h as u32) != app.win {
                app.resize(w as u32, h as u32, wl.scale());
            }
            let damage = app.paint();
            wl.present(&app.frame, damage);
            if !app.shown && app.current().is_some_and(|p| p.screen.is_some()) {
                app.shown = true;
                let _ = wl.conn.flush();
                if stamp {
                    eprintln!("alias-view: picture-monotonic-ns={}", monotonic_ns());
                }
                app.ask_neighbours();
            }
            if first_frame {
                first_frame = false;
                let _ = wl.conn.flush();
                if stamp {
                    eprintln!("alias-view: first-frame-monotonic-ns={} picture={}", monotonic_ns(), app.current().is_some_and(|p| p.screen.is_some()));
                }
                // The window has mapped at the picture's size; from now on it can be resized.
                wl.unfix_size(MIN_SIZE.0 as i32, MIN_SIZE.1 as i32);
                if let Some(dir) = folder_of.take() {
                    let (tx, rx) = channel();
                    let include = first.clone();
                    let _ = std::thread::Builder::new().name("alias-view-list".into()).spawn(move || {
                        let _ = tx.send(args::list_folder(&dir, Some(&include)));
                        wake::wake();
                    });
                    folder = Some(rx);
                }
                mark(stamp, "first frame sent");
                // With no session bus there's no screen reader to talk to, and AccessKit's
                // helper threads would only wake now and then to find that out.
                theme_watch = theme_paths.take().filter(theme::Paths::on_aliasos).and_then(|p| theme::Watch::new(p).ok());
                // Read once more now it's armed: a theme set while the window opened has
                // no event left to say so.
                if theme_watch.is_some() {
                    theme_due = Some(Instant::now());
                }
                if a11y::session_bus_exists() {
                    a11y = Some(a11y::A11y::start(app.snapshot_tree(), app.focused));
                }
                app.a11y_dirty = false;
                mark(stamp, "accessibility started");
            }
        }
        if app.a11y_dirty
            && let Some(a) = &mut a11y
        {
            a.update(app.snapshot_tree());
            app.a11y_dirty = false;
        }

        let flush_blocked = match wl.conn.flush() {
            Ok(()) => false,
            Err(wayland_client::backend::WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => true,
            Err(e) => {
                eprintln!("alias-view: lost the Wayland connection: {e}");
                return 1;
            }
        };
        let Some(guard) = wl.queue.prepare_read() else { continue };
        let first_deadline = if waiting_for_first { configured_at.map(|t| t + FIRST_FRAME_WAIT) } else { None };
        // With nothing due this waits forever: an idle viewer has no timers.
        let deadline = [app.next_deadline(wl.can_paint() || !wl.state.configured), first_deadline, theme_due].into_iter().flatten().min();
        let timeout = deadline.map(|t| {
            let d = t.saturating_duration_since(Instant::now());
            Timespec { tv_sec: d.as_secs() as _, tv_nsec: d.subsec_nanos() as _ }
        });
        let mut fds = vec![PollFd::from_borrowed_fd(wl.fd(), if flush_blocked { PollFlags::IN | PollFlags::OUT } else { PollFlags::IN })];
        if let Some(w) = wake_fd {
            fds.push(PollFd::from_borrowed_fd(w, PollFlags::IN));
        }
        let repeat_at = wl.repeat_fd().map(|f| {
            fds.push(PollFd::from_borrowed_fd(f, PollFlags::IN));
            fds.len() - 1
        });
        let theme_at = theme_watch.as_ref().map(|w| {
            fds.push(PollFd::from_borrowed_fd(w.as_fd(), PollFlags::IN));
            fds.len() - 1
        });
        let _ = poll(&mut fds, timeout.as_ref());
        let ready = |i: usize| fds[i].revents().intersects(PollFlags::IN | PollFlags::ERR | PollFlags::HUP);
        let wl_ready = ready(0);
        let hup = fds[0].revents().intersects(PollFlags::HUP | PollFlags::ERR);
        let repeat_ready = repeat_at.is_some_and(ready);
        let theme_ready = theme_at.is_some_and(ready);
        drop(fds);
        if wl_ready {
            if let Err(e) = guard.read()
                && !matches!(&e, wayland_client::backend::WaylandError::Io(io) if io.kind() == std::io::ErrorKind::WouldBlock)
            {
                eprintln!("alias-view: reading from the compositor failed: {e}");
                return 1;
            }
        } else {
            drop(guard);
        }
        if hup && !wl_ready {
            return 0;
        }
        if repeat_ready {
            wl.on_repeat_timer();
        }
        if theme_ready && theme_watch.as_mut().is_some_and(theme::Watch::changed) {
            // A swap deletes then moves; a short wait lets it finish.
            theme_due = Some(Instant::now() + Duration::from_millis(15));
        }
    }
}

/// With `ALIAS_VIEW_STAMP` set, says how far startup has got and the CPU spent so far.
fn mark(on: bool, what: &str) {
    if on {
        let cpu = rustix::time::clock_gettime(rustix::time::ClockId::ProcessCPUTime);
        eprintln!("alias-view: {what} at {:.1} ms wall, {:.1} ms cpu", monotonic_ns() as f64 / 1e6 - START_MS.get().copied().unwrap_or(0.0), cpu.tv_sec as f64 * 1000.0 + cpu.tv_nsec as f64 / 1e6);
    }
}

static START_MS: std::sync::OnceLock<f64> = std::sync::OnceLock::new();

fn monotonic_ns() -> u128 {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    t.tv_sec as u128 * 1_000_000_000 + t.tv_nsec as u128
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_hugs_the_picture_within_the_screen_share() {
        assert_eq!(window_for((6000, 4000), (1920, 1080), 1.0), (1296, 864));
        assert_eq!(window_for((4000, 6000), (1920, 1080), 1.0), (576, 864));
        // A small picture gets the smallest window, and is centred in it.
        assert_eq!(window_for((200, 100), (1920, 1080), 1.0), (560, 420));
        // At scale 2, actual size is half as many logical pixels.
        assert_eq!(window_for((1000, 800), (1920, 1080), 2.0), (560, 420));
        assert_eq!(window_for((3000, 2000), (1280, 720), 2.0), (864, 576));
        // A screen too small for the minimum still gets a window that fits.
        assert_eq!(window_for((6000, 4000), (600, 400), 1.0), (480, 320));
    }
}
