use serde::{Deserialize, Serialize};

use crate::domain::app_settings::{
    AppSettings, EXTERNAL_TOOLS_MAX, ExternalTool, ExternalToolShortcut,
    LIBRARY_HUD_FONT_LEVEL_MAX, LIBRARY_HUD_FONT_LEVEL_MIN, LIBRARY_WHEEL_SPEED_MAX,
    LIBRARY_WHEEL_SPEED_MIN, LibraryCardSelectionStyle, LibraryHudMode, LibraryHudStyle,
    LibraryViewMode, ReadingDirection, SUPPORTED_THEME_NAMES, UiLanguage, ViewerOpenMode,
    ViewerQuality, WEB_SEARCHES_MAX, WebSearchBrowser, WebSearchOpenMode,
};
use crate::domain::performance::{
    PERFORMANCE_CACHE_MIN_MIB, SPAD_RAM_RATIO_MAX_PERCENT, SPAD_RAM_RATIO_MIN_PERCENT,
};

const APP_SETTINGS_SCHEMA_VERSION: u16 = 2;

const APP_SETTINGS_FIELDS: &[&str] = &[
    "schema_version",
    "theme_name",
    "thumb_display_w",
    "ui_language",
    "viewer_quality",
    "viewer_l1_vram_cache_max_mb",
    "viewer_rgba_cache_max_mb",
    "viewer_background_worker_count",
    "viewer_danger_zone_enabled",
    "viewer_spad_ram_ratio_percent",
    "viewer_open_mode",
    "reading_direction",
    "library_hud_mode",
    "library_view_mode",
    "library_hud_style",
    "library_card_selection_style",
    "library_wheel_speed",
    "library_hud_font_level",
    "folder_book_open_as_viewer",
    "resume_from_last_reading_position",
    "viewer_show_operation_help",
    "open_rebuilt_cbz_in_new_viewer",
    "external_tools",
    "web_search_browser",
    "web_search_open_mode",
    "web_searches",
];

const EXTERNAL_TOOL_FIELDS: &[&str] = &["name", "executable", "args", "shortcut", "background"];
const WEB_SEARCH_FIELDS: &[&str] = &["display", "link"];

#[derive(Debug, Default)]
pub(crate) struct SettingsDecodeDiagnostics {
    pub(crate) unknown_fields: usize,
    pub(crate) invalid_fields: Vec<&'static str>,
    pub(crate) unknown_external_tool_fields: usize,
    pub(crate) invalid_external_tool_entries: usize,
    pub(crate) discarded_external_tool_entries: usize,
    pub(crate) unknown_web_search_fields: usize,
    pub(crate) invalid_web_search_entries: usize,
    pub(crate) discarded_web_search_entries: usize,
}

impl SettingsDecodeDiagnostics {
    pub(crate) fn has_issues(&self) -> bool {
        self.unknown_fields > 0
            || !self.invalid_fields.is_empty()
            || self.unknown_external_tool_fields > 0
            || self.invalid_external_tool_entries > 0
            || self.discarded_external_tool_entries > 0
            || self.unknown_web_search_fields > 0
            || self.invalid_web_search_entries > 0
            || self.discarded_web_search_entries > 0
    }
}

pub(crate) struct DecodedAppSettings {
    pub(crate) settings: Option<AppSettings>,
    pub(crate) diagnostics: SettingsDecodeDiagnostics,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingsJsonClassification {
    Supported,
    SupportedWithDiscardedData,
    RequiresExplicitRecovery,
}

pub(super) mod ui_language_serde {
    use super::UiLanguage;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(value: &UiLanguage, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(value.as_code())
    }

    #[allow(dead_code)]
    pub fn deserialize<'de, D>(deserializer: D) -> Result<UiLanguage, D::Error>
    where
        D: Deserializer<'de>,
    {
        let code = String::deserialize(deserializer)?;
        UiLanguage::from_code(&code).ok_or_else(|| serde::de::Error::custom("invalid ui_language"))
    }
}

#[allow(dead_code)]
pub(super) mod viewer_quality_serde {
    use super::ViewerQuality;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Value {
        Speed,
        Balanced,
        Quality,
        Original,
    }

