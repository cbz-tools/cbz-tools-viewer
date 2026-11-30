use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable as _, Selectable as _};
use gpui_kit::component::{
    FocusableExt as _, Icon, Sizable, Size,
    button::{Button, ButtonCustomVariant, ButtonVariants},
    text::{SelectionFormat, TextView},
};
use gpui_kit::{
    AnyElement, App, ClickEvent, ClipboardItem, Div, ElementId, FocusHandle, Hsla,
    InteractiveElement, IntoElement, KeyBinding, KeyDownEvent, MouseButton, MouseMoveEvent,
    NoAction, ParentElement, Styled, Window, div, px, svg,
};

pub(crate) const TOOLBAR_HEIGHT: f32 = 32.0;
pub(crate) const TOOLBAR_BUTTON_SIZE: f32 = 32.0;
pub(crate) const TOOLBAR_ICON_SIZE: f32 = 22.0;
pub(crate) const TOOLBAR_ITEM_GAP: f32 = 4.0;
pub(crate) const TOOLBAR_GROUP_GAP: f32 = 12.0;
const TOOLBAR_GROUP_SEPARATOR_WIDTH: f32 = 1.0;
const TOOLBAR_GROUP_SEPARATOR_HEIGHT: f32 = 16.0;

pub(crate) fn icon(icon: IconName, size: f32, color: impl Into<Hsla>) -> AnyElement {
    let color = color.into();
    div()
        .w(px(size))
        .h(px(size))
        .flex()
        .items_center()
        .justify_center()
        .child(Icon::new(icon).size(px(size)).text_color(color))
        .into_any_element()
}

pub(crate) fn icon_frame(icon: IconName, size: f32, color: impl Into<Hsla>) -> AnyElement {
    let color = color.into();
    div()
        .w(px(20.))
        .h(px(20.))
        .flex()
        .items_center()
        .justify_center()
        .child(Icon::new(icon).size(px(size)).text_color(color))
        .into_any_element()
}

pub(crate) fn icon_button(button: Button, width: f32) -> Button {
    button
        .ghost()
        .w(px(width))
        .h(px(24.))
        .p_0()
        .items_center()
        .justify_center()
        .focus_ring(true)
}

pub(crate) fn toolbar_icon_button(button: Button) -> Button {
    toolbar_button(button, TOOLBAR_BUTTON_SIZE).p_0()
}

pub(crate) fn toolbar_button(button: Button, width: f32) -> Button {
    button
        .ghost()
        .w(px(width))
        .h(px(TOOLBAR_BUTTON_SIZE))
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .focus_ring(true)
}

pub(crate) fn toolbar_text_button(button: Button, width: f32) -> Button {
    toolbar_button(button, width).xsmall()
}

/// Use inside a toolbar row with `TOOLBAR_ITEM_GAP`; the full boundary,
/// including this line, occupies `TOOLBAR_GROUP_GAP`.
pub(crate) fn toolbar_group_separator(cx: &App) -> Div {
    let margin = (TOOLBAR_GROUP_GAP - 2.0 * TOOLBAR_ITEM_GAP - TOOLBAR_GROUP_SEPARATOR_WIDTH) / 2.0;
    div()
        .w(px(TOOLBAR_GROUP_SEPARATOR_WIDTH))
        .h(px(TOOLBAR_GROUP_SEPARATOR_HEIGHT))
        .ml(px(margin))
        .mr(px(margin))
        .bg(super::theme::color(cx, super::theme::UiColor::Border))
}

pub(crate) fn selected_button(button: Button, selected: bool, disabled: bool, cx: &App) -> Button {
    let mut button = button.selected(selected);
    if selected {
        let background = super::theme::color(cx, super::theme::UiColor::Selected);
        let foreground = if disabled {
            super::theme::color(cx, super::theme::UiColor::Disabled)
        } else {
            super::theme::selected_foreground(cx)
        };
        button = button
            .bg(background)
            .border_1()
            .border_color(super::theme::color(cx, super::theme::UiColor::Accent))
            .text_color(foreground)
            .custom(
                ButtonCustomVariant::new(cx)
                    .color(background)
                    .foreground(foreground)
                    .hover(background)
                    .active(background),
            );
    } else if disabled {
        button = button.text_color(super::theme::color(cx, super::theme::UiColor::Disabled));
    }
    button
}

