//! The playback helper: libmpv in a bubblewrap jail, drawing on the graphics card and
//! handing its frames over as dmabufs (`alias_playback::gpu_helper`). Untrusted video never
//! decodes in this process. This is the only file that knows the helper's protocol; the
//! rest of the player sees [`Said`] and sends [`Command`]s.
//!
//! The helper is this program, started again inside the jail with [`HELPER_ARG`].

use std::fs::File;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::Path;
use std::process::Child;

use alias_playback::gpu_helper::{self, Started};
pub use alias_playback::gpu_helper::{MetaField, Said};
use alias_playback::helper::{EXIT_BAD_START, EXIT_CANT_PLAY, EXIT_NO_MPV};
use alias_playback::{Audio, Hwdec, Options, RenderPath, Vendor, jail};

pub const HELPER_ARG: &str = "--gpu-helper";
/// The helper's exit code when its own lock-down (Landlock, seccomp) couldn't be applied.
const EXIT_SANDBOX: i32 = 6;

/// What the player asks of the helper.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Play,
    Pause,
    /// To this many seconds from the start.
    SeekTo(f64),
    /// 0 to 100.
    Volume(f64),
    Mute(bool),
    /// The frame's box, in physical pixels: the helper draws the largest frame with the
    /// video's shape inside it.
    Size(u32, u32),
    /// The compositor is done with this buffer.
    Release(usize),
    /// The machine started (`true`) or stopped running on battery. Only an M1's helper
    /// changes anything for it: it scales the picture more cheaply on battery (ALI-3030).
    Battery(bool),
}

impl Command {
    fn line(self) -> String {
        match self {
            Command::Play => "play".into(),
            Command::Pause => "pause".into(),
            Command::SeekTo(s) => format!("seekat {:.3}", s.max(0.0)),
            Command::Volume(v) => format!("volume {:.0}", v.clamp(0.0, 100.0)),
            Command::Mute(true) => "mute".into(),
            Command::Mute(false) => "unmute".into(),
            Command::Size(w, h) => format!("size {} {}", w.max(1), h.max(1)),
            Command::Release(slot) => format!("release {slot}"),
            Command::Battery(true) => "battery".into(),
            Command::Battery(false) => "mains".into(),
        }
    }
}

/// The render node at `path`, or the first there is when the compositor didn't say.
pub fn open_node(path: Option<&Path>) -> Result<OwnedFd, String> {
    let opened = path.and_then(|p| std::fs::OpenOptions::new().read(true).write(true).open(p).ok()).map(OwnedFd::from);
    match opened {
        Some(fd) => Ok(fd),
        None => alias_playback::gpu::first_render_node().map_err(|_| "no graphics card can be opened to draw it".to_string()),
    }
}

/// One file playing in one helper.
pub struct Session {
    child: Child,
    socket: OwnedFd,
    /// The socket has closed: the helper is gone.
    pub gone: bool,
    /// It closed cleanly (end of stream), as a helper exiting does; not a read error with
    /// the helper perhaps still running.
    closed_cleanly: bool,
    /// It draws on an M1, which scales more cheaply on battery: only then is the power
    /// watched.
    pub apple: bool,
}

