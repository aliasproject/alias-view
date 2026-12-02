//! Generated from design/tokens.json by design/build (design-gen 2.2.0) — don't edit.
//!
//! Alias View's design tokens. Colours are sRGB `0xRRGGBB`, one module per theme.

#![allow(dead_code)]

/// The aliasOS (the default) theme's colours.
pub mod aliasos {
    /// The window's background, behind the picture and around it, and behind the grid. The theme's background as it is (src/theme.rs Colors::base).
    pub const BASE: u32 = 0x131A1F;

    /// Panels (Picture info, Keys), toasts, grid tiles before their thumbnail and the grid's caption bar: the background blended 8% toward the theme's text (src/theme.rs derive).
    pub const PANEL: u32 = 0x232A2E;

    /// A panel's and toast's 1 px edge: the background blended 25% toward the theme's text. Decorative: panels aren't controls, so it isn't in the contrast list. Proposed (ALI-2358): also a player button's fill under the pointer, behind its icon in foreground.
    pub const BORDER: u32 = 0x444B4F;

    /// Text: panel titles, values, toasts, the grid's caption, and the error and empty messages on the background. The theme's text, moved until it has 4.5:1 on panel and on base.
    pub const FOREGROUND: u32 = 0xD8DDE0;

    /// Labels in a panel of rows (Name, Size; a key in the key list): foreground blended 35% toward panel, then held to 4.5:1 on panel. Proposed (ALI-2358): also the unplayed part of the seek and volume bars, the time's total, and the artist and album under a song's title.
    pub const MUTED: u32 = 0x999EA2;

    /// The grid's focus ring. The theme's accent (or color4, or blue), moved until it has 3:1 against base and panel, the two things it sits beside. Proposed (ALI-2358): also the played part of the player's seek and volume bars, and the focus ring around its buttons.
    pub const ACCENT: u32 = 0x7F96A1;

    /// Errors. The theme's color1 (or red), held to 4.5:1 on panel. Derived but not drawn yet: error messages use foreground.
    pub const DANGER: u32 = 0xB9827B;
}

/// The aliasOS Amber theme's colours.
pub mod aliasos_amber {
    /// The window's background, behind the picture and around it, and behind the grid. The theme's background as it is (src/theme.rs Colors::base).
    pub const BASE: u32 = 0x14100C;

    /// Panels (Picture info, Keys), toasts, grid tiles before their thumbnail and the grid's caption bar: the background blended 8% toward the theme's text (src/theme.rs derive).
    pub const PANEL: u32 = 0x25211C;

    /// A panel's and toast's 1 px edge: the background blended 25% toward the theme's text. Decorative: panels aren't controls, so it isn't in the contrast list. Proposed (ALI-2358): also a player button's fill under the pointer, behind its icon in foreground.
    pub const BORDER: u32 = 0x49443E;

    /// Text: panel titles, values, toasts, the grid's caption, and the error and empty messages on the background. The theme's text, moved until it has 4.5:1 on panel and on base.
    pub const FOREGROUND: u32 = 0xE6DFD3;

    /// Labels in a panel of rows (Name, Size; a key in the key list): foreground blended 35% toward panel, then held to 4.5:1 on panel. Proposed (ALI-2358): also the unplayed part of the seek and volume bars, the time's total, and the artist and album under a song's title.
    pub const MUTED: u32 = 0xA29D93;

    /// The grid's focus ring. The theme's accent (or color4, or blue), moved until it has 3:1 against base and panel, the two things it sits beside. Proposed (ALI-2358): also the played part of the player's seek and volume bars, and the focus ring around its buttons.
    pub const ACCENT: u32 = 0xE0B36A;

    /// Errors. The theme's color1 (or red), held to 4.5:1 on panel. Derived but not drawn yet: error messages use foreground.
    pub const DANGER: u32 = 0xC97B72;
}

