//! The time, and test sessions (ALI-3007). Everything that times the bar, toasts and
//! animations reads [`now`], and the Trash's dates come from [`local`], so a test can
//! hold the time still and move it on without sleeping.
//!
//! `ALIAS_VIEW_TEST_SESSION=1` makes a run a test session. In one:
//!
//! - the Trash is only the one in `XDG_DATA_HOME`, which has to be set and can't be
//!   `~/.local/share`; a file on another disk is refused instead of going to that disk's Trash;
//! - the time stands still at `ALIAS_FAKE_NOW` (RFC 3339), if that's set;
//! - the accessibility tree has a "Test clock" whose value, in seconds, moves the time on.
//!
//! Outside one, none of these do anything, and the time is the machine's. What waits for
//! something real (the first frame, a theme being swapped, a decoder) keeps real time.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::trash::{civil, days_from_civil, tz_offset};

const SESSION_VAR: &str = "ALIAS_VIEW_TEST_SESSION";
const FAKE_NOW: &str = "ALIAS_FAKE_NOW";

struct Session {
    started: Instant,
    /// Where the time stands still, if it does: UTC seconds, and the zone it was given in.
    still: Option<(i64, i64)>,
    advanced_ms: AtomicU64,
}

static SESSION: OnceLock<Session> = OnceLock::new();

impl Session {
    /// `data_home` is `XDG_DATA_HOME`, and `own` the user's own data folder.
    fn new(fake_now: Option<&str>, data_home: Option<&Path>, own: Option<&Path>) -> Result<Self, String> {
        let data = data_home.filter(|p| p.is_absolute()).ok_or("a test session needs XDG_DATA_HOME set to a scratch folder, for its Trash")?;
        if let Some(own) = own
            && (resolve(data) == resolve(own) || resolve(&data.join("Trash")) == resolve(&own.join("Trash")))
        {
            return Err(format!("{} is your own data folder: a test session needs XDG_DATA_HOME set to a scratch one, for its Trash", data.display()));
        }
        let still = fake_now.map(|s| parse_rfc3339(s).ok_or_else(|| format!("{FAKE_NOW} isn't an RFC 3339 time, like 2026-12-08T09:00:00-07:00: {s}"))).transpose()?;
        Ok(Session { started: Instant::now(), still, advanced_ms: AtomicU64::new(0) })
    }

    fn advanced(&self) -> Duration {
        Duration::from_millis(self.advanced_ms.load(Ordering::Relaxed))
    }

    fn now(&self) -> Instant {
        (if self.still.is_some() { self.started } else { Instant::now() }) + self.advanced()
    }

    /// Moves the time on until it's `secs` ahead in all. It never goes back, and a day is
    /// as far as it goes.
    fn advance_to(&self, secs: f64) {
        self.advanced_ms.fetch_max((secs.clamp(0.0, 86_400.0) * 1000.0).round() as u64, Ordering::Relaxed);
    }

    fn until(&self, deadline: Instant) -> Option<Duration> {
        let left = deadline.saturating_duration_since(self.now());
        // Standing still, a time that's ahead never comes by waiting.
        if self.still.is_some() && !left.is_zero() { None } else { Some(left) }
    }

    fn local(&self) -> Option<String> {
        self.still.map(|(secs, offset)| civil(secs + offset + self.advanced().as_secs() as i64))
    }
}

/// Starts a test session if `ALIAS_VIEW_TEST_SESSION` asks for one. An error says why it
/// can't be one. Before anything reads the time.
pub fn begin() -> Result<(), String> {
    if std::env::var_os(SESSION_VAR).is_none_or(|v| v != "1") {
        return Ok(());
    }
    let fake = std::env::var_os(FAKE_NOW).map(|v| v.to_string_lossy().into_owned());
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    let s = Session::new(fake.as_deref(), data.as_deref(), own_home().map(|h| h.join(".local/share")).as_deref())?;
    let _ = SESSION.set(s);
    Ok(())
}

/// Whether this run is a test session.
pub fn testing() -> bool {
    SESSION.get().is_some()
}

