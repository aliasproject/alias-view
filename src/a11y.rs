//! Screen readers, through AccessKit's AT-SPI adapter. The window holds one image node
//! named for the picture and its place in the list; the info panel, the key list and
//! the grid appear as nodes while they're open, and the grid's focused tile carries
//! the focus so it's announced as it moves.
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
const INFO_LINE: u64 = 100;
const HELP_LINE: u64 = 200;
const TILE: u64 = 10_000;

pub fn tile_id(i: usize) -> NodeId {
    NodeId(TILE + i as u64)
}

pub fn tile_index(id: NodeId) -> Option<usize> {
    id.0.checked_sub(TILE).map(|i| i as usize)
}

/// What the tree is built from, so it can be built off the main thread's state.
pub struct Snapshot<'a> {
    pub title: &'a str,
    pub picture: String,
    pub bounds: Rect,
    pub info: Option<Vec<(String, String)>>,
    pub help: Option<Vec<(&'a str, &'a str)>>,
    /// Tile names and the focused one.
    pub grid: Option<(Vec<String>, usize)>,
    pub status: Option<&'a str>,
}

pub fn tree(s: &Snapshot) -> TreeUpdate {
    let mut nodes = Vec::new();
    let mut root = Node::new(Role::Window);
    root.set_label(s.title.to_string());
    let mut children = vec![PICTURE];
    let mut picture = Node::new(Role::Image);
    picture.set_label(s.picture.clone());
    picture.set_bounds(s.bounds);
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
    let mut status = Node::new(Role::Status);
    status.set_live(Live::Polite);
    if let Some(text) = s.status {
        status.set_label(text.to_string());
        status.set_value(text.to_string());
    }
    nodes.push((STATUS, status));
    children.push(STATUS);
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

    fn snap() -> Snapshot<'static> {
        Snapshot { title: "photo.jpg (3 of 12)", picture: "photo.jpg, 3 of 12".into(), bounds: Rect::new(0.0, 0.0, 10.0, 10.0), info: None, help: None, grid: None, status: None }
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
