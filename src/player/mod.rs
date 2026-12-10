//! Video and music (ALI-2358). A file the viewer recognises as video or sound plays in the
//! jailed GPU helper (`gpu`); its frames, or a song's cover art, show in a subsurface above
//! the window. The window's own surface keeps the background and whatever is drawn over it.

pub mod bar;
pub mod gpu;
pub mod icons;

use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};

use alias_playback::helper::PlayState;

use crate::canvas::Rect;
use crate::wl::{VIDEO_SLOTS, VideoBuffer, Wl};
use gpu::{Command, MetaField, Said, Session};

/// The containers aliasOS sends to a video player (`install/user/mimetypes.sh`), and every
/// other name shared-mime-info gives their types, so whatever the desktop file's `MimeType=`
/// brings in plays: .f4v, .lrv and .lrf are MP4; .qt and .moov QuickTime; .divx and .avf
/// AVI; .vob and .mpe MPEG; .3gpp, .3gp2 and .3gpp2 3GPP. Left out: .qtvr (QuickTime VR
/// panoramas and object movies, which libmpv can't show as they're meant to be).
const VIDEO: &[&str] = &[
    "mp4", "m4v", "f4v", "lrv", "lrf", "mkv", "webm", "mov", "qt", "moov", "avi", "divx", "avf", "flv", "wmv", "mpeg", "mpg", "mpe", "vob", "ogv", "ogm", "3gp", "3gpp", "3g2", "3gp2", "3gpp2", "asf",
];
/// Sound files. Plain `.ogg` is here: it's nearly always sound, and a video in one still
/// plays, shown as its picture. So are .mp2 (MPEG audio, `audio/mp2`) and .3ga (3GPP's
/// sound-only name, AMR from phone recorders), though shared-mime-info also gives them
/// video types. .mpga is MP3, .f4a MP4 audio, .adts AAC, .spx Speex in Ogg and .wvp WavPack.
const MUSIC: &[&str] = &["mp3", "mpga", "mp2", "flac", "ogg", "oga", "opus", "spx", "m4a", "f4a", "aac", "adts", "wav", "wma", "aif", "aiff", "mka", "wv", "wvp", "ape", "3ga"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Video,
    Music,
}

pub fn kind_of_name(name: &str) -> Option<Kind> {
    let (stem, ext) = name.rsplit_once('.')?;
    if stem.is_empty() {
        return None;
    }
    let is = |list: &[&str]| list.iter().any(|e| ext.eq_ignore_ascii_case(e));
    if is(VIDEO) {
        Some(Kind::Video)
    } else if is(MUSIC) {
        Some(Kind::Music)
    } else {
        None
    }
}

pub fn kind_of(path: &Path) -> Option<Kind> {
    kind_of_name(&path.file_name()?.to_string_lossy())
}

/// Where the player is, in the words the screen and the screen reader use.
#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Opening,
    Playing,
    Paused,
    /// Stopped on its last frame.
    Ended,
    Failed(String),
}

/// The song's tags, as the helper said them (already cleaned).
#[derive(Clone, Debug, Default, PartialEq, Hash)]
pub struct Meta {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
}

/// One video or song, open.
pub struct Media {
    pub path: PathBuf,
    pub kind: Kind,
    session: Option<Session>,
    pub state: PlayState,
    /// The helper has said where it is at least once.
    pub heard: bool,
    buffers: [Option<VideoBuffer>; VIDEO_SLOTS],
    /// The buffer on screen.
    pub shown: Option<usize>,
    /// It has a picture: a video's frames or a song's cover art. `None` until known.
    pub has_picture: Option<bool>,
    pub meta: Meta,
    pub error: Option<String>,
    /// The size asked of the helper, so it's only told of changes.
    asked: (u32, u32),
    /// A song that ended has gone on to the next one (or found none), once.
    pub advanced: bool,
    /// Where a seek just went, for MPRIS's Seeked signal.
    seeked: Option<f64>,
    /// Asked to pause while still opening.
    opening_paused: bool,
    /// Where to pick up once loaded, and whether to play: set when the same file opens
    /// again after the grid closed it.
    pub resume: Option<(f64, bool)>,
    /// Released by the compositor while still on screen: given back once replaced.
    released_early: [bool; VIDEO_SLOTS],
    /// The box the frame on screen was placed in.
    placed: Option<Rect>,
}

