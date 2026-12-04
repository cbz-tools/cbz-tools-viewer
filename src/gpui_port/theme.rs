use gpui_kit::component::theme::{Theme, ThemeRegistry};
use gpui_kit::{App, Hsla};

use crate::domain::app_settings::{AppSettings, SUPPORTED_THEME_NAMES};

pub(crate) const DEFAULT_THEME_NAME: &str = crate::domain::app_settings::DEFAULT_THEME_NAME;

#[derive(Clone, Copy, Debug)]
pub(crate) enum UiColor {
    Background,
    Foreground,
    Surface,
    SurfaceForeground,
    Border,
    Accent,
    AccentForeground,
    Muted,
    MutedForeground,
    Hover,
    Selected,
    Focus,
    Disabled,
    Destructive,
    DestructiveForeground,
    Success,
    SuccessForeground,
    Warning,
    ProgressBar,
    SliderBar,
    SliderThumb,
}

pub(crate) fn initialize(cx: &mut App) {
    let registry = ThemeRegistry::global_mut(cx);
    for (name, source) in [
        (
            "catppuccin",
            include_str!("../../assets/themes/catppuccin.json"),
        ),
        (
            "everforest",
            include_str!("../../assets/themes/everforest.json"),
        ),
        ("flexoki", include_str!("../../assets/themes/flexoki.json")),
        ("gruvbox", include_str!("../../assets/themes/gruvbox.json")),
        (
            "solarized",
            include_str!("../../assets/themes/solarized.json"),
        ),
        (
            "tokyonight",
            include_str!("../../assets/themes/tokyonight.json"),
        ),
    ] {
        if let Err(error) = registry.load_themes_from_str(source) {
            tracing::error!(theme_file = name, %error, "failed to register bundled theme");
        }
    }

    let settings =
        AppSettings::load_with_resources(&crate::infra::system_resources::detect_pc_resources());
    apply_theme(&settings.theme_name, cx);
}

pub(crate) fn theme_names(cx: &App) -> Vec<String> {
    ThemeRegistry::global(cx)
        .sorted_themes()
        .into_iter()
        .map(|config| config.name.to_string())
        .filter(|name| SUPPORTED_THEME_NAMES.contains(&name.as_str()))
        .collect()
}

pub(crate) fn resolve_theme_name(name: &str, cx: &App) -> String {
    if SUPPORTED_THEME_NAMES.contains(&name)
        && ThemeRegistry::global(cx).themes().contains_key(name)
    {
        name.to_owned()
    } else {
        DEFAULT_THEME_NAME.to_owned()
    }
}

pub(crate) fn apply_theme(name: &str, cx: &mut App) {
    let resolved = resolve_theme_name(name, cx);
    let Some(config) = ThemeRegistry::global(cx)
        .themes()
        .get(resolved.as_str())
        .cloned()
    else {
        tracing::error!(
            theme = resolved,
            "default theme is missing from GPUI Kit registry"
        );
        return;
    };
    Theme::update(cx, |theme| {
        theme.apply_config(&config);
        theme.overlay = gpui_kit::rgba(0x00000066).into();
        theme.tokens.tab_active = theme.secondary_active.into();
        theme.tab_active_foreground = selected_foreground_for_theme(theme);
    });
}

pub(crate) fn color(cx: &App, token: UiColor) -> Hsla {
    let theme = Theme::global(cx);
    let colors = theme.semantic_tokens().colors;
    match token {
        UiColor::Background => colors.background,
        UiColor::Foreground => colors.foreground,
        UiColor::Surface => colors.surface,
        UiColor::SurfaceForeground => colors.surface_foreground,
        UiColor::Border => colors.border,
        UiColor::Accent => colors.accent,
        UiColor::AccentForeground => colors.accent_foreground,
        UiColor::Muted => colors.muted,
        UiColor::MutedForeground => colors.muted_foreground,
        UiColor::Hover => theme.button_hover,
        UiColor::Selected => theme.secondary_active,
        UiColor::Focus => colors.ring,
        UiColor::Disabled => colors.muted_foreground,
        UiColor::Destructive => colors.destructive,
        UiColor::DestructiveForeground => colors.destructive_foreground,
        UiColor::Success => theme.success,
        UiColor::SuccessForeground => theme.success_foreground,
        UiColor::Warning => theme.warning,
        UiColor::ProgressBar => theme.progress_bar,
        UiColor::SliderBar => theme.slider_bar,
        UiColor::SliderThumb => theme.slider_thumb,
    }
}

pub(crate) fn selected_foreground(cx: &App) -> Hsla {
    selected_foreground_for_theme(Theme::global(cx))
}

fn selected_foreground_for_theme(theme: &Theme) -> Hsla {
    let background = composite_rgb(
        theme.secondary_active,
        theme.semantic_tokens().colors.surface,
    );
    [
        theme.foreground,
        theme.secondary_foreground,
        theme.primary_foreground,
        theme.accent_foreground,
        theme.popover_foreground,
    ]
    .into_iter()
    .max_by(|left, right| {
        contrast_ratio(composite_rgb(*left, theme.secondary_active), background).total_cmp(
            &contrast_ratio(composite_rgb(*right, theme.secondary_active), background),
        )
    })
    .unwrap_or(theme.foreground)
}

fn composite_rgb(foreground: Hsla, background: Hsla) -> (f32, f32, f32) {
    let foreground = foreground.to_rgb();
    let background = background.to_rgb();
    (
        foreground.r * foreground.a + background.r * (1. - foreground.a),
        foreground.g * foreground.a + background.g * (1. - foreground.a),
        foreground.b * foreground.a + background.b * (1. - foreground.a),
    )
}

fn contrast_ratio(left: (f32, f32, f32), right: (f32, f32, f32)) -> f32 {
    fn luminance((red, green, blue): (f32, f32, f32)) -> f32 {
        fn linear(channel: f32) -> f32 {
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue)
    }

    let left = luminance(left);
    let right = luminance(right);
    (left.max(right) + 0.05) / (left.min(right) + 0.05)
}