/// The aliasOS Azure theme's colours.
pub mod aliasos_azure {
    /// The window's background, behind the picture and around it, and behind the grid. The theme's background as it is (src/theme.rs Colors::base).
    pub const BASE: u32 = 0x06121A;

    /// Panels (Picture info, Keys), toasts, grid tiles before their thumbnail and the grid's caption bar: the background blended 8% toward the theme's text (src/theme.rs derive).
    pub const PANEL: u32 = 0x17232A;

    /// A panel's and toast's 1 px edge: the background blended 25% toward the theme's text. Decorative: panels aren't controls, so it isn't in the contrast list. Proposed (ALI-2358): also a player button's fill under the pointer, behind its icon in foreground.
    pub const BORDER: u32 = 0x3C464D;

    /// Text: panel titles, values, toasts, the grid's caption, and the error and empty messages on the background. The theme's text, moved until it has 4.5:1 on panel and on base.
    pub const FOREGROUND: u32 = 0xDCE2E6;

    /// Labels in a panel of rows (Name, Size; a key in the key list): foreground blended 35% toward panel, then held to 4.5:1 on panel. Proposed (ALI-2358): also the unplayed part of the seek and volume bars, the time's total, and the artist and album under a song's title.
    pub const MUTED: u32 = 0x979FA4;

    /// The grid's focus ring. The theme's accent (or color4, or blue), moved until it has 3:1 against base and panel, the two things it sits beside. Proposed (ALI-2358): also the played part of the player's seek and volume bars, and the focus ring around its buttons.
    pub const ACCENT: u32 = 0x5E9AC4;

    /// Errors. The theme's color1 (or red), held to 4.5:1 on panel. Derived but not drawn yet: error messages use foreground.
    pub const DANGER: u32 = 0xC97B72;
}

/// The aliasOS Teal theme's colours.
pub mod aliasos_teal {
    /// The window's background, behind the picture and around it, and behind the grid. The theme's background as it is (src/theme.rs Colors::base).
    pub const BASE: u32 = 0x06161A;

    /// Panels (Picture info, Keys), toasts, grid tiles before their thumbnail and the grid's caption bar: the background blended 8% toward the theme's text (src/theme.rs derive).
    pub const PANEL: u32 = 0x17262A;

    /// A panel's and toast's 1 px edge: the background blended 25% toward the theme's text. Decorative: panels aren't controls, so it isn't in the contrast list. Proposed (ALI-2358): also a player button's fill under the pointer, behind its icon in foreground.
    pub const BORDER: u32 = 0x3C494D;

    /// Text: panel titles, values, toasts, the grid's caption, and the error and empty messages on the background. The theme's text, moved until it has 4.5:1 on panel and on base.
    pub const FOREGROUND: u32 = 0xDCE2E6;

    /// Labels in a panel of rows (Name, Size; a key in the key list): foreground blended 35% toward panel, then held to 4.5:1 on panel. Proposed (ALI-2358): also the unplayed part of the seek and volume bars, the time's total, and the artist and album under a song's title.
    pub const MUTED: u32 = 0x97A0A4;

    /// The grid's focus ring. The theme's accent (or color4, or blue), moved until it has 3:1 against base and panel, the two things it sits beside. Proposed (ALI-2358): also the played part of the player's seek and volume bars, and the focus ring around its buttons.
    pub const ACCENT: u32 = 0x5EC4B6;

    /// Errors. The theme's color1 (or red), held to 4.5:1 on panel. Derived but not drawn yet: error messages use foreground.
    pub const DANGER: u32 = 0xC97B72;
}

/// The Ayu Dark theme's colours.
pub mod ayu_dark {
    /// The window's background, behind the picture and around it, and behind the grid. The theme's background as it is (src/theme.rs Colors::base).
    pub const BASE: u32 = 0x0B0E14;

    /// Panels (Picture info, Keys), toasts, grid tiles before their thumbnail and the grid's caption bar: the background blended 8% toward the theme's text (src/theme.rs derive).
    pub const PANEL: u32 = 0x191C21;

