//! HEIC and AVIF through libheif, the one C library here. Pure Rust HEVC decoding
//! doesn't exist in a usable form, and libheif with its codec threads decodes a 24 MP
//! HEIC in about 110 ms on this machine against about 550 ms single-threaded.
//!
//! The picture comes out of libheif as YCbCr planes, the codec's own layout, and is
//! turned into RGB a row at a time while it's shrunk. Asking libheif for RGB instead
//! would make a second full-size copy, 96 MB for 24 MP, just to throw most of it away.
//!
//! The decoding runs in a helper process, `alias-view --decode-helper`. libheif and its
//! codecs leave tens of megabytes in the C allocator's free lists after a big picture,
//! which a process can't hand back without unsafe calls into the C library. A helper
//! gives it all back when it exits, and a crash in a C codec on a hostile file ends
//! the helper, not the viewer. Starting it costs about 2 ms.
//!
//! The helper gets 30 seconds and 4 GiB. A 24 MP HEIC takes about 0.1 s here and the
//! biggest picture the viewer holds (268 MP) a second or two even on one core, so the
//! deadline only catches a codec that has hung, which would otherwise hold the loader's
//! one worker, and every picture after, for good. The memory is four times the largest
//! decoded picture (1 GiB), room for libheif's full-size planes at 16 bits and the copy
//! sent back; it's `RLIMIT_DATA`, which counts memory written to, not address space
//! merely reserved, so the C allocator's per-thread arenas don't eat into it.
//!
//! libheif applies the file's rotation and mirroring itself (HEIF's `irot` and `imir`,
//! which HEIF says take the place of EXIF's orientation), so EXIF supplies only the
//! date and camera here.

use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use libheif_rs::{ColorSpace, DecodingOptions, HeifContext, LibHeif, MatrixCoefficients};

use super::{Decoded, Info, Want, set_size, stored_box};
use crate::exif;
use crate::pixels::{self, Pixels};

pub const HELPER_ARG: &str = "--decode-helper";

/// The last helper's peak memory in KB, for `--headless-decode` to report honestly.
pub static HELPER_PEAK_KB: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How long a helper may run before it's killed, and the memory it may write to.
const HELPER_DEADLINE: Duration = Duration::from_secs(30);
const HELPER_MEMORY: u64 = 4 << 30;

pub fn decode(path: &Path, info: &mut Info, threads: usize, want: impl FnOnce(&Info) -> Want) -> Result<Decoded, String> {
    let exe = own_exe().map_err(|e| e.to_string())?;
    let mut helper = Command::new(exe);
    helper.arg(HELPER_ARG).arg(path);
    talk(helper, info, threads, want, HELPER_DEADLINE)
}

/// This program, to start again as the helper. After a package upgrade replaces the
/// running file, `current_exe` names ".../alias-view (deleted)", which can't be started:
/// the new file at the same path is used then. Without one, `/proc/self/exe` still
/// reaches the running file itself.
fn own_exe() -> std::io::Result<PathBuf> {
    Ok(undeleted(std::env::current_exe()?, Path::new("/proc/self/exe")))
}

fn undeleted(exe: PathBuf, running: &Path) -> PathBuf {
    let Some(path) = exe.as_os_str().as_bytes().strip_suffix(b" (deleted)").map(|b| Path::new(OsStr::from_bytes(b))) else { return exe };
    if path.is_file() { path.to_path_buf() } else { running.to_path_buf() }
}

