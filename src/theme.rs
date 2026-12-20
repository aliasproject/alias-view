//! The system theme, read the way Gannet reads it: on aliasOS that's
//! `aliasos/current/theme/colors.toml` in `XDG_STATE_HOME`, or in `~/.local/state` where
//! that isn't set or has no aliasOS folder: aliasOS itself always writes to the home
//! folder. Anywhere else it's the GTK light or dark preference and a built-in palette.

use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};

use rustix::fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags};
use rustix::io::Errno;

/// `0xRRGGBB`.
pub type Rgb = u32;

/// Blends `a` towards `b`: `t` of 0 is `a`, 1 is `b`.
pub fn blend(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let mix = |shift: u32| {
        let (x, y) = (((a >> shift) & 255) as f32, ((b >> shift) & 255) as f32);
        ((x + (y - x) * t).round() as u32) << shift
    };
    mix(16) | mix(8) | mix(0)
}

/// Relative luminance as WCAG 2.2 defines it, 0 to 1.
pub fn luminance(c: Rgb) -> f32 {
    let lin = |shift: u32| {
        let v = ((c >> shift) & 255) as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(16) + 0.7152 * lin(8) + 0.0722 * lin(0)
}

/// The WCAG contrast ratio, 1 to 21.
pub fn contrast(a: Rgb, b: Rgb) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

fn readable_on(bg: Rgb) -> Rgb {
    if contrast(bg, 0xffffff) >= contrast(bg, 0x000000) { 0xffffff } else { 0x000000 }
}

/// Moves `fg` away from `bg` until it reaches `ratio`, keeping its hue as long as it can.
/// A theme can come from any git repository, so its colours can't be trusted to pass.
pub fn ensure_contrast(fg: Rgb, bg: Rgb, ratio: f32) -> Rgb {
    if contrast(fg, bg) >= ratio {
        return fg;
    }
    let target = readable_on(bg);
    for i in 1..=20 {
        let c = blend(fg, target, i as f32 / 20.0);
        if contrast(c, bg) >= ratio {
            return c;
        }
    }
    target
}

/// Every colour the viewer draws with, derived from the theme's palette.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colors {
    pub dark: bool,
    /// Behind the picture, and the window's own background.
    pub base: Rgb,
    /// Overlay panels.
    pub panel: Rgb,
    pub border: Rgb,
    pub foreground: Rgb,
    /// Secondary text in panels, still 4.5:1 on `panel`.
    pub muted: Rgb,
    /// The grid's focus ring, 3:1 against the base and the panel.
    pub accent: Rgb,
    pub danger: Rgb,
}

impl Colors {
    /// The same colours as opaque premultiplied ARGB, for drawing on the player's overlay,
    /// which is clear where nothing is drawn.
    pub fn opaque(self) -> Colors {
        use crate::canvas::opaque;
        Colors {
            dark: self.dark,
            base: opaque(self.base),
            panel: opaque(self.panel),
            border: opaque(self.border),
            foreground: opaque(self.foreground),
            muted: opaque(self.muted),
            accent: opaque(self.accent),
            danger: opaque(self.danger),
        }
    }
}

/// Parses `colors.toml` by hand: only `key = "#rrggbb"` lines matter, and this is read
/// before the first frame, so it's not worth a TOML dependency. Anything malformed is
/// ignored.
pub fn parse_colors(text: &str) -> Option<Colors> {
    let get = |key: &str| -> Option<Rgb> {
        text.lines().find_map(|line| {
            let line = line.trim();
            if line.starts_with('#') {
                return None;
            }
            let (k, v) = line.split_once('=')?;
            if k.trim() != key {
                return None;
            }
            let v = v.trim().strip_prefix('"')?;
            let v = &v[..v.find('"')?];
            parse_hex(v)
        })
    };
    let bg = get("background")?;
    let fg = get("foreground")?;
    let accent = get("accent").or_else(|| get("color4")).or_else(|| get("blue")).unwrap_or_else(|| blend(fg, bg, 0.3));
    let mode = text.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == "mode").then(|| v.trim().trim_matches('"').to_string())
    });
    let dark = match mode.as_deref() {
        Some("light") => false,
        Some("dark") => true,
        _ => luminance(bg) < 0.4,
    };
    let danger = get("color1").or_else(|| get("red")).unwrap_or(if dark { 0xe06c75 } else { 0xc0392b });
    Some(derive(dark, bg, fg, accent, danger))
}

