//! MPRIS (ALI-2358), so the bar's media controls, `playerctl` and the screensaver's pause
//! work: org.mpris.MediaPlayer2 and its Player interface on the session bus, as
//! `org.mpris.MediaPlayer2.alias_view.instance<pid>`.
//!
//! It starts when the first video or song opens, never for pictures alone, and only when
//! there's a session bus. zbus's own thread answers the bus; a request becomes a
//! [`Request`] the loop reads after a wake, as the screen reader's actions do. The loop
//! tells it what's playing with [`Mpris::update`], which signals only what changed.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

const PATH: &str = "/org/mpris/MediaPlayer2";
/// MPRIS times are in microseconds.
const US: f64 = 1_000_000.0;

/// What a media controller asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Request {
    PlayPause,
    Play,
    Pause,
    Next,
    Previous,
    /// To this many seconds from the start.
    SeekTo(f64),
    /// 0 to 100.
    Volume(f64),
    Quit,
}

/// What's playing, as MPRIS says it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Now {
    /// "Playing", "Paused" or "Stopped" (no video or song open).
    pub status: &'static str,
    /// Changes with each file, so controllers see a new track.
    pub track: u64,
    pub path: Option<std::path::PathBuf>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub length: f64,
    pub position: f64,
    /// 0 to 100; 0 while muted.
    pub volume: f64,
    pub can_go_next: bool,
    pub can_go_previous: bool,
}

impl Now {
    fn metadata(&self) -> HashMap<String, OwnedValue> {
        let mut m = HashMap::new();
        if self.status == "Stopped" {
            let none = ObjectPath::from_static_str_unchecked("/org/mpris/MediaPlayer2/TrackList/NoTrack");
            m.insert("mpris:trackid".into(), owned(Value::from(none)));
            return m;
        }
        let id = format!("/com/aliasproject/view/track/{}", self.track);
        if let Ok(p) = ObjectPath::try_from(id) {
            m.insert("mpris:trackid".into(), owned(Value::from(p)));
        }
        if self.length > 0.0 {
            m.insert("mpris:length".into(), owned(Value::from((self.length * US) as i64)));
        }
        if let Some(t) = &self.title {
            m.insert("xesam:title".into(), owned(Value::from(t.as_str())));
        }
        if let Some(a) = &self.artist {
            m.insert("xesam:artist".into(), owned(Value::from(vec![a.as_str()])));
        }
        if let Some(a) = &self.album {
            m.insert("xesam:album".into(), owned(Value::from(a.as_str())));
        }
        if let Some(p) = &self.path {
            use std::os::unix::ffi::OsStrExt;
            let url = format!("file://{}", percent_encode(p.as_os_str().as_bytes()));
            m.insert("xesam:url".into(), owned(Value::from(url)));
        }
        m
    }
}

fn owned(v: Value<'_>) -> OwnedValue {
    v.try_to_owned().unwrap_or_else(|_| OwnedValue::from(0u8))
}