    impl From<ViewerQuality> for Value {
        fn from(value: ViewerQuality) -> Self {
            match value {
                ViewerQuality::Speed => Self::Speed,
                ViewerQuality::Balanced => Self::Balanced,
                ViewerQuality::Quality => Self::Quality,
                ViewerQuality::Original => Self::Original,
            }
        }
    }

    impl From<Value> for ViewerQuality {
        fn from(value: Value) -> Self {
            match value {
                Value::Speed => Self::Speed,
                Value::Balanced => Self::Balanced,
                Value::Quality => Self::Quality,
                Value::Original => Self::Original,
            }
        }
    }

    pub fn serialize<S>(value: &ViewerQuality, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        Value::from(*value).serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<ViewerQuality, D::Error>
    where
        D: Deserializer<'de>,
    {
        Value::deserialize(deserializer).map(Into::into)
    }
}

#[allow(dead_code)]
pub(super) mod viewer_open_mode_serde {
    use super::ViewerOpenMode;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Value {
        Windowed,
        Fullscreen,
    }

    impl From<ViewerOpenMode> for Value {
        fn from(value: ViewerOpenMode) -> Self {
            match value {
                ViewerOpenMode::Windowed => Self::Windowed,
                ViewerOpenMode::Fullscreen => Self::Fullscreen,
            }
        }
    }

    impl From<Value> for ViewerOpenMode {
        fn from(value: Value) -> Self {
            match value {
                Value::Windowed => Self::Windowed,
                Value::Fullscreen => Self::Fullscreen,
            }
        }
    }

    pub fn serialize<S>(value: &ViewerOpenMode, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        Value::from(*value).serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<ViewerOpenMode, D::Error>
    where
        D: Deserializer<'de>,
    {
        Value::deserialize(deserializer).map(Into::into)
    }
}

pub(super) mod web_search_browser_serde {
    use super::WebSearchBrowser;
    use serde::Serializer;

    pub fn serialize<S>(value: &WebSearchBrowser, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(match value {
            WebSearchBrowser::Chrome => "chrome",
            WebSearchBrowser::Edge => "edge",
            WebSearchBrowser::Firefox => "firefox",
        })
    }
}

pub(super) mod web_search_open_mode_serde {
    use super::WebSearchOpenMode;
    use serde::Serializer;

    pub fn serialize<S>(value: &WebSearchOpenMode, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(match value {
            WebSearchOpenMode::Tab => "tab",
            WebSearchOpenMode::NewWindow => "new_window",
        })
    }
}

#[allow(dead_code)]
pub(super) mod reading_direction_serde {
    use super::ReadingDirection;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Value {
        RightToLeft,
        LeftToRight,
    }

    impl From<ReadingDirection> for Value {
        fn from(value: ReadingDirection) -> Self {
            match value {
                ReadingDirection::RightToLeft => Self::RightToLeft,
                ReadingDirection::LeftToRight => Self::LeftToRight,
            }
        }
    }

    impl From<Value> for ReadingDirection {
        fn from(value: Value) -> Self {
            match value {
                Value::RightToLeft => Self::RightToLeft,
                Value::LeftToRight => Self::LeftToRight,
            }
        }
    }

    pub fn serialize<S>(value: &ReadingDirection, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        Value::from(*value).serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<ReadingDirection, D::Error>
    where
        D: Deserializer<'de>,
    {
        Value::deserialize(deserializer).map(Into::into)
    }
}

#[allow(dead_code)]
pub(super) mod library_hud_mode_serde {
    use super::LibraryHudMode;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Value {
        Off,
        On,
    }

    impl From<LibraryHudMode> for Value {
        fn from(value: LibraryHudMode) -> Self {
            match value {
                LibraryHudMode::Off => Self::Off,
                LibraryHudMode::On => Self::On,
            }
        }
    }