/// Fills in the rest of the palette and holds every pair to WCAG 2.2 AA: text 4.5:1 on
/// what it sits on, the focus ring 3:1 against both things it can sit next to.
fn derive(dark: bool, bg: Rgb, fg: Rgb, accent: Rgb, danger: Rgb) -> Colors {
    let panel = blend(bg, fg, 0.08);
    let foreground = ensure_contrast(ensure_contrast(fg, panel, 4.5), bg, 4.5);
    let muted = ensure_contrast(blend(foreground, panel, 0.35), panel, 4.5);
    let accent = ensure_contrast(ensure_contrast(accent, bg, 3.0), panel, 3.0);
    Colors { dark, base: bg, panel, border: blend(bg, fg, 0.25), foreground, muted, accent, danger: ensure_contrast(danger, panel, 4.5) }
}

fn parse_hex(v: &str) -> Option<Rgb> {
    let h = v.strip_prefix('#')?;
    if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(h, 16).ok()
}

/// Gannet's built-in palettes, for a desktop without an aliasOS theme.
pub const LIGHT: &str = "background = \"#fafafa\"\nforeground = \"#1f2328\"\naccent = \"#2f6feb\"\n";
pub const DARK: &str = "background = \"#1b1d21\"\nforeground = \"#d8dbe0\"\naccent = \"#5b9bf5\"\n";

pub fn builtin(dark: bool) -> Colors {
    parse_colors(if dark { DARK } else { LIGHT }).expect("built-in themes parse")
}

pub struct Paths {
    /// `XDG_STATE_HOME` if aliasOS's folder is in it, or else `~/.local/state`. In a test
    /// session, always `XDG_STATE_HOME` if it's set.
    pub state_home: PathBuf,
    pub config_home: PathBuf,
}

impl Paths {
    pub fn from_env() -> Self {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into());
        let config_home = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(".config"));
        let state = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from);
        Self { state_home: state_home(state, &home, crate::clock::testing()), config_home }
    }

    fn current(&self) -> PathBuf {
        self.state_home.join("aliasos/current")
    }

    /// Whether to watch for theme changes: only on aliasOS, which keeps its theme in the
    /// state folder. Elsewhere, watching the nearest parent, as Gannet does, would wake
    /// the viewer whenever another program writes to the state folder. A test session
    /// always watches, as its scratch folder may get its first theme later.
    pub fn watched(&self, testing: bool) -> bool {
        testing || self.state_home.join("aliasos").is_dir()
    }

    /// The deepest parts of the theme's path that exist, as Gannet watches them. The
    /// `theme` folder gets replaced, and on a fresh system its parents may appear later.
    /// Higher folders are only watched while nothing below them exists, because other
    /// apps write to the state folder and each write would wake us.
    fn watch_dirs(&self) -> Vec<PathBuf> {
        let current = self.current();
        let theme = current.join("theme");
        if current.is_dir() {
            let mut v = vec![current];
            if theme.is_dir() {
                v.push(theme);
            }
            return v;
        }
        match current.ancestors().skip(1).find(|p| p.is_dir()) {
            Some(p) => vec![p.to_path_buf()],
            None => Vec::new(),
        }
    }
}

/// aliasOS writes its theme in the home folder even when `XDG_STATE_HOME` is set, so a set
/// one without it isn't the last word. A test session's is: a scratch folder that's still
/// empty mustn't show the user's own theme, and may get one later.
fn state_home(set: Option<PathBuf>, home: &Path, testing: bool) -> PathBuf {
    set.filter(|p| p.is_absolute() && (testing || p.join("aliasos").is_dir())).unwrap_or_else(|| home.join(".local/state"))
}

/// Reads the theme: a few small file reads, cheap enough before the first frame.
pub fn load(paths: &Paths) -> Colors {
    if let Some(c) = read_aliasos(paths) {
        return c;
    }
    builtin(gtk_settings_dark(&paths.config_home).unwrap_or(false))
}

fn read_aliasos(paths: &Paths) -> Option<Colors> {
    let mut colors = parse_colors(&std::fs::read_to_string(paths.current().join("theme/colors.toml")).ok()?)?;
    // aliasOS marks light themes with this file too.
    if paths.current().join("theme/light.mode").symlink_metadata().is_ok() {
        colors.dark = false;
    }
    Some(colors)
}

/// The colours after a change on disk: `Some` only for a complete aliasOS theme, and
/// anything else means keep what's showing. `aliasos-theme-apply` deletes the theme
/// folder file by file and then moves the new one in, so missing or partial files are
/// normal for a moment, and the move fires another event.
pub fn reload(paths: &Paths) -> Option<Colors> {
    read_aliasos(paths)
}