/// A path's bytes as a `file://` URL's path: everything but unreserved characters and `/`
/// escaped, so a name that isn't UTF-8 still names the file.
fn percent_encode(p: &[u8]) -> String {
    let mut out = String::new();
    for &b in p {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

struct Shared {
    now: Mutex<Now>,
    tx: Mutex<Sender<Request>>,
}

impl Shared {
    fn ask(&self, r: Request) {
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(r);
        }
        crate::wake::wake();
    }

    fn now(&self) -> Now {
        self.now.lock().map(|n| n.clone()).unwrap_or_default()
    }
}

struct Root(Arc<Shared>);

#[zbus::interface(name = "org.mpris.MediaPlayer2")]
impl Root {
    fn raise(&self) {}

    fn quit(&self) {
        self.0.ask(Request::Quit);
    }

    #[zbus(property)]
    fn can_quit(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_raise(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn identity(&self) -> &str {
        "Alias View"
    }

    #[zbus(property)]
    fn desktop_entry(&self) -> &str {
        crate::APP_ID
    }

    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<String> {
        Vec::new()
    }

    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<String> {
        Vec::new()
    }
}

struct Player(Arc<Shared>);

#[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
impl Player {
    fn next(&self) {
        self.0.ask(Request::Next);
    }

    fn previous(&self) {
        self.0.ask(Request::Previous);
    }

    fn pause(&self) {
        self.0.ask(Request::Pause);
    }

    fn play_pause(&self) {
        self.0.ask(Request::PlayPause);
    }

    /// There's no stopped state with a file open: Stop pauses, as the screensaver wants.
    fn stop(&self) {
        self.0.ask(Request::Pause);
    }

    fn play(&self) {
        self.0.ask(Request::Play);
    }

    /// Past the end is the next track, and before the start the start, as the spec says.
    fn seek(&self, offset: i64) {
        let now = self.0.now();
        if now.status == "Stopped" {
            return;
        }
        let to = now.position + offset as f64 / US;
        if now.length > 0.0 && to > now.length {
            // The next track, or the end when there's none.
            self.0.ask(if now.can_go_next { Request::Next } else { Request::SeekTo(now.length) });
        } else {
            self.0.ask(Request::SeekTo(to.max(0.0)));
        }
    }

    /// Only for the track playing now, and only within it, as the spec says.
    fn set_position(&self, track_id: ObjectPath<'_>, position: i64) {
        let now = self.0.now();
        let at = position as f64 / US;
        if now.status != "Stopped" && track_id.as_str() == format!("/com/aliasproject/view/track/{}", now.track) && position >= 0 && at <= now.length {
            self.0.ask(Request::SeekTo(at));
        }
    }

    /// Opening another file isn't offered (no URI schemes are listed).
    fn open_uri(&self, _uri: &str) {}

    #[zbus(signal)]
    async fn seeked(emitter: &SignalEmitter<'_>, position: i64) -> zbus::Result<()>;

    #[zbus(property)]
    fn playback_status(&self) -> String {
        let s = self.0.now().status;
        if s.is_empty() { "Stopped".into() } else { s.into() }
    }

    #[zbus(property)]
    fn rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn set_rate(&self, _rate: f64) {}

    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedValue> {
        self.0.now().metadata()
    }

    #[zbus(property)]
    fn volume(&self) -> f64 {
        self.0.now().volume / 100.0
    }

    #[zbus(property)]
    fn set_volume(&self, v: f64) {
        if v.is_finite() {
            let v = (v * 100.0).clamp(0.0, 100.0);
            // Known at once, so the change signal sent after this setter has the new value;
            // with nothing playing there's nothing to set.
            if let Ok(mut n) = self.0.now.lock()
                && n.status != "Stopped"
            {
                n.volume = v;
            }
            self.0.ask(Request::Volume(v));
        }
    }

    /// Read when asked; MPRIS sends no signal for it.
    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        (self.0.now().position * US) as i64
    }

    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        self.0.now().can_go_next
    }

    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        self.0.now().can_go_previous
    }

    #[zbus(property)]
    fn can_play(&self) -> bool {
        self.0.now().status != "Stopped"
    }

    #[zbus(property)]
    fn can_pause(&self) -> bool {
        self.0.now().status != "Stopped"
    }

    #[zbus(property)]
    fn can_seek(&self) -> bool {
        self.0.now().status != "Stopped" && self.0.now().length > 0.0
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn can_control(&self) -> bool {
        true
    }
}

pub struct Mpris {
    conn: zbus::blocking::Connection,
    shared: Arc<Shared>,
    pub requests: Receiver<Request>,
}

impl Mpris {
    /// Joins the session bus on a thread of its own, so a slow bus never holds up the
    /// window: the result arrives on the receiver, with a wake.
    pub fn spawn() -> Receiver<Option<Mpris>> {
        let (tx, rx) = channel();
        let _ = std::thread::Builder::new().name("alias-view-mpris".into()).spawn(move || {
            let _ = tx.send(Mpris::start());
            crate::wake::wake();
        });
        rx
    }

    /// Where playback is, for controllers that read Position: stored, never signalled.
    pub fn set_position(&self, at: f64) {
        if let Ok(mut n) = self.shared.now.lock() {
            n.position = at;
        }
    }

    /// A seek went to `at` seconds: tells controllers, which otherwise only read Position.
    pub fn seeked(&self, at: f64) {
        let Ok(iface) = self.conn.object_server().interface::<_, Player>(PATH) else { return };
        let _ = zbus::block_on(Player::seeked(iface.signal_emitter(), (at * US) as i64));
    }

    /// Joins the session bus. `None` if there isn't one or the name can't be had.
    fn start() -> Option<Mpris> {
        let (tx, requests) = channel();
        let shared = Arc::new(Shared { now: Mutex::new(Now { status: "Stopped", ..Now::default() }), tx: Mutex::new(tx) });
        let name = format!("org.mpris.MediaPlayer2.alias_view.instance{}", std::process::id());
        let conn = zbus::blocking::connection::Builder::session().ok()?.name(name).ok()?.serve_at(PATH, Root(shared.clone())).ok()?.serve_at(PATH, Player(shared.clone())).ok()?.build().ok()?;
        Some(Mpris { conn, shared, requests })
    }

    /// What's playing now. Signals each property that changed, once. Position isn't
    /// signalled (MPRIS has controllers read it); a seek is, with [`Mpris::seeked`].
    pub fn update(&self, now: Now) {
        let before = {
            let Ok(mut n) = self.shared.now.lock() else { return };
            std::mem::replace(&mut *n, now.clone())
        };
        if before == now {
            return;
        }
        let Ok(iface) = self.conn.object_server().interface::<_, Player>(PATH) else { return };
        let player = iface.get();
        let e = iface.signal_emitter();
        let status = before.status != now.status;
        let stopped = (before.status == "Stopped") != (now.status == "Stopped");
        let metadata =
            stopped || before.track != now.track || before.title != now.title || before.artist != now.artist || before.album != now.album || before.length != now.length || before.path != now.path;
        let can_seek = stopped || (before.length > 0.0) != (now.length > 0.0);
        zbus::block_on(async {
            if status {
                let _ = player.playback_status_changed(e).await;
            }
            if stopped {
                let _ = player.can_play_changed(e).await;
                let _ = player.can_pause_changed(e).await;
            }
            if can_seek {
                let _ = player.can_seek_changed(e).await;
            }
            if metadata {
                let _ = player.metadata_changed(e).await;
            }
            if before.volume != now.volume {
                let _ = player.volume_changed(e).await;
            }
            if before.can_go_next != now.can_go_next {
                let _ = player.can_go_next_changed(e).await;
            }
            if before.can_go_previous != now.can_go_previous {
                let _ = player.can_go_previous_changed(e).await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playing() -> Now {
        Now {
            status: "Playing",
            track: 1,
            path: Some(std::path::PathBuf::from("/m/Night Drive.flac")),
            title: Some("Night Drive".into()),
            artist: Some("The Test Signals".into()),
            album: Some("Calibration".into()),
            length: 221.0,
            position: 52.0,
            volume: 80.0,
            can_go_next: true,
            can_go_previous: true,
        }
    }

    #[test]
    fn metadata_has_the_track_its_length_and_tags() {
        let m = playing().metadata();
        assert_eq!(m.get("mpris:length").and_then(|v| i64::try_from(v.clone()).ok()), Some(221_000_000));
        assert_eq!(m.get("xesam:title").and_then(|v| String::try_from(v.clone()).ok()).as_deref(), Some("Night Drive"));
        assert_eq!(m.get("xesam:url").and_then(|v| String::try_from(v.clone()).ok()).as_deref(), Some("file:///m/Night%20Drive.flac"));
        assert_eq!(percent_encode(b"/m/caf\xe9.mp3"), "/m/caf%E9.mp3", "a name that isn't UTF-8 keeps its byte");
        assert!(m.contains_key("mpris:trackid") && m.contains_key("xesam:artist") && m.contains_key("xesam:album"));
    }

    #[test]
    fn stopped_has_the_no_track_id_only() {
        let m = Now { status: "Stopped", ..Now::default() }.metadata();
        assert_eq!(m.len(), 1);
    }
}
