//! GIF and WebP, which can move. The first frame is decoded like any picture; the rest
//! come from a thread that stays one frame ahead and then waits, so a paused or hidden
//! animation costs nothing, and only one frame at window size is ever held.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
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

impl Player {
    /// The next frame, if the thread has it ready.
    pub fn next(&self) -> Option<Frame> {
        self.rx.try_recv().ok()
    }
}

/// Browsers treat a delay this short as a mistake and slow it down; so does this.
fn delay_of(ms: u32) -> Duration {
    Duration::from_millis(if ms <= 10 { 100 } else { ms as u64 })
}

fn spawn<S: Send + 'static>(mut source: S, mut step: impl FnMut(&mut S) -> Option<Frame> + Send + 'static) -> Receiver<Frame> {
    let (tx, rx): (SyncSender<Frame>, Receiver<Frame>) = sync_channel(1);
    let _ = std::thread::Builder::new().name("aliasview-anim".into()).spawn(move || {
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
    canvas: Vec<u32>,
    /// The canvas before the last frame, for frames that ask to be undone.
    saved: Option<Vec<u32>>,
    last: Option<(gif::DisposalMethod, (u32, u32, u32, u32))>,
    w: u32,
    h: u32,
    target: (u32, u32),
    loops_left: Option<u16>,
}

fn open_gif(path: &Path) -> Result<gif::Decoder<BufReader<File>>, String> {
    let mut opts = gif::DecodeOptions::new();
    opts.set_color_output(gif::ColorOutput::RGBA);
    opts.set_memory_limit(gif::MemoryLimit::Bytes(std::num::NonZeroU64::new(1 << 30).expect("nonzero")));
    opts.read_info(BufReader::new(File::open(path).map_err(|e| describe(&e))?)).map_err(|e| format!("broken GIF ({e})"))
}

impl Gif {
    /// Composes the next frame. At the end, starts over while loops remain.
    fn step(&mut self) -> Option<Frame> {
        for attempt in 0..2 {
            match self.dec.read_next_frame() {
                Ok(Some(f)) => {
                    let (fx, fy, fw, fh) = (f.left as u32, f.top as u32, f.width as u32, f.height as u32);
                    let dispose = f.dispose;
                    let delay = delay_of(f.delay as u32 * 10);
                    let buffer = f.buffer.to_vec();
                    self.undo_last();
                    if dispose == gif::DisposalMethod::Previous {
                        self.saved = Some(self.canvas.clone());
                    }
                    for y in 0..fh {
                        let cy = fy + y;
                        if cy >= self.h {
                            break;
                        }
                        for x in 0..fw {
                            let cx = fx + x;
                            if cx >= self.w {
                                break;
                            }
                            let i = ((y * fw + x) * 4) as usize;
                            let Some(c) = buffer.get(i..i + 4) else { break };
                            if c[3] != 0 {
                                self.canvas[(cy * self.w + cx) as usize] = pixels::from_rgba(c[0], c[1], c[2], c[3]);
                            }
                        }
                    }
                    self.last = Some((dispose, (fx, fy, fw, fh)));
                    let full = Pixels { w: self.w, h: self.h, px: self.canvas.clone(), opaque: false };
                    let pixels = if self.target == (self.w, self.h) { full } else { pixels::area(&full, (0.0, 0.0, self.w as f64, self.h as f64), self.target.0, self.target.1, 1) };
                    return Some(Frame { pixels, delay });
                }
                Ok(None) | Err(_) if attempt == 0 => {
                    match &mut self.loops_left {
                        Some(0) => return None,
                        Some(n) => *n -= 1,
                        None => {}
                    }
                    self.dec = open_gif(&self.path).ok()?;
                    self.canvas.fill(0);
                    self.saved = None;
                    self.last = None;
                }
                _ => return None,
            }
        }
        None
    }

    fn undo_last(&mut self) {
        match self.last.take() {
            Some((gif::DisposalMethod::Background, (x, y, w, h))) => {
                for row in y..(y + h).min(self.h) {
                    let a = (row * self.w + x.min(self.w)) as usize;
                    let b = (row * self.w + (x + w).min(self.w)) as usize;
                    self.canvas[a..b].fill(0);
                }
            }
            Some((gif::DisposalMethod::Previous, _)) => {
                if let Some(s) = self.saved.take() {
                    self.canvas = s;
                }
            }
            _ => {}
        }
    }
}

pub fn decode_gif(path: &Path, info: &mut Info, _threads: usize, want: impl FnOnce(&Info) -> Want) -> Result<Decoded, String> {
    let dec = open_gif(path)?;
    let (w, h) = (dec.width() as u32, dec.height() as u32);
    set_size(info, w, h, 1);
    let target = stored_box(want(info), w, h, 1);
    let loops_left = match dec.repeat() {
        gif::Repeat::Infinite => None,
        gif::Repeat::Finite(n) => Some(n),
    };
    let mut g = Gif { path: path.to_path_buf(), dec, canvas: vec![0; w as usize * h as usize], saved: None, last: None, w, h, target, loops_left };
    let first = g.step().ok_or("broken GIF (no frames)")?;
    // A second frame means it moves; it waits in the channel for its turn.
    let second = g.step();
    let anim = second.map(|second| {
        let mut pending = Some(second);
        let rx = spawn(g, move |g| pending.take().or_else(|| g.step()));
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
        Some(Frame { pixels: self.pixels(), delay: delay_of(ms) })
    }

    fn pixels(&self) -> Pixels {
        let p = if self.alpha {
            pixels::rgba_rows(self.w, self.h, &self.buf)
        } else {
            Pixels { w: self.w, h: self.h, px: self.buf.chunks_exact(3).map(|c| pixels::argb(255, c[0] as u32, c[1] as u32, c[2] as u32)).collect(), opaque: true }
        };
        super::finish(p, self.target, self.o, 1)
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
    let size = dec.output_buffer_size().ok_or("WebP too big")?;
    let animated = dec.is_animated() && dec.num_frames() > 1;
    let mut wp = Webp { dec, buf: vec![0; size], w, h, target, o, alpha };
    if !animated {
        wp.dec.read_image(&mut wp.buf).map_err(|e| format!("broken WebP ({e})"))?;
        let mut p = wp.pixels();
        drop(wp);
        if alpha {
            p.opaque = p.px.iter().all(|v| v >> 24 == 255);
        }
        let _ = threads;
        return Ok(Decoded { info: Info::default(), pixels: p, anim: None });
    }
    let first = wp.step().ok_or("broken WebP (no frames)")?;
    info.animated = true;
    let rx = spawn(wp, |wp| wp.step());
    Ok(Decoded { info: Info::default(), pixels: first.pixels, anim: Some(Player { first_delay: first.delay, rx }) })
}