impl Session {
    /// Starts a helper for `path` on the card at `node`, drawing into a box of `size`
    /// physical pixels. `Err` says why, in words for the screen.
    pub fn start(path: &Path, node: OwnedFd, size: (u32, u32)) -> Result<Session, String> {
        // Only a regular file: opening a FIFO would wait for a writer, with the window stuck.
        if std::fs::metadata(path).is_ok_and(|m| !m.is_file()) {
            return Err("it isn't a regular file".into());
        }
        let file = File::open(path).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => "it isn't there any more".to_string(),
            std::io::ErrorKind::PermissionDenied => "you don't have permission to read it".to_string(),
            _ => format!("it can't be read ({e})"),
        })?;
        let vendor = alias_playback::gpu::vendor(&node);
        let exe = jail::own_exe().map_err(|_| "Alias View's own program file is gone; was it updated? Open it again".to_string())?;
        let sound = jail::sound_socket();
        let mut command = std::process::Command::new("bwrap");
        command.args(jail::gpu_arguments(&exe, vendor, sound.as_deref())).arg(HELPER_ARG).arg(vendor_word(vendor)).arg(if sound.is_some() { "sound" } else { "silent" });
        let Started { child, socket } = gpu_helper::start(command, file, node, size, false).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound { "bubblewrap (bwrap), which keeps video in a sandbox, isn't installed".to_string() } else { format!("the player didn't start ({e})") }
        })?;
        rustix::io::ioctl_fionbio(&socket, true).map_err(|_| "the player didn't start".to_string())?;
        Ok(Session { child, socket, gone: false, closed_cleanly: false, apple: vendor == Vendor::Apple })
    }

    /// For the loop's poll.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.socket.as_fd()
    }

    /// Every message waiting, with the descriptors that came with it. A message that isn't
    /// sensible is dropped, with its descriptors. Sets `gone` when the helper has gone.
    pub fn read(&mut self) -> Vec<(Said, Vec<OwnedFd>)> {
        let mut out = Vec::new();
        loop {
            match gpu_helper::receive(&self.socket) {
                Ok(Some((text, fds))) => {
                    if let Some(said) = gpu_helper::parse_said(&text) {
                        out.push((said, fds));
                    }
                }
                Ok(None) => {
                    self.gone = true;
                    self.closed_cleanly = true;
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    self.gone = true;
                    break;
                }
            }
        }
        out
    }

    /// Sends a command. The socket doesn't block (for reading), so a full one is waited on
    /// briefly rather than the command dropped: a lost `release` would leave the helper a
    /// buffer short for good.
    pub fn send(&self, c: Command) {
        let line = c.line();
        for _ in 0..10 {
            match gpu_helper::send(&self.socket, &line, &[]) {
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    let mut fds = [rustix::event::PollFd::new(&self.socket, rustix::event::PollFlags::OUT)];
                    let wait = rustix::time::Timespec { tv_sec: 0, tv_nsec: 20_000_000 };
                    let _ = rustix::event::poll(&mut fds, Some(&wait));
                }
                _ => return,
            }
        }
    }

    /// After `gone`: why, if it wasn't a clean exit. Waits for the helper, which has
    /// closed its socket and so is ending.
    pub fn failure(&mut self) -> Option<String> {
        // A clean end of the socket is the helper exiting: bubblewrap follows once it has
        // reaped it, with its exit code, which says why. After a read error the helper may
        // still be running, so it's ended first and never waited on.
        // A close can also show up as a reset (the helper left with commands unread): a
        // moment's grace lets a helper that's exiting anyway finish, with its code.
        if !self.closed_cleanly {
            for _ in 0..10 {
                if matches!(self.child.try_wait(), Ok(Some(_))) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let _ = self.child.kill();
        }
        let status = self.child.wait().ok()?;
        match status.code() {
            Some(0) => None,
            Some(EXIT_NO_MPV) => Some("libmpv isn't installed".into()),
            Some(EXIT_SANDBOX) => Some("the sandbox video plays in couldn't be set up".into()),
            Some(EXIT_BAD_START) => Some("the player didn't start".into()),
            Some(EXIT_CANT_PLAY) | None => Some("the player stopped".into()),
            Some(_) => Some("the player stopped".into()),
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Closing the socket ends the helper; bubblewrap takes the jail with it.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn vendor_word(v: Vendor) -> &'static str {
    match v {
        Vendor::Nvidia => "nvidia",
        Vendor::Amd => "amd",
        Vendor::Intel => "intel",
        Vendor::Apple => "apple",
        Vendor::Other => "other",
    }
}

/// The helper's `main`, inside the jail: `HELPER_ARG VENDOR sound|silent WIDTH HEIGHT`.
/// Never returns.
pub fn helper_main(args: &[String]) -> ! {
    let vendor = match args.first().map(String::as_str) {
        Some("nvidia") => Vendor::Nvidia,
        Some("amd") => Vendor::Amd,
        Some("intel") => Vendor::Intel,
        Some("apple") => Vendor::Apple,
        Some("other") => Vendor::Other,
        _ => std::process::exit(EXIT_BAD_START),
    };
    let audio = match args.get(1).map(String::as_str) {
        Some("sound") => Audio::Pulse,
        Some("silent") => Audio::Off,
        _ => std::process::exit(EXIT_BAD_START),
    };
    // A song's cover art is drawn as its picture.
    let options = Options { render: RenderPath::Gpu, hwdec: Hwdec::For(vendor), audio, cover_art: true, start_paused: true };
    gpu_helper::run(&args[2..], &options, EXIT_SANDBOX, jail::lock_down_gpu_helper)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fifo_is_refused_without_waiting_for_a_writer() {
        let dir = std::env::temp_dir().join(format!("alias-view-fifo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fifo = dir.join("x.mp4");
        rustix::fs::mknodat(rustix::fs::CWD, &fifo, rustix::fs::FileType::Fifo, rustix::fs::Mode::from_raw_mode(0o600), 0).unwrap();
        let node = OwnedFd::from(File::open("/dev/null").unwrap());
        let started = Session::start(&fifo, node, (64, 64));
        assert_eq!(started.err().as_deref(), Some("it isn't a regular file"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn commands_are_the_lines_the_helper_reads() {
        assert_eq!(Command::SeekTo(-1.0).line(), "seekat 0.000", "never before the start");
        assert_eq!(Command::Volume(130.0).line(), "volume 100");
        assert_eq!(Command::Mute(true).line(), "mute");
        assert_eq!(Command::Size(0, 720).line(), "size 1 720");
        assert_eq!(Command::Release(2).line(), "release 2");
        // The words alias-playback's helper takes for the power changing.
        assert_eq!(Command::Battery(true).line(), "battery");
        assert_eq!(Command::Battery(false).line(), "mains");
    }
}
