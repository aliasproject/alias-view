//! The freedesktop Trash (spec 1.0), as Gannet uses it. A file on the same disk as the
//! home Trash (`$XDG_DATA_HOME/Trash`, `~/.local/share/Trash` by default) goes there.
//! One on another disk, a USB stick say, goes to that disk's Trash: `$topdir/.Trash/$uid`
//! if the disk has a valid shared `.Trash` (a real folder with the sticky bit), or else
//! `$topdir/.Trash-$uid`. The `.trashinfo` file is written first with `O_EXCL`, and the
//! name it reserves is then used in `files/`, so two programs trashing at once can't
//! take the same name. Restoring moves the file back and removes its info.

use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Trashed {
    /// The path the viewer's list had, so putting it back restores the same entry.
    pub original: PathBuf,
    /// The same place with its folder resolved, as it was moved from: restoring goes
    /// here, so a symlinked folder changed since can't send the file somewhere else.
    pub back_to: PathBuf,
    pub file: PathBuf,
    pub info: PathBuf,
}

pub fn home_trash() -> PathBuf {
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    let data = data.unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(".local/share"));
    data.join("Trash")
}

fn ensure_dirs(root: &Path) -> io::Result<()> {
    for d in [root.join("files"), root.join("info")] {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(d)?;
    }
    Ok(())
}

/// One Trash folder to try, and what `Path=` in its info files is relative to.
struct Place {
    root: PathBuf,
    relative_to: Option<PathBuf>,
    /// On a disk other users can reach, so it has to be checked as ours.
    shared: bool,
}

/// Why an attempt failed: this Trash folder can't be used, so try the next one, or the
/// file itself couldn't move, which the next folder wouldn't change. A move across
/// disks counts as the first kind.
enum Failure {
    Place(io::Error),
    Move(io::Error),
}

/// Moves `path` into the home Trash at `home`, or into its own disk's Trash. A test session
/// uses only the home one, in its scratch folder, so nothing it does lands anywhere else.
pub fn trash(home: &Path, path: &Path) -> Result<Trashed, String> {
    trash_within(home, path, crate::clock::testing())
}

fn trash_within(home: &Path, path: &Path, only_home: bool) -> Result<Trashed, String> {
    let abs = absolute_parent(path).map_err(|e| format!("can't move it to the Trash: {e}"))?;
    let dev = fs::symlink_metadata(&abs).map_err(|e| format!("can't move it to the Trash: {e}"))?.dev();
    // The home Trash is made only when it's used: a home Trash that can't be made
    // mustn't stop a file on a USB stick going to the stick's own Trash.
    let same_disk = disk_of(home) == Some(dev);
    // Even on the home Trash's disk a bind mount can refuse the move, so the disk's own
    // Trash comes next, as in Gannet.
    let top = if only_home { None } else { top_of_disk(&abs, dev) };
    if only_home && !same_disk {
        return Err(format!("it's on another disk than this test session's Trash ({}), so it stays where it is", home.display()));
    }
    let mut t = trash_to(home, &abs, same_disk, top.as_deref(), rustix::process::getuid().as_raw())?;
    // The viewer's list keeps paths as it was given them, so putting the file back adds
    // the same path it removed. The move, `Path=` and the restore use the resolved one.
    t.original = path.to_path_buf();
    Ok(t)
}

/// The work of `trash`, with the disk worked out, so tests can stand a folder in for one.
fn trash_to(home: &Path, abs: &Path, same_disk: bool, top: Option<&Path>, uid: u32) -> Result<Trashed, String> {
    let mut places = Vec::new();
    if same_disk {
        places.push(Place { root: home.to_path_buf(), relative_to: None, shared: false });
    }
    // A `.Trash-$uid` at the top of the disk could be the home Trash only in odd setups;
    // skipping that keeps a file from being trashed into itself.
    if let Some(top) = top.filter(|t| t.join(format!(".Trash-{uid}")) != home) {
        let admin = top.join(".Trash");
        if valid_admin_trash(&admin) {
            places.push(Place { root: admin.join(uid.to_string()), relative_to: Some(top.to_path_buf()), shared: true });
        }
        places.push(Place { root: top.join(format!(".Trash-{uid}")), relative_to: Some(top.to_path_buf()), shared: true });
    }
    let mut last = None;
    for place in &places {
        match move_into(place, abs) {
            Ok(t) => return Ok(t),
            Err(Failure::Move(e)) if e.raw_os_error() != Some(libc_exdev()) => return Err(format!("can't move it to the Trash: {e}")),
            Err(Failure::Move(e)) => last = Some((place.shared, e)),
            Err(Failure::Place(e)) if !place.shared => return Err(format!("can't write to the Trash: {e}")),
            Err(Failure::Place(e)) => last = Some((true, e)),
        }
    }
    Err(match last {
        Some((true, e)) if e.raw_os_error() != Some(libc_exdev()) => format!("this disk's Trash can't be used ({e}), so it stays where it is"),
        _ => "it's on a disk without a Trash, so it stays where it is".into(),
    })
}

