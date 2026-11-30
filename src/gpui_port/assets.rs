use std::borrow::Cow;

use gpui_kit::AssetSource;

gpui_kit::assets::icon_assets!(
    pub(crate) AppExtraIcons,
    [
        ArrowDownWideNarrow,
        ArrowUpNarrowWide,
        Book,
        BookOpenCheck,
        FolderMinus,
        Languages,
        Pencil,
        Tag,
        Trash,
        Video
    ]
);

/// Keep the app's small Lucide supplement beside GPUI Kit's standard assets.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = AppExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<gpui_kit::SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(AppExtraIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}
