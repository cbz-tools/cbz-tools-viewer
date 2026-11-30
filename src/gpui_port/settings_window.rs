//! Original AppSettings controls ported to GPUI.
//! Persistence, normalization and performance ranges use the shared
//! AppSettings and PerformanceResources implementation.
use crate::{
    domain::{
        app_settings::{
            AppSettings, EXTERNAL_TOOLS_MAX, ExternalTool, ExternalToolShortcut,
            LIBRARY_HUD_FONT_LEVEL_MAX, LIBRARY_HUD_FONT_LEVEL_MIN, LIBRARY_WHEEL_SPEED_MAX,
            LIBRARY_WHEEL_SPEED_MIN, LibraryCardSelectionStyle, LibraryHudStyle,
            ReadingDirection as ReadingDirectionValue, THUMB_DISPLAY_DEFAULT, THUMB_DISPLAY_MAX,
            THUMB_DISPLAY_MIN, THUMB_DISPLAY_STEP, UiLanguage, ViewerQuality as ViewerQualityValue,
            WEB_SEARCHES_MAX, WebSearchBrowser, WebSearchEntry, WebSearchOpenMode,
        },
        performance::{
            PERFORMANCE_CACHE_MIN_MIB, PerformanceResources, SPAD_RAM_RATIO_MAX_PERCENT,
            SPAD_RAM_RATIO_MIN_PERCENT,
        },
    },
    gpui_port::i18n::{TextKey, tr},
    infra::{system_resources::detect_pc_resources, web_search},
};
use gpui_kit::assets::IconName as AssetIconName;
use gpui_kit::base::{Disableable, InteractiveElementExt as _};
use gpui_kit::component::{
    FocusableExt as _, Icon,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    input::{Input, InputEvent, InputState, NumberInput},
    menu::{DropdownMenu, PopupMenuItem},
    scroll::{Scrollbar, ScrollbarMode},
    slider::{Slider, SliderEvent, SliderState, SliderValue},
};
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext, AsyncApp, Context, Div, Entity, FocusHandle,
    Focusable, InteractiveElement, IntoElement, ParentElement, Render, ScrollHandle,
    StatefulInteractiveElement, Styled, Subscription, TitlebarOptions, WeakEntity, Window,
    WindowBounds, WindowOptions, application, div, point, px, rgba, size,
};
use std::sync::atomic::{AtomicU8, Ordering};

#[path = "settings_window/tabs.rs"]
mod tabs;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Setting {
    Language,
    Theme,
    ViewerQuality,
    ReadingDirection,
    L1Cache,
    L2Cache,
    WorkerCount,
    DangerZone,
    SpadRatio,
    HudStyle,
    SelectionStyle,
    WheelSpeed,
    HudFont,
    ThumbnailWidth,
    FolderAsViewer,
    ResumePage,
    OperationHelp,
    OpenRebuilt,
    Browser,
    BrowserOpenMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsTab {
    Appearance,
    Library,
    Viewer,
    Performance,
    ExternalTools,
    WebSearch,
}

static LAST_SETTINGS_TAB: AtomicU8 = AtomicU8::new(0);

impl SettingsTab {
    fn from_process_index(index: u8) -> Self {
        Self::ALL
            .get(index as usize)
            .copied()
            .unwrap_or(Self::Appearance)
    }

    fn process_index(self) -> u8 {
        Self::ALL
            .iter()
            .position(|tab| *tab == self)
            .unwrap_or_default() as u8
    }
}

impl SettingsTab {
    const ALL: [Self; 6] = [
        Self::Appearance,
        Self::Library,
        Self::Viewer,
        Self::Performance,
        Self::ExternalTools,
        Self::WebSearch,
    ];

    fn label(self, language: UiLanguage) -> &'static str {
        match self {
            Self::Appearance => match language {
                UiLanguage::English => "Appearance",
                UiLanguage::Japanese => "外観",
            },
            Self::Library => tr(language, TextKey::Library),
            Self::Viewer => tr(language, TextKey::ViewerTab),
            Self::Performance => tr(language, TextKey::Performance),
            Self::ExternalTools => tr(language, TextKey::ExternalTools),
            Self::WebSearch => tr(language, TextKey::WebSearch),
        }
    }

    fn icon(self) -> AssetIconName {
        match self {
            Self::Appearance => AssetIconName::Settings,
            Self::Library => AssetIconName::FolderOpen,
            Self::Viewer => AssetIconName::BookOpen,
            Self::Performance => AssetIconName::RefreshCw,
            Self::ExternalTools => AssetIconName::PanelLeft,
            Self::WebSearch => AssetIconName::Search,
        }
    }
}

fn bool_label(language: UiLanguage, value: bool) -> &'static str {
    match (language, value) {
        (UiLanguage::Japanese, true) => "オン",
        (UiLanguage::Japanese, false) => "オフ",
        (_, true) => "On",
        (_, false) => "Off",
    }
}

fn viewer_quality_label(language: UiLanguage, quality: ViewerQualityValue) -> &'static str {
    match quality {
        ViewerQualityValue::Speed => tr(language, TextKey::QualitySpeed),
        ViewerQualityValue::Balanced => tr(language, TextKey::QualityBalanced),
        ViewerQualityValue::Quality => tr(language, TextKey::QualityQuality),
        ViewerQualityValue::Original => tr(language, TextKey::QualityOriginal),
    }
}

fn hud_style_label(language: UiLanguage, style: LibraryHudStyle) -> &'static str {
    match style {
        LibraryHudStyle::Default => tr(language, TextKey::HudStyleDefault),
        LibraryHudStyle::White => tr(language, TextKey::HudStyleWhite),
        LibraryHudStyle::Blue => tr(language, TextKey::HudStyleBlue),
        LibraryHudStyle::HighContrast => tr(language, TextKey::HudStyleHighContrast),
        LibraryHudStyle::Amber => tr(language, TextKey::HudStyleAmber),
        LibraryHudStyle::Rose => tr(language, TextKey::HudStyleRose),
        LibraryHudStyle::Violet => tr(language, TextKey::HudStyleViolet),
    }
}

fn selection_style_label(language: UiLanguage, style: LibraryCardSelectionStyle) -> &'static str {
    match style {
        LibraryCardSelectionStyle::Default => tr(language, TextKey::StandardLabel),
        LibraryCardSelectionStyle::Violet => tr(language, TextKey::CardSelectionStyleViolet),
        LibraryCardSelectionStyle::Amber => tr(language, TextKey::CardSelectionStyleAmber),
        LibraryCardSelectionStyle::Rose => tr(language, TextKey::CardSelectionStyleRose),
        LibraryCardSelectionStyle::HighContrast => {
            tr(language, TextKey::CardSelectionStyleHighContrast)
        }
    }
}

fn pad_editor_slots(settings: &mut AppSettings) {
    settings
        .web_searches
        .resize_with(WEB_SEARCHES_MAX, WebSearchEntry::default);
    settings.web_searches.truncate(WEB_SEARCHES_MAX);
    while settings.external_tools.len() < EXTERNAL_TOOLS_MAX {
        let Some(shortcut) =
            AppSettings::next_available_external_tool_shortcut(&settings.external_tools)
        else {
            break;
        };
        settings.external_tools.push(ExternalTool {
            name: String::new(),
            executable: String::new(),
            args: "\"{path}\"".into(),
            shortcut,
            background: true,
        });
    }
    settings.external_tools.truncate(EXTERNAL_TOOLS_MAX);
}

#[derive(Clone)]
struct WebEditor {
    display: Entity<InputState>,
    url: Entity<InputState>,
}
#[derive(Clone)]
struct ToolEditor {
    name: Entity<InputState>,
    executable: Entity<InputState>,
    args: Entity<InputState>,
    shortcut: ExternalToolShortcut,
    background: bool,
}

pub struct SettingsWindow {
    window_handle: AnyWindowHandle,
    base_settings: AppSettings,
    settings: AppSettings,
    resources: PerformanceResources,
    available_web_search_browsers: Vec<WebSearchBrowser>,
    web_editors: Vec<WebEditor>,
    tool_editors: Vec<ToolEditor>,
    library: Option<WeakEntity<super::window::LibraryWindow>>,
    active_tab: SettingsTab,
    scroll_reset_generation: u64,
    content_scroll: ScrollHandle,
    settings_focus_scope: FocusHandle,
    settings_return_focus: Option<FocusHandle>,
    status: String,
    recovery_available: bool,
    cache_size_mb: f32,
    clear_cache_dialog_open: bool,
    clear_cache_error_open: bool,
    clear_cache_choice: bool,
    clear_cache_focus_scope: FocusHandle,
    clear_cache_confirm_focus: FocusHandle,
    clear_cache_cancel_focus: FocusHandle,
    clear_cache_close_focus: FocusHandle,
    clear_cache_return_focus: Option<FocusHandle>,
    clear_cache_error_focus: FocusHandle,
    clear_cache_error_action_focus: FocusHandle,
    modal_position: Option<(f32, f32)>,
    drag_origin: Option<(f32, f32, f32, f32)>,
    library_number_drag_origin: Option<(Setting, f32, u16)>,
    thumb_width_slider: Entity<SliderState>,
    wheel_speed_slider: Entity<SliderState>,
    hud_font_slider: Entity<SliderState>,
    danger_l1_input: Entity<InputState>,
    danger_l2_input: Entity<InputState>,
    danger_workers_input: Entity<InputState>,
    danger_spad_input: Entity<InputState>,
    thumb_width_input: Entity<InputState>,
    wheel_speed_input: Entity<InputState>,
    hud_font_input: Entity<InputState>,
    input_subscriptions: Vec<Subscription>,
}

