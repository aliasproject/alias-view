//! The freedesktop Trash (spec 1.0), home Trash only: `$XDG_DATA_HOME/Trash`, which is
//! `~/.local/share/Trash` by default. The `.trashinfo` file is written first with
//! `O_EXCL`, and the name it reserves is then used in `files/`, so two programs trashing
//! at once can't take the same name. Restoring moves the file back and removes its info.

use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Trashed {
    pub original: PathBuf,
    pub file: PathBuf,
    pub info: PathBuf,
}

pub fn home_trash() -> PathBuf {
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    let data = data.unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(".local/share"));
    data.join("Trash")
}

fn ensure_dirs(root: &Path) -> std::io::Result<()> {
    for d in [root.join("files"), root.join("info")] {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(d)?;
    }
    Ok(())
}

/// Moves `path` into the Trash at `root`.
pub fn trash(root: &Path, path: &Path) -> Result<Trashed, String> {
    ensure_dirs(root).map_err(|e| format!("can't make the Trash folder: {e}"))?;
    let name = path.file_name().ok_or("that has no name")?;
    let info_text = format!("[Trash Info]\nPath={}\nDeletionDate={}\n", encode_path(path), local_now());
    for n in 1..10_000 {
        let candidate = trash_name(name, n);
        let file = root.join("files").join(&candidate);
        let mut info_name = candidate.clone();
        info_name.push(".trashinfo");
        let info = root.join("info").join(info_name);
        if file.symlink_metadata().is_ok() {
            continue;
        }
        let mut f = match OpenOptions::new().write(true).create_new(true).mode(0o600).open(&info) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("can't write to the Trash: {e}")),
        };
        if let Err(e) = f.write_all(info_text.as_bytes()) {
            let _ = fs::remove_file(&info);
            return Err(format!("can't write to the Trash: {e}"));
        }
        drop(f);
        return match fs::rename(path, &file) {
            Ok(()) => Ok(Trashed { original: path.to_path_buf(), file, info }),
            Err(e) => {
                let _ = fs::remove_file(&info);
                Err(if e.raw_os_error() == Some(18) { "it's on another disk from the home Trash, so it stays where it is".into() } else { format!("can't move it to the Trash: {e}") })
            }
        };
    }
    Err("the Trash has too many files with that name".into())
}

/// Puts a trashed file back where it was, unless something has taken its place. The
/// kernel checks that as it renames (`RENAME_NOREPLACE`), so a file made there a moment
/// before can't be overwritten.
pub fn restore(t: &Trashed) -> Result<(), String> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    use rustix::io::Errno;
    let taken = || format!("{} is back already", t.original.display());
    match renameat_with(CWD, &t.file, CWD, &t.original, RenameFlags::NOREPLACE) {
        Ok(()) => {}
        Err(Errno::EXIST) => return Err(taken()),
        // A file system that can't refuse to replace: look first, the best there is.
        Err(Errno::INVAL) => {
            if t.original.symlink_metadata().is_ok() {
                return Err(taken());
            }
            fs::rename(&t.file, &t.original).map_err(|e| format!("can't restore it: {e}"))?;
        }
        Err(e) => return Err(format!("can't restore it: {}", std::io::Error::from(e))),
    }
    let _ = fs::remove_file(&t.info);
    Ok(())
}

/// The longest name a file can have in `files/`: its info file is the same name plus
/// ".trashinfo", and that has to fit in a file name's 255 bytes too.
const MAX_NAME: usize = 255 - ".trashinfo".len();

/// The `n`th choice of name in the Trash for a file called `name`: the name itself,
/// then "photo.2.jpg" and so on, shortened to `MAX_NAME` where it must. The extension
/// stays, and the cut never splits a UTF-8 character. `Path=` keeps the real name.
fn trash_name(name: &OsStr, n: u32) -> OsString {
    let b = name.as_bytes();
    if n == 1 && b.len() <= MAX_NAME {
        return name.to_os_string();
    }
    // A long run after the last dot isn't an extension worth keeping whole.
    let (stem, ext) = match b.iter().rposition(|&c| c == b'.') {
        Some(i) if i > 0 && b.len() - i <= 32 => b.split_at(i),
        _ => (b, &b""[..]),
    };
    let num = if n == 1 { String::new() } else { format!(".{n}") };
    let mut cut = stem.len().min(MAX_NAME - num.len() - ext.len());
    while cut > 0 && cut < stem.len() && stem[cut] & 0xC0 == 0x80 {
        cut -= 1;
    }
    OsString::from_vec([&stem[..cut], num.as_bytes(), ext].concat())
}

/// Percent-encodes a path as the spec's `Path=` wants, as Gannet does.
pub fn encode_path(path: &Path) -> String {
    let mut out = String::new();
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Now as `YYYY-MM-DDThh:mm:ss` local time, which the spec asks for.
fn local_now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let offset = fs::read("/etc/localtime").ok().and_then(|d| tz_offset(&d, secs)).unwrap_or(0);
    civil(secs + offset)
}

/// The UTC offset in effect at `t`, from a TZif file. Reading it here keeps the C
/// library's `localtime_r`, and the unsafe code calling it takes, out of the program.
pub fn tz_offset(d: &[u8], t: i64) -> Option<i64> {
    if d.get(..4)? != b"TZif" {
        return None;
    }
    let be = |i: usize| -> Option<u32> { Some(u32::from_be_bytes(d.get(i..i + 4)?.try_into().ok()?)) };
    let (isutcnt, isstdcnt, leapcnt, timecnt, typecnt, charcnt) = (be(20)?, be(24)?, be(28)?, be(32)? as usize, be(36)? as usize, be(40)?);
    let _ = (isutcnt, isstdcnt, leapcnt, charcnt);
    let times = 44;
    let idx = times + timecnt * 4;
    let types = idx + timecnt;
    let mut which = 0usize;
    for i in 0..timecnt {
        let at = be(times + i * 4)? as i32 as i64;
        if at <= t {
            which = *d.get(idx + i)? as usize;
        } else {
            break;
        }
    }
    if which >= typecnt {
        return None;
    }
    Some(be(types + which * 6)? as i32 as i64)
}

