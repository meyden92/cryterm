use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString, assets};

assets::icon_assets!(
    ExtraIcons,
    [
        ArrowDownUp,
        ArrowLeftRight,
        CloudAlert,
        CloudCheck,
        CloudOff,
        CodeXml,
        Columns2,
        Ellipsis,
        FileSymlink,
        FolderSymlink,
        GitMerge,
        Import,
        KeyRound,
        LayoutDashboard,
        LayoutGrid,
        LayoutPanelLeft,
        List,
        Lock,
        Power,
        Radio,
        RadioOff,
        RefreshCw,
        Rows2,
        Save,
        Server,
        Trash
    ]
);

/// The icons of the app. Without them as its asset source, an app draws none.
///
/// It holds what GPUI Kit draws itself and the few others CryTerm uses, not all
/// of [`assets::IconName`].
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match ExtraIcons.load(path)? {
            Some(icon) => Ok(Some(icon)),
            None => assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = assets::Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        Ok(paths)
    }
}