    impl From<Value> for LibraryHudMode {
        fn from(value: Value) -> Self {
            match value {
                Value::Off => Self::Off,
                Value::On => Self::On,
            }
        }
    }

    pub fn serialize<S>(value: &LibraryHudMode, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        Value::from(*value).serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<LibraryHudMode, D::Error>
    where
        D: Deserializer<'de>,
    {
        Value::deserialize(deserializer).map(Into::into)
    }
}

#[allow(dead_code)]
pub(super) mod library_view_mode_serde {
    use super::LibraryViewMode;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(value: &LibraryViewMode, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(match value {
            LibraryViewMode::CardsHudOn => "cards_hud_on",
            LibraryViewMode::CardsHudOff => "cards_hud_off",
            LibraryViewMode::Details => "details",
        })
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<LibraryViewMode, D::Error>
    where
        D: Deserializer<'de>,
    {
        match String::deserialize(deserializer)?.as_str() {
            "cards_hud_on" => Ok(LibraryViewMode::CardsHudOn),
            "cards_hud_off" => Ok(LibraryViewMode::CardsHudOff),
            "details" => Ok(LibraryViewMode::Details),
            _ => Err(serde::de::Error::custom("invalid library_view_mode")),
        }
    }
}

#[allow(dead_code)]
pub(super) mod library_hud_style_serde {
    use super::LibraryHudStyle;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(value: &LibraryHudStyle, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(match value {
            LibraryHudStyle::Default => "default",
            LibraryHudStyle::White => "white",
            LibraryHudStyle::Blue => "blue",
            LibraryHudStyle::HighContrast => "high_contrast",
            LibraryHudStyle::Amber => "amber",
            LibraryHudStyle::Rose => "rose",
            LibraryHudStyle::Violet => "violet",
        })
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<LibraryHudStyle, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        super::parse_library_hud_style_name(&value)
            .ok_or_else(|| serde::de::Error::custom("invalid library_hud_style"))
    }
}

#[allow(dead_code)]
pub(super) mod library_card_selection_style_serde {
    use super::LibraryCardSelectionStyle;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Value {
        Default,
        Violet,
        Amber,
        Rose,
        HighContrast,
    }

    impl From<LibraryCardSelectionStyle> for Value {
        fn from(value: LibraryCardSelectionStyle) -> Self {
            match value {
                LibraryCardSelectionStyle::Default => Self::Default,
                LibraryCardSelectionStyle::Violet => Self::Violet,
                LibraryCardSelectionStyle::Amber => Self::Amber,
                LibraryCardSelectionStyle::Rose => Self::Rose,
                LibraryCardSelectionStyle::HighContrast => Self::HighContrast,
            }
        }
    }

    impl From<Value> for LibraryCardSelectionStyle {
        fn from(value: Value) -> Self {
            match value {
                Value::Default => Self::Default,
                Value::Violet => Self::Violet,
                Value::Amber => Self::Amber,
                Value::Rose => Self::Rose,
                Value::HighContrast => Self::HighContrast,
            }
        }
    }

    pub fn serialize<S>(value: &LibraryCardSelectionStyle, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        Value::from(*value).serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<LibraryCardSelectionStyle, D::Error>
    where
        D: Deserializer<'de>,
    {
        Value::deserialize(deserializer).map(Into::into)
    }
}

pub(super) mod external_tool_shortcut_serde {
    use super::ExternalToolShortcut;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Value {
        E,
        F,
        G,
        H,
        I,
        J,
        K,
        L,
        N,
        O,
        P,
        Q,
        R,
        T,
        U,
        V,
        X,
        Y,
        Z,
    }