pub(super) fn merge_settings_edits(
    base: &AppSettings,
    edited: &AppSettings,
    latest: &mut AppSettings,
) {
    macro_rules! merge_fields {
        ($($field:ident),+ $(,)?) => {
            $(
                if edited.$field != base.$field {
                    latest.$field = edited.$field.clone();
                }
            )+
        };
    }
    merge_fields!(
        thumb_display_w,
        ui_language,
        theme_name,
        viewer_quality,
        viewer_l1_vram_cache_max_mb,
        viewer_rgba_cache_max_mb,
        viewer_background_worker_count,
        viewer_danger_zone_enabled,
        viewer_spad_ram_ratio_percent,
        viewer_open_mode,
        reading_direction,
        library_hud_mode,
        library_hud_style,
        library_card_selection_style,
        library_wheel_speed,
        library_hud_font_level,
        folder_book_open_as_viewer,
        resume_from_last_reading_position,
        viewer_show_operation_help,
        open_rebuilt_cbz_in_new_viewer,
        web_search_browser,
        web_search_open_mode,
    );

    for index in 0..base.web_searches.len().max(edited.web_searches.len()) {
        let Some(edited_entry) = edited.web_searches.get(index) else {
            continue;
        };
        let Some(base_entry) = base.web_searches.get(index) else {
            while latest.web_searches.len() <= index {
                latest.web_searches.push(WebSearchEntry::default());
            }
            latest.web_searches[index] = edited_entry.clone();
            continue;
        };
        if edited_entry.display != base_entry.display || edited_entry.link != base_entry.link {
            while latest.web_searches.len() <= index {
                latest.web_searches.push(WebSearchEntry::default());
            }
            if edited_entry.display != base_entry.display {
                latest.web_searches[index]
                    .display
                    .clone_from(&edited_entry.display);
            }
            if edited_entry.link != base_entry.link {
                latest.web_searches[index]
                    .link
                    .clone_from(&edited_entry.link);
            }
        }
    }

    for index in 0..base.external_tools.len().max(edited.external_tools.len()) {
        let Some(edited_tool) = edited.external_tools.get(index) else {
            continue;
        };
        let Some(base_tool) = base.external_tools.get(index) else {
            while latest.external_tools.len() <= index {
                let next_index = latest.external_tools.len();
                let next = base
                    .external_tools
                    .get(next_index)
                    .or_else(|| edited.external_tools.get(next_index));
                let Some(next) = next else {
                    break;
                };
                latest.external_tools.push(next.clone());
            }
            if latest.external_tools.len() > index {
                latest.external_tools[index] = edited_tool.clone();
            }
            continue;
        };
        let any_change = edited_tool.name != base_tool.name
            || edited_tool.executable != base_tool.executable
            || edited_tool.args != base_tool.args
            || edited_tool.shortcut != base_tool.shortcut
            || edited_tool.background != base_tool.background;
        if !any_change {
            continue;
        }
        while latest.external_tools.len() <= index {
            let next_index = latest.external_tools.len();
            let next = base
                .external_tools
                .get(next_index)
                .or_else(|| edited.external_tools.get(next_index));
            let Some(next) = next else {
                break;
            };
            latest.external_tools.push(next.clone());
        }
        let Some(latest_tool) = latest.external_tools.get_mut(index) else {
            continue;
        };
        if edited_tool.name != base_tool.name {
            latest_tool.name.clone_from(&edited_tool.name);
        }
        if edited_tool.executable != base_tool.executable {
            latest_tool.executable.clone_from(&edited_tool.executable);
        }
        if edited_tool.args != base_tool.args {
            latest_tool.args.clone_from(&edited_tool.args);
        }
        if edited_tool.shortcut != base_tool.shortcut {
            latest_tool.shortcut = edited_tool.shortcut;
        }
        if edited_tool.background != base_tool.background {
            latest_tool.background = edited_tool.background;
        }
    }
}