    /// A panel's and toast's 1 px edge: the background blended 25% toward the theme's text. Decorative: panels aren't controls, so it isn't in the contrast list. Proposed (ALI-2358): also a player button's fill under the pointer, behind its icon in foreground.
    pub const BORDER: u32 = 0x383A3D;

    /// Text: panel titles, values, toasts, the grid's caption, and the error and empty messages on the background. The theme's text, moved until it has 4.5:1 on panel and on base.
    pub const FOREGROUND: u32 = 0xBFBDB6;

    /// Labels in a panel of rows (Name, Size; a key in the key list): foreground blended 35% toward panel, then held to 4.5:1 on panel. Proposed (ALI-2358): also the unplayed part of the seek and volume bars, the time's total, and the artist and album under a song's title.
    pub const MUTED: u32 = 0x858582;

    /// The grid's focus ring. The theme's accent (or color4, or blue), moved until it has 3:1 against base and panel, the two things it sits beside. Proposed (ALI-2358): also the played part of the player's seek and volume bars, and the focus ring around its buttons.
    pub const ACCENT: u32 = 0x53BDFA;

    /// Errors. The theme's color1 (or red), held to 4.5:1 on panel. Derived but not drawn yet: error messages use foreground.
    pub const DANGER: u32 = 0xEA6C73;
}

/// The Last Horizon theme's colours.
pub mod last_horizon {
    /// The window's background, behind the picture and around it, and behind the grid. The theme's background as it is (src/theme.rs Colors::base).
    pub const BASE: u32 = 0x0C0B0C;

    /// Panels (Picture info, Keys), toasts, grid tiles before their thumbnail and the grid's caption bar: the background blended 8% toward the theme's text (src/theme.rs derive).
    pub const PANEL: u32 = 0x1F1E1F;

    /// A panel's and toast's 1 px edge: the background blended 25% toward the theme's text. Decorative: panels aren't controls, so it isn't in the contrast list. Proposed (ALI-2358): also a player button's fill under the pointer, behind its icon in foreground.
    pub const BORDER: u32 = 0x484748;

    /// Text: panel titles, values, toasts, the grid's caption, and the error and empty messages on the background. The theme's text, moved until it has 4.5:1 on panel and on base.
    pub const FOREGROUND: u32 = 0xFAFCFB;

    /// Labels in a panel of rows (Name, Size; a key in the key list): foreground blended 35% toward panel, then held to 4.5:1 on panel. Proposed (ALI-2358): also the unplayed part of the seek and volume bars, the time's total, and the artist and album under a song's title.
    pub const MUTED: u32 = 0xADAEAE;

    /// The grid's focus ring. The theme's accent (or color4, or blue), moved until it has 3:1 against base and panel, the two things it sits beside. Proposed (ALI-2358): also the played part of the player's seek and volume bars, and the focus ring around its buttons.
    pub const ACCENT: u32 = 0xB59790;

    /// Errors. The theme's color1 (or red), held to 4.5:1 on panel. Derived but not drawn yet: error messages use foreground.
    pub const DANGER: u32 = 0xC38B7B;
}

/// The Matte Black theme's colours.
pub mod matte_black {
    /// The window's background, behind the picture and around it, and behind the grid. The theme's background as it is (src/theme.rs Colors::base).
    pub const BASE: u32 = 0x121212;

    /// Panels (Picture info, Keys), toasts, grid tiles before their thumbnail and the grid's caption bar: the background blended 8% toward the theme's text (src/theme.rs derive).
    pub const PANEL: u32 = 0x202020;

    /// A panel's and toast's 1 px edge: the background blended 25% toward the theme's text. Decorative: panels aren't controls, so it isn't in the contrast list. Proposed (ALI-2358): also a player button's fill under the pointer, behind its icon in foreground.
    pub const BORDER: u32 = 0x3D3D3D;