pub(crate) fn selectable_text(id: impl Into<gpui_kit::ElementId>, text: &str) -> TextView {
    let escaped = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;");
    TextView::html(id, format!("<span>{escaped}</span>"))
        .selectable(true)
        .selection_format(SelectionFormat::Plain)
        .max_lines(1)
}

pub(crate) fn copy_text_selection(window: &mut Window, cx: &mut App) -> bool {
    if !gpui_kit::base::TextSelection::has_selection(window, cx) {
        return false;
    }
    let text = gpui_kit::base::TextSelection::selected_text(window, cx)
        .trim()
        .to_owned();
    if !text.is_empty() {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }
    true
}

pub(crate) fn reading_direction_icon(right_to_left: bool, color: impl Into<Hsla>) -> AnyElement {
    let color = color.into();
    let data: &[u8] = if right_to_left {
        include_bytes!("../../assets/icons/book-open-arrow-left.svg")
    } else {
        include_bytes!("../../assets/icons/book-open-arrow-right.svg")
    };

    svg()
        .size(px(TOOLBAR_ICON_SIZE))
        .data(data)
        .text_color(color)
        .into_any_element()
}

/// GPUI Kit's Button keeps its outer root and its internal content in separate
/// layout nodes. Place this full-size child inside Button::child when its
/// contents need a non-default alignment.
pub(crate) fn button_content_start(content: impl IntoElement) -> Div {
    div()
        .w_full()
        .h_full()
        .min_w_0()
        .flex()
        .items_center()
        .justify_start()
        .overflow_hidden()
        .child(content)
}