/// Runs a helper and speaks its protocol, killing it at the deadline.
fn talk(mut helper: Command, info: &mut Info, threads: usize, want: impl FnOnce(&Info) -> Want, deadline: Duration) -> Result<Decoded, String> {
    let name = info.format.map_or("HEIF", |f| f.name());
    let mut child = helper.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("can't start the {name} decoder: {e}"))?;
    let watchdog = watch(&child, deadline);
    let mut to = child.stdin.take().ok_or("no pipe to the decoder")?;
    let mut from = BufReader::with_capacity(1 << 20, child.stdout.take().ok_or("no pipe from the decoder")?);
    let result = (|| {
        let mut line = String::new();
        from.read_line(&mut line).map_err(|e| e.to_string())?;
        let f: Vec<&str> = line.trim_end_matches('\n').split('\t').collect();
        match f.as_slice() {
            ["info", w, h, taken, camera] => {
                info.width = w.parse().unwrap_or(0);
                info.height = h.parse().unwrap_or(0);
                info.taken = (!taken.is_empty()).then(|| taken.to_string());
                info.camera = (!camera.is_empty()).then(|| camera.to_string());
            }
            ["error", msg] => return Err(msg.to_string()),
            _ => return Err(format!("the {name} decoder stopped")),
        }
        let reply = match want(info) {
            Want::Full => format!("full\t0\t0\t{threads}\n"),
            Want::Fit(w, h) => format!("fit\t{w}\t{h}\t{threads}\n"),
        };
        to.write_all(reply.as_bytes()).map_err(|e| e.to_string())?;
        drop(to);
        line.clear();
        from.read_line(&mut line).map_err(|e| e.to_string())?;
        let f: Vec<&str> = line.trim_end_matches('\n').split('\t').collect();
        match f.as_slice() {
            ["pixels", w, h, opaque, peak] => {
                HELPER_PEAK_KB.fetch_max(peak.parse().unwrap_or(0), std::sync::atomic::Ordering::Relaxed);
                let (w, h): (u32, u32) = (w.parse().unwrap_or(0), h.parse().unwrap_or(0));
                let mut p = Pixels::new(w, h, *opaque == "1")?;
                from.read_exact(bytemuck::cast_slice_mut(&mut p.px)).map_err(|_| format!("the {name} decoder stopped"))?;
                Ok(Decoded { info: Info::default(), pixels: p, anim: None })
            }
            ["error", msg] => Err(msg.to_string()),
            _ => Err(format!("the {name} decoder stopped")),
        }
    })();
    // Both pipes closed before waiting (stdin went with the closure, whichever way it
    // returned): a helper still writing then stops on a broken pipe, rather than
    // blocking on a full one while this waits for it to exit.
    drop(from);
    let _ = child.wait();
    let killed = watchdog.is_some_and(|w| w.join().unwrap_or(false));
    // A helper that finished just as the deadline came still sent a good picture.
    match result {
        Err(_) if killed => Err(format!("the {name} decoder took longer than {} seconds", deadline.as_secs())),
        r => r,
    }
}

/// Kills `child` if it's still running at the deadline, and says whether it did. A
/// pidfd names this one process, so a kill can't reach another that reused its number.
fn watch(child: &Child, deadline: Duration) -> Option<std::thread::JoinHandle<bool>> {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};
    let pidfd = pidfd_open(Pid::from_child(child), PidfdFlags::empty()).ok()?;
    let until = Instant::now() + deadline;
    std::thread::Builder::new()
        .name("alias-view-heif-watch".into())
        .spawn(move || {
            loop {
                let left = until.saturating_duration_since(Instant::now());
                let timeout = Timespec { tv_sec: left.as_secs() as _, tv_nsec: left.subsec_nanos() as _ };
                let mut fds = [PollFd::new(&pidfd, PollFlags::IN)];
                match poll(&mut fds, Some(&timeout)) {
                    // Readable: the helper has exited.
                    Ok(n) if n > 0 => return false,
                    Ok(_) => return pidfd_send_signal(&pidfd, Signal::KILL).is_ok(),
                    Err(rustix::io::Errno::INTR) => continue,
                    Err(_) => return false,
                }
            }
        })
        .ok()
}

/// The helper's side: reads the file, says its size, waits for the size to decode at,
/// and sends the pixels back.
pub fn helper_main(path: &Path) -> i32 {
    use rustix::process::{Resource, Rlimit, setrlimit};
    let _ = setrlimit(Resource::Data, Rlimit { current: Some(HELPER_MEMORY), maximum: Some(HELPER_MEMORY) });
    let mut out = std::io::BufWriter::with_capacity(1 << 20, std::io::stdout().lock());
    let mut info = Info::default();
    let name = path.extension().map(|e| e.to_string_lossy().to_lowercase());
    info.format = Some(if name.as_deref() == Some("avif") { super::Format::Avif } else { super::Format::Heic });
    let threads = std::cell::Cell::new(1usize);
    let clean = |s: &Option<String>| s.clone().unwrap_or_default().replace(['\t', '\n'], " ");
    let result = decode_here(
        path,
        &mut info,
        |i: &Info| {
            let _ = writeln!(out, "info\t{}\t{}\t{}\t{}", i.width, i.height, clean(&i.taken), clean(&i.camera));
            let _ = out.flush();
            let mut line = String::new();
            let _ = std::io::stdin().read_line(&mut line);
            let f: Vec<&str> = line.trim_end().split('\t').collect();
            match f.as_slice() {
                [kind, w, h, t] => {
                    threads.set(t.parse().unwrap_or(1));
                    if *kind == "fit" { Want::Fit(w.parse().unwrap_or(1920), h.parse().unwrap_or(1080)) } else { Want::Full }
                }
                _ => Want::Full,
            }
        },
        &threads,
    );
    match result {
        Ok(d) => {
            let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
            let peak = status.lines().find_map(|l| l.strip_prefix("VmHWM:")).and_then(|v| v.split_whitespace().next()).unwrap_or("0").to_string();
            let _ = writeln!(out, "pixels\t{}\t{}\t{}\t{peak}", d.pixels.w, d.pixels.h, if d.pixels.opaque { 1 } else { 0 });
            let _ = out.write_all(bytemuck::cast_slice(&d.pixels.px));
        }
        Err(e) => {
            let _ = writeln!(out, "error\t{}", e.replace(['\t', '\n'], " "));
        }
    }
    let _ = out.flush();
    0
}