impl SettingsWindow {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        library: Option<WeakEntity<super::window::LibraryWindow>>,
        settings_return_focus: Option<FocusHandle>,
    ) -> Self {
        let settings_focus_scope = cx.focus_handle();
        let resources = detect_pc_resources();
        let mut settings = AppSettings::load_with_resources(&resources);
        pad_editor_slots(&mut settings);
        let available_web_search_browsers = web_search::available_browsers();
        let base_settings = settings.clone();
        let web_slots = settings.web_searches.clone();
        let tool_slots = settings.external_tools.clone();
        let web_editors = web_slots
            .iter()
            .map(|item| WebEditor {
                display: cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(tr(settings.ui_language, TextKey::DisplayLabel))
                        .default_value(item.display.clone())
                }),
                url: cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(tr(settings.ui_language, TextKey::WebSearchLinkPlaceholder))
                        .default_value(item.link.clone())
                }),
            })
            .collect();
        let tool_editors = tool_slots
            .iter()
            .map(|tool| ToolEditor {
                name: cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(format!(
                            "{}: {}",
                            tr(settings.ui_language, TextKey::Example),
                            tr(settings.ui_language, TextKey::Optimizer)
                        ))
                        .default_value(tool.name.clone())
                }),
                executable: cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(format!(
                            "{}: cbz-opt.exe",
                            tr(settings.ui_language, TextKey::Example)
                        ))
                        .default_value(tool.executable.clone())
                }),
                args: cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(format!(
                            "{}: \"{{path}}\"",
                            tr(settings.ui_language, TextKey::Example)
                        ))
                        .default_value(tool.args.clone())
                }),
                shortcut: tool.shortcut,
                background: tool.background,
            })
            .collect();
        let thumb_width_slider = cx.new(|_| {
            SliderState::new()
                .max(THUMB_DISPLAY_MAX as f32)
                .min(THUMB_DISPLAY_MIN as f32)
                .step(THUMB_DISPLAY_STEP as f32)
                .default_value(settings.clamped_display_w() as f32)
        });
        let wheel_speed_slider = cx.new(|_| {
            SliderState::new()
                .max(LIBRARY_WHEEL_SPEED_MAX as f32)
                .min(LIBRARY_WHEEL_SPEED_MIN as f32)
                .step(1.)
                .default_value(settings.clamped_library_wheel_speed() as f32)
        });
        let hud_font_slider = cx.new(|_| {
            SliderState::new()
                .max(LIBRARY_HUD_FONT_LEVEL_MAX as f32)
                .min(LIBRARY_HUD_FONT_LEVEL_MIN as f32)
                .step(1.)
                .default_value(settings.clamped_library_hud_font_level() as f32)
        });
        let thumb_width_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(settings.clamped_display_w().to_string())
                .validate(|value, _| {
                    value.is_empty() || value.chars().all(|ch| ch.is_ascii_digit())
                })
                .min(THUMB_DISPLAY_MIN as f64)
                .max(THUMB_DISPLAY_MAX as f64)
                .step(THUMB_DISPLAY_STEP as f64)
        });
        let wheel_speed_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(settings.clamped_library_wheel_speed().to_string())
                .validate(|value, _| {
                    value.is_empty() || value.chars().all(|ch| ch.is_ascii_digit())
                })
                .min(LIBRARY_WHEEL_SPEED_MIN as f64)
                .max(LIBRARY_WHEEL_SPEED_MAX as f64)
                .step(1.)
        });
        let hud_font_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(settings.clamped_library_hud_font_level().to_string())
                .validate(|value, _| {
                    value.is_empty() || value.chars().all(|ch| ch.is_ascii_digit())
                })
                .min(LIBRARY_HUD_FONT_LEVEL_MIN as f64)
                .max(LIBRARY_HUD_FONT_LEVEL_MAX as f64)
                .step(1.)
        });
        let danger_l1_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(settings.viewer_l1_vram_cache_max_mb.to_string())
                .validate(|value, _| {
                    value.is_empty() || value.chars().all(|ch| ch.is_ascii_digit())
                })
                .min(PERFORMANCE_CACHE_MIN_MIB as f64)
                .max(resources.l1_danger_upper_mib() as f64)
                .step(1.)
        });
        let danger_l2_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(settings.viewer_rgba_cache_max_mb.to_string())
                .validate(|value, _| {
                    value.is_empty() || value.chars().all(|ch| ch.is_ascii_digit())
                })
                .min(PERFORMANCE_CACHE_MIN_MIB as f64)
                .max(resources.l2_danger_upper_mib() as f64)
                .step(1.)
        });
        let danger_workers_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(settings.viewer_background_worker_count.to_string())
                .validate(|value, _| {
                    value.is_empty() || value.chars().all(|ch| ch.is_ascii_digit())
                })
                .min(1.)
                .max(resources.bg_danger_upper_workers() as f64)
                .step(1.)
        });
        let danger_spad_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(settings.viewer_spad_ram_ratio_percent.to_string())
                .validate(|value, _| {
                    value.is_empty() || value.chars().all(|ch| ch.is_ascii_digit())
                })
                .min(SPAD_RAM_RATIO_MIN_PERCENT as f64)
                .max(SPAD_RAM_RATIO_MAX_PERCENT as f64)
                .step(1.)
        });
        let mut this = Self {
            window_handle: window.window_handle(),
            base_settings,
            settings,
            resources,
            available_web_search_browsers,
            web_editors,
            tool_editors,
            library,
            active_tab: SettingsTab::from_process_index(LAST_SETTINGS_TAB.load(Ordering::Relaxed)),
            scroll_reset_generation: 0,
            content_scroll: ScrollHandle::new(),
            settings_focus_scope,
            settings_return_focus,
            status: String::new(),
            recovery_available: false,
            cache_size_mb: -1.0,
            clear_cache_dialog_open: false,
            clear_cache_error_open: false,
            clear_cache_choice: true,
            clear_cache_focus_scope: cx.focus_handle(),
            clear_cache_confirm_focus: cx.focus_handle(),
            clear_cache_cancel_focus: cx.focus_handle(),
            clear_cache_close_focus: cx.focus_handle(),
            clear_cache_return_focus: None,
            clear_cache_error_focus: cx.focus_handle(),
            clear_cache_error_action_focus: cx.focus_handle(),
            modal_position: None,
            drag_origin: None,
            library_number_drag_origin: None,
            thumb_width_slider,
            wheel_speed_slider,
            hud_font_slider,
            danger_l1_input,
            danger_l2_input,
            danger_workers_input,
            danger_spad_input,
            thumb_width_input,
            wheel_speed_input,
            hud_font_input,
            input_subscriptions: Vec::new(),
        };
        let inputs = this
            .web_editors
            .iter()
            .flat_map(|editor| [editor.display.clone(), editor.url.clone()])
            .chain(this.tool_editors.iter().flat_map(|editor| {
                [
                    editor.name.clone(),
                    editor.executable.clone(),
                    editor.args.clone(),
                ]
            }))
            .collect::<Vec<_>>();
        this.input_subscriptions = inputs
            .into_iter()
            .map(|input| {
                cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.save_editors(cx);
                    }
                })
            })
            .collect();
        let thumb_width_slider = this.thumb_width_slider.clone();
        this.input_subscriptions.push(cx.subscribe(
            &thumb_width_slider,
            |this, _, event: &SliderEvent, cx| {
                if let SliderEvent::Change(SliderValue::Single(value)) = event {
                    this.settings.thumb_display_w = value
                        .round()
                        .clamp(THUMB_DISPLAY_MIN as f32, THUMB_DISPLAY_MAX as f32)
                        as u16;
                    this.persist_settings_now(cx);
                    this.apply(cx);
                    this.sync_library_number_input(
                        Setting::ThumbnailWidth,
                        this.settings.thumb_display_w,
                        cx,
                    );
                }
            },
        ));
        let wheel_speed_slider = this.wheel_speed_slider.clone();
        this.input_subscriptions.push(cx.subscribe(
            &wheel_speed_slider,
            |this, _, event: &SliderEvent, cx| {
                if let SliderEvent::Change(SliderValue::Single(value)) = event {
                    this.settings.library_wheel_speed = value.round().clamp(
                        LIBRARY_WHEEL_SPEED_MIN as f32,
                        LIBRARY_WHEEL_SPEED_MAX as f32,
                    ) as u16;
                    this.apply(cx);
                    this.sync_library_number_input(
                        Setting::WheelSpeed,
                        this.settings.library_wheel_speed,
                        cx,
                    );
                }
            },
        ));
        let hud_font_slider = this.hud_font_slider.clone();
        this.input_subscriptions.push(cx.subscribe(
            &hud_font_slider,
            |this, _, event: &SliderEvent, cx| {
                if let SliderEvent::Change(SliderValue::Single(value)) = event {
                    this.settings.library_hud_font_level = value.round().clamp(
                        LIBRARY_HUD_FONT_LEVEL_MIN as f32,
                        LIBRARY_HUD_FONT_LEVEL_MAX as f32,
                    ) as u16;
                    this.apply(cx);
                    this.sync_library_number_input(
                        Setting::HudFont,
                        this.settings.library_hud_font_level,
                        cx,
                    );
                }
            },
        ));
        let library_number_inputs = [
            (this.thumb_width_input.clone(), Setting::ThumbnailWidth),
            (this.wheel_speed_input.clone(), Setting::WheelSpeed),
            (this.hud_font_input.clone(), Setting::HudFont),
        ];
        for (input, setting) in library_number_inputs {
            let event_input = input.clone();
            this.input_subscriptions.push(cx.subscribe(
                &input,
                move |this, _, event: &InputEvent, cx| match event {
                    InputEvent::Change => {
                        let value = event_input.read(cx).value().to_string();
                        this.update_library_number(setting, &value, cx);
                    }
                    InputEvent::Blur => {
                        let value = match setting {
                            Setting::ThumbnailWidth => this.settings.thumb_display_w,
                            Setting::WheelSpeed => this.settings.library_wheel_speed,
                            Setting::HudFont => this.settings.library_hud_font_level,
                            _ => return,
                        };
                        this.sync_library_number_input(setting, value, cx);
                    }
                    _ => {}
                },
            ));
        }
        let danger_inputs = [
            (this.danger_l1_input.clone(), Setting::L1Cache),
            (this.danger_l2_input.clone(), Setting::L2Cache),
            (this.danger_workers_input.clone(), Setting::WorkerCount),
            (this.danger_spad_input.clone(), Setting::SpadRatio),
        ];
        for (input, setting) in danger_inputs {
            let event_input = input.clone();
            this.input_subscriptions.push(cx.subscribe(
                &input,
                move |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change)
                        && this.settings.viewer_danger_zone_enabled
                    {
                        let value = event_input.read(cx).value().to_string();
                        this.update_danger_setting(setting, &value, cx);
                    }
                },
            ));
        }
        window.focus(&this.settings_focus_scope, cx);
        if this.library.is_none() {
            let weak = cx.entity().downgrade();
            window.on_window_should_close(cx, move |window, cx| {
                let should_close = weak
                    .update(cx, |this, cx| {
                        this.save_editors(cx);
                        this.save(cx)
                    })
                    .unwrap_or(true);
                if should_close {
                    // Keep WM_CLOSE from letting DefWindowProc destroy the
                    // HWND before GPUI runs its native window teardown.
                    crate::platform::close_window(window, cx);
                }
                false
            });
        }
        this.refresh_cache_size(cx);

        this
    }

    fn refresh_cache_size(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |weak, cx: &mut AsyncApp| {
            let size = cx
                .background_spawn(async { crate::infra::cache::disk_usage_mb() })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.cache_size_mb = size;
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<Self>) -> bool {
        if let Err(error) = self.settings.save_with_resources(&self.resources) {
            self.show_save_error(error, cx);
            return false;
        }
        self.settings = AppSettings::load_with_resources(&self.resources);
        self.base_settings = self.settings.clone();
        self.recovery_available = false;
        self.status = tr(self.settings.ui_language, TextKey::SettingsSaved).into();
        if let Some(library) = self.library.clone() {
            let settings = self.settings.clone();
            let _ = library.update(cx, |this, cx| {
                this.replace_settings_from_settings_window(settings, cx);
            });
        }
        cx.notify();
        true
    }

    fn persist_settings_now(&mut self, cx: &mut Context<Self>) -> bool {
        match self.settings.save_with_resources(&self.resources) {
            Ok(()) => {
                self.recovery_available = false;
                self.status = tr(self.settings.ui_language, TextKey::SettingsSaved).into();
                cx.notify();
                true
            }
            Err(error) => {
                self.show_save_error(error, cx);
                false
            }
        }
    }

    fn show_save_error(&mut self, error: String, cx: &mut Context<Self>) {
        self.status = format!("Failed to save settings: {error}");
        self.recovery_available = AppSettings::settings_file_requires_recovery();
        cx.notify();
    }

    pub(super) fn reconcile_for_library_close(
        &mut self,
        latest: AppSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AppSettings {
        self.apply_external_settings(latest, window, cx)
    }

    pub(super) fn note_library_close_save_failure(
        &mut self,
        error: String,
        cx: &mut Context<Self>,
    ) {
        self.show_save_error(error, cx);
    }

    fn recover_settings(&mut self, cx: &mut Context<Self>) {
        self.collect_editor_values(cx);
        match self
            .settings
            .recover_invalid_settings_with_resources(&self.resources)
        {
            Ok(backup_path) => {
                self.settings = AppSettings::load_with_resources(&self.resources);
                self.base_settings = self.settings.clone();
                self.recovery_available = false;
                self.status = match self.settings.ui_language {
                    UiLanguage::English => format!(
                        "Recovered settings; original backed up to {}",
                        backup_path.display()
                    ),
                    UiLanguage::Japanese => format!(
                        "設定を復旧しました。元ファイルの退避先: {}",
                        backup_path.display()
                    ),
                };
                if let Some(library) = self.library.clone() {
                    let settings = self.settings.clone();
                    let _ = library.update(cx, |this, cx| {
                        this.replace_settings_from_settings_window(settings, cx);
                    });
                }
                cx.notify();
            }
            Err(error) => self.show_save_error(error, cx),
        }
    }

    pub(super) fn apply_external_settings(
        &mut self,
        mut latest: AppSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AppSettings {
        self.collect_editor_values(cx);
        let old_base = self.base_settings.clone();
        let edited = self.settings.clone();
        pad_editor_slots(&mut latest);
        let mut merged = latest.clone();
        merge_settings_edits(&old_base, &edited, &mut merged);
        self.base_settings = latest;
        self.settings = merged;
        let settings = self.settings.clone();
        let language = settings.ui_language;

        for (index, editor) in self.web_editors.iter().enumerate() {
            let Some(item) = settings.web_searches.get(index) else {
                continue;
            };
            editor.display.update(cx, |state, cx| {
                if state.value() != item.display {
                    state.set_value(item.display.clone(), window, cx);
                }
                state.set_placeholder(tr(language, TextKey::DisplayLabel), window, cx);
            });
            editor.url.update(cx, |state, cx| {
                if state.value() != item.link {
                    state.set_value(item.link.clone(), window, cx);
                }
                state.set_placeholder(tr(language, TextKey::WebSearchLinkPlaceholder), window, cx);
            });
        }
        for (index, editor) in self.tool_editors.iter_mut().enumerate() {
            let Some(tool) = settings.external_tools.get(index) else {
                continue;
            };
            editor.shortcut = tool.shortcut;
            editor.background = tool.background;
            editor.name.update(cx, |state, cx| {
                if state.value() != tool.name {
                    state.set_value(tool.name.clone(), window, cx);
                }
                state.set_placeholder(
                    format!(
                        "{}: {}",
                        tr(language, TextKey::Example),
                        tr(language, TextKey::Optimizer)
                    ),
                    window,
                    cx,
                );
            });
            editor.executable.update(cx, |state, cx| {
                if state.value() != tool.executable {
                    state.set_value(tool.executable.clone(), window, cx);
                }
                state.set_placeholder(
                    format!("{}: cbz-opt.exe", tr(language, TextKey::Example)),
                    window,
                    cx,
                );
            });
            editor.args.update(cx, |state, cx| {
                if state.value() != tool.args {
                    state.set_value(tool.args.clone(), window, cx);
                }
                state.set_placeholder(
                    format!("{}: \"{{path}}\"", tr(language, TextKey::Example)),
                    window,
                    cx,
                );
            });
        }

        self.thumb_width_slider.update(cx, |state, cx| {
            state.set_value(settings.thumb_display_w as f32, window, cx);
        });
        self.wheel_speed_slider.update(cx, |state, cx| {
            state.set_value(settings.library_wheel_speed as f32, window, cx);
        });
        self.hud_font_slider.update(cx, |state, cx| {
            state.set_value(settings.library_hud_font_level as f32, window, cx);
        });

        let thumb_input_draft = self
            .thumb_width_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
            && self.thumb_width_input.read(cx).value() != old_base.thumb_display_w.to_string();
        let wheel_input_draft = self
            .wheel_speed_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
            && self.wheel_speed_input.read(cx).value() != old_base.library_wheel_speed.to_string();
        let hud_font_input_draft = self
            .hud_font_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
            && self.hud_font_input.read(cx).value() != old_base.library_hud_font_level.to_string();
        if !thumb_input_draft {
            self.thumb_width_input.update(cx, |state, cx| {
                state.set_value(settings.thumb_display_w.to_string(), window, cx);
            });
        }
        if !wheel_input_draft {
            self.wheel_speed_input.update(cx, |state, cx| {
                state.set_value(settings.library_wheel_speed.to_string(), window, cx);
            });
        }
        if !hud_font_input_draft {
            self.hud_font_input.update(cx, |state, cx| {
                state.set_value(settings.library_hud_font_level.to_string(), window, cx);
            });
        }

        for (input, value, old_value) in [
            (
                &self.danger_l1_input,
                settings.viewer_l1_vram_cache_max_mb,
                old_base.viewer_l1_vram_cache_max_mb,
            ),
            (
                &self.danger_l2_input,
                settings.viewer_rgba_cache_max_mb,
                old_base.viewer_rgba_cache_max_mb,
            ),
            (
                &self.danger_workers_input,
                settings.viewer_background_worker_count,
                old_base.viewer_background_worker_count,
            ),
            (
                &self.danger_spad_input,
                u16::from(settings.viewer_spad_ram_ratio_percent),
                u16::from(old_base.viewer_spad_ram_ratio_percent),
            ),
        ] {
            let has_active_draft = input.read(cx).focus_handle(cx).is_focused(window)
                && input.read(cx).value() != old_value.to_string();
            if !has_active_draft {
                input.update(cx, |state, cx| {
                    state.set_value(value.to_string(), window, cx);
                });
            }
        }
        cx.notify();
        self.settings.clone()
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        if let Some(library) = self.library.clone() {
            let base_settings = self.base_settings.clone();
            let settings = self.settings.clone();
            let _ = library.update(cx, |this, cx| {
                this.apply_settings_from_settings_window(base_settings, settings, cx);
            });
        }
        cx.notify();
    }

    fn update_danger_setting(&mut self, setting: Setting, raw_value: &str, cx: &mut Context<Self>) {
        let Ok(value) = raw_value.parse::<u64>() else {
            return;
        };
        let value = value.min(u64::from(u16::MAX)) as u16;
        match setting {
            Setting::L1Cache => {
                self.settings.viewer_l1_vram_cache_max_mb = value.clamp(
                    PERFORMANCE_CACHE_MIN_MIB,
                    self.resources.l1_danger_upper_mib(),
                )
            }
            Setting::L2Cache => {
                self.settings.viewer_rgba_cache_max_mb = value.clamp(
                    PERFORMANCE_CACHE_MIN_MIB,
                    self.resources.l2_danger_upper_mib(),
                )
            }
            Setting::WorkerCount => {
                self.settings.viewer_background_worker_count =
                    value.clamp(1, self.resources.bg_danger_upper_workers())
            }
            Setting::SpadRatio => {
                self.settings.viewer_spad_ram_ratio_percent = value.clamp(
                    SPAD_RAM_RATIO_MIN_PERCENT.into(),
                    SPAD_RAM_RATIO_MAX_PERCENT.into(),
                ) as u8
            }
            _ => return,
        }
        self.apply(cx);
    }

    fn update_library_number(&mut self, setting: Setting, raw_value: &str, cx: &mut Context<Self>) {
        let Ok(value) = raw_value.parse::<u64>() else {
            return;
        };
        let value = value.min(u64::from(u16::MAX)) as u16;
        let width_changed = setting == Setting::ThumbnailWidth;
        match setting {
            Setting::ThumbnailWidth => {
                let rounded = value.saturating_add(THUMB_DISPLAY_STEP / 2) / THUMB_DISPLAY_STEP
                    * THUMB_DISPLAY_STEP;
                self.settings.thumb_display_w = rounded.clamp(THUMB_DISPLAY_MIN, THUMB_DISPLAY_MAX);
            }
            Setting::WheelSpeed => {
                self.settings.library_wheel_speed =
                    value.clamp(LIBRARY_WHEEL_SPEED_MIN, LIBRARY_WHEEL_SPEED_MAX)
            }
            Setting::HudFont => {
                self.settings.library_hud_font_level =
                    value.clamp(LIBRARY_HUD_FONT_LEVEL_MIN, LIBRARY_HUD_FONT_LEVEL_MAX)
            }
            _ => return,
        }
        let normalized = match setting {
            Setting::ThumbnailWidth => self.settings.thumb_display_w,
            Setting::WheelSpeed => self.settings.library_wheel_speed,
            Setting::HudFont => self.settings.library_hud_font_level,
            _ => unreachable!(),
        };
        if width_changed {
            self.persist_settings_now(cx);
        }
        self.apply(cx);
        self.sync_library_slider(setting, normalized, cx);
    }

    fn sync_library_slider(&self, setting: Setting, value: u16, cx: &mut Context<Self>) {
        let Some(slider) = (match setting {
            Setting::ThumbnailWidth => Some(self.thumb_width_slider.clone()),
            Setting::WheelSpeed => Some(self.wheel_speed_slider.clone()),
            Setting::HudFont => Some(self.hud_font_slider.clone()),
            _ => None,
        }) else {
            return;
        };
        let window_handle = self.window_handle;
        cx.spawn(async move |_: WeakEntity<Self>, cx: &mut AsyncApp| {
            let _ = cx.update_window(window_handle, |_, window, cx| {
                slider.update(cx, |state, cx| state.set_value(value as f32, window, cx));
            });
        })
        .detach();
    }

    fn sync_library_number_input(&self, setting: Setting, value: u16, cx: &mut Context<Self>) {
        let Some(input) = (match setting {
            Setting::ThumbnailWidth => Some(self.thumb_width_input.clone()),
            Setting::WheelSpeed => Some(self.wheel_speed_input.clone()),
            Setting::HudFont => Some(self.hud_font_input.clone()),
            _ => None,
        }) else {
            return;
        };
        let window_handle = self.window_handle;
        cx.spawn(async move |_: WeakEntity<Self>, cx: &mut AsyncApp| {
            let _ = cx.update_window(window_handle, |_, window, cx| {
                input.update(cx, |state, cx| {
                    let was_focused = state.focus_handle(cx).is_focused(window);
                    let cursor_position = state.cursor_position();
                    state.set_value(value.to_string(), window, cx);
                    if was_focused {
                        state.set_cursor_position(cursor_position, window, cx);
                    }
                });
            });
        })
        .detach();
    }

    fn library_setting_range(&self, setting: Setting) -> Option<(u16, u16, u16)> {
        match setting {
            Setting::ThumbnailWidth => {
                Some((THUMB_DISPLAY_MIN, THUMB_DISPLAY_MAX, THUMB_DISPLAY_STEP))
            }
            Setting::WheelSpeed => Some((LIBRARY_WHEEL_SPEED_MIN, LIBRARY_WHEEL_SPEED_MAX, 1)),
            Setting::HudFont => Some((LIBRARY_HUD_FONT_LEVEL_MIN, LIBRARY_HUD_FONT_LEVEL_MAX, 1)),
            _ => None,
        }
    }

    fn library_setting_value(&self, setting: Setting) -> Option<u16> {
        match setting {
            Setting::ThumbnailWidth => Some(self.settings.clamped_display_w()),
            Setting::WheelSpeed => Some(self.settings.clamped_library_wheel_speed()),
            Setting::HudFont => Some(self.settings.clamped_library_hud_font_level()),
            _ => None,
        }
    }

    fn request_clear_cache(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_cache_dialog_open = true;
        self.clear_cache_choice = true;
        self.clear_cache_return_focus = window.focused(cx);
        window.focus(&self.clear_cache_confirm_focus, cx);
        cx.notify();
    }

    fn close_clear_cache_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_cache_dialog_open = false;
        self.restore_clear_cache_focus(window, cx);
        cx.notify();
    }

    fn dismiss_clear_cache_error(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_cache_error_open = false;
        self.restore_clear_cache_focus(window, cx);
        cx.notify();
    }

    fn restore_clear_cache_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = self.clear_cache_return_focus.take() {
            window.focus(&focus, cx);
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_editors(cx);
        if !self.save(cx) {
            return;
        }
        self.clear_cache_dialog_open = false;
        if let Some(library) = self.library.clone() {
            let return_focus = self.settings_return_focus.take();
            let _ = library.update(cx, |this, cx| {
                this.settings_panel = None;
                cx.notify();
            });
            if let Some(focus) = return_focus {
                window.focus(&focus, cx);
            }
        } else {
            crate::platform::close_window(window, cx);
        }
    }

    fn perform_clear_cache(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_cache_dialog_open = false;
        if let Some(library) = self.library.clone() {
            match library.update(cx, |this, cx| this.clear_caches(cx)) {
                Ok(Ok(cleared)) => {
                    if cleared {
                        self.cache_size_mb = 0.0;
                    }
                }
                Ok(Err(())) => self.clear_cache_error_open = true,
                Err(_) => {
                    self.clear_cache_error_open = true;
                }
            }
        } else {
            match crate::infra::cache::clear_all_disk_caches() {
                Ok(cleared) => {
                    if cleared {
                        self.cache_size_mb = 0.0;
                    }
                }
                Err(()) => self.clear_cache_error_open = true,
            }
        }
        if !self.clear_cache_error_open {
            self.restore_clear_cache_focus(window, cx);
        }
        cx.notify();
    }

    fn change(&mut self, setting: Setting, cx: &mut Context<Self>) {
        use crate::domain::app_settings::{
            ReadingDirection as Direction, ViewerQuality as QualityProfile,
        };
        use Setting::*;
        match setting {
            Theme => return,
            Language => {
                self.settings.ui_language = match self.settings.ui_language {
                    UiLanguage::English => UiLanguage::Japanese,
                    UiLanguage::Japanese => UiLanguage::English,
                }
            }
            ViewerQuality => {
                self.settings.viewer_quality = match self.settings.viewer_quality {
                    QualityProfile::Speed => QualityProfile::Balanced,
                    QualityProfile::Balanced => QualityProfile::Quality,
                    QualityProfile::Quality => QualityProfile::Original,
                    QualityProfile::Original => QualityProfile::Speed,
                }
            }
            ReadingDirection => {
                self.settings.reading_direction = match self.settings.reading_direction {
                    Direction::LeftToRight => Direction::RightToLeft,
                    Direction::RightToLeft => Direction::LeftToRight,
                }
            }
            L1Cache | L2Cache | WorkerCount | SpadRatio => return,
            DangerZone => {
                self.settings.viewer_danger_zone_enabled = !self.settings.viewer_danger_zone_enabled
            }
            HudStyle => {
                let list = LibraryHudStyle::all();
                let index = list
                    .iter()
                    .position(|v| *v == self.settings.library_hud_style)
                    .unwrap_or(0);
                self.settings.library_hud_style = list[(index + 1) % list.len()];
            }
            SelectionStyle => {
                let list = LibraryCardSelectionStyle::all();
                let index = list
                    .iter()
                    .position(|v| *v == self.settings.library_card_selection_style)
                    .unwrap_or(0);
                self.settings.library_card_selection_style = list[(index + 1) % list.len()];
            }
            WheelSpeed => {
                self.settings.library_wheel_speed =
                    if self.settings.library_wheel_speed >= LIBRARY_WHEEL_SPEED_MAX {
                        LIBRARY_WHEEL_SPEED_MIN
                    } else {
                        self.settings.library_wheel_speed + 1
                    }
            }
            HudFont => {
                self.settings.library_hud_font_level =
                    if self.settings.library_hud_font_level >= LIBRARY_HUD_FONT_LEVEL_MAX {
                        LIBRARY_HUD_FONT_LEVEL_MIN
                    } else {
                        self.settings.library_hud_font_level + 1
                    }
            }
            ThumbnailWidth => {
                self.settings.thumb_display_w =
                    if self.settings.thumb_display_w >= THUMB_DISPLAY_MAX {
                        THUMB_DISPLAY_MIN
                    } else {
                        self.settings.thumb_display_w + THUMB_DISPLAY_STEP
                    }
            }
            FolderAsViewer => {
                self.settings.folder_book_open_as_viewer = !self.settings.folder_book_open_as_viewer
            }
            ResumePage => {
                self.settings.resume_from_last_reading_position =
                    !self.settings.resume_from_last_reading_position
            }
            OperationHelp => {
                self.settings.viewer_show_operation_help =
                    !self.settings.viewer_show_operation_help;
            }
            OpenRebuilt => {
                self.settings.open_rebuilt_cbz_in_new_viewer =
                    !self.settings.open_rebuilt_cbz_in_new_viewer
            }
            Browser => {
                let browsers = &self.available_web_search_browsers;
                if let Some(index) = browsers
                    .iter()
                    .position(|browser| *browser == self.settings.web_search_browser)
                {
                    self.settings.web_search_browser = browsers[(index + 1) % browsers.len()];
                } else if let Some(browser) = browsers
                    .iter()
                    .find(|browser| **browser == WebSearchBrowser::Edge)
                {
                    self.settings.web_search_browser = *browser;
                }
            }
            BrowserOpenMode => {
                self.settings.web_search_open_mode = match self.settings.web_search_open_mode {
                    WebSearchOpenMode::Tab => WebSearchOpenMode::NewWindow,
                    WebSearchOpenMode::NewWindow => WebSearchOpenMode::Tab,
                }
            }
        }
        self.apply(cx);
    }

    fn reset(&mut self, setting: Setting, window: &mut Window, cx: &mut Context<Self>) {
        use Setting::*;
        let defaults = AppSettings::default();
        match setting {
            Theme => {
                self.settings.theme_name =
                    crate::domain::app_settings::DEFAULT_THEME_NAME.to_owned()
            }
            Language => self.settings.ui_language = defaults.ui_language,
            ViewerQuality => self.settings.viewer_quality = defaults.viewer_quality,
            ReadingDirection => self.settings.reading_direction = defaults.reading_direction,
            L1Cache => self.settings.viewer_l1_vram_cache_max_mb = self.resources.l1_default_mib(),
            L2Cache => self.settings.viewer_rgba_cache_max_mb = self.resources.l2_default_mib(),
            WorkerCount => {
                self.settings.viewer_background_worker_count = self.resources.bg_default_workers()
            }
            DangerZone => {
                self.settings.viewer_danger_zone_enabled = defaults.viewer_danger_zone_enabled
            }
            SpadRatio => {
                self.settings.viewer_spad_ram_ratio_percent = defaults.viewer_spad_ram_ratio_percent
            }
            HudStyle => self.settings.library_hud_style = defaults.library_hud_style,
            SelectionStyle => {
                self.settings.library_card_selection_style = defaults.library_card_selection_style
            }
            WheelSpeed => self.settings.library_wheel_speed = defaults.library_wheel_speed,
            HudFont => self.settings.library_hud_font_level = defaults.library_hud_font_level,
            ThumbnailWidth => self.settings.thumb_display_w = defaults.thumb_display_w,
            FolderAsViewer => {
                self.settings.folder_book_open_as_viewer = defaults.folder_book_open_as_viewer
            }
            ResumePage => {
                self.settings.resume_from_last_reading_position =
                    defaults.resume_from_last_reading_position
            }
            OperationHelp => {
                self.settings.viewer_show_operation_help = defaults.viewer_show_operation_help
            }
            OpenRebuilt => {
                self.settings.open_rebuilt_cbz_in_new_viewer =
                    defaults.open_rebuilt_cbz_in_new_viewer
            }
            Browser => self.settings.web_search_browser = defaults.web_search_browser,
            BrowserOpenMode => self.settings.web_search_open_mode = defaults.web_search_open_mode,
        }
        let slider_value = match setting {
            ThumbnailWidth => Some(self.settings.thumb_display_w as f32),
            WheelSpeed => Some(self.settings.library_wheel_speed as f32),
            HudFont => Some(self.settings.library_hud_font_level as f32),
            _ => None,
        };
        if let Some(value) = slider_value {
            let slider = match setting {
                ThumbnailWidth => Some(self.thumb_width_slider.clone()),
                WheelSpeed => Some(self.wheel_speed_slider.clone()),
                HudFont => Some(self.hud_font_slider.clone()),
                _ => None,
            };
            if let Some(slider) = slider {
                slider.update(cx, |state, cx| state.set_value(value, window, cx));
            }
        }
        let number_value = match setting {
            L1Cache => Some(self.settings.viewer_l1_vram_cache_max_mb),
            L2Cache => Some(self.settings.viewer_rgba_cache_max_mb),
            WorkerCount => Some(self.settings.viewer_background_worker_count),
            SpadRatio => Some(self.settings.viewer_spad_ram_ratio_percent.into()),
            _ => None,
        };
        if let Some(value) = number_value {
            let input = match setting {
                L1Cache => Some(self.danger_l1_input.clone()),
                L2Cache => Some(self.danger_l2_input.clone()),
                WorkerCount => Some(self.danger_workers_input.clone()),
                SpadRatio => Some(self.danger_spad_input.clone()),
                _ => None,
            };
            if let Some(input) = input {
                input.update(cx, |state, cx| {
                    state.set_value(value.to_string(), window, cx)
                });
            }
        }
        let library_number_value = match setting {
            ThumbnailWidth => Some(self.settings.thumb_display_w),
            WheelSpeed => Some(self.settings.library_wheel_speed),
            HudFont => Some(self.settings.library_hud_font_level),
            _ => None,
        };
        if let Some(value) = library_number_value {
            let input = match setting {
                ThumbnailWidth => Some(self.thumb_width_input.clone()),
                WheelSpeed => Some(self.wheel_speed_input.clone()),
                HudFont => Some(self.hud_font_input.clone()),
                _ => None,
            };
            if let Some(input) = input {
                input.update(cx, |state, cx| {
                    state.set_value(value.to_string(), window, cx)
                });
            }
        }
        if setting == ThumbnailWidth {
            self.persist_settings_now(cx);
        }
        self.apply(cx);
    }

    fn performance_candidates(&self, setting: Setting) -> Vec<u16> {
        match setting {
            Setting::WorkerCount => self.resources.bg_normal_candidates(),
            Setting::L1Cache => self.resources.l1_normal_candidates(),
            Setting::L2Cache => self.resources.l2_normal_candidates(),
            _ => Vec::new(),
        }
    }

    fn performance_value(&self, setting: Setting) -> u16 {
        match setting {
            Setting::WorkerCount => self.settings.viewer_background_worker_count,
            Setting::L1Cache => self.settings.viewer_l1_vram_cache_max_mb,
            Setting::L2Cache => self.settings.viewer_rgba_cache_max_mb,
            _ => 0,
        }
    }

    fn select_performance_candidate(
        &mut self,
        setting: Setting,
        value: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.performance_candidates(setting).contains(&value) {
            return;
        }
        match setting {
            Setting::WorkerCount => self.settings.viewer_background_worker_count = value,
            Setting::L1Cache => self.settings.viewer_l1_vram_cache_max_mb = value,
            Setting::L2Cache => self.settings.viewer_rgba_cache_max_mb = value,
            _ => return,
        }
        let input = match setting {
            Setting::WorkerCount => Some(self.danger_workers_input.clone()),
            Setting::L1Cache => Some(self.danger_l1_input.clone()),
            Setting::L2Cache => Some(self.danger_l2_input.clone()),
            _ => None,
        };
        if let Some(input) = input {
            input.update(cx, |state, cx| {
                state.set_value(value.to_string(), window, cx)
            });
        }
        self.apply(cx);
    }

    fn choice_labels(
        &self,
        setting: Setting,
        language: UiLanguage,
        cx: &gpui_kit::App,
    ) -> Vec<String> {
        use Setting::*;
        match setting {
            Language => vec!["English".into(), "日本語".into()],
            Theme => super::theme::theme_names(cx),
            ViewerQuality => [
                ViewerQualityValue::Speed,
                ViewerQualityValue::Balanced,
                ViewerQualityValue::Quality,
                ViewerQualityValue::Original,
            ]
            .into_iter()
            .map(|quality| viewer_quality_label(language, quality).to_owned())
            .collect(),
            ReadingDirection => vec![
                tr(language, TextKey::RightOpen).into(),
                tr(language, TextKey::LeftOpen).into(),
            ],
            HudStyle => LibraryHudStyle::all()
                .iter()
                .map(|style| hud_style_label(language, *style).to_owned())
                .collect(),
            SelectionStyle => LibraryCardSelectionStyle::all()
                .iter()
                .map(|style| selection_style_label(language, *style).to_owned())
                .collect(),
            Browser => self
                .available_web_search_browsers
                .iter()
                .copied()
                .map(|browser| match browser {
                    WebSearchBrowser::Chrome => "Chrome".to_owned(),
                    WebSearchBrowser::Edge => "Edge".to_owned(),
                    WebSearchBrowser::Firefox => "Firefox".to_owned(),
                })
                .collect(),
            BrowserOpenMode => vec!["Tab".into(), "New Window".into()],
            _ => Vec::new(),
        }
    }

    fn choice_index(&self, setting: Setting, cx: &gpui_kit::App) -> Option<usize> {
        use Setting::*;
        Some(match setting {
            Language => usize::from(self.settings.ui_language == UiLanguage::Japanese),
            Theme => super::theme::theme_names(cx)
                .iter()
                .position(|name| name == &self.settings.theme_name)?,
            ViewerQuality => match self.settings.viewer_quality {
                ViewerQualityValue::Speed => 0,
                ViewerQualityValue::Balanced => 1,
                ViewerQualityValue::Quality => 2,
                ViewerQualityValue::Original => 3,
            },
            ReadingDirection => {
                usize::from(self.settings.reading_direction == ReadingDirectionValue::LeftToRight)
            }
            HudStyle => LibraryHudStyle::all()
                .iter()
                .position(|value| *value == self.settings.library_hud_style)?,
            SelectionStyle => LibraryCardSelectionStyle::all()
                .iter()
                .position(|value| *value == self.settings.library_card_selection_style)?,
            Browser => self
                .available_web_search_browsers
                .iter()
                .position(|browser| *browser == self.settings.web_search_browser)
                .or_else(|| {
                    self.available_web_search_browsers
                        .iter()
                        .position(|browser| *browser == WebSearchBrowser::Edge)
                })?,
            BrowserOpenMode => {
                usize::from(self.settings.web_search_open_mode == WebSearchOpenMode::NewWindow)
            }
            _ => return None,
        })
    }

    fn select_choice(&mut self, setting: Setting, index: usize, cx: &mut Context<Self>) {
        use Setting::*;
        match setting {
            Language => {
                self.settings.ui_language = if index == 1 {
                    UiLanguage::Japanese
                } else {
                    UiLanguage::English
                }
            }
            Theme => {
                let Some(name) = super::theme::theme_names(cx).get(index).cloned() else {
                    return;
                };
                self.settings.theme_name = name;
                super::theme::apply_theme(&self.settings.theme_name, cx);
            }
            ViewerQuality => {
                self.settings.viewer_quality = match index {
                    0 => ViewerQualityValue::Speed,
                    1 => ViewerQualityValue::Balanced,
                    2 => ViewerQualityValue::Quality,
                    _ => ViewerQualityValue::Original,
                }
            }
            ReadingDirection => {
                self.settings.reading_direction = if index == 0 {
                    ReadingDirectionValue::RightToLeft
                } else {
                    ReadingDirectionValue::LeftToRight
                }
            }
            HudStyle => {
                if let Some(style) = LibraryHudStyle::all().get(index) {
                    self.settings.library_hud_style = *style;
                }
            }
            SelectionStyle => {
                if let Some(style) = LibraryCardSelectionStyle::all().get(index) {
                    self.settings.library_card_selection_style = *style;
                }
            }
            Browser => {
                let Some(browser) = self.available_web_search_browsers.get(index).copied() else {
                    return;
                };
                self.settings.web_search_browser = browser;
            }
            BrowserOpenMode => {
                self.settings.web_search_open_mode = if index == 0 {
                    WebSearchOpenMode::Tab
                } else {
                    WebSearchOpenMode::NewWindow
                }
            }
            _ => return,
        }
        self.apply(cx);
    }

    fn setting_tooltip(&self, setting: Setting, language: UiLanguage) -> String {
        match (setting, language) {
            (Setting::Language, UiLanguage::English) => {
                "Changes the display language in this Settings window.".into()
            }
            (Setting::Language, UiLanguage::Japanese) => {
                "このSettings画面の表示言語を変更します。".into()
            }
            (Setting::Theme, UiLanguage::English) => "Changes the application theme.".into(),
            (Setting::Theme, UiLanguage::Japanese) => {
                "アプリ全体のテーマを変更します。".into()
            }
            (Setting::ThumbnailWidth, UiLanguage::English) => {
                "Sets the width of book cards in the Library.".into()
            }
            (Setting::ThumbnailWidth, UiLanguage::Japanese) => {
                "Libraryに表示する本のカード幅を設定します。".into()
            }
            (Setting::WheelSpeed, UiLanguage::English) => {
                "Sets the mouse-wheel scrolling speed in the Library.".into()
            }
            (Setting::WheelSpeed, UiLanguage::Japanese) => {
                "Libraryでマウスホイールを回したときのスクロール速度を設定します。".into()
            }
            (Setting::HudFont, UiLanguage::English) => {
                "Sets the file-name text size on Library cards.".into()
            }
            (Setting::HudFont, UiLanguage::Japanese) => {
                "Libraryカードに表示するファイル名の文字サイズを設定します。".into()
            }
            (Setting::HudStyle, UiLanguage::English) => {
                "Changes the appearance of file names on Library cards.".into()
            }
            (Setting::HudStyle, UiLanguage::Japanese) => {
                "Libraryカードに表示するファイル名の見た目を変更します。".into()
            }
            (Setting::SelectionStyle, UiLanguage::English) => {
                "Changes the highlight color of selected Library cards.".into()
            }
            (Setting::SelectionStyle, UiLanguage::Japanese) => {
                "Libraryで選択中のカードの強調色を変更します。".into()
            }
            (Setting::FolderAsViewer, UiLanguage::English) => {
                "When on, image folders open in the Viewer. When off, the Library opens the folder.".into()
            }
            (Setting::FolderAsViewer, UiLanguage::Japanese) => {
                "オンでは画像フォルダをViewerで開き、オフではLibraryでフォルダを開きます。".into()
            }
            (Setting::ViewerQuality, language) => {
                let quality_description = match self.settings.viewer_quality {
                    ViewerQualityValue::Speed => tr(language, TextKey::QualitySpeedDesc),
                    ViewerQualityValue::Balanced => tr(language, TextKey::QualityBalancedDesc),
                    ViewerQualityValue::Quality => tr(language, TextKey::QualityQualityDesc),
                    ViewerQualityValue::Original => tr(language, TextKey::QualityOriginalDesc),
                };
                let book_specific = tr(language, TextKey::QualityByBookNote);
                let animation = tr(language, TextKey::QualityAnimationNote);
                if language == UiLanguage::Japanese {
                    format!("{quality_description}{book_specific}{animation}")
                } else {
                    format!("{quality_description} {book_specific} {animation}")
                }
            }
            (Setting::ReadingDirection, UiLanguage::English) => {
                "Sets the default page opening direction when a book has no individual setting.".into()
            }
            (Setting::ReadingDirection, UiLanguage::Japanese) => {
                "本ごとの設定がない場合に使う既定のページ開きを設定します。".into()
            }
            (Setting::ResumePage, UiLanguage::English) => {
                "Opens each book at its saved reading position when enabled.".into()
            }
            (Setting::ResumePage, UiLanguage::Japanese) => {
                "オンにすると保存済みの読書位置から本を開きます。".into()
            }
            (Setting::OperationHelp, UiLanguage::English) => {
                "Shows the operation help in the Viewer.".into()
            }
            (Setting::OperationHelp, UiLanguage::Japanese) => {
                "Viewerの操作ヘルプを表示します。".into()
            }
            (Setting::OpenRebuilt, UiLanguage::English) => {
                "Opens the rebuilt archive in a separate Viewer window after pages are removed.".into()
            }
            (Setting::OpenRebuilt, UiLanguage::Japanese) => {
                "ページ削除後、再構築したアーカイブを別のViewerウィンドウで開きます。".into()
            }
            (Setting::WorkerCount, UiLanguage::English) => {
                "Sets how many pages are processed in the background. Higher values can increase CPU and memory use.".into()
            }
            (Setting::WorkerCount, UiLanguage::Japanese) => {
                "バックグラウンドで処理するページ数を設定します。値を大きくするとCPU・メモリ負荷が高くなる場合があります。".into()
            }
            (Setting::L1Cache, UiLanguage::English) => {
                "Sets the GPU memory limit for cached pages. High limits can exhaust VRAM and make the app unstable.".into()
            }
            (Setting::L1Cache, UiLanguage::Japanese) => {
                "ページを保持するGPUメモリの上限を設定します。高すぎるとVRAM不足で動作が不安定になる場合があります。".into()
            }
            (Setting::L2Cache, UiLanguage::English) => {
                "Sets the RAM limit for cached page images. High limits can leave too little memory for other apps.".into()
            }
            (Setting::L2Cache, UiLanguage::Japanese) => {
                "ページ画像を保持するRAMの上限を設定します。高すぎると他のアプリが使うメモリが不足する場合があります。".into()
            }
            (Setting::DangerZone, UiLanguage::English) => {
                "Allows cache and background-processing limits above the normal range. High values can exhaust system resources and make the app unstable.".into()
            }
            (Setting::DangerZone, UiLanguage::Japanese) => {
                "キャッシュ容量やバックグラウンド処理の上限を通常より高く設定できます。値を上げすぎると資源が不足し、動作が不安定になる場合があります。".into()
            }
            (Setting::SpadRatio, UiLanguage::English) => {
                "Sets how much RAM cache can be used to preload each neighboring book.".into()
            }
            (Setting::SpadRatio, UiLanguage::Japanese) => {
                "隣の本を先読みするために使うRAMキャッシュの割合を設定します。".into()
            }
            (Setting::Browser, UiLanguage::English) => {
                "Selects the browser used for Web Search; it must be installed to open results.".into()
            }
            (Setting::Browser, UiLanguage::Japanese) => {
                "WEB検索に使うブラウザーを選びます。検索を開くにはブラウザーのインストールが必要です。".into()
            }
            (Setting::BrowserOpenMode, UiLanguage::English) => {
                "Chooses whether Web Search opens a tab or a new browser window.".into()
            }
            (Setting::BrowserOpenMode, UiLanguage::Japanese) => {
                "WEB検索結果をタブと新しいブラウザーウィンドウのどちらで開くか選びます。".into()
            }
        }
    }
    fn row(
        &self,
        title: &'static str,
        value: String,
        setting: Setting,
        language: UiLanguage,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tooltip = self.setting_tooltip(setting, language);
        let mut controls = div().flex().items_center().gap_2().child(
            Button::new(format!("setting-{setting:?}"))
                .label(value)
                .tooltip(tooltip)
                .on_click(cx.listener(move |this, _, _, cx| this.change(setting, cx))),
        );
        if matches!(setting, Setting::HudStyle | Setting::SelectionStyle) {
            controls = controls.child(
                Button::new(format!("reset-{setting:?}"))
                    .label(tr(language, TextKey::StandardLabel))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.reset(setting, window, cx)),
                    ),
            );
        }
        div()
            .flex()
            .items_center()
            .justify_between()
            .p_2()
            .border_b_1()
            .border_color(super::theme::color(cx, super::theme::UiColor::Border))
            .child(
                div()
                    .text_color(super::theme::color(cx, super::theme::UiColor::Foreground))
                    .child(title),
            )
            .child(controls)
            .into_any_element()
    }

    fn choice_row(
        &self,
        title: &'static str,
        value: String,
        setting: Setting,
        language: UiLanguage,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let labels = self.choice_labels(setting, language, cx);
        let selected = self.choice_index(setting, cx).unwrap_or(0);
        let entity = cx.entity();
        let tooltip = self.setting_tooltip(setting, language);
        let choice = Button::new(format!("setting-{setting:?}"))
            .h(px(30.))
            .label(value)
            .tooltip(tooltip)
            .dropdown_menu(move |mut menu, _, _| {
                for (index, label) in labels.iter().cloned().enumerate() {
                    let entity = entity.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .checked(index == selected)
                            .on_click(move |_, _, cx| {
                                entity
                                    .update(cx, |this, cx| this.select_choice(setting, index, cx));
                            }),
                    );
                }
                menu
            });
        let controls = if matches!(setting, Setting::HudStyle | Setting::SelectionStyle) {
            let reset_tooltip = match (setting, language) {
                (Setting::HudStyle, UiLanguage::English) => format!(
                    "Restore the default Library filename HUD style ({})",
                    hud_style_label(
                        UiLanguage::English,
                        crate::domain::app_settings::LIBRARY_HUD_STYLE_DEFAULT,
                    )
                ),
                (Setting::HudStyle, UiLanguage::Japanese) => format!(
                    "Libraryの既定ファイル名HUDスタイル（{}）に戻します",
                    hud_style_label(
                        UiLanguage::Japanese,
                        crate::domain::app_settings::LIBRARY_HUD_STYLE_DEFAULT,
                    )
                ),
                (Setting::SelectionStyle, UiLanguage::English) => format!(
                    "Restore the default Library selection color ({})",
                    selection_style_label(
                        UiLanguage::English,
                        crate::domain::app_settings::LIBRARY_CARD_SELECTION_STYLE_DEFAULT,
                    )
                ),
                (Setting::SelectionStyle, UiLanguage::Japanese) => format!(
                    "Libraryの既定選択色（{}）に戻します",
                    selection_style_label(
                        UiLanguage::Japanese,
                        crate::domain::app_settings::LIBRARY_CARD_SELECTION_STYLE_DEFAULT,
                    )
                ),
                _ => unreachable!(),
            };
            let reset_disabled = match setting {
                Setting::HudStyle => {
                    self.settings.library_hud_style
                        == crate::domain::app_settings::LIBRARY_HUD_STYLE_DEFAULT
                }
                Setting::SelectionStyle => {
                    self.settings.library_card_selection_style
                        == crate::domain::app_settings::LIBRARY_CARD_SELECTION_STYLE_DEFAULT
                }
                _ => true,
            };
            div()
                .w_full()
                .flex()
                .items_center()
                .gap_2()
                .child(choice)
                .child(div().flex_1())
                .child(self.setting_reset_button(
                    setting,
                    language,
                    reset_disabled,
                    Some(reset_tooltip),
                    cx,
                ))
        } else {
            div().w_full().flex().items_center().child(choice)
        };
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(super::theme::color(cx, super::theme::UiColor::Foreground))
                    .child(title),
            )
            .child(controls)
            .into_any_element()
    }

    fn setting_reset_button(
        &self,
        setting: Setting,
        language: UiLanguage,
        disabled: bool,
        tooltip: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group = format!("library-settings-reset-{setting:?}");
        let mut button = Button::new(format!("reset-{setting:?}"))
            .w(px(56.))
            .h(px(24.))
            .rounded(px(2.))
            .label(tr(language, TextKey::Reset))
            .text()
            .text_color(if disabled {
                super::theme::color(cx, super::theme::UiColor::Disabled)
            } else {
                super::theme::color(cx, super::theme::UiColor::Foreground)
            })
            .bg(rgba(0x00000000))
            .border_color(rgba(0x00000000))
            .focus_ring(true)
            .disabled(disabled)
            .on_click(cx.listener(move |this, _, window, cx| this.reset(setting, window, cx)));
        if let Some(tooltip) = tooltip {
            button = button.tooltip(tooltip);
        }
        let mut wrapper = div().relative().w(px(56.)).h(px(24.));
        if !disabled {
            wrapper = wrapper.group(group.clone()).child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(2.))
                    .group_hover(group, |style| {
                        style.bg(super::theme::color(cx, super::theme::UiColor::Hover))
                    }),
            );
        }
        wrapper.child(button).into_any_element()
    }

    fn numeric_slider_row(
        &self,
        title: &'static str,
        setting: Setting,
        language: UiLanguage,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (slider, input, default, unit, value) = match setting {
            Setting::ThumbnailWidth => (
                self.thumb_width_slider.clone(),
                self.thumb_width_input.clone(),
                THUMB_DISPLAY_DEFAULT,
                "px",
                self.settings.clamped_display_w(),
            ),
            Setting::WheelSpeed => (
                self.wheel_speed_slider.clone(),
                self.wheel_speed_input.clone(),
                AppSettings::default().library_wheel_speed,
                "",
                self.settings.clamped_library_wheel_speed(),
            ),
            Setting::HudFont => (
                self.hud_font_slider.clone(),
                self.hud_font_input.clone(),
                AppSettings::default().library_hud_font_level,
                "",
                self.settings.clamped_library_hud_font_level(),
            ),
            _ => return self.row(title, String::new(), setting, language, cx),
        };
        let reset_tooltip = match setting {
            Setting::ThumbnailWidth => format!(
                "{} ({}px)",
                tr(language, TextKey::BackToDefaultSize),
                THUMB_DISPLAY_DEFAULT,
            ),
            Setting::WheelSpeed => tr(language, TextKey::WheelSpeedReset)
                .replacen("{}", &default.to_string(), 1)
                .replacen("{}", "4.0", 1),
            Setting::HudFont => tr(language, TextKey::HudTextReset)
                .replacen("{}", &default.to_string(), 1)
                .replacen("{}", "12", 1),
            _ => String::new(),
        };
        let reset_disabled = match setting {
            Setting::ThumbnailWidth => self.settings.thumb_display_w == default,
            Setting::WheelSpeed => self.settings.clamped_library_wheel_speed() == default,
            Setting::HudFont => self.settings.clamped_library_hud_font_level() == default,
            _ => true,
        };
        let number_value = value;
        let number_input = div()
            .w(px(76.))
            .flex_shrink_0()
            .h(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(2.))
            .border_1()
            .border_color(super::theme::color(cx, super::theme::UiColor::Border))
            .bg(super::theme::color(cx, super::theme::UiColor::Surface))
            .hover(|style| {
                style
                    .border_color(super::theme::color(cx, super::theme::UiColor::Border))
                    .bg(super::theme::color(cx, super::theme::UiColor::Hover))
            })
            .on_mouse_down(
                gpui_kit::MouseButton::Left,
                cx.listener(move |this, event: &gpui_kit::MouseDownEvent, _, cx| {
                    this.library_number_drag_origin =
                        Some((setting, event.position.x / px(1.), number_value));
                    cx.notify();
                }),
            )
            .on_key_down(
                cx.listener(move |this, event: &gpui_kit::KeyDownEvent, window, cx| {
                    let delta = match event.keystroke.key.to_ascii_lowercase().as_str() {
                        "arrowup" | "up" => 1,
                        "arrowdown" | "down" => -1,
                        _ => return,
                    };
                    let Some((min, max, step)) = this.library_setting_range(setting) else {
                        return;
                    };
                    let Some(current) = this.library_setting_value(setting) else {
                        return;
                    };
                    let value = (i32::from(current) + delta * i32::from(step))
                        .clamp(i32::from(min), i32::from(max))
                        as u16;
                    if value != current {
                        this.update_library_number(setting, &value.to_string(), cx);
                        this.sync_library_number_input(setting, value, cx);
                    }
                    window.prevent_default();
                }),
            )
            .child(
                Input::new(&input)
                    .w_full()
                    .h(px(24.))
                    .appearance(false)
                    .bordered(false)
                    .focus_bordered(false)
                    .text_size(px(12.))
                    .text_color(super::theme::color(cx, super::theme::UiColor::Foreground))
                    .text_align(gpui_kit::TextAlign::Center)
                    .aria_label(title),
            );
        let slider = Slider::new(&slider)
            .flex_1()
            .min_w(px(96.))
            .h(px(24.))
            .accessibility_label(title);
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_size(px(13.))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(super::theme::color(cx, super::theme::UiColor::Foreground))
                    .child(title)
                    .child(help_tooltip_button(
                        format!("setting-help-{setting:?}"),
                        self.setting_tooltip(setting, language),
                        cx,
                    )),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap_2()
                            .child(number_input)
                            .children((!unit.is_empty()).then(|| {
                                div()
                                    .whitespace_nowrap()
                                    .text_color(super::theme::color(
                                        cx,
                                        super::theme::UiColor::Foreground,
                                    ))
                                    .child(unit)
                            })),
                    )
                    .child(slider)
                    .child(self.setting_reset_button(
                        setting,
                        language,
                        reset_disabled,
                        Some(reset_tooltip),
                        cx,
                    )),
            )
            .into_any_element()
    }

    fn render_header(
        &self,
        viewport_width: f32,
        viewport_height: f32,
        language: UiLanguage,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let panel_width = viewport_width.min(840.);
        let panel_height = viewport_height.min(620.);
        let mut header = div()
            .w_full()
            .h(px(48.))
            .px_4()
            .flex()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(super::theme::color(cx, super::theme::UiColor::Border))
            .bg(super::theme::color(cx, super::theme::UiColor::Surface))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(super::theme::color(cx, super::theme::UiColor::Foreground))
                    .child(tr(language, TextKey::Settings)),
            )
            .child(
                super::components::icon_button(
                    Button::new("close-settings")
                        .accessibility_label(tr(language, TextKey::Close))
                        .tooltip(tr(language, TextKey::Close))
                        .child(super::components::icon(
                            AssetIconName::Close,
                            14.,
                            super::theme::color(cx, super::theme::UiColor::Foreground),
                        )),
                    28.,
                )
                .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
            );
        if self.library.is_some() {
            header = header.on_mouse_down(
                gpui_kit::MouseButton::Left,
                cx.listener(move |this, event: &gpui_kit::MouseDownEvent, window, _| {
                    let viewport = window.viewport_size();
                    let viewport_width = viewport.width / px(1.);
                    let viewport_height = viewport.height / px(1.);
                    let width = panel_width.min(viewport_width);
                    let height = panel_height.min(viewport_height);
                    let (left, top) = this.modal_position.unwrap_or((
                        (viewport_width - width) * 0.5,
                        (viewport_height - height) * 0.5,
                    ));
                    let left = left.clamp(0., (viewport_width - width).max(0.));
                    let top = top.clamp(0., (viewport_height - height).max(0.));
                    this.modal_position = Some((left, top));
                    this.drag_origin = Some((
                        event.position.x / px(1.),
                        event.position.y / px(1.),
                        left,
                        top,
                    ));
                }),
            );
        }
        header.into_any_element()
    }

    fn render_sidebar(
        &self,
        width: f32,
        language: UiLanguage,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entries = SettingsTab::ALL.into_iter().map(|tab| {
            let selected = self.active_tab == tab;
            let label = tab.label(language);
            let icon_color = if selected {
                super::theme::selected_foreground(cx)
            } else {
                super::theme::color(cx, super::theme::UiColor::Foreground)
            };
            let button = Button::new(format!("settings-nav-{tab:?}"))
                .w_full()
                .min_w(px(0.))
                .h(px(38.))
                .px_2()
                .focus_ring(true)
                .accessibility_label(label)
                .child(super::components::button_content_start(
                    div()
                        .min_w(px(0.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(Icon::new(tab.icon()).size(px(16.)).text_color(icon_color))
                        .child(
                            div()
                                .min_w(px(0.))
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_left()
                                .child(label),
                        ),
                ))
                .border_1()
                .border_color(super::theme::color(cx, super::theme::UiColor::Border))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.active_tab != tab {
                        this.active_tab = tab;
                        LAST_SETTINGS_TAB.store(tab.process_index(), Ordering::Relaxed);
                        this.scroll_reset_generation = this.scroll_reset_generation.wrapping_add(1);
                        this.content_scroll.set_offset(point(px(0.), px(0.)));
                        cx.notify();
                    }
                }));
            div()
                .w_full()
                .h(px(38.))
                .child(super::components::selected_button(
                    button, selected, false, cx,
                ))
        });
        div()
            .w(px(width))
            .flex_shrink_0()
            .h_full()
            .px_2()
            .py_3()
            .flex()
            .flex_col()
            .gap_1()
            .border_r_1()
            .border_color(super::theme::color(cx, super::theme::UiColor::Border))
            .bg(super::theme::color(cx, super::theme::UiColor::Background))
            .children(entries)
            .into_any_element()
    }

    fn render_footer(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mut footer = div()
            .w_full()
            .h(px(32.))
            .px_4()
            .flex()
            .items_center()
            .justify_between()
            .border_t_1()
            .border_color(super::theme::color(cx, super::theme::UiColor::Border))
            .bg(super::theme::color(cx, super::theme::UiColor::Surface))
            .text_size(px(11.5))
            .text_color(super::theme::color(
                cx,
                super::theme::UiColor::MutedForeground,
            ))
            .child(div().flex_1().overflow_hidden().child(self.status.clone()));
        if self.recovery_available {
            footer = footer.child(
                Button::new("recover-invalid-settings")
                    .secondary()
                    .h(px(24.))
                    .flex_shrink_0()
                    .label(tr(
                        self.settings.ui_language,
                        TextKey::SettingsRecoveryAction,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.recover_settings(cx))),
            );
        }
        footer.into_any_element()
    }

    fn save_editors(&mut self, cx: &mut Context<Self>) {
        self.collect_editor_values(cx);
        self.apply(cx);
    }

    fn collect_editor_values(&mut self, cx: &mut Context<Self>) {
        self.settings.web_searches = self
            .web_editors
            .iter()
            .map(|editor| WebSearchEntry {
                display: editor.display.read(cx).value().to_string(),
                link: editor.url.read(cx).value().to_string(),
            })
            .collect();
        self.settings.external_tools = self
            .tool_editors
            .iter()
            .map(|editor| ExternalTool {
                name: editor.name.read(cx).value().to_string(),
                executable: editor.executable.read(cx).value().to_string(),
                args: editor.args.read(cx).value().to_string(),
                shortcut: editor.shortcut,
                background: editor.background,
            })
            .collect();
    }
}