/// Seconds since the epoch to a calendar date and time, by the days-from-civil method.
fn civil(t: i64) -> String {
    let (days, rem) = (t.div_euclid(86400), t.rem_euclid(86400));
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("alias-view-trash-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn trash_then_restore() {
        let d = scratch("round");
        let root = d.join("Trash");
        let pic = d.join("my photo #1.jpg");
        fs::write(&pic, b"pixels").unwrap();
        let t = trash(&root, &pic).unwrap();
        assert!(!pic.exists());
        assert_eq!(fs::read(&t.file).unwrap(), b"pixels");
        let info = fs::read_to_string(&t.info).unwrap();
        assert!(info.starts_with("[Trash Info]\n"), "{info}");
        assert!(info.contains(&format!("Path={}/my%20photo%20%231.jpg\n", encode_path(&d))), "{info}");
        let date = info.lines().find_map(|l| l.strip_prefix("DeletionDate=")).unwrap();
        assert_eq!(date.len(), 19);
        assert_eq!(&date[10..11], "T");
        restore(&t).unwrap();
        assert_eq!(fs::read(&pic).unwrap(), b"pixels");
        assert!(!t.info.exists() && !t.file.exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_second_file_with_the_same_name_gets_its_own_slot() {
        let d = scratch("names");
        let root = d.join("Trash");
        let mut got = Vec::new();
        for i in 0..3 {
            let pic = d.join("a.png");
            fs::write(&pic, [i]).unwrap();
            got.push(trash(&root, &pic).unwrap());
        }
        let names: Vec<_> = got.iter().map(|t| t.file.file_name().unwrap().to_str().unwrap().to_string()).collect();
        assert_eq!(names, ["a.png", "a.2.png", "a.3.png"]);
        assert!(got[1].info.ends_with("info/a.2.png.trashinfo"));
        // Restoring refuses to overwrite a file that has come back meanwhile.
        fs::write(d.join("a.png"), b"new").unwrap();
        assert_eq!(restore(&got[2]), Err(format!("{} is back already", d.join("a.png").display())));
        assert_eq!(fs::read(d.join("a.png")).unwrap(), b"new");
        assert!(got[2].file.exists() && got[2].info.exists(), "the trashed one stays in the Trash");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_name_too_long_for_its_info_file_is_shortened_in_the_trash() {
        let d = scratch("long");
        let root = d.join("Trash");
        // 254 bytes: fine as a file, but with ".trashinfo" too long for its info file.
        let name = format!("{}.jpg", "é".repeat(125));
        let pic = d.join(&name);
        for round in 0..2 {
            fs::write(&pic, [round]).unwrap();
            let t = trash(&root, &pic).unwrap();
            let kept = t.file.file_name().unwrap();
            assert!(kept.len() <= MAX_NAME && t.info.file_name().unwrap().len() <= 255, "{kept:?}");
            let kept = kept.to_str().expect("still UTF-8: no character cut in half");
            assert!(kept.ends_with(if round == 0 { "é.jpg" } else { "é.2.jpg" }), "{kept}");
            let info = fs::read_to_string(&t.info).unwrap();
            assert!(info.contains(&format!("Path={}\n", encode_path(&pic))), "the real name is kept");
            restore(&t).unwrap();
            assert_eq!(fs::read(&pic).unwrap(), [round]);
            if round == 0 {
                // Trash it again with the first one still there, for the numbered name.
                fs::write(root.join("files").join(t.file.file_name().unwrap()), b"x").unwrap();
                fs::write(&t.info, b"x").unwrap();
            }
        }
        assert_eq!(trash_name(OsStr::new("a.png"), 3), "a.3.png");
        let odd = OsStr::from_bytes(&[b'x'; 300]);
        assert_eq!(trash_name(odd, 1).len(), MAX_NAME);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_missing_file_leaves_no_info_behind() {
        let d = scratch("missing");
        let root = d.join("Trash");
        assert!(trash(&root, &d.join("gone.jpg")).is_err());
        assert_eq!(fs::read_dir(root.join("info")).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn calendar_dates() {
        assert_eq!(civil(0), "1970-01-01T00:00:00");
        assert_eq!(civil(951_782_400), "2000-02-29T00:00:00");
        assert_eq!(civil(1_795_779_296), "2026-11-27T11:34:56");
    }

    #[test]
    fn tzif_offsets() {
        // A hand-made TZif with one zone change at t=1000: -5 h before, -4 h after.
        let mut d = b"TZif2".to_vec();
        d.resize(20, 0);
        for v in [0u32, 0, 0, 1, 2, 0] {
            d.extend_from_slice(&v.to_be_bytes());
        }
        d.extend_from_slice(&1000u32.to_be_bytes());
        d.push(1);
        for off in [-5i32 * 3600, -4 * 3600] {
            d.extend_from_slice(&off.to_be_bytes());
            d.extend_from_slice(&[0, 0]);
        }
        assert_eq!(tz_offset(&d, 500), Some(-5 * 3600));
        assert_eq!(tz_offset(&d, 2000), Some(-4 * 3600));
        assert_eq!(tz_offset(b"nope", 0), None);
    }
}