fn decode_here(path: &Path, info: &mut Info, want: impl FnOnce(&Info) -> Want, threads: &std::cell::Cell<usize>) -> Result<Decoded, String> {
    let name = info.format.map_or("HEIF", |f| f.name());
    let bad = |e: libheif_rs::HeifError| format!("broken {name} ({})", e.message);
    let path_str = path.to_str().ok_or("the file name isn't UTF-8, which libheif needs")?;
    let ctx = HeifContext::read_from_file(path_str).map_err(bad)?;
    let handle = ctx.primary_image_handle().map_err(bad)?;
    let mut ids = [0u32; 4];
    let n = handle.metadata_block_ids(&mut ids, b"Exif");
    if let Some(&id) = ids[..n].first()
        && let Ok(raw) = handle.metadata(id)
    {
        // HEIF's EXIF starts with the offset to the TIFF header.
        let skip = raw.get(..4).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize) + 4;
        let e = exif::parse(raw.get(skip..).unwrap_or(&[]));
        info.taken = e.taken;
        info.camera = e.camera;
    }
    let (w, h) = (handle.width(), handle.height());
    set_size(info, w, h, 1);
    let target = stored_box(want(info), w, h, 1);
    // libheif decodes the whole picture before a row of it is read.
    pixels::check_size(w, h)?;
    let threads = threads.get().max(1);
    let (matrix, full_range) = match handle.color_profile_nclx() {
        Some(p) => (p.matrix_coefficients(), p.full_range_flag() != 0),
        None => (MatrixCoefficients::ITU_R_BT_601_6, true),
    };
    let lib = LibHeif::new();
    let mut opts = DecodingOptions::new().ok_or("libheif is out of memory")?;
    opts.set_convert_hdr_to_8bit(true);
    opts.set_num_codec_threads(threads.min(16) as u32);
    let img = lib.decode(&handle, ColorSpace::Undefined, Some(opts)).map_err(bad)?;
    drop(handle);
    let planes = img.planes();
    let (iw, ih) = (img.width(), img.height());
    let alpha = planes.a.as_ref().map(|a| (a.data, a.stride));
    let mut out = Pixels::new(target.0, target.1, alpha.is_none())?;
    type Row<'a> = Box<dyn Fn(u32, &mut [u32]) + Sync + 'a>;
    let row: Row = if let (Some(y), Some(cb), Some(cr)) = (&planes.y, &planes.cb, &planes.cr) {
        let m = Matrix::new(matrix, full_range);
        let (ys, cs) = (y.stride, cb.stride);
        // Chroma planes at half width or height for 4:2:0 and 4:2:2.
        let hs = if cb.width < y.width { 1 } else { 0 };
        let vs = if cb.height < y.height { 1 } else { 0 };
        let (yd, cbd, crd) = (y.data, cb.data, cr.data);
        Box::new(move |r: u32, buf: &mut [u32]| {
            let yrow = &yd[r as usize * ys..];
            let crow = (r >> vs) as usize * cs;
            let (cbrow, crrow) = (&cbd[crow..], &crd[crow..]);
            let arow = alpha.map(|(a, s)| &a[r as usize * s..]);
            for (x, p) in buf.iter_mut().enumerate() {
                let c = x >> hs;
                let rgb = m.rgb(yrow[x], cbrow[c], crrow[c]);
                *p = match arow {
                    Some(a) => {
                        let [r, g, b] = rgb;
                        pixels::from_rgba(r, g, b, a[x])
                    }
                    None => pixels::argb(255, rgb[0] as u32, rgb[1] as u32, rgb[2] as u32),
                };
            }
        })
    } else if let Some(y) = &planes.y {
        let (yd, ys) = (y.data, y.stride);
        Box::new(move |r: u32, buf: &mut [u32]| {
            let yrow = &yd[r as usize * ys..];
            for (x, p) in buf.iter_mut().enumerate() {
                let v = yrow[x] as u32;
                *p = pixels::argb(255, v, v, v);
            }
        })
    } else if let (Some(r), Some(g), Some(b)) = (&planes.r, &planes.g, &planes.b) {
        let (rd, gd, bd, s) = (r.data, g.data, b.data, r.stride);
        Box::new(move |y: u32, buf: &mut [u32]| {
            let o = y as usize * s;
            for (x, p) in buf.iter_mut().enumerate() {
                *p = pixels::argb(255, rd[o + x] as u32, gd[o + x] as u32, bd[o + x] as u32);
            }
        })
    } else {
        return Err(format!("{name} in a layout Alias View can't read"));
    };
    pixels::area_from(row.as_ref(), iw, ih, (0.0, 0.0, iw as f64, ih as f64), &mut out.px, target.0, target.1, threads);
    drop(row);
    drop(img);
    if !out.opaque {
        out.opaque = out.px.iter().all(|p| p >> 24 == 255);
    }
    Ok(Decoded { info: Info::default(), pixels: out, anim: None })
}