fn libc_exdev() -> i32 {
    rustix::io::Errno::XDEV.raw_os_error()
}

/// Where the disk holding `abs` starts: the highest folder above it still on `dev`.
/// The disk `path` is on, or would be on once made: that of its nearest folder that exists.
fn disk_of(path: &Path) -> Option<u64> {
    path.ancestors().find_map(|p| fs::metadata(p).ok()).map(|m| m.dev())
}

fn top_of_disk(abs: &Path, dev: u64) -> Option<PathBuf> {
    let mut top = abs.parent()?.to_path_buf();
    for p in abs.parent()?.ancestors().skip(1) {
        match fs::metadata(p) {
            Ok(m) if m.dev() == dev => top = p.to_path_buf(),
            _ => break,
        }
    }
    Some(top)
}

/// Canonicalizes the folder, not the file: a symlink gets trashed, not its target.
fn absolute_parent(path: &Path) -> io::Result<PathBuf> {
    let name = path.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "that has no name"))?;
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    Ok(fs::canonicalize(parent)?.join(name))
}

/// The spec: a shared `.Trash` must be a real folder with the sticky bit, not a symlink.
fn valid_admin_trash(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && m.mode() & 0o1000 != 0)
}

/// A shared disk's Trash must be a real folder that we own. Otherwise another user could
/// read what's trashed there, or a symlink could send it somewhere else.
fn verify_ours(root: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(root)?;
    if m.is_dir() && m.uid() == rustix::process::geteuid().as_raw() { Ok(()) } else { Err(io::Error::other("its Trash folder isn't safe to use")) }
}

fn move_into(place: &Place, abs: &Path) -> Result<Trashed, Failure> {
    // Checked before and after making it: before, so nothing is made through a symlink.
    if place.shared && fs::symlink_metadata(&place.root).is_ok() {
        verify_ours(&place.root).map_err(Failure::Place)?;
    }
    ensure_dirs(&place.root).map_err(Failure::Place)?;
    if place.shared {
        verify_ours(&place.root).map_err(Failure::Place)?;
    }
    let shown = match &place.relative_to {
        Some(top) => abs.strip_prefix(top).unwrap_or(abs),
        None => abs,
    };
    let name = abs.file_name().ok_or_else(|| Failure::Move(io::Error::from(io::ErrorKind::InvalidInput)))?;
    let info_text = format!("[Trash Info]\nPath={}\nDeletionDate={}\n", encode_path(shown), crate::clock::local());
    let root = &place.root;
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
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(Failure::Place(e)),
        };
        if let Err(e) = f.write_all(info_text.as_bytes()) {
            let _ = fs::remove_file(&info);
            return Err(Failure::Place(e));
        }
        drop(f);
        return match fs::rename(abs, &file) {
            Ok(()) => Ok(Trashed { original: abs.to_path_buf(), back_to: abs.to_path_buf(), file, info }),
            Err(e) => {
                let _ = fs::remove_file(&info);
                Err(Failure::Move(e))
            }
        };
    }
    Err(Failure::Place(io::Error::other("the Trash has too many files with that name")))
}

/// The path to show the restored file under: the one the list had while it still leads
/// to where the file went back, or else the resolved one, so the entry can't name some
/// other folder's file after a symlink in its path has changed.
pub fn restored_path(t: &Trashed) -> PathBuf {
    let same = absolute_parent(&t.original).is_ok_and(|p| p == t.back_to);
    if same { t.original.clone() } else { t.back_to.clone() }
}

