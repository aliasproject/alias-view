//! Screen readers, through AccessKit's AT-SPI adapter. The window holds one image node
//! named for the picture and its place in the list; the info panel, the key list and
//! the grid appear as nodes while they're open, and the grid's focused tile carries
//! the focus so it's announced as it moves. The "Viewer actions" group has a button for
//! every key with no control of its own ([`Do`]). They aren't drawn and never take the
//! focus. They're nodes, not AccessKit custom actions on the picture, because its AT-SPI
//! adapter offers one action a node, the click, and leaves custom actions out.
//!
//! The adapter starts after the first frame, so it never delays the picture, and does
//! nothing until a screen reader asks.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use accesskit::{Action, ActionHandler, ActionRequest, ActivationHandler, DeactivationHandler, Live, Node, NodeId, Rect, Role, TreeId, TreeInfo, TreeUpdate};

pub const ROOT: NodeId = NodeId(1);
pub const PICTURE: NodeId = NodeId(2);
pub const INFO: NodeId = NodeId(3);
pub const HELP: NodeId = NodeId(4);
pub const GRID: NodeId = NodeId(5);
pub const STATUS: NodeId = NodeId(6);
pub const CONTROLS: NodeId = NodeId(7);
const SONG: NodeId = NodeId(8);
const ANNOUNCE: [NodeId; 2] = [NodeId(10), NodeId(11)];
const BYLINE: NodeId = NodeId(9);
/// A test session's clock (src/clock.rs). Not there in an ordinary run.
pub const CLOCK: NodeId = NodeId(12);
const CONTROL: u64 = 300;
const ACTIONS: NodeId = NodeId(13);
const ACTION: u64 = 400;
const INFO_LINE: u64 = 100;
const HELP_LINE: u64 = 200;
const TILE: u64 = 10_000;

pub fn tile_id(i: usize) -> NodeId {
    NodeId(TILE + i as u64)
}

pub fn tile_index(id: NodeId) -> Option<usize> {
    id.0.checked_sub(TILE).map(|i| i as usize)
}

/// The player's control at `i` in its list.
pub fn control_id(i: usize) -> NodeId {
    NodeId(CONTROL + i as u64)
}

pub fn control_index(id: NodeId) -> Option<usize> {
    id.0.checked_sub(CONTROL).filter(|i| *i < 100).map(|i| i as usize)
}

/// What a key does that no drawn control offers, as a button in "Viewer actions".
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Do {
    Next,
    Previous,
    First,
    Last,
    ZoomIn,
    ZoomOut,
    Fit,
    ActualSize,
    MoveLeft,
    MoveRight,
    MoveUp,
    MoveDown,
    PlayAnimation,
    Grid,
    Info,
    Copy,
    Trash,
    PutBack,
    SayPosition,
    Keys,
    Back,
    Quit,
}

impl Do {
    /// In the order the key lists have them, which is the order in the tree.
    pub const ALL: [Do; 22] = [
        Do::Next,
        Do::Previous,
        Do::First,
        Do::Last,
        Do::ZoomIn,
        Do::ZoomOut,
        Do::Fit,
        Do::ActualSize,
        Do::MoveLeft,
        Do::MoveRight,
        Do::MoveUp,
        Do::MoveDown,
        Do::PlayAnimation,
        Do::Grid,
        Do::Info,
        Do::Copy,
        Do::Trash,
        Do::PutBack,
        Do::SayPosition,
        Do::Keys,
        Do::Back,
        Do::Quit,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Do::Next => "Next picture",
            Do::Previous => "Previous picture",
            Do::First => "First picture",
            Do::Last => "Last picture",
            Do::ZoomIn => "Zoom in",
            Do::ZoomOut => "Zoom out",
            Do::Fit => "Fit to the window",
            Do::ActualSize => "Actual size",
            Do::MoveLeft => "Move left",
            Do::MoveRight => "Move right",
            Do::MoveUp => "Move up",
            Do::MoveDown => "Move down",
            Do::PlayAnimation => "Play animation",
            Do::Grid => "Folder grid",
            Do::Info => "Picture info",
            Do::Copy => "Copy",
            Do::Trash => "Move to the Trash",
            Do::PutBack => "Put back from the Trash",
            Do::SayPosition => "Say the position",
            Do::Keys => "Keys",
            Do::Back => "Back out",
            Do::Quit => "Quit",
        }
    }

    pub fn id(self) -> NodeId {
        NodeId(ACTION + self as u64)
    }

    pub fn from_id(id: NodeId) -> Option<Do> {
        Self::ALL.into_iter().find(|d| d.id() == id)
    }
}

