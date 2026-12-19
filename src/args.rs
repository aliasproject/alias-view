//! What to open, from the command line, and the folder listing that goes with it.

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use crate::decode::is_picture_name;
use crate::sort::natural_cmp;

pub const USAGE: &str = "Usage: alias-view FILE...\n       alias-view FOLDER\n\nShows pictures and plays videos and songs. One file opens with the rest of its\nfolder; several files are shown in the order given; a folder opens at its first file.\n\nWithout a window:\n  --render OUT.png [--size WxH] FILE          draw the window to a PNG\n  --headless-decode FILE [--size WxH|full] [--thumbnail N] [--json]\n                                              decode it and say how it went\n";

#[derive(Debug, PartialEq)]
pub enum Command {
    View(Opening),
    /// Test mode: decode at the size a window would use, print timings, and exit.
    HeadlessDecode {
        file: PathBuf,
        size: Option<(u32, u32)>,
        full: bool,
        thumbnail: Option<u32>,
        json: bool,
    },
    /// Draws the view with no window, at `size` pixels, into a PNG at `out`.
    Render {
        opening: Opening,
        out: PathBuf,
        size: Option<(u32, u32)>,
    },
    Help,
    Version,
}

#[derive(Debug, PartialEq)]
pub struct Opening {
    pub files: Vec<PathBuf>,
    pub start: usize,
    /// For a single file, the folder whose other pictures join the list once the first
    /// one is showing.
    pub folder_of: Option<PathBuf>,
}

pub fn parse(args: Vec<OsString>, cwd: &Path) -> Result<Command, String> {
    let mut paths = Vec::new();
    let mut it = args.into_iter();
    let mut decode_only = None;
    let mut size = None;
    let mut full = false;
    let mut thumbnail = None;
    let mut json = false;
    let mut render = None;
    let mut end_of_options = false;
    while let Some(a) = it.next() {
        let s = a.to_string_lossy();
        if !end_of_options && s.starts_with('-') && s.len() > 1 {
            match s.as_ref() {
                "--" => end_of_options = true,
                "-h" | "--help" => return Ok(Command::Help),
                "--version" => return Ok(Command::Version),
                "--headless-decode" => decode_only = Some(it.next().ok_or("--headless-decode needs a file")?),
                "--json" => json = true,
                "--render" => render = Some(it.next().filter(|v| !v.as_bytes().starts_with(b"--")).ok_or("--render needs a file to write, like out.png")?),
                "--size" => {
                    let v = it.next().ok_or("--size needs WxH")?;
                    let v = v.to_string_lossy();
                    if v == "full" {
                        full = true;
                    } else {
                        size = Some(parse_size(&v).ok_or_else(|| format!("--size wants WxH, like 1920x1080, not {v:?}"))?);
                    }
                }
                "--thumbnail" => {
                    let v = it.next().ok_or("--thumbnail needs a size")?;
                    thumbnail = Some(v.to_string_lossy().parse::<u32>().ok().filter(|n| *n > 0).ok_or("--thumbnail wants a size in pixels")?);
                }
                _ => return Err(format!("unknown option {s}\n\n{USAGE}")),
            }
            continue;
        }
        paths.push(absolute(cwd, Path::new(&a)));
    }
    if decode_only.is_some() && render.is_some() {
        return Err("--headless-decode and --render don't go together".into());
    }
    if let Some(file) = decode_only {
        return Ok(Command::HeadlessDecode { file: absolute(cwd, Path::new(&file)), size, full, thumbnail, json });
    }
    if json {
        return Err("--json goes with --headless-decode".into());
    }
    if let Some(out) = render {
        if full || thumbnail.is_some() {
            return Err("--render takes a --size in pixels, like 1280x800".into());
        }
        return match open(paths)? {
            Command::View(opening) => Ok(Command::Render { opening, out: absolute(cwd, Path::new(&out)), size }),
            other => Ok(other),
        };
    }
    open(paths)
}

/// The files to show for the paths given.
fn open(mut paths: Vec<PathBuf>) -> Result<Command, String> {
    if paths.is_empty() {
        return Err(USAGE.to_string());
    }
    if paths.len() == 1 {
        let p = paths.remove(0);
        if p.is_dir() {
            let files = list_folder(&p, None);
            if files.is_empty() {
                return Err(format!("no pictures, videos or songs in {}", p.display()));
            }
            return Ok(Command::View(Opening { files, start: 0, folder_of: None }));
        }
        if !p.exists() {
            return Err(format!("{} isn't there", p.display()));
        }
        let folder = p.parent().map(|f| f.to_path_buf());
        return Ok(Command::View(Opening { files: vec![p], start: 0, folder_of: folder }));
    }
    let mut files = Vec::new();
    for p in paths {
        if p.is_dir() {
            files.extend(list_folder(&p, None));
        } else if p.exists() {
            files.push(p);
        } else {
            eprintln!("alias-view: {} isn't there", p.display());
        }
    }
    if files.is_empty() {
        return Err("nothing to show".into());
    }
    Ok(Command::View(Opening { files, start: 0, folder_of: None }))
}