#[path = "settings_window/render.rs"]
mod render;

pub fn window_options(cx: &mut App) -> WindowOptions {
    let language = AppSettings::load_with_resources(&detect_pc_resources()).ui_language;
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(840.), px(620.)), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some(tr(language, TextKey::Settings).into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(840.), px(620.))),
        is_resizable: false,
        app_id: Some("cbz-viewer-gpui-settings".into()),
        ..Default::default()
    }
}

fn format_mib_label(mib: u16) -> String {
    if mib.is_multiple_of(1024) {
        format!("{} GiB", mib / 1024)
    } else {
        format!("{} MiB", mib)
    }
}

fn help_tooltip_button(
    id: impl Into<gpui_kit::ElementId>,
    tooltip: impl Into<String>,
    cx: &App,
) -> Button {
    let tooltip = tooltip.into();
    Button::new(id)
        .w(px(18.))
        .h(px(18.))
        .p_0()
        .ghost()
        .focus_ring(false)
        .tab_stop(false)
        .icon(
            Icon::new(AssetIconName::Info)
                .size(px(13.))
                .text_color(super::theme::color(
                    cx,
                    super::theme::UiColor::MutedForeground,
                )),
        )
        .tooltip(tooltip.clone())
        .accessibility_label(tooltip)
}