/// One of the "Viewer actions" as it is now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActionSnap {
    pub what: Do,
    /// Whether it would do anything now. If not, it's there but disabled.
    pub enabled: bool,
    /// For what's on or off: a panel, the grid, an animation playing.
    pub on: Option<bool>,
}

/// What a player control is to a screen reader.
#[derive(Clone, Debug, PartialEq)]
pub enum ControlKind {
    Button,
    /// A toggle button, pressed or not.
    Toggle(bool),
    Slider {
        min: f64,
        max: f64,
        value: f64,
        step: f64,
        text: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ControlSnap {
    pub name: String,
    pub kind: ControlKind,
    pub bounds: Rect,
}

/// The player: its controls, which has the keyboard focus, and a song's words.
pub struct PlayerSnap {
    pub controls: Vec<ControlSnap>,
    pub focus: Option<usize>,
    /// A song's title and "artist, album".
    pub song: Option<(String, Option<String>)>,
}

/// What the tree is built from, so it can be built off the main thread's state.
pub struct Snapshot<'a> {
    pub title: &'a str,
    pub picture: String,
    pub bounds: Rect,
    /// How far it's zoomed, and whether that's past fitting.
    pub zoom: Option<String>,
    pub actions: Vec<ActionSnap>,
    pub info: Option<Vec<(String, String)>>,
    pub help: Option<Vec<(&'a str, &'a str)>>,
    /// Tile names and the focused one.
    pub grid: Option<(Vec<String>, usize)>,
    pub status: Option<&'a str>,
    /// Set for a video or song; the picture node is then the video or cover art.
    pub player: Option<PlayerSnap>,
    /// The picture node's role: an image, or a video.
    pub video: bool,
    /// Something to say once, politely, and which of two nodes to say it in: alternating,
    /// the same words twice still change a node, so they're said again.
    pub announce: Option<(String, bool)>,
    /// How far a test session's time has been moved on, in seconds.
    pub clock: Option<f64>,
}

pub fn tree(s: &Snapshot) -> TreeUpdate {
    let mut nodes = Vec::new();
    let mut root = Node::new(Role::Window);
    root.set_label(s.title.to_string());
    let mut children = vec![PICTURE];
    let mut picture = Node::new(if s.video { Role::Video } else { Role::Image });
    picture.set_label(s.picture.clone());
    picture.set_bounds(s.bounds);
    if let Some(zoom) = &s.zoom {
        picture.set_description(zoom.clone());
    }
    nodes.push((PICTURE, picture));
    let mut focus = PICTURE;
    if let Some(lines) = &s.info {
        let mut panel = Node::new(Role::Group);
        panel.set_label("Picture info");
        let ids: Vec<NodeId> = (0..lines.len()).map(|i| NodeId(INFO_LINE + i as u64)).collect();
        for (id, (k, v)) in ids.iter().zip(lines) {
            let mut n = Node::new(Role::Label);
            n.set_value(format!("{k}: {v}"));
            nodes.push((*id, n));
        }
        panel.set_children(ids);
        nodes.push((INFO, panel));
        children.push(INFO);
    }
    if let Some(lines) = &s.help {
        let mut panel = Node::new(Role::Dialog);
        panel.set_label("Keys");
        let ids: Vec<NodeId> = (0..lines.len()).map(|i| NodeId(HELP_LINE + i as u64)).collect();
        for (id, (k, v)) in ids.iter().zip(lines) {
            let mut n = Node::new(Role::Label);
            n.set_value(format!("{k}: {v}"));
            nodes.push((*id, n));
        }
        panel.set_children(ids);
        nodes.push((HELP, panel));
        children.push(HELP);
        focus = HELP;
    }
    if let Some((names, focused)) = &s.grid {
        let mut list = Node::new(Role::ListBox);
        list.set_label("Pictures in this folder");
        let ids: Vec<NodeId> = (0..names.len()).map(tile_id).collect();
        for (i, name) in names.iter().enumerate() {
            let mut n = Node::new(Role::ListBoxOption);
            n.set_label(format!("{name}, {} of {}", i + 1, names.len()));
            n.set_position_in_set(i + 1);
            n.set_size_of_set(names.len());
            n.set_selected(i == *focused);
            n.add_action(Action::Click);
            n.add_action(Action::Focus);
            nodes.push((tile_id(i), n));
        }
        list.set_children(ids);
        nodes.push((GRID, list));
        children.push(GRID);
        if s.help.is_none() {
            focus = tile_id(*focused);
        }
    }
    if let Some(p) = &s.player {
        if let Some((title, byline)) = &p.song {
            let mut n = Node::new(Role::Label);
            n.set_value(title.clone());
            nodes.push((SONG, n));
            children.push(SONG);
            if let Some(b) = byline {
                let mut n = Node::new(Role::Label);
                n.set_value(b.clone());
                nodes.push((BYLINE, n));
                children.push(BYLINE);
            }
        }
        let mut group = Node::new(Role::Group);
        group.set_label("Player controls");
        let ids: Vec<NodeId> = (0..p.controls.len()).map(control_id).collect();
        for (id, c) in ids.iter().zip(&p.controls) {
            let mut n = match &c.kind {
                ControlKind::Button => Node::new(Role::Button),
                ControlKind::Toggle(on) => {
                    let mut n = Node::new(Role::Button);
                    n.set_toggled(accesskit::Toggled::from(*on));
                    n
                }
                ControlKind::Slider { min, max, value, step, text } => {
                    let mut n = Node::new(Role::Slider);
                    n.set_min_numeric_value(*min);
                    n.set_max_numeric_value(*max);
                    n.set_numeric_value(*value);
                    n.set_numeric_value_step(*step);
                    n.set_value(text.clone());
                    n.add_action(Action::Increment);
                    n.add_action(Action::Decrement);
                    n.add_action(Action::SetValue);
                    n
                }
            };
            n.set_label(c.name.clone());
            n.set_bounds(c.bounds);
            if !matches!(c.kind, ControlKind::Slider { .. }) {
                n.add_action(Action::Click);
            }
            n.add_action(Action::Focus);
            nodes.push((*id, n));
        }
        group.set_children(ids);
        nodes.push((CONTROLS, group));
        children.push(CONTROLS);
        if let Some(i) = p.focus
            && s.help.is_none()
        {
            focus = control_id(i);
        }
    }
    let mut group = Node::new(Role::Group);
    group.set_label("Viewer actions");
    group.set_children(s.actions.iter().map(|a| a.what.id()).collect::<Vec<_>>());
    for a in &s.actions {
        let mut n = Node::new(Role::Button);
        n.set_label(a.what.name());
        if let Some(on) = a.on {
            n.set_toggled(accesskit::Toggled::from(on));
        }
        // Always there, even disabled: libatspi reads which interfaces a node has once, so
        // an action that came later would never be seen. `App::a11y_action` checks.
        n.add_action(Action::Click);
        if !a.enabled {
            n.set_disabled();
        }
        nodes.push((a.what.id(), n));
    }
    nodes.push((ACTIONS, group));
    children.push(ACTIONS);
    let mut status = Node::new(Role::Status);
    status.set_live(Live::Polite);
    if let Some(text) = s.status {
        status.set_label(text.to_string());
        status.set_value(text.to_string());
    }
    nodes.push((STATUS, status));
    children.push(STATUS);
    for (i, id) in ANNOUNCE.into_iter().enumerate() {
        let mut n = Node::new(Role::Status);
        n.set_live(Live::Polite);
        if let Some((text, flip)) = &s.announce
            && usize::from(*flip) == i
        {
            n.set_value(text.clone());
        }
        nodes.push((id, n));
        children.push(id);
    }
    if let Some(secs) = s.clock {
        let mut n = Node::new(Role::SpinButton);
        n.set_label("Test clock");
        n.set_numeric_value(secs);
        n.set_min_numeric_value(0.0);
        n.add_action(Action::SetValue);
        nodes.push((CLOCK, n));
        children.push(CLOCK);
    }
    root.set_children(children);
    nodes.push((ROOT, root));
    TreeUpdate { nodes, tree: Some(TreeInfo::new(ROOT)), tree_id: TreeId::ROOT, focus }
}

/// Whether there's a D-Bus session bus to find a screen reader on: an address in the
/// environment, or the usual socket in the runtime folder.
pub fn session_bus_exists() -> bool {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some_and(|a| !a.is_empty()) {
        return true;
    }
    std::env::var_os("XDG_RUNTIME_DIR").is_some_and(|d| std::path::Path::new(&d).join("bus").exists())
}

struct Activation(Arc<Mutex<Option<TreeUpdate>>>);

impl ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.0.lock().ok()?.clone()
    }
}