    /// Text: panel titles, values, toasts, the grid's caption, and the error and empty messages on the background. The theme's text, moved until it has 4.5:1 on panel and on base.
    pub const FOREGROUND: u32 = 0xBEBEBE;

    /// Labels in a panel of rows (Name, Size; a key in the key list): foreground blended 35% toward panel, then held to 4.5:1 on panel. Proposed (ALI-2358): also the unplayed part of the seek and volume bars, the time's total, and the artist and album under a song's title.
    pub const MUTED: u32 = 0x878787;

    /// The grid's focus ring. The theme's accent (or color4, or blue), moved until it has 3:1 against base and panel, the two things it sits beside. Proposed (ALI-2358): also the played part of the player's seek and volume bars, and the focus ring around its buttons.
    pub const ACCENT: u32 = 0xE68E0D;

    /// Errors. The theme's color1 (or red), held to 4.5:1 on panel. Derived but not drawn yet: error messages use foreground.
    pub const DANGER: u32 = 0xD56767;
}

/// The Osaka Jade theme's colours.
pub mod osaka_jade {
    /// The window's background, behind the picture and around it, and behind the grid. The theme's background as it is (src/theme.rs Colors::base).
    pub const BASE: u32 = 0x111C18;

    /// Panels (Picture info, Keys), toasts, grid tiles before their thumbnail and the grid's caption bar: the background blended 8% toward the theme's text (src/theme.rs derive).
    pub const PANEL: u32 = 0x1F2922;

    /// A panel's and toast's 1 px edge: the background blended 25% toward the theme's text. Decorative: panels aren't controls, so it isn't in the contrast list. Proposed (ALI-2358): also a player button's fill under the pointer, behind its icon in foreground.
    pub const BORDER: u32 = 0x3D4638;

    /// Text: panel titles, values, toasts, the grid's caption, and the error and empty messages on the background. The theme's text, moved until it has 4.5:1 on panel and on base.
    pub const FOREGROUND: u32 = 0xC1C497;

    /// Labels in a panel of rows (Name, Size; a key in the key list): foreground blended 35% toward panel, then held to 4.5:1 on panel. Proposed (ALI-2358): also the unplayed part of the seek and volume bars, the time's total, and the artist and album under a song's title.
    pub const MUTED: u32 = 0x8E9475;

    /// The grid's focus ring. The theme's accent (or color4, or blue), moved until it has 3:1 against base and panel, the two things it sits beside. Proposed (ALI-2358): also the played part of the player's seek and volume bars, and the focus ring around its buttons.
    pub const ACCENT: u32 = 0x509475;

    /// Errors. The theme's color1 (or red), held to 4.5:1 on panel. Derived but not drawn yet: error messages use foreground.
    pub const DANGER: u32 = 0xFF5345;
}

/// The Retro 82 theme's colours.
pub mod retro_82 {
    /// The window's background, behind the picture and around it, and behind the grid. The theme's background as it is (src/theme.rs Colors::base).
    pub const BASE: u32 = 0x05182E;

    /// Panels (Picture info, Keys), toasts, grid tiles before their thumbnail and the grid's caption bar: the background blended 8% toward the theme's text (src/theme.rs derive).
    pub const PANEL: u32 = 0x182838;

    /// A panel's and toast's 1 px edge: the background blended 25% toward the theme's text. Decorative: panels aren't controls, so it isn't in the contrast list. Proposed (ALI-2358): also a player button's fill under the pointer, behind its icon in foreground.
    pub const BORDER: u32 = 0x41494E;

    /// Text: panel titles, values, toasts, the grid's caption, and the error and empty messages on the background. The theme's text, moved until it has 4.5:1 on panel and on base.
    pub const FOREGROUND: u32 = 0xF6DCAC;

    /// Labels in a panel of rows (Name, Size; a key in the key list): foreground blended 35% toward panel, then held to 4.5:1 on panel. Proposed (ALI-2358): also the unplayed part of the seek and volume bars, the time's total, and the artist and album under a song's title.
    pub const MUTED: u32 = 0xA89D83;