    impl From<ExternalToolShortcut> for Value {
        fn from(value: ExternalToolShortcut) -> Self {
            match value {
                ExternalToolShortcut::E => Self::E,
                ExternalToolShortcut::F => Self::F,
                ExternalToolShortcut::G => Self::G,
                ExternalToolShortcut::H => Self::H,
                ExternalToolShortcut::I => Self::I,
                ExternalToolShortcut::J => Self::J,
                ExternalToolShortcut::K => Self::K,
                ExternalToolShortcut::L => Self::L,
                ExternalToolShortcut::N => Self::N,
                ExternalToolShortcut::O => Self::O,
                ExternalToolShortcut::P => Self::P,
                ExternalToolShortcut::Q => Self::Q,
                ExternalToolShortcut::R => Self::R,
                ExternalToolShortcut::T => Self::T,
                ExternalToolShortcut::U => Self::U,
                ExternalToolShortcut::V => Self::V,
                ExternalToolShortcut::X => Self::X,
                ExternalToolShortcut::Y => Self::Y,
                ExternalToolShortcut::Z => Self::Z,
            }
        }
    }

    impl From<Value> for ExternalToolShortcut {
        fn from(value: Value) -> Self {
            match value {
                Value::E => Self::E,
                Value::F => Self::F,
                Value::G => Self::G,
                Value::H => Self::H,
                Value::I => Self::I,
                Value::J => Self::J,
                Value::K => Self::K,
                Value::L => Self::L,
                Value::N => Self::N,
                Value::O => Self::O,
                Value::P => Self::P,
                Value::Q => Self::Q,
                Value::R => Self::R,
                Value::T => Self::T,
                Value::U => Self::U,
                Value::V => Self::V,
                Value::X => Self::X,
                Value::Y => Self::Y,
                Value::Z => Self::Z,
            }
        }
    }

    pub fn serialize<S>(value: &ExternalToolShortcut, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        Value::from(*value).serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<ExternalToolShortcut, D::Error>
    where
        D: Deserializer<'de>,
    {
        Value::deserialize(deserializer).map(Into::into)
    }
}

#[derive(Serialize)]
struct AppSettingsEnvelope {
    schema_version: u16,
    #[serde(flatten)]
    settings: AppSettings,
}

#[allow(dead_code)]
pub(super) fn deserialize_u16_clamped_library_wheel_speed<'de, D>(
    deserializer: D,
) -> Result<u16, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let level = u16::deserialize(deserializer)?;
    Ok(level.clamp(LIBRARY_WHEEL_SPEED_MIN, LIBRARY_WHEEL_SPEED_MAX))
}

#[allow(dead_code)]
pub(super) fn deserialize_library_hud_font_level<'de, D>(deserializer: D) -> Result<u16, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let level = u16::deserialize(deserializer)?;
    Ok(level.clamp(LIBRARY_HUD_FONT_LEVEL_MIN, LIBRARY_HUD_FONT_LEVEL_MAX))
}

#[allow(dead_code)]
pub(super) fn deserialize_viewer_rgba_cache_max_mb<'de, D>(deserializer: D) -> Result<u16, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = u16::deserialize(deserializer)?;
    Ok(raw.max(PERFORMANCE_CACHE_MIN_MIB))
}

#[allow(dead_code)]
pub(super) fn deserialize_viewer_background_worker_count<'de, D>(
    deserializer: D,
) -> Result<u16, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = u16::deserialize(deserializer)?;
    Ok(raw.max(1))
}

#[allow(dead_code)]
pub(super) fn deserialize_viewer_spad_ram_ratio_percent<'de, D>(
    deserializer: D,
) -> Result<u8, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = u16::deserialize(deserializer)?;
    Ok((raw.min(u8::MAX as u16) as u8)
        .clamp(SPAD_RAM_RATIO_MIN_PERCENT, SPAD_RAM_RATIO_MAX_PERCENT))
}

pub(crate) fn decode_settings_json(
    text: &str,
    defaults: AppSettings,
) -> Result<DecodedAppSettings, serde_json::Error> {
    let value = serde_json::from_str::<serde_json::Value>(text)?;
    if !settings_root_is_supported(&value) {
        return Ok(DecodedAppSettings {
            settings: None,
            diagnostics: SettingsDecodeDiagnostics::default(),
        });
    }

    let diagnostics = settings_decode_diagnostics(&value);
    let settings = load_app_settings_from_value(value, defaults);
    Ok(DecodedAppSettings {
        settings,
        diagnostics,
    })
}