pub(crate) fn modal_input_barrier<E: InteractiveElement>(mut overlay: E) -> E {
    for button in MouseButton::all() {
        overlay = overlay
            .on_mouse_down(button, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(button, |_, _, cx| cx.stop_propagation());
    }
    // Hover/enter/leave and tooltip state derive from GPUI hit-testing. Occlusion
    // excludes every background hitbox from those paths; stop move propagation
    // as well for window-level listeners that are not associated with a hitbox.
    overlay
        .on_mouse_move(|_: &MouseMoveEvent, _, cx| cx.stop_propagation())
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .occlude()
}

pub(crate) fn dialog_surface(width: f32, cx: &App) -> Div {
    div()
        .w(px(width))
        .rounded(px(8.))
        .bg(super::theme::color(cx, super::theme::UiColor::Surface))
        .text_color(super::theme::color(cx, super::theme::UiColor::Foreground))
        .border_1()
        .border_color(super::theme::color(cx, super::theme::UiColor::Border))
}

pub(crate) fn dialog_header(
    title: impl Into<String>,
    close_button: impl IntoElement,
    cx: &App,
) -> Div {
    div()
        .w_full()
        .min_h(px(36.))
        .px(px(12.))
        .py(px(6.))
        .flex()
        .items_center()
        .justify_between()
        .border_b_1()
        .border_color(super::theme::color(cx, super::theme::UiColor::Border))
        .child(div().text_size(px(14.)).child(title.into()))
        .child(close_button)
}

pub(crate) fn dialog_body(cx: &App) -> Div {
    div()
        .mx(px(12.))
        .mb(px(12.))
        .px(px(16.))
        .py(px(14.))
        .rounded(px(7.))
        .bg(super::theme::color(cx, super::theme::UiColor::Background))
}

pub(crate) fn dialog_actions() -> Div {
    div()
        .w_full()
        .flex()
        .justify_center()
        .gap(px(8.))
        .mt(px(16.))
}

pub(crate) const CONFIRMATION_KEY_CONTEXT: &str = "CbzConfirmation";

pub(crate) fn init_confirmation_keybindings(cx: &mut App) {
    // Kit Root's bindings otherwise run before the raw modal key capture.
    cx.bind_keys(
        ["tab", "shift-tab", "ctrl-c", "cmd-c"]
            .map(|key| KeyBinding::new(key, NoAction, Some(CONFIRMATION_KEY_CONTEXT))),
    );
}

#[derive(Default)]
pub(crate) struct DialogKeyCapture {
    pressed: [bool; 3],
}

impl DialogKeyCapture {
    fn index(key: &str) -> Option<usize> {
        match key {
            "enter" => Some(0),
            "space" => Some(1),
            "escape" => Some(2),
            _ => None,
        }
    }

    pub(crate) fn contains(&self, key: &str) -> bool {
        Self::index(key).is_some_and(|index| self.pressed[index])
    }

    /// Returns whether a modal can execute this press. Its release is captured
    /// by the window root even when the operation dismisses the dialog.
    pub(crate) fn press(&mut self, event: &KeyDownEvent) -> bool {
        if let Some(index) = Self::index(&event.keystroke.key) {
            let was_pressed = std::mem::replace(&mut self.pressed[index], true);
            return !was_pressed && !event.is_held && !event.keystroke.modifiers.modified();
        }
        true
    }

    pub(crate) fn release(&mut self, key: &str) -> bool {
        Self::index(key).is_some_and(|index| std::mem::take(&mut self.pressed[index]))
    }
}

pub(crate) fn focused_dialog_choice<T: Copy>(
    window: &Window,
    choices: &[(&FocusHandle, T)],
    selected: T,
) -> T {
    choices
        .iter()
        .find(|(focus, _)| focus.is_focused(window))
        .map_or(selected, |(_, choice)| *choice)
}

pub(crate) fn cycle_dialog_focus_handles(
    handles: &[&FocusHandle],
    backwards: bool,
    fallback_index: usize,
    window: &mut Window,
    cx: &mut App,
) {
    if handles.is_empty() {
        return;
    }
    let current = handles.iter().position(|handle| handle.is_focused(window));
    let index = match current {
        Some(index) if backwards => index.checked_sub(1).unwrap_or(handles.len() - 1),
        Some(index) => (index + 1) % handles.len(),
        None if backwards => handles.len() - 1,
        None => fallback_index.min(handles.len() - 1),
    };
    window.focus(handles[index], cx);
}

pub(crate) fn cycle_dialog_focus_scope(
    scope: &FocusHandle,
    backwards: bool,
    window: &mut Window,
    cx: &mut App,
) {
    if scope.contains_focused(window, cx) {
        if backwards {
            window.focus_prev(cx);
        } else {
            window.focus_next(cx);
        }
        if scope.contains_focused(window, cx) {
            return;
        }
    }

    window.focus(scope, cx);
    if !backwards {
        window.focus_next(cx);
        return;
    }

    let mut last_inside = None;
    for _ in 0..64 {
        window.focus_next(cx);
        let Some(current) = window.focused(cx) else {
            break;
        };
        if !scope.contains_focused(window, cx) {
            break;
        }
        last_inside = Some(current);
    }
    if let Some(last_inside) = last_inside {
        window.focus(&last_inside, cx);
    }
}

#[derive(Clone, Copy)]
pub(crate) enum DialogActionVariant {
    Primary,
    Secondary,
    Danger,
}

pub(crate) fn dialog_action_button(
    id: impl Into<ElementId>,
    width: f32,
    label: impl Into<String>,
    highlighted: bool,
    variant: DialogActionVariant,
    cx: &App,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    dialog_action_button_with_focus(
        id,
        width,
        label,
        highlighted,
        variant,
        false,
        None,
        cx,
        on_click,
    )
}

#[allow(clippy::too_many_arguments)] // Keeps sizing, variant, focus, disabled and action in one shared control.
pub(crate) fn dialog_action_button_with_focus(
    id: impl Into<ElementId>,
    width: f32,
    label: impl Into<String>,
    highlighted: bool,
    variant: DialogActionVariant,
    disabled: bool,
    focus_handle: Option<&FocusHandle>,
    cx: &App,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let mut button = Button::new(id)
        .w(px(width))
        .h(px(31.))
        .px(px(8.))
        .with_size(Size::Small)
        .label(label.into())
        .disabled(disabled)
        .selected(highlighted)
        .tab_stop(!disabled)
        .focus_ring(true);
    if let Some(focus_handle) = focus_handle {
        button = button.track_focus(focus_handle);
    }
    button = match variant {
        DialogActionVariant::Primary => button.primary(),
        DialogActionVariant::Secondary => button.secondary(),
        DialogActionVariant::Danger => button.danger(),
    };
    if highlighted {
        button = button
            .border_1()
            .border_color(super::theme::color(cx, super::theme::UiColor::Accent));
    }
    button.on_click(on_click).into_any_element()
}