    /// The grid's focus ring. The theme's accent (or color4, or blue), moved until it has 3:1 against base and panel, the two things it sits beside. Proposed (ALI-2358): also the played part of the player's seek and volume bars, and the focus ring around its buttons.
    pub const ACCENT: u32 = 0xFAA968;

    /// Errors. The theme's color1 (or red), held to 4.5:1 on panel. Derived but not drawn yet: error messages use foreground.
    pub const DANGER: u32 = 0xF85525;
}

/// The Built-in light (no aliasOS theme) theme's colours.
pub mod light {
    /// The window's background, behind the picture and around it, and behind the grid. The theme's background as it is (src/theme.rs Colors::base).
    pub const BASE: u32 = 0xFAFAFA;

    /// Panels (Picture info, Keys), toasts, grid tiles before their thumbnail and the grid's caption bar: the background blended 8% toward the theme's text (src/theme.rs derive).
    pub const PANEL: u32 = 0xE8E9E9;

    /// A panel's and toast's 1 px edge: the background blended 25% toward the theme's text. Decorative: panels aren't controls, so it isn't in the contrast list. Proposed (ALI-2358): also a player button's fill under the pointer, behind its icon in foreground.
    pub const BORDER: u32 = 0xC3C4C6;

    /// Text: panel titles, values, toasts, the grid's caption, and the error and empty messages on the background. The theme's text, moved until it has 4.5:1 on panel and on base.
    pub const FOREGROUND: u32 = 0x1F2328;

    /// Labels in a panel of rows (Name, Size; a key in the key list): foreground blended 35% toward panel, then held to 4.5:1 on panel. Proposed (ALI-2358): also the unplayed part of the seek and volume bars, the time's total, and the artist and album under a song's title.
    pub const MUTED: u32 = 0x65686C;

    /// The grid's focus ring. The theme's accent (or color4, or blue), moved until it has 3:1 against base and panel, the two things it sits beside. Proposed (ALI-2358): also the played part of the player's seek and volume bars, and the focus ring around its buttons.
    pub const ACCENT: u32 = 0x2F6FEB;

    /// Errors. The theme's color1 (or red), held to 4.5:1 on panel. Derived but not drawn yet: error messages use foreground.
    pub const DANGER: u32 = 0xB63629;
}

/// The Built-in dark (no aliasOS theme) theme's colours.
pub mod dark {
    /// The window's background, behind the picture and around it, and behind the grid. The theme's background as it is (src/theme.rs Colors::base).
    pub const BASE: u32 = 0x1B1D21;

    /// Panels (Picture info, Keys), toasts, grid tiles before their thumbnail and the grid's caption bar: the background blended 8% toward the theme's text (src/theme.rs derive).
    pub const PANEL: u32 = 0x2A2C30;

    /// A panel's and toast's 1 px edge: the background blended 25% toward the theme's text. Decorative: panels aren't controls, so it isn't in the contrast list. Proposed (ALI-2358): also a player button's fill under the pointer, behind its icon in foreground.
    pub const BORDER: u32 = 0x4A4D51;

    /// Text: panel titles, values, toasts, the grid's caption, and the error and empty messages on the background. The theme's text, moved until it has 4.5:1 on panel and on base.
    pub const FOREGROUND: u32 = 0xD8DBE0;

    /// Labels in a panel of rows (Name, Size; a key in the key list): foreground blended 35% toward panel, then held to 4.5:1 on panel. Proposed (ALI-2358): also the unplayed part of the seek and volume bars, the time's total, and the artist and album under a song's title.
    pub const MUTED: u32 = 0x9B9EA2;

    /// The grid's focus ring. The theme's accent (or color4, or blue), moved until it has 3:1 against base and panel, the two things it sits beside. Proposed (ALI-2358): also the played part of the player's seek and volume bars, and the focus ring around its buttons.
    pub const ACCENT: u32 = 0x5B9BF5;