/// Classify supported JSON as clean, lossy on save, or requiring explicit recovery.
pub(crate) fn classify_settings_json(
    text: &str,
) -> Result<SettingsJsonClassification, serde_json::Error> {
    let value = serde_json::from_str::<serde_json::Value>(text)?;
    if !settings_root_is_supported(&value) {
        return Ok(SettingsJsonClassification::RequiresExplicitRecovery);
    }

    Ok(if settings_decode_diagnostics(&value).has_issues() {
        SettingsJsonClassification::SupportedWithDiscardedData
    } else {
        SettingsJsonClassification::Supported
    })
}

pub(crate) fn encode_settings_json(settings: AppSettings) -> Result<String, serde_json::Error> {
    let envelope = AppSettingsEnvelope {
        schema_version: APP_SETTINGS_SCHEMA_VERSION,
        settings,
    };
    serde_json::to_string_pretty(&envelope)
}

fn load_app_settings_from_value(
    value: serde_json::Value,
    mut settings: AppSettings,
) -> Option<AppSettings> {
    let obj = value.as_object()?;
    let schema_version = obj.get("schema_version")?.as_u64()?;
    if !matches!(schema_version, 1 | 2) {
        return None;
    }

    if let Some(theme_name) = obj.get("theme_name").and_then(serde_json::Value::as_str) {
        settings.theme_name = theme_name.to_owned();
    }

    if let Some(value) = obj.get("thumb_display_w").and_then(parse_u16) {
        settings.thumb_display_w = value;
    }
    if let Some(value) = obj.get("ui_language").and_then(parse_ui_language) {
        settings.ui_language = value;
    }
    if let Some(value) = obj.get("viewer_quality").and_then(parse_viewer_quality) {
        settings.viewer_quality = value;
    }
    if let Some(value) = obj.get("viewer_l1_vram_cache_max_mb").and_then(parse_u16) {
        settings.viewer_l1_vram_cache_max_mb = value;
    }
    if let Some(value) = obj.get("viewer_rgba_cache_max_mb").and_then(parse_u16) {
        settings.viewer_rgba_cache_max_mb = value;
    }
    if let Some(value) = obj
        .get("viewer_background_worker_count")
        .and_then(parse_u16)
    {
        settings.viewer_background_worker_count = value;
    }
    if let Some(value) = obj
        .get("viewer_danger_zone_enabled")
        .and_then(serde_json::Value::as_bool)
    {
        settings.viewer_danger_zone_enabled = value;
    }
    if let Some(value) = obj
        .get("viewer_spad_ram_ratio_percent")
        .and_then(parse_spad_ram_ratio_percent)
    {
        settings.viewer_spad_ram_ratio_percent = value;
    }
    if let Some(value) = obj.get("viewer_open_mode").and_then(parse_viewer_open_mode) {
        settings.viewer_open_mode = value;
    }
    if let Some(value) = obj
        .get("reading_direction")
        .and_then(parse_reading_direction)
    {
        settings.reading_direction = value;
    }
    if let Some(value) = obj.get("library_hud_mode").and_then(parse_library_hud_mode) {
        settings.library_hud_mode = value;
    }
    settings.library_view_mode = obj
        .get("library_view_mode")
        .and_then(parse_library_view_mode)
        .unwrap_or(match settings.library_hud_mode {
            LibraryHudMode::On => LibraryViewMode::CardsHudOn,
            LibraryHudMode::Off => LibraryViewMode::CardsHudOff,
        });
    if let Some(value) = obj
        .get("library_hud_style")
        .and_then(parse_library_hud_style)
    {
        settings.library_hud_style = value;
    }
    if let Some(value) = obj
        .get("library_card_selection_style")
        .and_then(parse_library_card_selection_style)
    {
        settings.library_card_selection_style = value;
    }
    if let Some(value) = obj.get("library_wheel_speed").and_then(parse_u16) {
        settings.library_wheel_speed = value;
    }
    if let Some(value) = obj.get("library_hud_font_level").and_then(parse_u16) {
        settings.library_hud_font_level = value;
    }
    if let Some(value) = obj
        .get("folder_book_open_as_viewer")
        .and_then(serde_json::Value::as_bool)
    {
        settings.folder_book_open_as_viewer = value;
    }
    if let Some(value) = obj
        .get("resume_from_last_reading_position")
        .and_then(serde_json::Value::as_bool)
    {
        settings.resume_from_last_reading_position = value;
    }
    if let Some(value) = obj
        .get("viewer_show_operation_help")
        .and_then(serde_json::Value::as_bool)
    {
        settings.viewer_show_operation_help = value;
    }
    if let Some(value) = obj.get("external_tools").and_then(parse_external_tools) {
        settings.external_tools = value;
    }
    if let Some(value) = obj
        .get("web_search_browser")
        .and_then(parse_web_search_browser)
    {
        settings.web_search_browser = value;
    }
    if let Some(value) = obj
        .get("web_search_open_mode")
        .and_then(parse_web_search_open_mode)
    {
        settings.web_search_open_mode = value;
    }
    if let Some(value) = obj.get("web_searches").and_then(parse_web_searches) {
        settings.web_searches = value;
    }

    settings.viewer_spad_ram_ratio_percent = settings
        .viewer_spad_ram_ratio_percent
        .clamp(SPAD_RAM_RATIO_MIN_PERCENT, SPAD_RAM_RATIO_MAX_PERCENT);
    settings.sanitize_web_searches();

    Some(settings)
}