impl Media {
    /// Its helper scales differently on battery (an M1's), so the power is worth watching.
    pub fn watches_power(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.apple)
    }

    /// The machine started (`true`) or stopped running on battery.
    pub fn set_on_battery(&self, on_battery: bool) {
        if let Some(s) = self.session.as_ref().filter(|s| s.apple) {
            s.send(Command::Battery(on_battery));
        }
    }

    /// Opens `path` in a new helper on the card at `node`, playing from the start, with the
    /// volume and mute the last file had. On battery, an M1's helper is told so at once.
    pub fn open(path: PathBuf, kind: Kind, node: Result<OwnedFd, String>, size: (u32, u32), volume: f64, muted: bool, on_battery: bool) -> Media {
        let mut m = Media {
            path,
            kind,
            session: None,
            state: PlayState { volume, muted, ..PlayState::default() },
            heard: false,
            buffers: Default::default(),
            shown: None,
            has_picture: None,
            meta: Meta::default(),
            error: None,
            asked: size,
            advanced: false,
            seeked: None,
            opening_paused: false,
            resume: None,
            released_early: [false; VIDEO_SLOTS],
            placed: None,
        };
        match node.and_then(|node| Session::start(&m.path, node, size)) {
            Ok(s) => {
                s.send(Command::Volume(volume));
                s.send(Command::Mute(muted));
                // It starts as on mains.
                if on_battery && s.apple {
                    s.send(Command::Battery(true));
                }
                s.send(Command::Play);
                m.session = Some(s);
            }
            Err(e) => m.error = Some(e),
        }
        m
    }

    /// A media file that can't be opened at all, with why.
    pub fn failed(path: PathBuf, kind: Kind, why: String) -> Media {
        Media::open(path, kind, Err(why), (1, 1), 100.0, false, false)
    }

    /// The screen should stay awake: a video is playing, as with mpv. A song, a video file
    /// with no picture (an audio-only .mp4, say), or a video that's paused, ended, opening or
    /// failed lets the screensaver and the lock come as usual. Read from the fields, not
    /// `phase()`, which would copy an error's text on every wake.
    pub fn keeps_screen_awake(&self) -> bool {
        let playing = self.error.is_none() && self.heard && !self.state.ended && !self.state.paused;
        keeps_screen_awake(self.kind, playing, self.has_picture)
    }

    pub fn phase(&self) -> Phase {
        if let Some(e) = &self.error {
            Phase::Failed(e.clone())
        } else if !self.heard {
            Phase::Opening
        } else if self.state.ended {
            Phase::Ended
        } else if self.state.paused {
            Phase::Paused
        } else {
            Phase::Playing
        }
    }

    pub fn session_fd(&self) -> Option<std::os::fd::BorrowedFd<'_>> {
        self.session.as_ref().filter(|s| !s.gone).map(|s| s.fd())
    }

    pub fn send(&self, c: Command) {
        if let Some(s) = &self.session {
            s.send(c);
        }
    }

    /// Play or pause. At the end, plays again from the start.
    pub fn toggle(&mut self) {
        match self.phase() {
            Phase::Ended => {
                self.send(Command::SeekTo(0.0));
                self.send(Command::Play);
                // At the start now, as a seek shows it at once.
                (self.state.ended, self.state.position, self.seeked) = (false, 0.0, Some(0.0));
            }
            Phase::Paused => self.send(Command::Play),
            Phase::Opening if self.opening_paused => self.play(),
            Phase::Playing | Phase::Opening => self.pause(),
            Phase::Failed(_) => {}
        }
    }

    /// Plays, whatever the state: from the start after the end. Opening, it plays once
    /// loaded, as it would anyway.
    pub fn play(&mut self) {
        match self.phase() {
            Phase::Ended => self.toggle(),
            Phase::Paused | Phase::Opening => {
                self.opening_paused = false;
                self.send(Command::Play);
            }
            Phase::Playing | Phase::Failed(_) => {}
        }
    }

    /// Paused while still opening: it'll stay paused once loaded.
    pub fn opening_paused(&self) -> bool {
        self.opening_paused && !self.heard
    }

    /// Pauses, opening too, so it stays paused once loaded.
    pub fn pause(&mut self) {
        if matches!(self.phase(), Phase::Playing | Phase::Opening) {
            self.opening_paused = !self.heard;
            self.send(Command::Pause);
        }
    }

    /// Where the last seek went, once.
    pub fn take_seeked(&mut self) -> Option<f64> {
        self.seeked.take()
    }

    /// Seeks by `by` seconds, and shows the new position at once.
    pub fn seek_by(&mut self, by: f64) {
        if !self.heard {
            return;
        }
        let to = (self.state.position + by).clamp(0.0, self.state.duration.max(0.0));
        self.seek_to(to);
    }

    /// Seeks to `at` seconds from the start, and shows it at once.
    pub fn seek_to(&mut self, at: f64) {
        if !self.heard {
            return;
        }
        let at = at.clamp(0.0, self.state.duration.max(0.0));
        self.send(Command::SeekTo(at));
        self.state.position = at;
        self.seeked = Some(at);
        self.state.ended = self.state.ended && at >= self.state.duration;
    }

    /// Sets the volume, 0 to 100; a change unmutes, as a volume control does.
    pub fn set_volume(&mut self, v: f64) {
        let v = v.clamp(0.0, 100.0).round();
        self.send(Command::Volume(v));
        self.state.volume = v;
        if self.state.muted {
            self.set_muted(false);
        }
    }

    pub fn set_muted(&mut self, on: bool) {
        self.send(Command::Mute(on));
        self.state.muted = on;
    }

    /// The position as the screen reader says it: "1:23 of 4:56".
    pub fn position_text(&self) -> String {
        if self.state.ended { format!("Ended at {}, on the last frame", clock(self.state.duration)) } else { format!("{} of {}", clock(self.state.position), clock(self.state.duration)) }
    }

    /// The volume as the screen reader says it.
    pub fn volume_text(&self) -> String {
        if self.state.muted { format!("Muted, {:.0}% when unmuted", self.state.volume) } else { format!("{:.0}%", self.state.volume) }
    }

    /// A song's title, or its file name without the extension.
    pub fn title(&self) -> String {
        self.meta.title.clone().unwrap_or_else(|| self.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default())
    }

    /// "artist · album", or whichever there is, with `sep` between.
    pub fn byline(&self, sep: &str) -> Option<String> {
        let parts: Vec<&str> = [self.meta.artist.as_deref(), self.meta.album.as_deref()].into_iter().flatten().collect();
        (!parts.is_empty()).then(|| parts.join(sep))
    }

    /// The frame's box changed size (physical px).
    pub fn resize(&mut self, size: (u32, u32)) {
        if size != self.asked {
            self.asked = size;
            self.send(Command::Size(size.0, size.1));
        }
    }

    /// The compositor let a buffer go.
    pub fn released(&mut self, slot: usize) {
        if self.shown == Some(slot) {
            // Some compositors let go of a buffer they've copied while it's still attached:
            // it goes back once the next frame replaces it, or the slot would be lost.
            self.released_early[slot] = true;
        } else if slot < VIDEO_SLOTS {
            self.send(Command::Release(slot));
        }
    }

    /// The window or the frame's box changed: the frame on screen moves to the middle of
    /// the new box, even with no new frame coming (paused, ended, a song's cover).
    pub fn replace(&mut self, wl: &mut Wl, frame_box: Rect, scale: f64) {
        if self.placed == Some(frame_box) {
            return;
        }
        if let Some(b) = self.shown.and_then(|s| self.buffers[s]) {
            wl.video_place(centre(b.width, b.height, frame_box, scale));
            self.placed = Some(frame_box);
        }
    }

    /// Reads the helper's messages and acts on them: buffers become `wl_buffer`s, frames
    /// are shown centred in `frame_box` (physical px; `scale` turns them logical). Returns
    /// true if what's drawn or said about it changed.
    pub fn pump(&mut self, wl: &mut Wl, frame_box: Rect, scale: f64) -> bool {
        let Some(session) = &mut self.session else { return false };
        let messages = session.read();
        let gone = session.gone;
        let mut changed = false;
        for (said, mut fds) in messages {
            match said {
                Said::Hello | Said::Dropped { .. } | Said::Decoder(_) => {}
                Said::Buffer { slot, width, height, fourcc, modifier, stride, offset } => {
                    let Some(fd) = fds.pop().filter(|_| fds.is_empty()) else { continue };
                    let b = VideoBuffer { width, height, fourcc, modifier, stride, offset };
                    wl.video_begin();
                    if let Err(why) = wl.video_buffer(slot, fd, b) {
                        self.error = Some(why);
                        changed = true;
                        continue;
                    }
                    self.buffers[slot] = Some(b);
                    self.released_early[slot] = false;
                    if self.shown == Some(slot) {
                        self.shown = None;
                    }
                }
                // A file that can't play shows its reason; no more frames go up.
                Said::Frame { slot } if self.error.is_some() => self.send(Command::Release(slot)),
                Said::Frame { slot } => {
                    let Some(b) = self.buffers[slot] else {
                        self.send(Command::Release(slot));
                        continue;
                    };
                    let place = centre(b.width, b.height, frame_box, scale);
                    // The one shown until now is given back when the compositor releases it,
                    // or now if it already has.
                    if wl.video_frame(slot, place) {
                        if let Some(old) = self.shown.replace(slot).filter(|o| *o != slot)
                            && std::mem::take(&mut self.released_early[old])
                        {
                            self.send(Command::Release(old));
                        }
                        self.placed = Some(frame_box);
                        if self.has_picture != Some(true) {
                            self.has_picture = Some(true);
                            changed = true;
                        }
                    } else {
                        self.send(Command::Release(slot));
                    }
                }
                Said::State(s) => {
                    changed |= !self.heard
                        || s.paused != self.state.paused
                        || s.ended != self.state.ended
                        || s.muted != self.state.muted
                        || (s.volume - self.state.volume).abs() >= 0.5
                        || (s.duration - self.state.duration).abs() >= 0.5
                        || s.position.floor() != self.state.position.floor();
                    self.state = s;
                    self.heard = true;
                }
                Said::Meta(field, text) => {
                    let slot = match field {
                        MetaField::Title => &mut self.meta.title,
                        MetaField::Artist => &mut self.meta.artist,
                        MetaField::Album => &mut self.meta.album,
                    };
                    *slot = Some(text);
                    changed = true;
                }
                Said::NoVideo => {
                    self.has_picture = Some(false);
                    changed = true;
                }
                Said::CantPlay => {
                    self.error = Some(self.cant_play_reason());
                    changed = true;
                }
            }
        }
        if gone {
            let why = self.session.as_mut().and_then(Session::failure);
            if self.error.is_none() {
                self.error = Some(why.unwrap_or_else(|| "the player stopped".into()));
            }
            self.session = None;
            changed = true;
        }
        // A file that can't play stops: its helper ends (with the session), so no sound
        // plays on under the reason.
        if self.error.is_some() && self.session.is_some() {
            self.session = None;
        }
        // A file that can't play shows its reason, not a frozen frame over it.
        if self.error.is_some() && self.shown.is_some() {
            self.shown = None;
            self.placed = None;
            wl.video_end();
        }
        changed
    }

    /// Why it can't play, in the canvas's words.
    fn cant_play_reason(&self) -> String {
        if self.heard && self.state.position >= 1.0 { format!("it's damaged after {}", clock(self.state.position)) } else { "it's damaged or in a format that can't be played".into() }
    }
}