/// Puts a trashed file back where it was, unless something has taken its place. The
/// kernel checks that as it renames (`RENAME_NOREPLACE`), so a file made there a moment
/// before can't be overwritten.
pub fn restore(t: &Trashed) -> Result<(), String> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    use rustix::io::Errno;
    let taken = || format!("{} is back already", restored_path(t).display());
    match renameat_with(CWD, &t.file, CWD, &t.back_to, RenameFlags::NOREPLACE) {
        Ok(()) => {}
        Err(Errno::EXIST) => return Err(taken()),
        // A file system that can't refuse to replace: look first, the best there is.
        Err(Errno::INVAL) => {
            if t.back_to.symlink_metadata().is_ok() {
                return Err(taken());
            }
            fs::rename(&t.file, &t.back_to).map_err(|e| format!("can't restore it: {e}"))?;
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
pub fn civil(t: i64) -> String {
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

/// Days since the epoch of a calendar date: the other way round.
pub fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468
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
    fn the_home_trash_is_placed_on_its_disk_before_it_exists() {
        let d = scratch("disk-of");
        let home = d.join("not").join("made").join("Trash");
        assert_eq!(disk_of(&home), Some(fs::metadata(&d).unwrap().dev()));
        assert!(!home.exists(), "working out the disk makes nothing");
        // Trashing still makes it, on first use.
        let pic = d.join("a.jpg");
        fs::write(&pic, b"x").unwrap();
        let t = trash(&home, &pic).unwrap();
        assert!(home.join("files").is_dir() && t.file.starts_with(&home));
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
    fn the_trashed_file_keeps_the_path_it_was_given() {
        let d = scratch("given");
        let real = d.join("real");
        fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, d.join("link")).unwrap();
        let given = d.join("link/a.jpg");
        fs::write(&given, b"x").unwrap();
        let t = trash(&d.join("Trash"), &given).unwrap();
        assert_eq!(t.original, given, "undo must put back the path the list had");
        assert_eq!(t.back_to, fs::canonicalize(&real).unwrap().join("a.jpg"), "and restore to the folder it left");
        assert_eq!(restored_path(&t), given, "the link unchanged, the list keeps its path");
        assert!(fs::read_to_string(&t.info).unwrap().contains(&format!("Path={}\n", encode_path(&fs::canonicalize(&real).unwrap().join("a.jpg")))));
        // The link now points somewhere else: the file still goes back to its own folder.
        let other = d.join("other");
        fs::create_dir_all(&other).unwrap();
        fs::remove_file(d.join("link")).unwrap();
        std::os::unix::fs::symlink(&other, d.join("link")).unwrap();
        restore(&t).unwrap();
        assert!(real.join("a.jpg").exists() && !other.join("a.jpg").exists());
        // And the list gets the path that leads to it, not the link's new folder.
        assert_eq!(restored_path(&t), t.back_to);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_missing_file_leaves_no_info_behind() {
        let d = scratch("missing");
        let root = d.join("Trash");
        assert!(trash(&root, &d.join("gone.jpg")).is_err());
        // Nothing is made for it, or at least nothing is left in it.
        assert!(fs::read_dir(root.join("info")).map_or(true, |d| d.count() == 0));
        let _ = fs::remove_dir_all(&d);
    }

    fn me() -> u32 {
        rustix::process::getuid().as_raw()
    }

    #[test]
    fn a_file_on_another_disk_goes_to_that_disks_trash_and_comes_back() {
        let d = scratch("disk");
        let (home, top) = (d.join("home/Trash"), d.join("usb"));
        fs::create_dir_all(top.join("Photos")).unwrap();
        let pic = top.join("Photos/beach.jpg");
        fs::write(&pic, b"pixels").unwrap();
        let t = trash_to(&home, &pic, false, Some(&top), me()).unwrap();
        let root = top.join(format!(".Trash-{}", me()));
        assert_eq!(t.file, root.join("files/beach.jpg"));
        assert_eq!(fs::symlink_metadata(&root).unwrap().mode() & 0o777, 0o700);
        let info = fs::read_to_string(&t.info).unwrap();
        assert!(info.contains("\nPath=Photos/beach.jpg\n"), "Path= is relative to the disk's top: {info}");
        assert!(!home.join("files/beach.jpg").exists());
        restore(&t).unwrap();
        assert_eq!(fs::read(&pic).unwrap(), b"pixels");
        assert!(!t.file.exists() && !t.info.exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_shared_trash_is_used_only_when_it_is_a_sticky_folder() {
        let d = scratch("admin");
        let (home, top) = (d.join("home/Trash"), d.join("usb"));
        fs::create_dir_all(top.join(".Trash")).unwrap();
        let pic = top.join("a.jpg");
        // Not sticky: the spec says to ignore it.
        fs::write(&pic, b"1").unwrap();
        let t = trash_to(&home, &pic, false, Some(&top), me()).unwrap();
        assert!(t.file.starts_with(top.join(format!(".Trash-{}", me()))), "{:?}", t.file);
        fs::set_permissions(top.join(".Trash"), std::os::unix::fs::PermissionsExt::from_mode(0o1777)).unwrap();
        fs::write(&pic, b"2").unwrap();
        let t = trash_to(&home, &pic, false, Some(&top), me()).unwrap();
        assert_eq!(t.file, top.join(format!(".Trash/{}/files/a.jpg", me())));
        restore(&t).unwrap();
        assert_eq!(fs::read(&pic).unwrap(), b"2");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_disk_trash_that_is_a_symlink_is_refused_and_the_file_stays() {
        let d = scratch("symlink");
        let (home, top) = (d.join("home/Trash"), d.join("usb"));
        let elsewhere = d.join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        fs::create_dir_all(&top).unwrap();
        std::os::unix::fs::symlink(&elsewhere, top.join(format!(".Trash-{}", me()))).unwrap();
        let pic = top.join("a.jpg");
        fs::write(&pic, b"x").unwrap();
        let e = trash_to(&home, &pic, false, Some(&top), me()).unwrap_err();
        assert!(e.contains("stays where it is"), "{e}");
        assert!(pic.exists());
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0, "nothing was made through the symlink");
        // No disk at all to put it on says so too.
        assert!(trash_to(&home, &pic, false, None, me()).unwrap_err().contains("without a Trash"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_top_of_a_disk_is_the_highest_folder_on_it() {
        let d = scratch("top");
        fs::create_dir_all(d.join("a/b")).unwrap();
        let dev = fs::metadata(&d).unwrap().dev();
        let top = top_of_disk(&d.join("a/b/c.jpg"), dev).unwrap();
        assert!(d.starts_with(&top), "{top:?}");
        // A device nothing is on stops at the file's own folder.
        assert_eq!(top_of_disk(&d.join("a/b/c.jpg"), u64::MAX).unwrap(), d.join("a/b"));
        let _ = fs::remove_dir_all(&d);
    }

    /// Needs a second disk to show anything: /dev/shm is one wherever the tests run.
    #[test]
    fn a_test_session_refuses_a_file_on_another_disk_and_leaves_that_disk_alone() {
        let d = scratch("session");
        let home = d.join("data/Trash");
        let shm = Path::new("/dev/shm").join(format!("alias-view-trash-{}", std::process::id()));
        let _ = fs::remove_dir_all(&shm);
        if fs::create_dir_all(&shm).is_err() || disk_of(&shm) == disk_of(&home) {
            eprintln!("no second disk here: not checked");
            return;
        }
        let pic = shm.join("a.jpg");
        fs::write(&pic, b"x").unwrap();
        let disk_trash = Path::new("/dev/shm").join(format!(".Trash-{}", me()));
        let before = disk_trash.exists();
        let e = trash_within(&home, &pic, true).unwrap_err();
        assert!(e.contains("another disk") && e.contains("stays where it is"), "{e}");
        assert!(pic.exists() && !home.exists());
        assert_eq!(disk_trash.exists(), before, "nothing made on the other disk");
        // On the scratch folder's own disk it goes to the scratch Trash, and comes back.
        let near = d.join("b.jpg");
        fs::write(&near, b"x").unwrap();
        let t = trash_within(&home, &near, true).unwrap();
        assert!(t.file.starts_with(&home), "{:?}", t.file);
        restore(&t).unwrap();
        assert!(near.exists());
        let _ = fs::remove_dir_all(&shm);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn calendar_dates() {
        assert_eq!(civil(0), "1970-01-01T00:00:00");
        assert_eq!(civil(951_782_400), "2000-02-29T00:00:00");
        assert_eq!(civil(1_795_779_296), "2026-11-27T11:34:56");
        for (y, m, d) in [(1970, 1, 1), (2000, 2, 29), (2026, 12, 31), (1969, 3, 1)] {
            assert_eq!(civil(days_from_civil(y, m, d) * 86400), format!("{y:04}-{m:02}-{d:02}T00:00:00"));
        }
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