fn settings_root_is_supported(value: &serde_json::Value) -> bool {
    value
        .as_object()
        .and_then(|object| object.get("schema_version"))
        .and_then(serde_json::Value::as_u64)
        .is_some_and(|version| matches!(version, 1 | 2))
}

fn settings_field_is_valid(key: &str, value: &serde_json::Value) -> bool {
    match key {
        "theme_name" => value
            .as_str()
            .is_some_and(|name| SUPPORTED_THEME_NAMES.contains(&name)),
        "thumb_display_w"
        | "viewer_l1_vram_cache_max_mb"
        | "viewer_rgba_cache_max_mb"
        | "viewer_background_worker_count"
        | "viewer_spad_ram_ratio_percent"
        | "library_wheel_speed"
        | "library_hud_font_level" => is_u16(value),
        "ui_language" => parse_ui_language(value).is_some(),
        "viewer_quality" => parse_viewer_quality(value).is_some(),
        "viewer_danger_zone_enabled"
        | "folder_book_open_as_viewer"
        | "resume_from_last_reading_position"
        | "viewer_show_operation_help"
        | "open_rebuilt_cbz_in_new_viewer" => value.is_boolean(),
        "viewer_open_mode" => parse_viewer_open_mode(value).is_some(),
        "reading_direction" => parse_reading_direction(value).is_some(),
        "library_hud_mode" => parse_library_hud_mode(value).is_some(),
        "library_view_mode" => parse_library_view_mode(value).is_some(),
        "library_hud_style" => parse_library_hud_style(value).is_some(),
        "library_card_selection_style" => parse_library_card_selection_style(value).is_some(),
        "external_tools" => value.as_array().is_some_and(|items| {
            items.iter().all(|item| {
                json_object_has_only_fields(item, EXTERNAL_TOOL_FIELDS)
                    && serde_json::from_value::<ExternalTool>(item.clone()).is_ok()
            })
        }),
        "web_search_browser" => parse_web_search_browser(value).is_some(),
        "web_search_open_mode" => parse_web_search_open_mode(value).is_some(),
        "web_searches" => value.as_array().is_some_and(|items| {
            items.iter().all(|item| {
                json_object_has_only_fields(item, WEB_SEARCH_FIELDS)
                    && serde_json::from_value::<crate::domain::app_settings::WebSearchEntry>(
                        item.clone(),
                    )
                    .is_ok()
            })
        }),
        _ => false,
    }
}