struct Actions(Sender<ActionRequest>);

impl ActionHandler for Actions {
    fn do_action(&mut self, request: ActionRequest) {
        let _ = self.0.send(request);
        crate::wake::wake();
    }
}

struct Deactivation;

impl DeactivationHandler for Deactivation {
    fn deactivate_accessibility(&mut self) {}
}

pub struct A11y {
    adapter: accesskit_unix::Adapter,
    latest: Arc<Mutex<Option<TreeUpdate>>>,
    pub actions: Receiver<ActionRequest>,
}

impl A11y {
    pub fn start(initial: TreeUpdate, focused: bool) -> Self {
        let latest = Arc::new(Mutex::new(Some(initial)));
        let (tx, actions) = channel();
        let mut adapter = accesskit_unix::Adapter::new(Activation(latest.clone()), Actions(tx), Deactivation);
        adapter.update_window_focus_state(focused);
        A11y { adapter, latest, actions }
    }

    pub fn update(&mut self, t: TreeUpdate) {
        if let Ok(mut l) = self.latest.lock() {
            *l = Some(t.clone());
        }
        self.adapter.update_if_active(|| t);
    }

    pub fn focus(&mut self, focused: bool) {
        self.adapter.update_window_focus_state(focused);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_player_has_named_buttons_toggles_and_sliders() {
        let mut s = snap();
        s.video = true;
        s.player = Some(PlayerSnap {
            controls: vec![
                ControlSnap { name: "Previous: beach.mkv".into(), kind: ControlKind::Button, bounds: Rect::new(16.0, 810.0, 60.0, 854.0) },
                ControlSnap { name: "Play".into(), kind: ControlKind::Toggle(true), bounds: Rect::new(64.0, 810.0, 108.0, 854.0) },
                ControlSnap {
                    name: "Position".into(),
                    kind: ControlKind::Slider { min: 0.0, max: 296.0, value: 83.0, step: 5.0, text: "1:23 of 4:56".into() },
                    bounds: Rect::new(300.0, 810.0, 900.0, 854.0),
                },
            ],
            focus: Some(2),
            song: None,
        });
        let t = tree(&s);
        let node = |id: NodeId| &t.nodes.iter().find(|(i, _)| *i == id).unwrap().1;
        assert_eq!(node(PICTURE).role(), Role::Video);
        assert_eq!(node(control_id(0)).label(), Some("Previous: beach.mkv"));
        assert_eq!(node(control_id(1)).toggled(), Some(accesskit::Toggled::True));
        let slider = node(control_id(2));
        assert_eq!(slider.role(), Role::Slider);
        assert_eq!(slider.value(), Some("1:23 of 4:56"));
        assert_eq!(slider.numeric_value(), Some(83.0));
        assert!(slider.supports_action(Action::Increment) && slider.supports_action(Action::SetValue));
        assert_eq!(t.focus, control_id(2), "the focused control has the focus");
        assert_eq!(control_index(control_id(2)), Some(2));
        assert_eq!(control_index(tile_id(0)), None);
    }

    #[test]
    fn the_same_words_twice_land_in_different_nodes() {
        let mut s = snap();
        let value = |t: &TreeUpdate, id: NodeId| t.nodes.iter().find(|(i, _)| *i == id).and_then(|(_, n)| n.value().map(str::to_string));
        s.announce = Some(("1:23 of 4:56".into(), false));
        let a = tree(&s);
        s.announce = Some(("1:23 of 4:56".into(), true));
        let b = tree(&s);
        assert_eq!((value(&a, ANNOUNCE[0]).as_deref(), value(&a, ANNOUNCE[1])), (Some("1:23 of 4:56"), None));
        assert_eq!((value(&b, ANNOUNCE[0]), value(&b, ANNOUNCE[1]).as_deref()), (None, Some("1:23 of 4:56")));
        s.announce = None;
        let c = tree(&s);
        assert_eq!((value(&c, ANNOUNCE[0]), value(&c, ANNOUNCE[1])), (None, None), "said once, then gone");
    }

    fn snap() -> Snapshot<'static> {
        Snapshot {
            title: "photo.jpg (3 of 12)",
            picture: "photo.jpg, 3 of 12".into(),
            bounds: Rect::new(0.0, 0.0, 10.0, 10.0),
            zoom: None,
            actions: Vec::new(),
            info: None,
            help: None,
            grid: None,
            status: None,
            player: None,
            video: false,
            announce: None,
            clock: None,
        }
    }