/// Watches the theme's path with inotify, as Gannet does. Its fd goes in the main
/// loop's poll set, so an unchanged theme costs nothing. Replaced folders are new
/// inodes, so the watches are rebuilt on every change.
pub struct Watch {
    fd: OwnedFd,
    paths: Paths,
    wds: Vec<i32>,
}

impl Watch {
    pub fn new(paths: Paths) -> rustix::io::Result<Self> {
        let mut w = Self { fd: inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?, paths, wds: Vec::new() };
        w.rearm();
        Ok(w)
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    fn rearm(&mut self) {
        // Add first, then look again: a folder created meanwhile needs watching too.
        for _ in 0..4 {
            let dirs = self.paths.watch_dirs();
            self.set_dirs(&dirs);
            if self.paths.watch_dirs() == dirs {
                break;
            }
        }
    }

    fn set_dirs(&mut self, dirs: &[PathBuf]) {
        let flags = WatchFlags::CREATE
            | WatchFlags::DELETE
            | WatchFlags::MOVED_FROM
            | WatchFlags::MOVED_TO
            | WatchFlags::CLOSE_WRITE
            | WatchFlags::ATTRIB
            | WatchFlags::DELETE_SELF
            | WatchFlags::MOVE_SELF
            | WatchFlags::ONLYDIR;
        // The same inode gets the same watch back, and a replaced folder a new one.
        // Adds come before removes so nothing goes unwatched.
        let next: Vec<i32> = dirs.iter().filter_map(|d| inotify::add_watch(&self.fd, d, flags).ok()).collect();
        for wd in std::mem::replace(&mut self.wds, next) {
            if !self.wds.contains(&wd) {
                let _ = inotify::remove_watch(&self.fd, wd);
            }
        }
    }

    /// Reads everything pending; true if anything changed. Removing a watch queues an
    /// "ignored" event, which isn't a change.
    fn drain(&self) -> bool {
        let mut any = false;
        let mut buf = [std::mem::MaybeUninit::<u8>::uninit(); 4096];
        loop {
            let mut reader = inotify::Reader::new(&self.fd, &mut buf);
            match reader.next() {
                Ok(ev) => {
                    any |= !ev.events().contains(ReadFlags::IGNORED);
                    while let Ok(ev) = reader.next() {
                        any |= !ev.events().contains(ReadFlags::IGNORED);
                    }
                }
                Err(Errno::INTR) => continue,
                Err(_) => return any,
            }
        }
    }

    /// Call when the fd is readable. True if the theme should be read again. Rearming
    /// happens before the read, so a change right after isn't missed.
    pub fn changed(&mut self) -> bool {
        let any = self.drain();
        if any {
            self.rearm();
        }
        any
    }
}

impl AsFd for Watch {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}

/// The GTK settings file, as Gannet reads it first.
fn gtk_settings_dark(config_home: &Path) -> Option<bool> {
    for file in ["gtk-4.0/settings.ini", "gtk-3.0/settings.ini"] {
        let Ok(text) = std::fs::read_to_string(config_home.join(file)) else { continue };
        let value = |key: &str| {
            text.lines().find_map(|l| {
                let (k, v) = l.split_once('=')?;
                (k.trim() == key).then(|| v.trim())
            })
        };
        if let Some(v) = value("gtk-application-prefer-dark-theme") {
            return Some(v == "1" || v.eq_ignore_ascii_case("true"));
        }
        if value("gtk-theme-name").is_some_and(|v| v.to_ascii_lowercase().contains("dark")) {
            return Some(true);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# comment with = \"#000000\"\naccent = \"#5E92C6\"\nforeground = \"#C5CED6\"\nbackground = \"#0B111A\"\ncolor1 = \"#C25F54\"\n";

    fn scratch() -> PathBuf {
        let d = std::env::temp_dir().join(format!("alias-view-theme-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn swap_theme(home: &Path, text: &str) {
        let cur = home.join(".local/state/aliasos/current");
        let next = cur.join("next-theme");
        std::fs::create_dir_all(&next).unwrap();
        std::fs::write(next.join("colors.toml"), text).unwrap();
        let _ = std::fs::remove_dir_all(cur.join("theme"));
        std::fs::rename(&next, cur.join("theme")).unwrap();
    }

    fn paths_in(home: &Path) -> Paths {
        Paths { state_home: home.join(".local/state"), config_home: home.join(".config") }
    }

    #[test]
    fn the_watch_notices_each_theme_swap_and_ignores_the_rest_of_the_state_folder() {
        let home = scratch();
        swap_theme(&home, SAMPLE);
        let mut w = Watch::new(paths_in(&home)).unwrap();
        assert!(!w.changed());
        swap_theme(&home, "background = \"#111111\"\nforeground = \"#eeeeee\"\n");
        assert!(w.changed());
        assert_eq!(reload(w.paths()).unwrap().base, 0x111111);
        // The watch must follow the new folder: an edit inside it counts too.
        std::fs::write(home.join(".local/state/aliasos/current/theme/colors.toml"), "background = \"#333333\"\nforeground = \"#eeeeee\"\n").unwrap();
        assert!(w.changed(), "an edit in the swapped-in folder was missed");
        assert_eq!(reload(w.paths()).unwrap().base, 0x333333);
        std::fs::create_dir_all(home.join(".local/state/other-app")).unwrap();
        std::fs::write(home.join(".local/state/other-app/log"), "x").unwrap();
        std::fs::write(home.join(".local/state/log"), "x").unwrap();
        assert!(!w.changed(), "writes elsewhere in the state folder woke the viewer");
        // Mid-swap the theme is missing: keep what's showing.
        std::fs::remove_dir_all(home.join(".local/state/aliasos/current/theme")).unwrap();
        assert!(w.changed());
        assert!(reload(w.paths()).is_none());
    }

    #[test]
    fn a_theme_appearing_later_is_noticed() {
        let home = scratch();
        let paths = paths_in(&home);
        assert!(paths.watched(true) && !paths.watched(false), "with no aliasOS folder yet, only a test session watches");
        let mut w = Watch::new(paths).unwrap();
        std::fs::create_dir_all(home.join(".local/state")).unwrap();
        assert!(w.changed());
        std::fs::create_dir_all(home.join(".local/state/aliasos/current")).unwrap();
        assert!(w.changed());
        swap_theme(&home, SAMPLE);
        assert!(w.changed());
        assert_eq!(reload(w.paths()).unwrap().base, 0x0B111A);
    }

    #[test]
    fn the_theme_is_read_from_xdg_state_home_and_falls_back_to_the_home_folder() {
        let d = scratch();
        let (home, state) = (d.join("home"), d.join("state"));
        swap_theme(&home, SAMPLE);
        let base = |set: Option<&Path>| load(&Paths { state_home: state_home(set.map(Path::to_path_buf), &home, false), config_home: d.join("config") }).base;
        assert_eq!(base(None), 0x0B111A);
        assert_eq!(base(Some(&state)), 0x0B111A, "set, but aliasOS writes its theme in the home folder");
        assert_eq!(state_home(Some(state.clone()), &home, true), state, "a test session never falls back to the user's theme");
        assert_eq!(state_home(None, &home, true), home.join(".local/state"));
        std::fs::create_dir_all(state.join("aliasos/current/theme")).unwrap();
        std::fs::write(state.join("aliasos/current/theme/colors.toml"), "background = \"#111111\"\nforeground = \"#eeeeee\"\n").unwrap();
        assert_eq!(base(Some(&state)), 0x111111, "set, with a theme in it");
        assert_eq!(base(Some(Path::new("state"))), 0x0B111A, "relative, so XDG says to ignore it");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn parses_an_aliasos_theme() {
        let c = parse_colors(SAMPLE).unwrap();
        assert_eq!(c.base, 0x0B111A);
        assert_eq!(c.foreground, 0xC5CED6);
        assert_eq!(c.accent, 0x5E92C6);
        assert!(c.dark);
    }

    #[test]
    fn semantic_names_stand_in_for_numbered_colours_and_mode_wins() {
        let c = parse_colors("background = \"#8a8a8a\"\nforeground = \"#000000\"\nblue = \"#0000aa\"\nmode = \"dark\"\n").unwrap();
        assert!(c.dark);
        assert!(contrast(c.accent, c.base) >= 3.0);
    }

    #[test]
    fn malformed_themes_are_rejected_without_panicking() {
        for bad in [
            "",
            "background = \"#xyz\"\nforeground = \"#000000\"",
            "background = \"#12345\"\nforeground = \"#000000\"",
            "background = #000000\nforeground = \"#000000\"",
            "background = \"#ééé\"\nforeground = \"#000000\"",
            "background = \"#000000",
            "=\n=\"\n\"",
            "background = \"#+12345\"\nforeground = \"#000000\"\n",
        ] {
            assert!(parse_colors(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn inline_comments_and_tight_spacing_parse() {
        let c = parse_colors("background = \"#101010\" # dark\nforeground=\"#eeeeee\"\n").unwrap();
        assert_eq!(c.base, 0x101010);
    }

    #[test]
    fn the_wcag_formula_matches_known_ratios() {
        assert!((contrast(0x000000, 0xffffff) - 21.0).abs() < 0.01);
        assert!((contrast(0xffffff, 0xffffff) - 1.0).abs() < 0.001);
        // #767676 on white is the classic just-passing grey: 4.54:1.
        assert!((contrast(0x767676, 0xffffff) - 4.54).abs() < 0.01);
    }

    #[test]
    fn the_defaults_meet_wcag_aa() {
        for dark in [false, true] {
            let c = builtin(dark);
            for (text, on) in [(c.foreground, c.base), (c.foreground, c.panel), (c.muted, c.panel), (c.danger, c.panel)] {
                assert!(contrast(text, on) >= 4.5, "dark={dark}: {text:06x} on {on:06x} is {:.2}", contrast(text, on));
            }
            assert!(contrast(c.accent, c.base) >= 3.0, "focus ring on the background, dark={dark}");
            assert!(contrast(c.accent, c.panel) >= 3.0, "focus ring on a panel, dark={dark}");
        }
    }

    /// design/tokens.json lists each theme's colours so its contrast check (design/build
    /// --check, in CI) covers every theme aliasOS ships. They must be what this module
    /// really derives, or the check would pass on colours nobody sees.
    #[test]
    fn the_token_file_holds_the_colours_each_theme_derives() {
        use crate::tokens::{self, shipped_themes as shipped};
        macro_rules! colors {
            ($m:ident, $dark:expr) => {
                Colors {
                    dark: $dark,
                    base: tokens::$m::BASE,
                    panel: tokens::$m::PANEL,
                    border: tokens::$m::BORDER,
                    foreground: tokens::$m::FOREGROUND,
                    muted: tokens::$m::MUTED,
                    accent: tokens::$m::ACCENT,
                    danger: tokens::$m::DANGER,
                }
            };
        }
        assert_eq!(builtin(false), colors!(light, false));
        assert_eq!(builtin(true), colors!(dark, true));
        let themes = [
            (shipped::ALIASOS, colors!(aliasos, true)),
            (shipped::ALIASOS_AMBER, colors!(aliasos_amber, true)),
            (shipped::ALIASOS_AZURE, colors!(aliasos_azure, true)),
            (shipped::ALIASOS_TEAL, colors!(aliasos_teal, true)),
            (shipped::AYU_DARK, colors!(ayu_dark, true)),
            (shipped::LAST_HORIZON, colors!(last_horizon, true)),
            (shipped::MATTE_BLACK, colors!(matte_black, true)),
            (shipped::OSAKA_JADE, colors!(osaka_jade, true)),
            (shipped::RETRO_82, colors!(retro_82, true)),
        ];
        assert_eq!(themes.len(), shipped::ALL.len(), "every shipped theme needs its colours checked here");
        for (row, want) in themes {
            let toml = format!("background = \"{}\"\nforeground = \"{}\"\naccent = \"{}\"\ncolor1 = \"{}\"\n", row.background, row.foreground, row.accent, row.danger);
            assert_eq!(parse_colors(&toml), Some(want), "{}: design/tokens.json differs from what the viewer derives", row.name);
        }
    }

    #[test]
    fn a_theme_with_weak_colours_is_pulled_up_to_aa() {
        let c = parse_colors("background = \"#777777\"\nforeground = \"#888888\"\naccent = \"#7a7a7a\"\n").unwrap();
        assert!(contrast(c.foreground, c.panel) >= 4.5);
        assert!(contrast(c.foreground, c.base) >= 4.5);
        assert!(contrast(c.muted, c.panel) >= 4.5);
        assert!(contrast(c.accent, c.base) >= 3.0);
    }

    #[test]
    fn aliasos_theme_wins_then_gtk_then_light() {
        let d = scratch();
        let p = Paths { state_home: d.join("home/.local/state"), config_home: d.join("config") };
        assert!(!load(&p).dark);
        std::fs::create_dir_all(d.join("config/gtk-4.0")).unwrap();
        std::fs::write(d.join("config/gtk-4.0/settings.ini"), "[Settings]\ngtk-application-prefer-dark-theme=1\n").unwrap();
        assert!(load(&p).dark);
        std::fs::create_dir_all(d.join("home/.local/state/aliasos/current/theme")).unwrap();
        std::fs::write(d.join("home/.local/state/aliasos/current/theme/colors.toml"), SAMPLE).unwrap();
        assert_eq!(load(&p).base, 0x0B111A);
        std::fs::write(d.join("home/.local/state/aliasos/current/theme/light.mode"), "").unwrap();
        assert!(!load(&p).dark);
        let _ = std::fs::remove_dir_all(&d);
    }
}
