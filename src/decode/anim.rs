//! GIF and WebP, which can move. The first frame is decoded like any picture; the rest
//! come from a thread that stays one frame ahead and then waits, so a paused or hidden
//! animation costs nothing, and only one frame at window size is ever held.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
use std::time::Duration;

use super::{Decoded, Info, Want, describe, set_size, stored_box};
use crate::exif::{self, Exif};
use crate::pixels::{self, Pixels};

pub struct Frame {
    pub pixels: Pixels,
    pub delay: Duration,
}

/// Plays the frames after the first. Dropping it stops the thread.
pub struct Player {
    pub first_delay: Duration,
    rx: Receiver<Frame>,
}

/// What the frame thread has for the player now.
pub enum Next {
    Frame(Frame),
    /// Still decoding; its arrival wakes the main loop.
    NotYet,
    /// The thread has stopped: the last loop played, or the file went bad.
    Ended,
}

impl Player {
    /// The next frame, if the thread has it ready.
    pub fn next(&self) -> Next {
        match self.rx.try_recv() {
            Ok(f) => Next::Frame(f),
            Err(TryRecvError::Empty) => Next::NotYet,
            Err(TryRecvError::Disconnected) => Next::Ended,
        }
    }

    #[cfg(test)]
    pub fn from_channel(rx: Receiver<Frame>, first_delay: Duration) -> Player {
        Player { first_delay, rx }
    }
}

/// Browsers treat a delay this short as a mistake and slow it down; so does this.
fn delay_of(ms: u32) -> Duration {
    Duration::from_millis(if ms <= 10 { 100 } else { ms as u64 })
}

fn spawn<S: Send + 'static>(mut source: S, mut step: impl FnMut(&mut S) -> Option<Frame> + Send + 'static) -> Receiver<Frame> {
    let (tx, rx): (SyncSender<Frame>, Receiver<Frame>) = sync_channel(1);
    let _ = std::thread::Builder::new().name("alias-view-anim".into()).spawn(move || {
        while let Some(f) = step(&mut source) {
            if tx.send(f).is_err() {
                return;
            }
            crate::wake::wake();
        }
    });
    rx
}

struct Gif {
    path: std::path::PathBuf,
    dec: gif::Decoder<BufReader<File>>,
    /// The logical screen, premultiplied, as frames build it up.
    canvas: Pixels,
    /// The canvas before the last frame, for frames that ask to be undone.
    saved: Option<Vec<u32>>,
    last: Option<(gif::DisposalMethod, (u32, u32, u32, u32))>,
    target: (u32, u32),
    loops_left: Option<u16>,
    threads: usize,
}

fn open_gif(path: &Path) -> Result<gif::Decoder<BufReader<File>>, String> {
    let mut opts = gif::DecodeOptions::new();
    opts.set_color_output(gif::ColorOutput::RGBA);
    opts.set_memory_limit(gif::MemoryLimit::Bytes(std::num::NonZeroU64::new(1 << 30).expect("nonzero")));
    opts.read_info(BufReader::new(File::open(path).map_err(|e| describe(&e))?)).map_err(|e| format!("broken GIF ({e})"))
}

/// Clears what the last frame asked to have cleared before the next one is drawn.
fn undo(canvas: &mut Pixels, saved: &mut Option<Vec<u32>>, last: Option<(gif::DisposalMethod, (u32, u32, u32, u32))>) {
    let (cw, ch) = (canvas.w, canvas.h);
    match last {
        Some((gif::DisposalMethod::Background, (x, y, w, h))) => {
            for row in y..(y + h).min(ch) {
                let a = (row * cw + x.min(cw)) as usize;
                let b = (row * cw + (x + w).min(cw)) as usize;
                canvas.px[a..b].fill(0);
            }
        }
        Some((gif::DisposalMethod::Previous, _)) => {
            if let Some(s) = saved.take() {
                canvas.px = s;
            }
        }
        _ => {}
    }
}

impl Gif {
    /// Composes the next frame. At the end, with `restart`, starts over while loops remain.
    fn step(&mut self, restart: bool) -> Option<Frame> {
        for attempt in 0..2 {
            let Gif { dec, canvas, saved, last, .. } = self;
            match dec.read_next_frame() {
                Ok(Some(f)) => {
                    let (fx, fy, fw, fh) = (f.left as u32, f.top as u32, f.width as u32, f.height as u32);
                    let delay = delay_of(f.delay as u32 * 10);
                    undo(canvas, saved, last.take());
                    if f.dispose == gif::DisposalMethod::Previous {
                        *saved = Some(canvas.px.clone());
                    }
                    let (cw, ch) = (canvas.w, canvas.h);
                    for (y, src) in (0..fh.min(ch.saturating_sub(fy))).zip(f.buffer.chunks(fw.max(1) as usize * 4)) {
                        let row = &mut canvas.px[((fy + y) * cw) as usize..][..cw as usize];
                        for (x, c) in src.as_chunks::<4>().0.iter().enumerate().take(cw.saturating_sub(fx) as usize) {
                            if c[3] != 0 {
                                row[fx as usize + x] = pixels::from_rgba(c[0], c[1], c[2], c[3]);
                            }
                        }
                    }
                    *last = Some((f.dispose, (fx, fy, fw, fh)));
                    let pixels = if self.target == (cw, ch) {
                        let mut p = self.canvas.clone();
                        p.opaque = p.px.iter().all(|v| v >> 24 == 255);
                        p
                    } else {
                        let mut p = pixels::area(&self.canvas, (0.0, 0.0, cw as f64, ch as f64), self.target.0, self.target.1, self.threads).ok()?;
                        p.opaque = p.px.iter().all(|v| v >> 24 == 255);
                        p
                    };
                    return Some(Frame { pixels, delay });
                }
                Ok(None) | Err(_) if attempt == 0 && restart => {
                    match &mut self.loops_left {
                        Some(0) => return None,
                        Some(n) => *n -= 1,
                        None => {}
                    }
                    self.dec = open_gif(&self.path).ok()?;
                    self.canvas.px.fill(0);
                    self.saved = None;
                    self.last = None;
                }
                _ => return None,
            }
        }
        None
    }
}