    #[test]
    fn the_picture_is_an_image_named_by_file_and_position() {
        let t = tree(&snap());
        let (_, pic) = t.nodes.iter().find(|(id, _)| *id == PICTURE).unwrap();
        assert_eq!(pic.role(), Role::Image);
        assert_eq!(pic.label(), Some("photo.jpg, 3 of 12"));
        assert_eq!(t.focus, PICTURE);
    }

    #[test]
    fn only_a_test_session_has_the_clock() {
        let mut s = snap();
        assert!(!tree(&s).nodes.iter().any(|(id, _)| *id == CLOCK));
        s.clock = Some(4.0);
        let t = tree(&s);
        let (_, clock) = t.nodes.iter().find(|(id, _)| *id == CLOCK).unwrap();
        assert_eq!((clock.label(), clock.numeric_value(), clock.supports_action(Action::SetValue)), (Some("Test clock"), Some(4.0), true));
    }

    #[test]
    fn the_grid_announces_its_focused_tile() {
        let mut s = snap();
        s.grid = Some((vec!["a.jpg".into(), "b.jpg".into(), "c.jpg".into()], 1));
        let t = tree(&s);
        assert_eq!(t.focus, tile_id(1));
        let (_, tile) = t.nodes.iter().find(|(id, _)| *id == tile_id(1)).unwrap();
        assert_eq!(tile.label(), Some("b.jpg, 2 of 3"));
        assert_eq!(tile.is_selected(), Some(true));
        assert_eq!(tile_index(tile_id(2)), Some(2));
    }

    #[test]
    fn the_info_panel_reads_as_lines() {
        let mut s = snap();
        s.info = Some(vec![("Name".into(), "photo.jpg".into()), ("Camera".into(), "X-T5".into())]);
        let t = tree(&s);
        let values: Vec<_> = t.nodes.iter().filter(|(id, _)| id.0 >= INFO_LINE && id.0 < HELP_LINE).filter_map(|(_, n)| n.value().map(str::to_string)).collect();
        assert_eq!(values, ["Name: photo.jpg", "Camera: X-T5"]);
    }
}
