use gpui_cn::{Icon, MenuItem};
use gpui_kit::{SharedString, Styled, assets::IconName, px};

use crate::theme::ICON;

pub fn item(key: &'static str, label: impl Into<SharedString>) -> MenuItem {
    MenuItem::new(key, label).icon(Icon::from(icon(key)).size(px(ICON)))
}

fn icon(key: &str) -> IconName {
    match key {
        "open" | "new-shell" => IconName::Terminal,
        "new-workspace" => IconName::FolderPlus,
        "hibernate" => IconName::Moon,
        "wake" => IconName::Sun,
        "interrupt" => IconName::CircleAlert,
        "stop" => IconName::Square,
        "settle" => IconName::Archive,
        "unsettle" => IconName::ArchiveRestore,
        "dispatch" => IconName::RotateCcw,
        "copy-path" => IconName::Copy,
        "copy-branch" => IconName::GitBranch,
        "reveal" => IconName::FolderOpen,
        _ => IconName::Terminal,
    }
}