fn field_label_with_help(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<String>,
    width: f32,
    tooltip: impl Into<String>,
    cx: &App,
) -> gpui_kit::Div {
    div()
        .w(px(width))
        .min_w(px(0.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap_1()
        .child(
            div()
                .min_w(px(0.))
                .flex_1()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(label.into()),
        )
        .child(help_tooltip_button(id, tooltip, cx))
}

fn performance_value_label(setting: Setting, value: u16) -> String {
    match setting {
        Setting::L1Cache | Setting::L2Cache => format_mib_label(value),
        Setting::WorkerCount => value.to_string(),
        _ => value.to_string(),
    }
}

struct NumberSettingHint {
    unit: String,
    range: String,
    tooltip: String,
}

fn number_setting_row(
    label: String,
    setting: Setting,
    input: Entity<InputState>,
    hint: NumberSettingHint,
    cx: &mut Context<SettingsWindow>,
) -> AnyElement {
    div()
        .w_full()
        .py_2()
        .border_b_1()
        .border_color(super::theme::color(cx, super::theme::UiColor::Border))
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(px(12.5))
                        .text_color(super::theme::color(cx, super::theme::UiColor::Foreground))
                        .child(label),
                )
                .child(help_tooltip_button(
                    format!("danger-setting-help-{setting:?}"),
                    hint.tooltip,
                    cx,
                ))
                .child(
                    div()
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .text_color(super::theme::color(
                            cx,
                            super::theme::UiColor::MutedForeground,
                        ))
                        .child(hint.unit),
                )
                .child(NumberInput::new(&input).w(px(76.))),
        )
        .child(
            div()
                .text_sm()
                .text_color(super::theme::color(
                    cx,
                    super::theme::UiColor::MutedForeground,
                ))
                .child(hint.range),
        )
        .into_any_element()
}

fn format_bytes_label(bytes: u64) -> String {
    const GIB: u64 = 1024 * 1024 * 1024;
    const MIB: u64 = 1024 * 1024;
    if bytes == 0 {
        "Unavailable".into()
    } else if bytes.is_multiple_of(GIB) {
        format!("{} GiB", bytes / GIB)
    } else {
        format!("{} MiB", bytes / MIB)
    }
}

pub fn run() {
    application()
        .with_assets(super::assets::AppAssets)
        .run(|cx| {
            gpui_kit::init(cx);
            super::configure_source_theme(cx);
            let options = window_options(cx);
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| SettingsWindow::new(window, cx, None, None))
            })
            .expect("open GPUI settings window");
        });
}

#[path = "settings_window/render_forms.rs"]
mod render_forms;
#[path = "settings_window/render_rows.rs"]
mod render_rows;