/// YCbCr to RGB for the matrix the file names, in 16.16 fixed point.
#[derive(Clone, Copy)]
struct Matrix {
    cr_r: i32,
    cb_g: i32,
    cr_g: i32,
    cb_b: i32,
    y_mul: i32,
    y_off: i32,
}

impl Matrix {
    fn new(m: MatrixCoefficients, full: bool) -> Self {
        let (kr, kb) = match m {
            MatrixCoefficients::ITU_R_BT_709_5 => (0.2126, 0.0722),
            MatrixCoefficients::ITU_R_BT_2020_2_NonConstantLuminance | MatrixCoefficients::ITU_R_BT_2020_2_ConstantLuminance => (0.2627, 0.0593),
            MatrixCoefficients::SMPTE_240M => (0.212, 0.087),
            _ => (0.299, 0.114),
        };
        let kg = 1.0 - kr - kb;
        let f = |v: f64| (v * 65536.0).round() as i32;
        let (y_mul, y_off, c_mul) = if full { (1.0, 0, 1.0) } else { (255.0 / 219.0, 16, 255.0 / 224.0) };
        Matrix {
            cr_r: f(2.0 * (1.0 - kr) * c_mul),
            cb_g: f(2.0 * (1.0 - kb) * kb / kg * c_mul),
            cr_g: f(2.0 * (1.0 - kr) * kr / kg * c_mul),
            cb_b: f(2.0 * (1.0 - kb) * c_mul),
            y_mul: f(y_mul),
            y_off,
        }
    }

    #[inline(always)]
    fn rgb(&self, y: u8, cb: u8, cr: u8) -> [u8; 3] {
        let y = (y as i32 - self.y_off) * self.y_mul + 32768;
        let (cb, cr) = (cb as i32 - 128, cr as i32 - 128);
        let c = |v: i32| (v >> 16).clamp(0, 255) as u8;
        [c(y + self.cr_r * cr), c(y - self.cb_g * cb - self.cr_g * cr), c(y + self.cb_b * cb)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heic() -> Info {
        Info { format: Some(super::super::Format::Heic), ..Default::default() }
    }

    fn sh(script: &str) -> Command {
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        c
    }

    #[test]
    fn a_hung_helper_is_killed_at_the_deadline() {
        let t = Instant::now();
        let err = talk(sh("exec sleep 60"), &mut heic(), 1, |_| Want::Full, Duration::from_millis(500)).err().unwrap();
        assert!(err.contains("took longer"), "{err}");
        assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
    }

    #[test]
    fn a_helper_that_talks_nonsense_is_not_waited_on_forever() {
        // The first line is wrong, and it then has far more to write than a pipe holds:
        // waiting while still holding its stdout left it blocked until the deadline.
        let t = Instant::now();
        let err = talk(sh("echo nonsense; exec head -c 100000000 /dev/zero"), &mut heic(), 1, |_| Want::Full, Duration::from_secs(20)).err().unwrap();
        assert!(err.contains("stopped"), "{err}");
        assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
    }

    #[test]
    fn after_an_upgrade_the_helper_starts_from_the_new_file() {
        let dir = std::env::temp_dir().join(format!("alias-view-exe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("alias-view");
        std::fs::write(&exe, b"new").unwrap();
        let running = Path::new("/proc/self/exe");
        assert_eq!(undeleted(dir.join("alias-view (deleted)"), running), exe);
        assert_eq!(undeleted(exe.clone(), running), exe);
        // Removed and not replaced: the running file itself.
        assert_eq!(undeleted(dir.join("gone (deleted)"), running), running);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn full_range_bt601_matches_jfif() {
        let m = Matrix::new(MatrixCoefficients::ITU_R_BT_601_6, true);
        assert_eq!(m.rgb(128, 128, 128), [128, 128, 128]);
        let [r, g, b] = m.rgb(76, 85, 255);
        assert!(r >= 253 && g <= 2 && b <= 2, "{r} {g} {b}");
    }

    #[test]
    fn limited_range_stretches_16_to_235() {
        let m = Matrix::new(MatrixCoefficients::ITU_R_BT_709_5, false);
        assert_eq!(m.rgb(16, 128, 128), [0, 0, 0]);
        assert_eq!(m.rgb(235, 128, 128), [255, 255, 255]);
    }
}