fn settings_decode_diagnostics(value: &serde_json::Value) -> SettingsDecodeDiagnostics {
    let mut diagnostics = SettingsDecodeDiagnostics::default();
    let Some(object) = value.as_object() else {
        return diagnostics;
    };

    for (key, field_value) in object {
        if !APP_SETTINGS_FIELDS.contains(&key.as_str()) {
            diagnostics.unknown_fields += 1;
            continue;
        }
        if key == "schema_version" {
            continue;
        }

        match key.as_str() {
            "external_tools" => {
                let Some(items) = field_value.as_array() else {
                    diagnostics.invalid_fields.push("external_tools");
                    continue;
                };
                let mut seen_shortcuts = std::collections::HashSet::new();
                let mut retained_entries = 0;
                for item in items {
                    if let Some(item_object) = item.as_object() {
                        diagnostics.unknown_external_tool_fields += item_object
                            .keys()
                            .filter(|key| !EXTERNAL_TOOL_FIELDS.contains(&key.as_str()))
                            .count();
                    }
                    match serde_json::from_value::<ExternalTool>(item.clone()) {
                        Ok(tool)
                            if seen_shortcuts.insert(tool.shortcut)
                                && retained_entries < EXTERNAL_TOOLS_MAX =>
                        {
                            retained_entries += 1;
                        }
                        Ok(_) => diagnostics.discarded_external_tool_entries += 1,
                        Err(_) => diagnostics.invalid_external_tool_entries += 1,
                    }
                }
            }
            "web_searches" => {
                let Some(items) = field_value.as_array() else {
                    diagnostics.invalid_fields.push("web_searches");
                    continue;
                };
                let mut valid_entries = 0;
                for item in items {
                    if let Some(item_object) = item.as_object() {
                        diagnostics.unknown_web_search_fields += item_object
                            .keys()
                            .filter(|key| !WEB_SEARCH_FIELDS.contains(&key.as_str()))
                            .count();
                    }
                    match serde_json::from_value::<crate::domain::app_settings::WebSearchEntry>(
                        item.clone(),
                    ) {
                        Ok(_) if valid_entries < WEB_SEARCHES_MAX => valid_entries += 1,
                        Ok(_) => diagnostics.discarded_web_search_entries += 1,
                        Err(_) => diagnostics.invalid_web_search_entries += 1,
                    }
                }
            }
            _ if !settings_field_is_valid(key, field_value) => {
                if let Some(field) = APP_SETTINGS_FIELDS
                    .iter()
                    .copied()
                    .find(|field| *field == key.as_str())
                {
                    diagnostics.invalid_fields.push(field);
                }
            }
            _ => {}
        }
    }

    diagnostics
}

fn json_object_has_only_fields(value: &serde_json::Value, fields: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|object| object.keys().all(|key| fields.contains(&key.as_str())))
}

fn is_u16(value: &serde_json::Value) -> bool {
    value.as_u64().is_some_and(|raw| u16::try_from(raw).is_ok())
}

fn parse_u16(value: &serde_json::Value) -> Option<u16> {
    value.as_u64().and_then(|raw| u16::try_from(raw).ok())
}

fn parse_spad_ram_ratio_percent(value: &serde_json::Value) -> Option<u8> {
    parse_u16(value).map(|raw| raw.min(u8::MAX as u16) as u8)
}

fn parse_ui_language(value: &serde_json::Value) -> Option<UiLanguage> {
    UiLanguage::from_code(value.as_str()?)
}

fn parse_viewer_quality(value: &serde_json::Value) -> Option<ViewerQuality> {
    match value.as_str()? {
        "speed" => Some(ViewerQuality::Speed),
        "balanced" => Some(ViewerQuality::Balanced),
        "quality" => Some(ViewerQuality::Quality),
        "original" => Some(ViewerQuality::Original),
        _ => None,
    }
}