    /// Errors. The theme's color1 (or red), held to 4.5:1 on panel. Derived but not drawn yet: error messages use foreground.
    pub const DANGER: u32 = 0xE2737C;
}

/// Every word the viewer draws. Not a font name: fontconfig's monospace alias, the desktop's monospace font, which aliasOS's font menu (aliasos-font-set) sets, the same one Gannet, the terminal and the bar use (src/text.rs). Drawn unhinted, so letters keep their true shapes.
pub const FONT_UI: &str = "monospace";

/// Font sizes in px, by group; `<NAME>_WEIGHT` is the weight (400 regular, 700 bold).
pub mod type_scale {
    /// The viewer's one text size (src/text.rs). The weight is the font's regular; the code sets none.
    pub mod ui {
        /// Everything: panel titles (Picture info, Keys), their labels and values, toasts, the grid's caption, and the error and empty messages. In pixels at scale 1, times the window's scale.
        pub const BODY: f32 = 14.0;
    }
}

/// Spacing, in px.
pub mod spacing {
    /// From the window's edge to a panel or toast, to the grid's first row and outer tiles, and to the grid caption's and the error message's text (src/ui.rs MARGIN).
    pub const MARGIN: f32 = 16.0;

    /// Inside a panel or toast, from its edge to its text; a stacked row's value is indented by it too. A toast is one line plus this much high (src/ui.rs PAD).
    pub const PAD: f32 = 14.0;

    /// Between the grid's tiles, across and down (src/ui.rs GAP).
    pub const GRID_GAP: f32 = 12.0;

    /// In a panel of rows, between a label and its value; twice it between two columns of rows (src/ui.rs draw_rows).
    pub const ROW_GAP: f32 = 20.0;

    /// Between the grid's focus ring and the tile it marks, so the ring never touches the thumbnail; at least 1 device pixel (src/app.rs paint_grid).
    pub const RING_GAP: f32 = 2.0;

    /// Inside a grid tile, around its thumbnail on each side (src/app.rs grid_follow).
    pub const THUMB_INSET: f32 = 8.0;

    /// Proposed (ALI-2358): between the buttons in the player's control bar, so each keeps its 44 px target.
    pub const CONTROLS_GAP: f32 = 4.0;

    /// Proposed (ALI-2358): in the music view, between the cover art and the title under it.
    pub const COVER_GAP: f32 = 24.0;

    /// Proposed (ALI-2358): either side of the time (1:23 / 4:56) in the player's control bar (src/player/bar.rs).
    pub const TIME_PAD: f32 = 12.0;

    /// Proposed (ALI-2358): in the player's control bar, the extra space before the Mute and Full screen buttons, which sets the sound and window controls apart from the position (src/player/bar.rs).
    pub const CONTROLS_GROUP_GAP: f32 = 8.0;
}

/// Corner radii, in px.
pub mod radius {
    /// Panels, toasts and grid tiles. A panel's fill inside its 1 px border takes this less the border (src/ui.rs RADIUS).
    pub const CORNER: f32 = 8.0;
}

/// Fixed sizes, in px.
pub mod size {
    /// A grid tile, square. Seven across in a 1296 px window (src/ui.rs TILE).
    pub const TILE: f32 = 168.0;

    /// The bar along the grid's foot that names the focused picture, as "photo.jpg (3 of 40)" (src/ui.rs CAPTION).
    pub const CAPTION_BAR: f32 = 44.0;

    /// The smallest thing to click: WCAG 2.2's target size and our 44 px rule. A grid tile has to be at least this big (src/ui.rs tests).
    pub const TOUCH_TARGET: f32 = 44.0;

    /// A panel's and toast's edge, drawn in border; at least 1 device pixel (src/ui.rs panel).
    pub const BORDER_WIDTH: f32 = 1.0;

    /// The grid's focus ring, in accent: a little more than WCAG's 2 px minimum, and at least 2 device pixels (src/ui.rs RING).
    pub const FOCUS_RING: f32 = 3.0;

