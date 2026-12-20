//! What the viewer can do with no window, for tests and agents: `--render` draws the real
//! view into a PNG, and `--headless-decode --json` says how a decode went.

use std::os::unix::fs::MetadataExt;
use std::path::Path;

use crate::app::App;
use crate::args::Opening;
use crate::loader::Loader;
use crate::pixels::{self, Pixels};
use crate::{clip, player, theme, window_for};

/// `--render`: the first file as the window would show it at `size` pixels, in the theme in
/// use, written to `out`. Without a size, it's the window's on a 1920x1080 screen. A file that
/// can't be shown still gives a PNG, of the window saying why, and an error.
pub fn render(o: Opening, out: &Path, size: Option<(u32, u32)>, threads: usize) -> Result<(), String> {
    let file = o.files[o.start].clone();
    if player::kind_of(&file).is_some() {
        return Err(format!("can't render {}: videos and songs need a window", file.display()));
    }
    // By inode, so no link or other spelling of the path can have the picture written over.
    if let (Ok(a), Ok(b)) = (std::fs::metadata(&file), std::fs::metadata(out))
        && (a.dev(), a.ino()) == (b.dev(), b.ino())
    {
        return Err(format!("{} is the picture itself: render to another file", out.display()));
    }
    let mut app = App::new(o.files, o.start, theme::load(&theme::Paths::from_env()), Loader::new(threads), threads);
    let (w, h) = match size {
        Some(s) => s,
        None => {
            // Only its headers are wanted: the smallest decode there is.
            let img = crate::decode::decode(&file, crate::decode::Want::Fit(1, 1), threads).map_or((1, 1), |d| (d.info.width, d.info.height));
            let (w, h) = window_for(img, (1920, 1080), 1.0);
            (w as u32, h as u32)
        }
    };
    pixels::check_size(w, h).map_err(|e| format!("can't render {}: {e}", file.display()))?;
    app.resize(w, h, 1.0);
    // A window that's the size it started at doesn't ask by itself.
    app.ask_current();
    while app.current().is_none_or(|p| p.screen.is_none() && p.error.is_none()) {
        let done = app.loader.done.recv().map_err(|_| "the decoder stopped".to_string())?;
        app.done(done);
    }
    app.paint();
    // Text can ask for a fallback font, which then needs drawing once more.
    app.paint();
    let png = clip::encode_png(&Pixels { w, h, px: std::mem::take(&mut app.frame), opaque: true }).ok_or("can't make the PNG")?;
    std::fs::write(out, png).map_err(|e| format!("can't write {}: {}", out.display(), crate::decode::describe(&e)))?;
    match app.current().and_then(|p| p.error.clone()) {
        Some(e) => Err(format!("can't show {}: {e}", file.display())),
        None => Ok(()),
    }
}

/// How a decode went, as `--headless-decode` says it.
pub struct Report {
    pub decoded: (u32, u32),
    pub source: (u32, u32),
    pub format: &'static str,
    pub animated: bool,
    pub ms: f64,
    pub rss_kb: u64,
    pub peak_kb: u64,
}

impl Report {
    pub fn text(&self) -> String {
        let Report { decoded, source, ms, rss_kb, peak_kb, .. } = self;
        format!("decoded={}x{} ms={ms:.1} rss_kb={rss_kb} peak_kb={peak_kb} format={} source={}x{}", decoded.0, decoded.1, self.format.replace(' ', "_"), source.0, source.1)
    }

    pub fn json(&self, file: &Path) -> String {
        let Report { decoded, source, animated, ms, rss_kb, peak_kb, .. } = self;
        format!(
            r#"{{"file":{},"ok":true,"format":{},"animated":{animated},"source":{{"width":{},"height":{}}},"decoded":{{"width":{},"height":{}}},"ms":{ms:.1},"rss_kb":{rss_kb},"peak_kb":{peak_kb}}}"#,
            json_string(&file.to_string_lossy()),
            json_string(self.format),
            source.0,
            source.1,
            decoded.0,
            decoded.1
        )
    }
}

pub fn error_json(file: &Path, error: &str) -> String {
    format!(r#"{{"file":{},"ok":false,"error":{}}}"#, json_string(&file.to_string_lossy()), json_string(error))
}

fn json_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_strings_escape_what_json_needs() {
        assert_eq!(json_string("a \"b\" \\ c\n\t\u{1}é"), "\"a \\\"b\\\" \\\\ c\\n\\u0009\\u0001é\"");
        assert_eq!(error_json(Path::new("/x/a.png"), "it's \"bad\""), r#"{"file":"/x/a.png","ok":false,"error":"it's \"bad\""}"#);
    }
}