fn parse_viewer_open_mode(value: &serde_json::Value) -> Option<ViewerOpenMode> {
    match value.as_str()? {
        "windowed" => Some(ViewerOpenMode::Windowed),
        "fullscreen" => Some(ViewerOpenMode::Fullscreen),
        _ => None,
    }
}

fn parse_web_search_browser(value: &serde_json::Value) -> Option<WebSearchBrowser> {
    match value.as_str()? {
        "chrome" => Some(WebSearchBrowser::Chrome),
        "edge" => Some(WebSearchBrowser::Edge),
        "firefox" => Some(WebSearchBrowser::Firefox),
        _ => None,
    }
}

fn parse_web_search_open_mode(value: &serde_json::Value) -> Option<WebSearchOpenMode> {
    match value.as_str()? {
        "tab" => Some(WebSearchOpenMode::Tab),
        "new_window" => Some(WebSearchOpenMode::NewWindow),
        _ => None,
    }
}

fn parse_reading_direction(value: &serde_json::Value) -> Option<ReadingDirection> {
    match value.as_str()? {
        "right_to_left" => Some(ReadingDirection::RightToLeft),
        "left_to_right" => Some(ReadingDirection::LeftToRight),
        _ => None,
    }
}

fn parse_library_hud_mode(value: &serde_json::Value) -> Option<LibraryHudMode> {
    match value.as_str()? {
        "off" => Some(LibraryHudMode::Off),
        "on" => Some(LibraryHudMode::On),
        _ => None,
    }
}

fn parse_library_view_mode(value: &serde_json::Value) -> Option<LibraryViewMode> {
    match value.as_str()? {
        "cards_hud_on" => Some(LibraryViewMode::CardsHudOn),
        "cards_hud_off" => Some(LibraryViewMode::CardsHudOff),
        "details" => Some(LibraryViewMode::Details),
        _ => None,
    }
}

fn parse_library_hud_style(value: &serde_json::Value) -> Option<LibraryHudStyle> {
    parse_library_hud_style_name(value.as_str()?)
}

fn parse_library_hud_style_name(value: &str) -> Option<LibraryHudStyle> {
    match value {
        "default" => Some(LibraryHudStyle::Default),
        "white" => Some(LibraryHudStyle::White),
        "blue" => Some(LibraryHudStyle::Blue),
        "high_contrast" => Some(LibraryHudStyle::HighContrast),
        "amber" => Some(LibraryHudStyle::Amber),
        "rose" => Some(LibraryHudStyle::Rose),
        "violet" => Some(LibraryHudStyle::Violet),
        _ => None,
    }
}

fn parse_library_card_selection_style(
    value: &serde_json::Value,
) -> Option<LibraryCardSelectionStyle> {
    match value.as_str()? {
        "default" => Some(LibraryCardSelectionStyle::Default),
        "violet" => Some(LibraryCardSelectionStyle::Violet),
        "amber" => Some(LibraryCardSelectionStyle::Amber),
        "rose" => Some(LibraryCardSelectionStyle::Rose),
        "high_contrast" => Some(LibraryCardSelectionStyle::HighContrast),
        _ => None,
    }
}

fn parse_external_tools(value: &serde_json::Value) -> Option<Vec<ExternalTool>> {
    let items = value.as_array()?;
    let mut tools = Vec::with_capacity(items.len());
    for item in items {
        if let Ok(tool) = serde_json::from_value::<ExternalTool>(item.clone()) {
            tools.push(tool);
        }
    }
    Some(tools)
}

fn parse_web_searches(
    value: &serde_json::Value,
) -> Option<Vec<crate::domain::app_settings::WebSearchEntry>> {
    let items = value.as_array()?;
    let mut searches = Vec::with_capacity(items.len());
    for item in items {
        if let Ok(search) = serde_json::from_value(item.clone()) {
            searches.push(search);
        }
    }
    Some(searches)
}
