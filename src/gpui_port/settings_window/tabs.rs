use super::*;

type SettingRow = (&'static str, String, Setting);

pub(super) fn rows_for(
    tab: SettingsTab,
    settings: &AppSettings,
    language: UiLanguage,
) -> Vec<SettingRow> {
    match tab {
        SettingsTab::Appearance => appearance_rows(settings, language),
        SettingsTab::Library => library_rows(settings, language),
        SettingsTab::Viewer => viewer_rows(settings, language),
        SettingsTab::Performance => performance_rows(settings, language),
        SettingsTab::ExternalTools => external_tools_rows(),
        SettingsTab::WebSearch => web_search_rows(settings, language),
    }
}

fn appearance_rows(settings: &AppSettings, language: UiLanguage) -> Vec<SettingRow> {
    vec![
        (
            tr(language, TextKey::Theme),
            settings.theme_name.clone(),
            Setting::Theme,
        ),
        (
            tr(language, TextKey::Size),
            format!("{} px", settings.thumb_display_w),
            Setting::ThumbnailWidth,
        ),
        (
            tr(language, TextKey::HudText),
            format!(
                "{} ({} px)",
                settings.library_hud_font_level,
                settings.library_hud_font_size()
            ),
            Setting::HudFont,
        ),
        (
            tr(language, TextKey::HudStyle),
            hud_style_label(language, settings.library_hud_style).into(),
            Setting::HudStyle,
        ),
        (
            tr(language, TextKey::CardSelectionStyle),
            selection_style_label(language, settings.library_card_selection_style).into(),
            Setting::SelectionStyle,
        ),
    ]
}

fn library_rows(settings: &AppSettings, language: UiLanguage) -> Vec<SettingRow> {
    vec![
        (
            tr(language, TextKey::WheelSpeed),
            settings.library_wheel_speed.to_string(),
            Setting::WheelSpeed,
        ),
        (
            tr(language, TextKey::ImageFolderOpenAsBook),
            bool_label(language, settings.folder_book_open_as_viewer).into(),
            Setting::FolderAsViewer,
        ),
    ]
}

fn viewer_rows(settings: &AppSettings, language: UiLanguage) -> Vec<SettingRow> {
    vec![
        (
            tr(language, TextKey::QualityGlobal),
            viewer_quality_label(language, settings.viewer_quality).into(),
            Setting::ViewerQuality,
        ),
        (
            tr(language, TextKey::DefaultReadingDirection),
            match settings.reading_direction {
                ReadingDirectionValue::RightToLeft => tr(language, TextKey::RightOpen),
                ReadingDirectionValue::LeftToRight => tr(language, TextKey::LeftOpen),
            }
            .into(),
            Setting::ReadingDirection,
        ),
        (
            tr(language, TextKey::ResumeFromLastReadingPosition),
            bool_label(language, settings.resume_from_last_reading_position).into(),
            Setting::ResumePage,
        ),
        (
            tr(language, TextKey::OpenRebuiltCbzInNewViewer),
            bool_label(language, settings.open_rebuilt_cbz_in_new_viewer).into(),
            Setting::OpenRebuilt,
        ),
        (
            tr(language, TextKey::ShowOperationHelp),
            bool_label(language, settings.viewer_show_operation_help).into(),
            Setting::OperationHelp,
        ),
    ]
}

fn performance_rows(settings: &AppSettings, language: UiLanguage) -> Vec<SettingRow> {
    vec![
        (
            tr(language, TextKey::BackgroundWorkers),
            settings.viewer_background_worker_count.to_string(),
            Setting::WorkerCount,
        ),
        (
            tr(language, TextKey::L1VramCache),
            format_mib_label(settings.viewer_l1_vram_cache_max_mb),
            Setting::L1Cache,
        ),
        (
            tr(language, TextKey::L2RamCache),
            format_mib_label(settings.viewer_rgba_cache_max_mb),
            Setting::L2Cache,
        ),
    ]
}

fn external_tools_rows() -> Vec<SettingRow> {
    Vec::new()
}

fn web_search_rows(settings: &AppSettings, language: UiLanguage) -> Vec<SettingRow> {
    vec![
        (
            tr(language, TextKey::Browser),
            match settings.web_search_browser {
                WebSearchBrowser::Chrome => "Chrome",
                WebSearchBrowser::Edge => "Edge",
                WebSearchBrowser::Firefox => "Firefox",
            }
            .into(),
            Setting::Browser,
        ),
        (
            tr(language, TextKey::OpenMode),
            match settings.web_search_open_mode {
                WebSearchOpenMode::Tab => "Tab",
                WebSearchOpenMode::NewWindow => {
                    if language == UiLanguage::Japanese {
                        "新しいウィンドウ"
                    } else {
                        "New Window"
                    }
                }
            }
            .into(),
            Setting::BrowserOpenMode,
        ),
    ]
}