    /// The smallest a thumbnail is asked for, in device pixels, however small the tile (src/app.rs grid_follow).
    pub const THUMB_MIN: f32 = 16.0;

    /// The smallest window's width: room for the key list (src/main.rs MIN_SIZE).
    pub const MIN_WINDOW_WIDTH: f32 = 560.0;

    /// The smallest window's height: room for the key list (src/main.rs MIN_SIZE).
    pub const MIN_WINDOW_HEIGHT: f32 = 420.0;

    /// Proposed (ALI-2358): the player's control bar along the window's foot: a 44 px button with 10 px above and below. Opaque panel, so its text and icons keep their contrast over any video.
    pub const CONTROLS_HEIGHT: f32 = 64.0;

    /// Proposed (ALI-2358): an icon inside a 44 px control button, drawn in foreground (border behind it under the pointer).
    pub const CONTROL_ICON: f32 = 20.0;

    /// Proposed (ALI-2358): the part of the seek and volume bars still to come, in muted. Thinner than the played part, so the two differ in shape, not colour alone.
    pub const SEEK_TRACK: f32 = 2.0;

    /// Proposed (ALI-2358): the part of the seek and volume bars already played or set, in accent.
    pub const SEEK_PLAYED: f32 = 4.0;

    /// Proposed (ALI-2358): the round handle on the seek and volume bars, in foreground; its 44 px target is the bar's whole height.
    pub const SEEK_THUMB: f32 = 14.0;

    /// Proposed (ALI-2358): the volume bar's length in the control bar.
    pub const VOLUME_WIDTH: f32 = 96.0;

    /// Proposed (ALI-2358): the music view's cover art, square, at most; smaller in a smaller window. No cover art: a panel square with a note icon in muted.
    pub const COVER_ART: f32 = 320.0;

    /// Proposed (ALI-2358): the note icon in the panel square a song with no cover art shows, in muted (src/player/bar.rs).
    pub const COVER_ICON: f32 = 96.0;
}

/// Durations, and easings as cubic Béziers `[x1, y1, x2, y2]`.
pub mod motion {
    use std::time::Duration;

    /// How long a toast stays: "Moved photo.jpg to the Trash. Ctrl+Z puts it back.", "Paused", "Back to the first picture" (src/app.rs TOAST_FOR).
    pub const TOAST: Duration = Duration::from_millis(4000);

    /// How long the first frame waits for the picture before showing just the background (src/main.rs FIRST_FRAME_WAIT).
    pub const FIRST_FRAME_WAIT: Duration = Duration::from_millis(60);

    /// After the theme folder changes, how long the viewer waits before reading it, so a theme swap is read once it's whole (src/main.rs).
    pub const THEME_SETTLE: Duration = Duration::from_millis(15);

    /// Proposed (ALI-2358): while a video plays, how long the control bar stays after the pointer last moved or a key was pressed. Paused, ended, loading, failed, music, or a keyboard focus inside the bar: it stays.
    pub const CONTROLS_HIDE: Duration = Duration::from_millis(2000);

    /// Proposed (ALI-2358): how far Left and Right (or a click on the seek bar's keyboard focus) move in a video.
    pub const SEEK_STEP: Duration = Duration::from_millis(5000);

    /// Proposed (ALI-2358): after the last seek by key, how long the player waits before telling the screen reader the new position, so a held key is announced once, where it stops (src/app.rs).
    pub const SEEK_ANNOUNCE: Duration = Duration::from_millis(500);

    /// Proposed (ALI-2358): two clicks on a video this close together are a double-click, which toggles full screen (src/app.rs).
    pub const DOUBLE_CLICK: Duration = Duration::from_millis(400);
}

/// Unitless multiples.
pub mod scale {
    /// The share of the screen a window may take at most: it opens sized to the picture within 80% of the screen (src/main.rs SCREEN_SHARE).
    pub const SCREEN_SHARE: f32 = 0.8;