/// Now, for what the viewer times itself.
pub fn now() -> Instant {
    SESSION.get().map_or_else(Instant::now, Session::now)
}

/// How long to wait for `deadline`, or `None` if it won't come by waiting.
pub fn until(deadline: Instant) -> Option<Duration> {
    SESSION.get().map_or_else(|| Some(deadline.saturating_duration_since(Instant::now())), |s| s.until(deadline))
}

/// How far a test session's time has been moved on, in seconds.
pub fn advanced() -> Option<f64> {
    SESSION.get().map(|s| s.advanced().as_secs_f64())
}

/// Moves a test session's time on until it's `secs` ahead. Does nothing outside one.
pub fn advance_to(secs: f64) {
    if let Some(s) = SESSION.get() {
        s.advance_to(secs);
    }
}

/// Now as `YYYY-MM-DDThh:mm:ss` local time, which the Trash's spec asks for. Standing
/// still, it's in the zone `ALIAS_FAKE_NOW` was given in.
pub fn local() -> String {
    if let Some(t) = SESSION.get().and_then(Session::local) {
        return t;
    }
    #[allow(clippy::disallowed_methods, reason = "the one place the machine's clock is read")]
    let now = std::time::SystemTime::now();
    let secs = now.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let offset = std::fs::read("/etc/localtime").ok().and_then(|d| tz_offset(&d, secs)).unwrap_or(0);
    civil(secs + offset)
}

/// The user's home as the system has it, whatever `HOME` says.
fn own_home() -> Option<PathBuf> {
    home_in(&std::fs::read_to_string("/etc/passwd").ok()?, rustix::process::getuid().as_raw())
}

fn home_in(passwd: &str, uid: u32) -> Option<PathBuf> {
    passwd.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|f| f.len() > 5 && f[2] == uid.to_string()).map(|f| PathBuf::from(f[5]))
}

/// The path with its symlinks followed, as far as it exists.
fn resolve(p: &Path) -> PathBuf {
    for a in p.ancestors() {
        if let Ok(real) = std::fs::canonicalize(a) {
            return real.join(p.strip_prefix(a).unwrap_or(Path::new("")));
        }
    }
    p.to_path_buf()
}

