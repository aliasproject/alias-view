//! The player's icons, from the design canvas: Lucide's (ISC licence, see LICENSE), drawn
//! with resvg into coverage masks the size of the control-icon token, and kept per size.

use std::collections::HashMap;

use resvg::{tiny_skia, usvg};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    Previous,
    Play,
    Pause,
    Replay,
    Next,
    Sound,
    Muted,
    FullScreen,
    /// In the panel a song with no cover art shows.
    Note,
}

impl Icon {
    /// The SVG body: Lucide's paths, on a 24 px grid.
    fn body(self) -> &'static str {
        match self {
            Icon::Previous => r#"<path d="M19 20 9 12l10-8v16Z"/><path d="M5 19V5"/>"#,
            Icon::Play => r#"<path d="M7 4v16l13-8L7 4Z"/>"#,
            Icon::Pause => r#"<path d="M8 4v16"/><path d="M16 4v16"/>"#,
            Icon::Replay => r#"<path d="M3 12a9 9 0 1 0 3-6.7L3 8"/><path d="M3 3v5h5"/>"#,
            Icon::Next => r#"<path d="m5 4 10 8-10 8V4Z"/><path d="M19 5v14"/>"#,
            Icon::Sound => r#"<path d="M11 5 6 9H2v6h4l5 4V5Z"/><path d="M15.5 8.5a5 5 0 0 1 0 7"/><path d="M19 5a10 10 0 0 1 0 14"/>"#,
            Icon::Muted => r#"<path d="M11 5 6 9H2v6h4l5 4V5Z"/><path d="m22 9-6 6"/><path d="m16 9 6 6"/>"#,
            Icon::FullScreen => r#"<path d="M8 3H3v5"/><path d="M16 3h5v5"/><path d="M3 16v5h5"/><path d="M21 16v5h-5"/>"#,
            Icon::Note => r#"<path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/>"#,
        }
    }

    /// The canvas draws the big note thinner, as Lucide does at that size.
    fn stroke(self) -> &'static str {
        if self == Icon::Note { "1.5" } else { "2" }
    }
}

/// Masks already drawn, by icon and size in px.
#[derive(Default)]
pub struct Icons {
    masks: HashMap<(Icon, i32), Vec<u8>>,
}

impl Icons {
    /// `icon` as a `px`×`px` coverage mask.
    pub fn mask(&mut self, icon: Icon, px: i32) -> &[u8] {
        let px = px.max(1);
        self.masks.entry((icon, px)).or_insert_with(|| draw(icon, px))
    }
}

fn draw(icon: Icon, px: i32) -> Vec<u8> {
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round">{}</svg>"#,
        icon.stroke(),
        icon.body()
    );
    let size = px as usize * px as usize;
    let Ok(tree) = usvg::Tree::from_str(&svg, &usvg::Options::default()) else { return vec![0; size] };
    let Some(mut pixmap) = tiny_skia::Pixmap::new(px as u32, px as u32) else { return vec![0; size] };
    let s = px as f32 / 24.0;
    resvg::render(&tree, tiny_skia::Transform::from_scale(s, s), &mut pixmap.as_mut());
    pixmap.data().as_chunks::<4>().0.iter().map(|p| p[3]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_draws_something_inside_its_square() {
        let mut icons = Icons::default();
        for icon in [Icon::Previous, Icon::Play, Icon::Pause, Icon::Replay, Icon::Next, Icon::Sound, Icon::Muted, Icon::FullScreen, Icon::Note] {
            for px in [20, 40, 96] {
                let m = icons.mask(icon, px);
                assert_eq!(m.len(), (px * px) as usize);
                let inked = m.iter().filter(|a| **a > 128).count();
                assert!(inked > (px * px) as usize / 50 && inked < (px * px) as usize / 2, "{icon:?} at {px}: {inked}");
            }
        }
    }

    #[test]
    fn play_pause_and_replay_differ_in_shape() {
        let mut icons = Icons::default();
        let (a, b, c) = (icons.mask(Icon::Play, 20).to_vec(), icons.mask(Icon::Pause, 20).to_vec(), icons.mask(Icon::Replay, 20).to_vec());
        assert!(a != b && b != c && a != c);
    }
}
