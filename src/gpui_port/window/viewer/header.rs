use super::*;

#[derive(Clone, PartialEq)]
pub(super) struct ViewerHeaderInput {
    pub(super) book_title: String,
    pub(super) page_title: Option<String>,
}

pub(super) struct ViewerHeader {
    viewer: WeakEntity<ViewerWindow>,
    input: ViewerHeaderInput,
}

impl ViewerHeader {
    pub(super) fn new(viewer: WeakEntity<ViewerWindow>, input: ViewerHeaderInput) -> Self {
        Self { viewer, input }
    }

    pub(super) fn update_input(&mut self, input: ViewerHeaderInput, cx: &mut Context<Self>) {
        if self.input != input {
            self.input = input;
            cx.notify();
        }
    }
}

impl Render for ViewerHeader {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewer = self.viewer.clone();
        let mut current_title = div()
            .h(px(crate::gpui_port::components::TOOLBAR_BUTTON_SIZE))
            .flex()
            .items_center()
            .flex_shrink(1.)
            .min_w(px(0.))
            .overflow_hidden()
            .gap(px(crate::gpui_port::components::TOOLBAR_ITEM_GAP))
            .text_size(px(12.))
            .font_weight(gpui_kit::FontWeight::BOLD)
            .text_color(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Foreground,
            ))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                let _ = viewer.update(cx, |this, _| this.title_selection_dragging = true);
            });
        let viewer = self.viewer.clone();
        current_title = current_title.on_mouse_up(MouseButton::Left, move |_, _, cx| {
            let _ = viewer.update(cx, |this, _| this.title_selection_dragging = false);
        });
        let viewer = self.viewer.clone();
        current_title = current_title
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                let _ = viewer.update(cx, |this, _| this.title_selection_dragging = false);
            })
            .child(
                crate::gpui_port::components::selectable_text(
                    "viewer-book-title",
                    &self.input.book_title,
                )
                .min_w(px(0.))
                .flex_shrink(1.)
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis(),
            );
        if let Some(page_title) = self.input.page_title.as_ref() {
            current_title = current_title.child(div().flex_shrink_0().child("|")).child(
                crate::gpui_port::components::selectable_text("viewer-page-title", page_title)
                    .min_w(px(0.))
                    .flex_shrink(1.)
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis(),
            );
        }
        current_title
    }
}