/// An RFC 3339 time as UTC seconds and its zone's offset. Fractions are dropped.
fn parse_rfc3339(s: &str) -> Option<(i64, i64)> {
    let b = s.as_bytes();
    let num = |from: usize, len: usize| -> Option<i64> {
        let part = b.get(from..from + len)?;
        part.iter().all(u8::is_ascii_digit).then(|| part.iter().fold(0, |n, d| n * 10 + i64::from(d - b'0')))
    };
    let is = |at: usize, any: &[u8]| b.get(at).is_some_and(|c| any.contains(c));
    let (year, month, day, hour, min, sec) = (num(0, 4)?, num(5, 2)?, num(8, 2)?, num(11, 2)?, num(14, 2)?, num(17, 2)?);
    if !(is(4, b"-") && is(7, b"-") && is(10, b"Tt ") && is(13, b":") && is(16, b":")) || !(1..=12).contains(&month) || hour > 23 || min > 59 || sec > 59 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    // A day the month doesn't have would come back as another date.
    if !civil(days * 86400).starts_with(&s[..10]) {
        return None;
    }
    let mut at = 19;
    if is(at, b".") {
        let digits = b[at + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 {
            return None;
        }
        at += 1 + digits;
    }
    let offset = if is(at, b"Zz") && b.len() == at + 1 {
        0
    } else if is(at, b"+-") && is(at + 3, b":") && b.len() == at + 6 {
        let (h, m) = (num(at + 1, 2)?, num(at + 4, 2)?);
        if h > 23 || m > 59 {
            return None;
        }
        (h * 3600 + m * 60) * if b[at] == b'-' { -1 } else { 1 }
    } else {
        return None;
    };
    Some((days * 86400 + hour * 3600 + min * 60 + sec - offset, offset))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(fake: Option<&str>) -> Session {
        Session::new(fake, Some(Path::new("/scratch/data")), None).unwrap()
    }

    #[test]
    fn rfc3339_times_parse_and_nothing_else_does() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some((0, 0)));
        assert_eq!(parse_rfc3339("2026-11-27T11:34:56Z"), Some((1_795_779_296, 0)));
        assert_eq!(parse_rfc3339("2026-11-27T04:34:56.25-07:00"), Some((1_795_779_296, -7 * 3600)));
        assert_eq!(parse_rfc3339("2000-02-29T05:30:00+05:30"), Some((951_782_400, 19_800)));
        for bad in [
            "",
            "now",
            "2026-11-27",
            "2026-11-27T11:34:56",
            "2026-02-30T00:00:00Z",
            "2026-13-01T00:00:00Z",
            "2026-11-27T24:00:00Z",
            "2026-11-27T11:34:56.Z",
            "2026-11-27T11:34:56Zz",
            "2026-11-27T11:34:56+7:00",
            "é026-11-27T11:34:56Z",
        ] {
            assert_eq!(parse_rfc3339(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_fake_time_stands_still_until_moved_on() {
        let s = session(Some("2026-12-08T09:00:00-07:00"));
        let t = s.now();
        std::thread::sleep(Duration::from_millis(2));
        assert_eq!(s.now(), t, "it stands still");
        assert_eq!(s.local().as_deref(), Some("2026-12-08T09:00:00"), "in the zone it was given in");
        let toast = t + Duration::from_secs(4);
        assert_eq!(s.until(toast), None, "waiting doesn't bring it");
        s.advance_to(4.0);
        assert_eq!((s.now(), s.until(toast)), (toast, Some(Duration::ZERO)));
        assert_eq!(s.local().as_deref(), Some("2026-12-08T09:00:04"), "the Trash's date moves too");
        s.advance_to(1.0);
        assert_eq!(s.now(), toast, "never back");
        s.advance_to(f64::NAN);
        s.advance_to(f64::INFINITY);
        assert_eq!(s.advanced(), Duration::from_secs(86_400));
    }

    #[test]
    fn without_a_fake_time_a_session_runs_on_and_can_still_be_moved() {
        let s = session(None);
        assert_eq!(s.local(), None, "the Trash's dates are real");
        let later = Instant::now() + Duration::from_secs(100);
        assert!(s.until(later).is_some_and(|d| d > Duration::from_secs(90)));
        s.advance_to(100.0);
        assert_eq!(s.until(later), Some(Duration::ZERO));
    }

    #[test]
    fn a_session_is_refused_without_a_data_folder_of_its_own() {
        let d = std::env::temp_dir().join(format!("alias-view-clock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (own, scratch) = (d.join("home/.local/share"), d.join("scratch"));
        std::fs::create_dir_all(own.join("Trash")).unwrap();
        std::fs::create_dir_all(&scratch).unwrap();
        let new = |p: Option<&Path>| Session::new(None, p, Some(&own)).map(|_| ());
        assert!(new(None).unwrap_err().contains("XDG_DATA_HOME"));
        assert!(new(Some(Path::new("data"))).is_err(), "relative, so XDG says to ignore it");
        assert!(new(Some(&own)).unwrap_err().contains("your own"));
        assert_eq!(new(Some(&scratch)), Ok(()));
        assert_eq!(new(Some(&d.join("not/made/yet"))), Ok(()));
        std::os::unix::fs::symlink(&own, d.join("link")).unwrap();
        assert!(new(Some(&d.join("link"))).is_err(), "a link to it is it");
        std::os::unix::fs::symlink(own.join("Trash"), scratch.join("Trash")).unwrap();
        assert!(new(Some(&scratch)).is_err(), "its Trash is the user's");
        assert!(Session::new(Some("yesterday"), Some(Path::new("/x")), None).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_home_comes_from_the_user_s_own_line() {
        let passwd = "root:x:0:0::/root:/bin/bash\nme:x:1000:1000:Me,,,:/home/me:/bin/bash\n";
        assert_eq!(home_in(passwd, 1000), Some("/home/me".into()));
        assert_eq!(home_in(passwd, 7), None);
    }
}