/// `w`×`h` physical px centred in `b`, as logical x, y, width and height.
fn centre(w: u32, h: u32, b: Rect, scale: f64) -> (i32, i32, i32, i32) {
    let s = scale.max(1e-6);
    let x = b.x as f64 + (b.w as f64 - w as f64) / 2.0;
    let y = b.y as f64 + (b.h as f64 - h as f64) / 2.0;
    ((x / s).round() as i32, (y / s).round() as i32, (w as f64 / s).round() as i32, (h as f64 / s).round() as i32)
}

/// A time as the player writes it: 0:05, 4:56, 1:02:03.
pub fn clock(seconds: f64) -> String {
    let t = if seconds.is_finite() { seconds.max(0.0) as u64 } else { 0 };
    let (h, m, s) = (t / 3600, t / 60 % 60, t % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

fn keeps_screen_awake(kind: Kind, playing: bool, has_picture: Option<bool>) -> bool {
    // `None`: the first frame hasn't come yet, which is still a video.
    kind == Kind::Video && playing && has_picture != Some(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_playing_video_keeps_the_screen_awake() {
        assert!(keeps_screen_awake(Kind::Video, true, Some(true)));
        assert!(keeps_screen_awake(Kind::Video, true, None), "before the first frame it's still a video");
        assert!(!keeps_screen_awake(Kind::Video, false, Some(true)), "a paused, ended, opening or failed video lets the screen idle");
        assert!(!keeps_screen_awake(Kind::Video, true, Some(false)), "an audio-only video file lets the screen idle");
        assert!(!keeps_screen_awake(Kind::Music, true, Some(true)), "a song with cover art lets the screen idle");
        assert!(!keeps_screen_awake(Kind::Music, true, None));
    }

    #[test]
    fn files_are_told_apart_by_name() {
        assert_eq!(kind_of_name("clip.MP4"), Some(Kind::Video));
        assert_eq!(kind_of_name("a.mkv"), Some(Kind::Video));
        assert_eq!(kind_of_name("song.flac"), Some(Kind::Music));
        assert_eq!(kind_of_name("song.ogg"), Some(Kind::Music));
        assert_eq!(kind_of_name("film.ogv"), Some(Kind::Video));
        assert_eq!(kind_of_name("photo.jpg"), None);
        assert_eq!(kind_of_name(".mp4"), None, "a hidden name with no stem");
        assert_eq!(kind_of_name("mp4"), None);
    }

    /// Every extension shared-mime-info gives a type in the desktop file's `MimeType=`, so a
    /// file "Open with" hands over plays rather than failing as a picture. .ass (a subtitle
    /// name `audio/aac` also claims), .qtvr (QuickTime VR) and `NNN.vdr` stay out.
    #[test]
    fn the_desktop_files_other_names_play() {
        for ext in ["f4v", "lrv", "lrf", "qt", "moov", "divx", "avf", "vob", "mpe", "3gpp", "3gp2", "3gpp2"] {
            assert_eq!(kind_of_name(&format!("clip.{ext}")), Some(Kind::Video), "{ext}");
        }
        for ext in ["mp2", "mpga", "f4a", "adts", "spx", "wvp", "3ga"] {
            assert_eq!(kind_of_name(&format!("song.{ext}")), Some(Kind::Music), "{ext}");
        }
        for name in ["subs.ass", "pano.qtvr", "001.vdr"] {
            assert_eq!(kind_of_name(name), None, "{name}");
        }
    }

    #[test]
    fn no_name_is_both_a_picture_and_media() {
        for ext in VIDEO.iter().chain(MUSIC) {
            assert!(!crate::decode::is_picture_name(&format!("x.{ext}")), "{ext}");
        }
    }

    #[test]
    fn times_read_as_a_clock() {
        assert_eq!(clock(0.0), "0:00");
        assert_eq!(clock(83.9), "1:23");
        assert_eq!(clock(296.0), "4:56");
        assert_eq!(clock(3723.0), "1:02:03");
        assert_eq!(clock(f64::NAN), "0:00");
        assert_eq!(clock(-4.0), "0:00");
    }

    #[test]
    fn a_song_reads_its_tags_or_its_name() {
        let mut m = Media::failed("/m/Night Drive.flac".into(), Kind::Music, "x".into());
        assert_eq!(m.title(), "Night Drive");
        assert_eq!(m.byline(" · "), None);
        m.meta = Meta { title: Some("Night Drive".into()), artist: Some("The Test Signals".into()), album: Some("Calibration".into()) };
        assert_eq!(m.byline(" · ").as_deref(), Some("The Test Signals · Calibration"));
        m.meta.artist = None;
        assert_eq!(m.byline(", ").as_deref(), Some("Calibration"));
    }

    #[test]
    fn positions_and_volume_read_as_the_canvas_has_them() {
        let mut m = Media::failed("/m/clip.mp4".into(), Kind::Video, "x".into());
        m.state = PlayState { position: 83.0, duration: 296.0, volume: 80.0, ..PlayState::default() };
        assert_eq!(m.position_text(), "1:23 of 4:56");
        assert_eq!(m.volume_text(), "80%");
        m.state.muted = true;
        assert_eq!(m.volume_text(), "Muted, 80% when unmuted");
        m.state.ended = true;
        assert_eq!(m.position_text(), "Ended at 4:56, on the last frame");
    }

    #[test]
    fn a_buffer_let_go_while_on_screen_is_kept_until_replaced() {
        let mut m = Media::failed("/m/clip.mp4".into(), Kind::Video, "x".into());
        m.shown = Some(1);
        m.released(1);
        assert!(m.released_early[1], "remembered, to give back once the next frame is up");
        m.released(2);
        assert!(!m.released_early[2], "one not on screen goes straight back");
    }

    #[test]
    fn a_frame_sits_in_the_middle_of_its_box() {
        assert_eq!(centre(1920, 800, Rect::new(0, 0, 1920, 1080), 1.0), (0, 140, 1920, 800));
        assert_eq!(centre(1000, 1000, Rect::new(0, 0, 2000, 1000), 2.0), (250, 0, 500, 500));
    }
}
