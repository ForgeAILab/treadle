use gpui_kit::{AssetSource, Result, SharedString, assets::AllAssets};
use std::borrow::Cow;

pub const CLAUDE: &str = "agents/claude.svg";
pub const OPENAI: &str = "agents/openai.svg";
pub const PI: &str = "agents/pi.svg";
pub const GROK: &str = "agents/grok.svg";
pub const TREADLE: &str = "icon/treadle-256.png";
pub const TREADLE_2X: &str = "icon/treadle-512.png";

const EMBEDDED: [(&str, &[u8]); 6] = [
    (CLAUDE, include_bytes!("../assets/agents/claude.svg")),
    (OPENAI, include_bytes!("../assets/agents/openai.svg")),
    (PI, include_bytes!("../assets/agents/pi.svg")),
    (GROK, include_bytes!("../assets/agents/grok.svg")),
    (TREADLE, include_bytes!("../assets/icon/treadle-256.png")),
    (TREADLE_2X, include_bytes!("../assets/icon/treadle-512.png")),
];

pub fn app_icon(scale: f32) -> &'static str {
    if scale > 1. { TREADLE_2X } else { TREADLE }
}

pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = EMBEDDED.iter().find(|(name, _)| *name == path) {
            Ok(Some(Cow::Borrowed(bytes)))
        } else {
            AllAssets.load(path)
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut names = AllAssets.list(path)?;
        names.extend(
            EMBEDDED
                .iter()
                .filter_map(|(name, _)| name.starts_with(path).then(|| SharedString::from(*name))),
        );
        names.sort();
        names.dedup();
        Ok(names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::assets::IconName;

    #[test]
    fn logos_are_embedded_and_builtin_icons_still_load() {
        for (name, bytes) in &EMBEDDED[..4] {
            let loaded = AppAssets.load(name).unwrap().unwrap();
            assert!(matches!(loaded, Cow::Borrowed(_)));
            assert_eq!(loaded.as_ref(), *bytes);
            assert!(std::str::from_utf8(&loaded).unwrap().contains("<svg"));
            assert!(
                AppAssets
                    .list("agents/")
                    .unwrap()
                    .iter()
                    .any(|path| path == *name)
            );
        }
        let path = IconName::Folder.path();
        assert_eq!(
            AppAssets.load(&path).unwrap(),
            AllAssets.load(&path).unwrap()
        );
        assert!(AppAssets.list("icons/").unwrap().contains(&path));
    }

    #[test]
    fn app_icons_load_as_embedded_pngs_at_both_densities() {
        for (scale, side) in [(1., 256u32), (2., 512), (3., 512)] {
            let path = app_icon(scale);
            let bytes = AppAssets.load(path).unwrap().unwrap();
            assert!(matches!(bytes, Cow::Borrowed(_)));
            assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
            assert_eq!(u32::from_be_bytes(bytes[16..20].try_into().unwrap()), side);
            assert_eq!(u32::from_be_bytes(bytes[20..24].try_into().unwrap()), side);
            assert!(
                AppAssets
                    .list("icon/")
                    .unwrap()
                    .iter()
                    .any(|name| name == path)
            );
        }
    }
}
