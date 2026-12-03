//! Terminal placement; ordering is supplied by the workspace projection, and a
//! reordered workspace's tab order is remembered here so it outlives the app.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

pub type PaneId = u64;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Tab {
    pub workspace: String,
    pub id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Center,
    Left,
    Right,
    Top,
    Bottom,
    /// A tab-strip gap: before the tab at this index, or the end at the tab count.
    Gap(usize),
}

impl Zone {
    pub fn at(x: f32, y: f32, width: f32, height: f32, tab_height: f32) -> Self {
        if y < tab_height {
            return Self::Center;
        }
        let distances = [
            x / width,
            (width - x) / width,
            y / height,
            (height - y) / height,
        ];
        let edge = distances
            .iter()
            .enumerate()
            .min_by(|a, b| a.1.total_cmp(b.1))
            .unwrap();
        if *edge.1 >= 0.25 {
            Self::Center
        } else {
            [Self::Left, Self::Right, Self::Top, Self::Bottom][edge.0]
        }
    }
    pub fn split(self) -> Option<(Axis, bool)> {
        match self {
            Self::Center | Self::Gap(_) => None,
            Self::Left => Some((Axis::Horizontal, true)),
            Self::Right => Some((Axis::Horizontal, false)),
            Self::Top => Some((Axis::Vertical, true)),
            Self::Bottom => Some((Axis::Vertical, false)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pane {
    pub id: PaneId,
    pub tabs: Vec<Tab>,
    pub active: Option<Tab>,
    #[serde(default)]
    pub empty_workspace: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Tree {
    Leaf(Pane),
    Split {
        id: u64,
        axis: Axis,
        ratio: f32,
        first: Box<Tree>,
        second: Box<Tree>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    pub tree: Tree,
    pub focused: PaneId,
    next_id: u64,
    /// Workspaces whose tabs were reordered, with that order.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    tab_orders: BTreeMap<String, Vec<String>>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            tree: Tree::Leaf(Pane {
                id: 1,
                tabs: Vec::new(),
                active: None,
                empty_workspace: None,
            }),
            focused: 1,
            next_id: 2,
            tab_orders: BTreeMap::new(),
        }
    }
}

impl Tree {
    pub fn minimum(&self, leaf: (f32, f32)) -> (f32, f32) {
        match self {
            Self::Leaf(_) => leaf,
            Self::Split {
                axis,
                first,
                second,
                ..
            } => {
                let a = first.minimum(leaf);
                let b = second.minimum(leaf);
                match axis {
                    Axis::Horizontal => (a.0 + b.0 + 1., a.1.max(b.1)),
                    Axis::Vertical => (a.0.max(b.0), a.1 + b.1 + 1.),
                }
            }
        }
    }
    pub fn extent(&self, available: f32, minimum: (f32, f32)) -> f32 {
        let Self::Split {
            axis,
            ratio,
            first,
            second,
            ..
        } = self
        else {
            return available;
        };
        let a = first.minimum(minimum);
        let b = second.minimum(minimum);
        let (a, b) = if *axis == Axis::Horizontal {
            (a.0, b.0)
        } else {
            (a.1, b.1)
        };
        let available = (available - 1.).max(0.);
        if available < a + b {
            available * a / (a + b)
        } else {
            (available * ratio).clamp(a, available - b)
        }
    }
    pub fn rectangles(&self, area: Rect, minimum: (f32, f32)) -> Vec<(PaneId, Rect)> {
        match self {
            Self::Leaf(pane) => vec![(pane.id, area)],
            Self::Split {
                axis,
                first,
                second,
                ..
            } => {
                let horizontal = *axis == Axis::Horizontal;
                let extent =
                    self.extent(if horizontal { area.width } else { area.height }, minimum);
                let a = if horizontal {
                    Rect {
                        width: extent,
                        ..area
                    }
                } else {
                    Rect {
                        height: extent,
                        ..area
                    }
                };
                let b = if horizontal {
                    Rect {
                        x: area.x + extent + 1.,
                        width: (area.width - extent - 1.).max(0.),
                        ..area
                    }
                } else {
                    Rect {
                        y: area.y + extent + 1.,
                        height: (area.height - extent - 1.).max(0.),
                        ..area
                    }
                };
                [first.rectangles(a, minimum), second.rectangles(b, minimum)].concat()
            }
        }
    }
    pub fn set_ratio(&mut self, target: u64, value: f32) {
        match self {
            Self::Split {
                id,
                ratio,
                first,
                second,
                ..
            } => {
                if *id == target {
                    *ratio = value.clamp(0., 1.);
                } else {
                    first.set_ratio(target, value);
                    second.set_ratio(target, value);
                }
            }
            Self::Leaf(_) => {}
        }
    }
    pub fn panes(&self) -> Vec<&Pane> {
        match self {
            Self::Leaf(pane) => vec![pane],
            Self::Split { first, second, .. } => [first.panes(), second.panes()].concat(),
        }
    }
    fn pane_mut(&mut self, id: PaneId) -> Option<&mut Pane> {
        match self {
            Self::Leaf(pane) => (pane.id == id).then_some(pane),
            Self::Split { first, second, .. } => first.pane_mut(id).or_else(|| second.pane_mut(id)),
        }
    }
    fn split(
        &mut self,
        target: PaneId,
        pane: Pane,
        split_id: u64,
        axis: Axis,
        before: bool,
    ) -> bool {
        match self {
            Self::Leaf(old) if old.id == target => {
                let old = Box::new(Self::Leaf(old.clone()));
                let new = Box::new(Self::Leaf(pane));
                let (first, second) = if before { (new, old) } else { (old, new) };
                *self = Self::Split {
                    id: split_id,
                    axis,
                    ratio: 0.5,
                    first,
                    second,
                };
                true
            }
            Self::Split { first, second, .. } => {
                first.split(target, pane.clone(), split_id, axis, before)
                    || second.split(target, pane, split_id, axis, before)
            }
            _ => false,
        }
    }
    fn prune(&mut self) -> bool {
        match self {
            Self::Leaf(pane) => pane.tabs.is_empty() && pane.empty_workspace.is_none(),
            Self::Split { first, second, .. } => {
                let a = first.prune();
                let b = second.prune();
                if a {
                    *self = *second.clone();
                } else if b {
                    *self = *first.clone();
                }
                a && b
            }
        }
    }
}

impl Layout {
    pub fn focus_direction(&mut self, direction: Zone, area: Rect, minimum: (f32, f32)) {
        let rectangles = self.tree.rectangles(area, minimum);
        let Some((_, current)) = rectangles.iter().find(|(id, _)| *id == self.focused) else {
            return;
        };
        let cx = current.x + current.width / 2.;
        let cy = current.y + current.height / 2.;
        let target = rectangles
            .iter()
            .filter(|(id, _)| *id != self.focused)
            .filter_map(|(id, rect)| {
                let dx = rect.x + rect.width / 2. - cx;
                let dy = rect.y + rect.height / 2. - cy;
                let (forward, sideways) = match direction {
                    Zone::Left => (-dx, dy.abs()),
                    Zone::Right => (dx, dy.abs()),
                    Zone::Top => (-dy, dx.abs()),
                    Zone::Bottom => (dy, dx.abs()),
                    Zone::Center | Zone::Gap(_) => return None,
                };
                (forward > 0.).then_some((*id, forward + sideways * 2.))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((id, _)) = target {
            self.focused = id;
        }
    }
    pub fn next_tab(&self, ordered: &[Tab]) -> Option<Tab> {
        let active = self.active()?;
        let index = ordered.iter().position(|tab| tab == active)?;
        ordered
            .iter()
            .cycle()
            .skip(index + 1)
            .take(ordered.len().saturating_sub(1))
            .find(|tab| {
                tab.workspace == active.workspace
                    && self.containing(tab).is_none_or(|pane| pane == self.focused)
            })
            .cloned()
    }
    pub fn panes(&self) -> Vec<&Pane> {
        self.tree.panes()
    }
    pub fn pane(&self, id: PaneId) -> Option<&Pane> {
        self.panes().into_iter().find(|pane| pane.id == id)
    }
    pub fn active(&self) -> Option<&Tab> {
        self.pane(self.focused)?.active.as_ref()
    }
    pub fn context(&self) -> Option<&str> {
        let pane = self.pane(self.focused)?;
        pane.active
            .as_ref()
            .map(|tab| tab.workspace.as_str())
            .or(pane.empty_workspace.as_deref())
    }
    pub fn show_empty(&mut self, workspace: String) {
        if let Some(pane) = self.tree.pane_mut(self.focused) {
            pane.active = None;
            pane.empty_workspace = Some(workspace);
        }
    }
    pub fn keep_workspace(&mut self, workspace: &str) {
        if let Some(pane) = self.tree.pane_mut(self.focused) {
            pane.tabs.retain(|tab| tab.workspace == workspace);
            if pane
                .active
                .as_ref()
                .is_some_and(|tab| !pane.tabs.contains(tab))
            {
                pane.active = pane.tabs.first().cloned();
            }
        }
    }
    pub fn retain_workspaces(&mut self, exists: impl Fn(&str) -> bool) {
        for id in self.panes().iter().map(|pane| pane.id).collect::<Vec<_>>() {
            let pane = self.tree.pane_mut(id).unwrap();
            if pane
                .empty_workspace
                .as_deref()
                .is_some_and(|id| !exists(id))
            {
                pane.empty_workspace = None;
                pane.active = pane.tabs.first().cloned();
            }
        }
    }
    pub fn containing(&self, tab: &Tab) -> Option<PaneId> {
        self.panes()
            .into_iter()
            .find(|pane| pane.tabs.contains(tab))
            .map(|pane| pane.id)
    }
    pub fn focus(&mut self, id: PaneId) {
        if self.pane(id).is_some() {
            self.focused = id;
        }
    }
    pub fn show(&mut self, tab: Tab) {
        let id = self.containing(&tab).unwrap_or(self.focused);
        self.focused = id;
        if let Some(pane) = self.tree.pane_mut(id) {
            if !pane.tabs.contains(&tab) {
                pane.tabs.push(tab.clone());
            }
            pane.active = Some(tab);
            pane.empty_workspace = None;
        }
    }
    pub fn remove(&mut self, tab: &Tab) {
        for id in self.panes().iter().map(|p| p.id).collect::<Vec<_>>() {
            let pane = self.tree.pane_mut(id).unwrap();
            let index = pane.tabs.iter().position(|item| item == tab).unwrap_or(0);
            pane.tabs.retain(|item| item != tab);
            if pane.active.as_ref() == Some(tab) {
                pane.active = pane
                    .tabs
                    .get(index.min(pane.tabs.len().saturating_sub(1)))
                    .cloned();
            }
        }
        self.tree.prune();
        if self.pane(self.focused).is_none() {
            self.focused = self.panes()[0].id;
        }
    }
    pub fn tab_order(&self, workspace: &str) -> Option<&[String]> {
        self.tab_orders.get(workspace).map(Vec::as_slice)
    }
    pub fn remember_order(&mut self, workspace: &str, ids: Vec<String>) {
        self.tab_orders.insert(workspace.into(), ids);
    }
    pub fn retain_orders(&mut self, keep: impl Fn(&str) -> bool) {
        self.tab_orders.retain(|workspace, _| keep(workspace));
    }
    /// Places `tab` in `target`'s strip before the tab now at `gap`, or last.
    pub fn insert_tab(&mut self, tab: &Tab, target: PaneId, gap: usize) -> bool {
        let Some(source) = self.containing(tab) else {
            return false;
        };
        if self.pane(target).is_none() {
            return false;
        }
        let mut at = gap;
        if source == target {
            let pane = self.tree.pane_mut(target).unwrap();
            let from = pane.tabs.iter().position(|item| item == tab).unwrap();
            at = gap.min(pane.tabs.len());
            if at == from || at == from + 1 {
                return false;
            }
            pane.tabs.remove(from);
            at -= usize::from(at > from);
        } else {
            self.remove(tab);
        }
        let Some(pane) = self.tree.pane_mut(target) else {
            self.show(tab.clone());
            return true;
        };
        pane.tabs.insert(at.min(pane.tabs.len()), tab.clone());
        pane.active = Some(tab.clone());
        pane.empty_workspace = None;
        self.focused = target;
        true
    }
    pub fn move_tab(&mut self, tab: &Tab, target: PaneId, zone: Zone) -> bool {
        if let Zone::Gap(gap) = zone {
            return self.insert_tab(tab, target, gap);
        }
        let Some(source) = self.containing(tab) else {
            return false;
        };
        if self.pane(target).is_none()
            || (source == target
                && (zone == Zone::Center || self.pane(source).unwrap().tabs.len() == 1))
        {
            return false;
        }
        // Keep the target alive until the tab is installed, even for a self-split.
        if let Some((axis, before)) = zone.split() {
            let id = self.next_id;
            self.next_id += 2;
            self.tree.split(
                target,
                Pane {
                    id,
                    tabs: vec![tab.clone()],
                    active: Some(tab.clone()),
                    empty_workspace: None,
                },
                id + 1,
                axis,
                before,
            );
            let old = self.tree.pane_mut(source).unwrap();
            old.tabs.retain(|item| item != tab);
            if old.active.as_ref() == Some(tab) {
                old.active = old.tabs.first().cloned();
            }
            self.focused = id;
        } else {
            self.remove(tab);
            self.focused = target;
            self.show(tab.clone());
        }
        self.tree.prune();
        true
    }
    pub fn reconcile(&mut self, ordered: &[Tab]) {
        let mut seen = HashSet::new();
        for id in self.panes().iter().map(|p| p.id).collect::<Vec<_>>() {
            let pane = self.tree.pane_mut(id).unwrap();
            pane.tabs
                .retain(|tab| ordered.contains(tab) && seen.insert(tab.clone()));
            sort_strip(&mut pane.tabs, &self.tab_orders, ordered);
            if pane.empty_workspace.is_none()
                && pane
                    .active
                    .as_ref()
                    .is_none_or(|tab| !pane.tabs.contains(tab))
            {
                pane.active = pane.tabs.first().cloned();
            }
        }
        self.tree.prune();
        if self.pane(self.focused).is_none() {
            self.focused = self.panes()[0].id;
        }
    }
}

/// Sorts a strip into the default order, except that a reordered workspace's
/// tabs keep the slots they hold and follow its remembered order there; tabs
/// it doesn't name yet go after the ones it does.
fn sort_strip(tabs: &mut [Tab], orders: &BTreeMap<String, Vec<String>>, ordered: &[Tab]) {
    let mut slots: BTreeMap<_, Vec<usize>> = BTreeMap::new();
    for (index, tab) in tabs.iter().enumerate() {
        slots
            .entry(orders.get_key_value(&tab.workspace))
            .or_default()
            .push(index);
    }
    for (order, slots) in slots {
        let mut group: Vec<_> = slots.iter().map(|&index| tabs[index].clone()).collect();
        match order {
            Some((_, order)) => group.sort_by_key(|tab| {
                order
                    .iter()
                    .position(|id| *id == tab.id)
                    .unwrap_or(usize::MAX)
            }),
            None => group.sort_by_key(|tab| ordered.iter().position(|item| item == tab)),
        }
        for (index, tab) in slots.into_iter().zip(group) {
            tabs[index] = tab;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tab(workspace: &str, id: &str) -> Tab {
        Tab {
            workspace: workspace.into(),
            id: id.into(),
        }
    }
    #[test]
    fn moves_are_unique_and_empty_panes_collapse() {
        let mut layout = Layout::default();
        let a = tab("a", "a.1");
        let b = tab("b", "b.1");
        layout.show(a.clone());
        layout.show(b.clone());
        assert!(!layout.move_tab(&a, 1, Zone::Center));
        assert!(layout.move_tab(&b, 1, Zone::Right));
        let right = layout.focused;
        assert_eq!(layout.panes().len(), 2);
        assert!(!layout.move_tab(&b, right, Zone::Bottom));
        assert!(layout.move_tab(&a, right, Zone::Center));
        assert_eq!(layout.panes().len(), 1);
        assert_eq!(layout.active(), Some(&a));
        layout.remove(&a);
        layout.remove(&b);
        assert_eq!(layout.panes().len(), 1);
        assert!(layout.active().is_none());
    }
    #[test]
    fn all_edges_split_and_restore_prunes_missing_tabs_and_orders_by_creation() {
        for zone in [Zone::Left, Zone::Right, Zone::Top, Zone::Bottom] {
            let mut layout = Layout::default();
            let a = tab("a", "a");
            let b = tab("b", "b");
            layout.show(b.clone());
            layout.show(a.clone());
            assert!(layout.move_tab(&b, 1, zone));
            layout.reconcile(&[a.clone(), b.clone()]);
            assert_eq!(layout.panes().len(), 2);
            layout.show(a.clone());
            assert_eq!(layout.focused, 1);
            layout.reconcile(&[a.clone()]);
            assert_eq!(layout.panes().len(), 1);
            assert_eq!(layout.active(), Some(&a));
        }
    }
    #[test]
    fn tab_strip_is_always_a_move_zone() {
        assert_eq!(Zone::at(1., 15., 800., 600., 32.), Zone::Center);
        assert_eq!(Zone::at(1., 300., 800., 600., 32.), Zone::Left);
        assert_eq!(Zone::at(400., 300., 800., 600., 32.), Zone::Center);
        assert_eq!(Zone::at(400., 40., 800., 600., 32.), Zone::Top);
    }

    #[test]
    fn workspace_selection_replaces_only_the_destination_pane() {
        let (a, b, c) = (tab("a", "a"), tab("b", "b"), tab("c", "c"));
        let mut layout = Layout::default();
        layout.show(a.clone());
        layout.show(b.clone());
        layout.show(c.clone());
        layout.move_tab(&c, 1, Zone::Right);
        let right = layout.focused;
        layout.show(b.clone());
        layout.keep_workspace("b");
        assert_eq!(layout.pane(1).unwrap().tabs, [b]);
        assert_eq!(layout.pane(right).unwrap().tabs, [c]);
        layout.keep_workspace("empty");
        layout.show_empty("empty".into());
        layout.reconcile(&[a]);
        assert!(layout.pane(1).unwrap().tabs.is_empty());
        assert_eq!(layout.context(), Some("empty"));
        assert_eq!(layout.panes().len(), 1);
    }

    #[test]
    fn empty_workspace_context_survives_polling_and_reselecting_a_tab_restores_it() {
        let a = tab("a", "a.1");
        let b = tab("b", "b.1");
        let mut layout = Layout::default();
        layout.show(a.clone());
        layout.show(b.clone());
        layout.move_tab(&b, 1, Zone::Right);
        let right = layout.focused;
        layout.focus(1);
        layout.show_empty("empty".into());
        layout.reconcile(&[a.clone(), b.clone()]);
        assert_eq!(layout.context(), Some("empty"));
        assert!(layout.active().is_none());
        layout.focus(right);
        assert_eq!(layout.context(), Some("b"));
        layout.show(a.clone());
        assert_eq!(layout.focused, 1);
        assert_eq!(layout.context(), Some("a"));
        assert_eq!(layout.pane(1).unwrap().tabs, [a]);
        assert!(layout.pane(1).unwrap().empty_workspace.is_none());
        layout.show_empty("removed".into());
        layout.retain_workspaces(|id| id == "a" || id == "b");
        layout.reconcile(&[tab("a", "a.1"), b]);
        assert_eq!(layout.context(), Some("a"));
    }

    #[test]
    fn center_moves_preserve_creation_order_without_reordering_on_self_drop() {
        let ordered = [tab("a", "a.1"), tab("a", "a.2"), tab("b", "b.1")];
        let mut layout = Layout::default();
        for tab in &ordered {
            layout.show(tab.clone());
        }
        layout.move_tab(&ordered[1], 1, Zone::Bottom);
        let bottom = layout.focused;
        layout.move_tab(&ordered[2], bottom, Zone::Center);
        layout.reconcile(&ordered);
        let before = layout.pane(bottom).unwrap().tabs.clone();
        assert_eq!(before, ordered[1..]);
        assert!(!layout.move_tab(&ordered[1], bottom, Zone::Center));
        assert_eq!(layout.pane(bottom).unwrap().tabs, before);
        layout.remove(&ordered[0]);
        assert_eq!(layout.panes().len(), 1);
        assert_eq!(layout.context(), Some("b"));
    }

    #[test]
    fn split_shortcut_uses_next_tab_from_active_workspace_or_requests_a_shell() {
        let a = tab("a", "a.1");
        let b = tab("b", "b.1");
        let c = tab("a", "a.2");
        let ordered = vec![a.clone(), b.clone(), c.clone()];
        let mut layout = Layout::default();
        for tab in &ordered {
            layout.show(tab.clone());
        }
        layout.show(a.clone());
        assert_eq!(layout.next_tab(&ordered), Some(c.clone()));
        layout.move_tab(&c, 1, Zone::Right);
        assert!(layout.next_tab(&ordered).is_none());
        layout.remove(&c);
        assert_eq!(layout.focused, 1);
        assert_eq!(layout.panes().len(), 1);
    }

    fn ids(layout: &Layout, pane: PaneId) -> Vec<&str> {
        layout
            .pane(pane)
            .unwrap()
            .tabs
            .iter()
            .map(|tab| tab.id.as_str())
            .collect()
    }

    #[test]
    fn a_strip_gap_reorders_within_its_pane() {
        let tabs: Vec<_> = ["a.1", "a.2", "a.3", "a.4"]
            .into_iter()
            .map(|id| tab("a", id))
            .collect();
        let mut layout = Layout::default();
        for tab in &tabs {
            layout.show(tab.clone());
        }
        // Forward: the gap before a.4 is index 3, which is 2 once a.1 leaves.
        assert!(layout.move_tab(&tabs[0], 1, Zone::Gap(3)));
        assert_eq!(ids(&layout, 1), ["a.2", "a.3", "a.1", "a.4"]);
        assert_eq!(layout.active(), Some(&tabs[0]));
        assert!(layout.insert_tab(&tabs[3], 1, 0));
        assert_eq!(ids(&layout, 1), ["a.4", "a.2", "a.3", "a.1"]);
        assert!(layout.insert_tab(&tabs[1], 1, 4));
        assert_eq!(ids(&layout, 1), ["a.4", "a.3", "a.1", "a.2"]);
        // The gaps on either side of a tab leave it where it is.
        assert!(!layout.insert_tab(&tabs[2], 1, 1));
        assert!(!layout.insert_tab(&tabs[2], 1, 2));
        assert_eq!(ids(&layout, 1), ["a.4", "a.3", "a.1", "a.2"]);
        assert_eq!(layout.panes().len(), 1);
    }

    #[test]
    fn a_strip_gap_moves_a_tab_into_another_pane() {
        let (a1, a2, a3, b1) = (
            tab("a", "a.1"),
            tab("a", "a.2"),
            tab("a", "a.3"),
            tab("b", "b.1"),
        );
        let mut layout = Layout::default();
        for tab in [&a1, &a2, &a3, &b1] {
            layout.show(tab.clone());
        }
        assert!(layout.move_tab(&b1, 1, Zone::Right));
        let right = layout.focused;
        layout.focus(1);
        assert!(layout.move_tab(&a2, right, Zone::Gap(0)));
        assert_eq!(ids(&layout, right), ["a.2", "b.1"]);
        assert_eq!(ids(&layout, 1), ["a.1", "a.3"]);
        assert_eq!(layout.focused, right);
        assert_eq!(layout.active(), Some(&a2));
        assert!(layout.insert_tab(&a3, right, 1));
        assert_eq!(ids(&layout, right), ["a.2", "a.3", "b.1"]);
        // Moving the last tab out collapses its pane.
        assert!(layout.insert_tab(&a1, right, 3));
        assert_eq!(layout.panes().len(), 1);
        assert_eq!(ids(&layout, right), ["a.2", "a.3", "b.1", "a.1"]);
    }

    #[test]
    fn reconcile_keeps_a_reordered_workspace_and_appends_its_new_tabs() {
        let default: Vec<_> = ["a.1", "a.2", "a.3"]
            .into_iter()
            .map(|id| tab("a", id))
            .collect();
        let mut layout = Layout::default();
        for tab in &default {
            layout.show(tab.clone());
        }
        assert!(layout.insert_tab(&default[2], 1, 0));
        layout.remember_order("a", vec!["a.3".into(), "a.1".into(), "a.2".into()]);
        layout.reconcile(&default);
        assert_eq!(ids(&layout, 1), ["a.3", "a.1", "a.2"]);
        let a4 = tab("a", "a.4");
        layout.show(a4.clone());
        let mut refreshed = default.clone();
        refreshed.insert(0, a4);
        layout.reconcile(&refreshed);
        assert_eq!(ids(&layout, 1), ["a.3", "a.1", "a.2", "a.4"]);
        // A closed tab leaves without moving the others.
        refreshed.retain(|tab| tab.id != "a.1");
        layout.reconcile(&refreshed);
        assert_eq!(ids(&layout, 1), ["a.3", "a.2", "a.4"]);
    }

    #[test]
    fn reconcile_keeps_a_dropped_tab_between_another_workspaces_tabs() {
        let (a1, a2, b1) = (tab("a", "a.1"), tab("a", "a.2"), tab("b", "b.1"));
        let mut layout = Layout::default();
        for tab in [&a1, &a2, &b1] {
            layout.show(tab.clone());
        }
        assert!(layout.insert_tab(&b1, 1, 1));
        layout.remember_order("b", vec!["b.1".into()]);
        layout.reconcile(&[a1, a2, b1]);
        assert_eq!(ids(&layout, 1), ["a.1", "b.1", "a.2"]);
    }

    #[test]
    fn reconcile_sorts_a_never_reordered_workspace_into_the_default_order() {
        let ordered = [tab("a", "a.1"), tab("a", "a.2"), tab("b", "b.1")];
        let mut layout = Layout::default();
        for tab in ordered.iter().rev() {
            layout.show(tab.clone());
        }
        layout.reconcile(&ordered);
        assert_eq!(ids(&layout, 1), ["a.1", "a.2", "b.1"]);
    }

    #[test]
    fn tab_orders_round_trip_and_layouts_saved_without_them_still_load() {
        let mut layout = Layout::default();
        layout.show(tab("a", "a.1"));
        let old = serde_json::to_value(&layout).unwrap();
        assert!(old.get("tab_orders").is_none());
        assert_eq!(serde_json::from_value::<Layout>(old).unwrap(), layout);
        layout.remember_order("a", vec!["a.2".into(), "a.1".into()]);
        let restored: Layout =
            serde_json::from_value(serde_json::to_value(&layout).unwrap()).unwrap();
        assert_eq!(
            restored.tab_order("a"),
            Some(&["a.2".to_string(), "a.1".into()][..])
        );
        assert_eq!(restored.tab_order("b"), None);
        assert_eq!(restored, layout);
    }

    #[test]
    fn dividers_clamp_to_subtree_minimum_and_double_click_equalizes() {
        let mut layout = Layout::default();
        let a = tab("a", "a");
        let b = tab("b", "b");
        let c = tab("c", "c");
        for tab in [&a, &b, &c] {
            layout.show(tab.clone());
        }
        layout.move_tab(&b, 1, Zone::Right);
        let right = layout.focused;
        layout.move_tab(&c, 1, Zone::Bottom);
        let bottom = layout.focused;
        let area = Rect {
            width: 1001.,
            height: 701.,
            ..Default::default()
        };
        let split = match &layout.tree {
            Tree::Split { id, .. } => *id,
            _ => unreachable!(),
        };
        layout.tree.set_ratio(split, 0.);
        let rectangles = layout.tree.rectangles(area, (200., 150.));
        assert!(
            rectangles
                .iter()
                .all(|(_, rect)| rect.width >= 200. && rect.height >= 150.)
        );
        layout.tree.set_ratio(split, 0.5);
        let rectangles = layout.tree.rectangles(area, (200., 150.));
        assert!(rectangles.iter().all(|(_, rect)| rect.width == 500.));
        layout.focus(1);
        layout.focus_direction(Zone::Right, area, (200., 150.));
        assert_eq!(layout.focused, right);
        assert_eq!(layout.active().unwrap().workspace, "b");
        layout.focus(1);
        layout.focus_direction(Zone::Bottom, area, (200., 150.));
        assert_eq!(layout.focused, bottom);
        assert_eq!(layout.active().unwrap().workspace, "c");
    }
}