pub fn decode_gif(path: &Path, info: &mut Info, threads: usize, want: impl FnOnce(&Info) -> Want) -> Result<Decoded, String> {
    let dec = open_gif(path)?;
    let (w, h) = (dec.width() as u32, dec.height() as u32);
    set_size(info, w, h, 1);
    let target = stored_box(want(info), w, h, 1);
    // Frames are composed on a canvas the GIF's full size.
    let canvas = Pixels::new(w, h, false)?;
    let loops_left = match dec.repeat() {
        gif::Repeat::Infinite => None,
        gif::Repeat::Finite(n) => Some(n),
    };
    let mut g = Gif { path: path.to_path_buf(), dec, canvas, saved: None, last: None, target, loops_left, threads };
    let first = g.step(false).ok_or("broken GIF (no frames)")?;
    // A second frame means it moves; it waits in the channel for its turn.
    let second = g.step(false);
    let anim = second.map(|second| {
        let mut pending = Some(second);
        let rx = spawn(g, move |g| pending.take().or_else(|| g.step(true)));
        Player { first_delay: first.delay, rx }
    });
    info.animated = anim.is_some();
    let mut p = first.pixels;
    p.opaque = p.px.iter().all(|v| v >> 24 == 255);
    Ok(Decoded { info: Info::default(), pixels: p, anim })
}

struct Webp {
    dec: image_webp::WebPDecoder<BufReader<File>>,
    buf: Vec<u8>,
    w: u32,
    h: u32,
    target: (u32, u32),
    o: u8,
    alpha: bool,
}

impl Webp {
    fn step(&mut self) -> Option<Frame> {
        let ms = match self.dec.read_frame(&mut self.buf) {
            Ok(ms) => ms,
            Err(_) => {
                self.dec.reset_animation();
                self.dec.read_frame(&mut self.buf).ok()?
            }
        };
        Some(Frame { pixels: self.pixels(1).ok()?, delay: delay_of(ms) })
    }

    fn pixels(&self, threads: usize) -> Result<Pixels, String> {
        let p = pixels::from_bytes(&self.buf, self.w, self.h, if self.alpha { 4 } else { 3 }, self.target, threads)?;
        exif::orient(p, self.o)
    }
}

pub fn decode_webp(path: &Path, info: &mut Info, threads: usize, want: impl FnOnce(&Info) -> Want) -> Result<Decoded, String> {
    let file = BufReader::with_capacity(256 * 1024, File::open(path).map_err(|e| describe(&e))?);
    let mut dec = image_webp::WebPDecoder::new(file).map_err(|e| format!("broken WebP ({e})"))?;
    let ex = dec.exif_metadata().ok().flatten().map(|e| exif::parse(&e)).unwrap_or(Exif { orientation: 1, ..Default::default() });
    info.taken = ex.taken.clone();
    info.camera = ex.camera.clone();
    let (w, h) = dec.dimensions();
    let o = ex.orientation;
    set_size(info, w, h, o);
    let target = stored_box(want(info), w, h, o);
    let alpha = dec.has_alpha();
    // The decoder writes the whole picture into one buffer.
    pixels::check_size(w, h)?;
    let size = dec.output_buffer_size().ok_or("WebP too big")?;
    let animated = dec.is_animated() && dec.num_frames() > 1;
    let mut wp = Webp { dec, buf: pixels::try_vec(0, size)?, w, h, target, o, alpha };
    if !animated {
        wp.dec.read_image(&mut wp.buf).map_err(|e| format!("broken WebP ({e})"))?;
        let p = wp.pixels(threads)?;
        drop(wp);
        return Ok(Decoded { info: Info::default(), pixels: p, anim: None });
    }
    let first = wp.step().ok_or("broken WebP (no frames)")?;
    info.animated = true;
    let rx = spawn(wp, |wp| wp.step());
    Ok(Decoded { info: Info::default(), pixels: first.pixels, anim: Some(Player { first_delay: first.delay, rx }) })
}