fn parse_size(v: &str) -> Option<(u32, u32)> {
    let (w, h) = v.split_once(['x', 'X'])?;
    let (w, h) = (w.parse().ok()?, h.parse().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

/// Makes a path absolute without touching the disk, the way a shell user means it. A
/// `file://` URI, as file managers pass, becomes its path.
pub fn absolute(cwd: &Path, p: &Path) -> PathBuf {
    let p = file_uri_path(p.as_os_str().as_bytes()).unwrap_or_else(|| p.to_path_buf());
    if p.is_absolute() { p } else { cwd.join(p) }
}

/// The path in a `file://` URI on this machine (`file:///x` or `file://localhost/x`),
/// with its percent escapes decoded byte by byte, so names that aren't UTF-8 survive. A
/// URI naming another host isn't a file here: it stays as given, and isn't found.
fn file_uri_path(uri: &[u8]) -> Option<PathBuf> {
    let rest = uri.strip_prefix(b"file://")?;
    let rest = match rest.get(..9) {
        Some(host) if host.eq_ignore_ascii_case(b"localhost") && rest.get(9) == Some(&b'/') => &rest[9..],
        _ => rest,
    };
    if !rest.starts_with(b"/") {
        return None;
    }
    let hex = |b: u8| (b as char).to_digit(16).map(|v| v as u8);
    let mut out = Vec::with_capacity(rest.len());
    let mut i = 0;
    while i < rest.len() {
        if rest[i] == b'%'
            && let (Some(hi), Some(lo)) = (rest.get(i + 1).copied().and_then(hex), rest.get(i + 2).copied().and_then(hex))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(rest[i]);
        i += 1;
    }
    Some(PathBuf::from(OsString::from_vec(out)))
}

/// The pictures, videos and songs in a folder, in Gannet's natural order. Hidden files stay
/// hidden, as in Gannet, and only those extensions count, except `include`: it's what was asked for,
/// and opened by its bytes, so it stays in the list whatever its name.
pub fn list_folder(dir: &Path, include: Option<&Path>) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return include.map(|p| vec![p.to_path_buf()]).unwrap_or_default() };
    let mut names: Vec<OsString> = rd
        .filter_map(|e| e.ok())
        .filter(|e| {
            let name = e.file_name();
            let s = name.to_string_lossy();
            let wanted = include.is_some_and(|p| p.file_name() == Some(name.as_os_str()));
            wanted || (!s.starts_with('.') && (is_picture_name(&s) || crate::player::kind_of_name(&s).is_some()) && e.path().is_file())
        })
        .map(|e| e.file_name())
        .collect();
    names.sort_by(|a, b| natural_cmp(a.as_bytes(), b.as_bytes()));
    names.into_iter().map(|n| dir.join(n)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("alias-view-args-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn a_folder_opens_its_pictures_in_natural_order() {
        let d = scratch("folder");
        for n in ["img10.jpg", "img9.png", "IMG1.webp", "notes.txt", ".hidden.jpg", "img2.HEIC"] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        std::fs::create_dir(d.join("sub.jpg")).unwrap();
        let Command::View(o) = parse(os(&[d.to_str().unwrap()]), Path::new("/")).unwrap() else { panic!() };
        let names: Vec<_> = o.files.iter().map(|p| p.file_name().unwrap().to_str().unwrap().to_string()).collect();
        assert_eq!(names, ["IMG1.webp", "img2.HEIC", "img9.png", "img10.jpg"]);
        assert_eq!((o.start, o.folder_of), (0, None));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn one_file_opens_with_its_folder_to_come() {
        let d = scratch("one");
        std::fs::write(d.join("b.jpg"), b"x").unwrap();
        let Command::View(o) = parse(os(&["b.jpg"]), &d).unwrap() else { panic!() };
        assert_eq!(o.files, [d.join("b.jpg")]);
        assert_eq!(o.folder_of.as_deref(), Some(d.as_path()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_hidden_file_asked_for_is_listed_with_its_folder() {
        let d = scratch("hidden");
        for n in [".secret.png", "a.png", ".other.png"] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        let list = list_folder(&d, Some(&d.join(".secret.png")));
        assert_eq!(list, [d.join(".secret.png"), d.join("a.png")]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_asked_for_stays_listed_whatever_its_name() {
        let d = scratch("noext");
        for n in ["b.jpg", "photo", "a.jpg", "notes"] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        // Without this the folder's list arrives without it and the viewer jumps to "a.jpg".
        assert_eq!(list_folder(&d, Some(&d.join("photo"))), [d.join("a.jpg"), d.join("b.jpg"), d.join("photo")]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn several_files_keep_their_order_and_skip_missing_ones() {
        let d = scratch("several");
        for n in ["z.png", "a.png"] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        let Command::View(o) = parse(os(&["z.png", "gone.png", "a.png"]), &d).unwrap() else { panic!() };
        assert_eq!(o.files, [d.join("z.png"), d.join("a.png")]);
        assert_eq!(o.folder_of, None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn errors_and_options() {
        assert!(parse(vec![], Path::new("/")).unwrap_err().contains("Usage"));
        assert!(parse(os(&["/nonexistent/alias-view/x.jpg"]), Path::new("/")).unwrap_err().contains("isn't there"));
        assert!(parse(os(&["--bogus"]), Path::new("/")).unwrap_err().contains("unknown option"));
        assert_eq!(parse(os(&["--help"]), Path::new("/")).unwrap(), Command::Help);
        assert_eq!(parse(os(&["--version"]), Path::new("/")).unwrap(), Command::Version);
        assert_eq!(
            parse(os(&["--headless-decode", "p.jpg", "--size", "1920x1080"]), Path::new("/w")).unwrap(),
            Command::HeadlessDecode { file: "/w/p.jpg".into(), size: Some((1920, 1080)), full: false, thumbnail: None, json: false }
        );
        assert_eq!(
            parse(os(&["--headless-decode", "/p.jpg", "--size", "full"]), Path::new("/w")).unwrap(),
            Command::HeadlessDecode { file: "/p.jpg".into(), size: None, full: true, thumbnail: None, json: false }
        );
        assert!(parse(os(&["--headless-decode", "p.jpg", "--size", "0x5"]), Path::new("/")).is_err());
        assert!(parse(os(&["--headless-decode"]), Path::new("/")).is_err());
        assert_eq!(
            parse(os(&["--headless-decode", "/p.jpg", "--thumbnail", "256"]), Path::new("/")).unwrap(),
            Command::HeadlessDecode { file: "/p.jpg".into(), size: None, full: false, thumbnail: Some(256), json: false }
        );
        assert!(matches!(parse(os(&["--headless-decode", "/p.jpg", "--json"]), Path::new("/")).unwrap(), Command::HeadlessDecode { json: true, .. }));
        // --render draws what a window would open, and needs both its files.
        let r = scratch("render");
        std::fs::write(r.join("p.png"), b"x").unwrap();
        let Command::Render { opening, out, size } = parse(os(&["--render", "out.png", "--size", "640x480", "p.png"]), &r).unwrap() else { panic!() };
        assert_eq!((opening.files, out, size), (vec![r.join("p.png")], r.join("out.png"), Some((640, 480))));
        for (bad, why) in [
            (&["--render"][..], "needs a file"),
            (&["--render", "--size", "9x9", "p.png"], "needs a file"),
            (&["--render", "p.png"], "Usage"),
            (&["--render", "out.png", "--size", "full", "p.png"], "in pixels"),
            (&["--render", "out.png", "--headless-decode", "p.png"], "don't go together"),
            (&["--json", "p.png"], "--headless-decode"),
        ] {
            let e = parse(os(bad), &r).unwrap_err();
            assert!(e.contains(why), "{bad:?}: {e}");
        }
        let _ = std::fs::remove_dir_all(&r);
        let d = scratch("dash");
        std::fs::write(d.join("-odd.png"), b"x").unwrap();
        let Command::View(o) = parse(os(&["--", "-odd.png"]), &d).unwrap() else { panic!() };
        assert_eq!(o.files, [d.join("-odd.png")]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn file_uris_are_paths_too() {
        assert_eq!(absolute(Path::new("/w"), Path::new("file:///p/q.jpg")), PathBuf::from("/p/q.jpg"));
        assert_eq!(absolute(Path::new("/w"), Path::new("q.jpg")), PathBuf::from("/w/q.jpg"));
        assert_eq!(absolute(Path::new("/w"), Path::new("file:///p/my%20photo%20%231.jpg")), PathBuf::from("/p/my photo #1.jpg"));
        assert_eq!(absolute(Path::new("/w"), Path::new("file:///p/caf%C3%A9.jpg")), PathBuf::from("/p/café.jpg"));
        assert_eq!(absolute(Path::new("/w"), Path::new("file://localhost/p/q.jpg")), PathBuf::from("/p/q.jpg"));
        assert_eq!(absolute(Path::new("/w"), Path::new("file://LOCALHOST/p/q.jpg")), PathBuf::from("/p/q.jpg"));
        // Bytes that aren't UTF-8, and a stray % that isn't an escape.
        assert_eq!(absolute(Path::new("/w"), Path::new("file:///p/%FF%zz.jpg")).as_os_str().as_bytes(), b"/p/\xff%zz.jpg");
        // Another machine's file isn't one here.
        assert!(!absolute(Path::new("/w"), Path::new("file://nas/p/q.jpg")).starts_with("/p"));
        assert!(!absolute(Path::new("/w"), Path::new("file://localhostile/p/q.jpg")).starts_with("ile"));
    }
}