    /// A line of text's height, as a multiple of the font's own line height, rounded up to a whole pixel (src/ui.rs line_height).
    pub const LINE_HEIGHT: f32 = 1.3;

    /// Proposed (ALI-2358): how many points of 100 Up and Down (and the volume bar's arrow keys) move the volume.
    pub const VOLUME_STEP: f32 = 5.0;
}

/// The colours of every theme aliasOS ships, as its colors.toml gives them (aliasproject/aliasos, themes/*/colors.toml, at c3e9f60). The viewer derives its colour roles from these at run time; a test checks that what it derives matches each theme's tokens above, so the contrast list checks what's really drawn. A new aliasOS theme needs a row here and a theme above.
pub mod shipped_themes {
    /// One row of the table.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Row {
        /// The row's name in tokens.json.
        pub name: &'static str,
        /// background.
        pub background: &'static str,
        /// foreground.
        pub foreground: &'static str,
        /// accent.
        pub accent: &'static str,
        /// color1, or red where the theme names its colours.
        pub danger: &'static str,
    }

    /// themes/aliasos/colors.toml.
    pub const ALIASOS: Row = Row {
        name: "aliasos",
        background: "#131A1F",
        foreground: "#D8DDE0",
        accent: "#7F96A1",
        danger: "#B9827B",
    };

    /// themes/aliasos-amber/colors.toml.
    pub const ALIASOS_AMBER: Row = Row {
        name: "aliasos-amber",
        background: "#14100C",
        foreground: "#E6DFD3",
        accent: "#E0B36A",
        danger: "#C97B72",
    };

    /// themes/aliasos-azure/colors.toml.
    pub const ALIASOS_AZURE: Row = Row {
        name: "aliasos-azure",
        background: "#06121A",
        foreground: "#DCE2E6",
        accent: "#5E9AC4",
        danger: "#C97B72",
    };

    /// themes/aliasos-teal/colors.toml.
    pub const ALIASOS_TEAL: Row = Row {
        name: "aliasos-teal",
        background: "#06161A",
        foreground: "#DCE2E6",
        accent: "#5EC4B6",
        danger: "#C97B72",
    };

    /// themes/ayu-dark/colors.toml.
    pub const AYU_DARK: Row = Row {
        name: "ayu-dark",
        background: "#0b0e14",
        foreground: "#bfbdb6",
        accent: "#53bdfa",
        danger: "#ea6c73",
    };

    /// themes/last-horizon/colors.toml (mode = "dark"; red and blue name its colours).
    pub const LAST_HORIZON: Row = Row {
        name: "last-horizon",
        background: "#0c0b0c",
        foreground: "#FAFCFB",
        accent: "#b59790",
        danger: "#c38b7b",
    };

    /// themes/matte-black/colors.toml.
    pub const MATTE_BLACK: Row = Row {
        name: "matte-black",
        background: "#121212",
        foreground: "#bebebe",
        accent: "#e68e0d",
        danger: "#D35F5F",
    };

    /// themes/osaka-jade/colors.toml.
    pub const OSAKA_JADE: Row = Row {
        name: "osaka-jade",
        background: "#111c18",
        foreground: "#C1C497",
        accent: "#509475",
        danger: "#FF5345",
    };

    /// themes/retro-82/colors.toml (mode = "dark"; red and blue name its colours).
    pub const RETRO_82: Row = Row {
        name: "retro-82",
        background: "#05182e",
        foreground: "#f6dcac",
        accent: "#faa968",
        danger: "#f85525",
    };

    /// Every row, in tokens.json's order.
    pub const ALL: [Row; 9] = [
        ALIASOS,
        ALIASOS_AMBER,
        ALIASOS_AZURE,
        ALIASOS_TEAL,
        AYU_DARK,
        LAST_HORIZON,
        MATTE_BLACK,
        OSAKA_JADE,
        RETRO_82,
    ];
}
