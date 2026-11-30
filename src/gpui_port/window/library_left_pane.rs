use super::*;

impl LibraryWindow {
    pub(super) fn left_pane(
        &mut self,
        _window: &Window,
        _pane_width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tab = self.model.session.left_pane_tab;
        let tab_buttons = self
            .tabs
            .clone()
            .cached(gpui_kit::StyleRefinement::default().w_full().h(px(24.)))
            .into_any_element();

        let library_panel = (tab == LeftPaneTab::Library).then(|| {
            self.tree_entity
                .clone()
                .cached(
                    gpui_kit::StyleRefinement::default()
                        .w_full()
                        .h_full()
                        .min_h(px(0.)),
                )
                .into_any_element()
        });
        let panel: Vec<AnyElement> = match tab {
            LeftPaneTab::Library => Vec::new(),
            LeftPaneTab::Filter => vec![self.filter_entity.clone().into_any_element()],
            LeftPaneTab::History => vec![
                self.history_entity
                    .clone()
                    .cached(
                        gpui_kit::StyleRefinement::default()
                            .w_full()
                            .h_full()
                            .min_h(px(0.)),
                    )
                    .into_any_element(),
            ],
        };

        let (scroll_area_id, panel_scroll) = if tab == LeftPaneTab::History {
            ("history-scroll-area", &self.history_scroll)
        } else {
            ("left-pane-scroll-area", &self.left_pane_scroll)
        };
        let panel_scrollbar_visible = panel_scroll.base_handle().max_offset().y > px(0.);
        let panel_content = if let Some(library_panel) = library_panel {
            library_panel
        } else if tab == LeftPaneTab::History {
            let history_content = div()
                .w_full()
                .flex_1()
                .min_h(px(0.))
                .flex()
                .flex_col()
                .children(panel);
            history_content.into_any_element()
        } else {
            let scroll_area = div()
                .id(scroll_area_id)
                .flex_1()
                .min_h(px(0.))
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .lock_scroll_axis()
                .track_scroll(panel_scroll.base_handle())
                .children(panel);
            let mut scroll_row = div().flex_1().min_h(px(0.)).flex().child(scroll_area);
            if panel_scrollbar_visible {
                scroll_row = scroll_row.child(
                    div().relative().w(px(14.)).h_full().flex_shrink_0().child(
                        Scrollbar::vertical(panel_scroll)
                            .mode(ScrollbarMode::Always)
                            .viewport_from_layout(),
                    ),
                );
            }
            scroll_row.into_any_element()
        };

        let pane = div()
            .w_full()
            .min_w(px(160.))
            .min_h(px(0.))
            .h_full()
            .flex()
            .flex_col()
            .border_1()
            .border_color(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Border,
            ))
            .p(px(10.))
            .bg(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Background,
            ))
            .child(tab_buttons)
            .child(div().w_full().h(px(1.)).my(px(8.)).flex_shrink_0().bg(
                crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Border),
            ))
            .child(panel_content);
        pane.into_any_element()
    }
}
