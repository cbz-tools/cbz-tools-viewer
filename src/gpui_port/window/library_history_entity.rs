use super::*;

#[derive(Clone, Debug)]
pub(super) enum LibraryHistoryEvent {
    SwitchView(HistoryView),
    OpenPath(PathBuf),
    Scrolled,
    ViewportMeasured(f32),
}

#[derive(Clone)]
pub(super) struct LibraryHistoryInput {
    pub(super) view: HistoryView,
    pub(super) items: Rc<Vec<HistoryListItem>>,
    pub(super) row_sizes: HistoryRowSizes,
    pub(super) images: HashMap<String, Arc<RenderImage>>,
    pub(super) language: UiLanguage,
    pub(super) displayed: bool,
    pub(super) pane_width_bits: u32,
    pub(super) hud_font_size_bits: u32,
    pub(super) hud_style: LibraryHudStyle,
    pub(super) theme_revision: u64,
    pub(super) image_revision: u64,
    pub(super) viewport_height_bits: u32,
}

impl LibraryHistoryInput {
    fn pane_width(&self) -> f32 {
        f32::from_bits(self.pane_width_bits)
    }

    fn hud_font_size(&self) -> f32 {
        f32::from_bits(self.hud_font_size_bits)
    }

    fn viewport_height(&self) -> f32 {
        f32::from_bits(self.viewport_height_bits)
    }

    fn matches(&self, other: &Self) -> bool {
        self.view == other.view
            && Rc::ptr_eq(&self.items, &other.items)
            && Rc::ptr_eq(&self.row_sizes, &other.row_sizes)
            && self.images.len() == other.images.len()
            && self.images.iter().all(|(key, image)| {
                other
                    .images
                    .get(key)
                    .is_some_and(|other_image| Arc::ptr_eq(image, other_image))
            })
            && self.language == other.language
            && self.displayed == other.displayed
            && self.pane_width_bits == other.pane_width_bits
            && self.hud_font_size_bits == other.hud_font_size_bits
            && self.hud_style == other.hud_style
            && self.theme_revision == other.theme_revision
            && self.image_revision == other.image_revision
            && self.viewport_height_bits == other.viewport_height_bits
    }
}

pub(super) struct LibraryHistory {
    input: LibraryHistoryInput,
    scroll: VirtualListScrollHandle,
    measured_viewport_height: Option<f32>,
}

impl EventEmitter<LibraryHistoryEvent> for LibraryHistory {}

impl LibraryHistory {
    pub(super) fn new(input: LibraryHistoryInput, scroll: VirtualListScrollHandle) -> Self {
        Self {
            input,
            scroll,
            measured_viewport_height: None,
        }
    }

    // Hidden history must release its image inputs without rebuilding its rows.
    pub(super) fn hide(&mut self, cx: &mut Context<Self>) {
        if self.input.displayed {
            self.input.displayed = false;
            self.input.images.clear();
            cx.notify();
        }
    }

    pub(super) fn update_input(
        &mut self,
        input: LibraryHistoryInput,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.input.matches(&input) {
            return false;
        }

        self.input = input;
        cx.notify();
        true
    }

    fn emit(&self, event: LibraryHistoryEvent, cx: &mut Context<Self>) {
        cx.emit(event);
    }
}

impl Render for LibraryHistory {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let input = self.input.clone();

        let history_tabs = TabBar::new("history-view-tabs")
            .w_full()
            .with_size(Size::Small)
            .with_variant(TabVariant::Tab)
            .selected_index(usize::from(input.view == HistoryView::Read))
            .on_click(cx.listener(|this, index, _, cx| {
                let view = if *index == 0 {
                    HistoryView::Added
                } else {
                    HistoryView::Read
                };
                this.emit(LibraryHistoryEvent::SwitchView(view), cx);
            }))
            .child(
                Tab::new()
                    .flex_1()
                    .label(tr(input.language, TextKey::HistoryAdded)),
            )
            .child(
                Tab::new()
                    .flex_1()
                    .label(tr(input.language, TextKey::HistoryRead)),
            );

        let rows = Rc::clone(&input.items);
        let mut history_list = v_virtual_list(
            cx.entity(),
            "history-items",
            Rc::clone(&input.row_sizes),
            move |_this, range, window, cx| {
                range
                    .map(|index| match rows[index].clone() {
                        HistoryListItem::DateHeader(label) => div()
                            .id(("history-date-header", index))
                            .w_full()
                            .h(px(HISTORY_DATE_HEADER_HEIGHT))
                            .child(
                                div()
                                    .w_full()
                                    .mt(px(4.))
                                    .mb(px(2.))
                                    .text_sm()
                                    .text_color(crate::gpui_port::theme::color(
                                        cx,
                                        crate::gpui_port::theme::UiColor::MutedForeground,
                                    ))
                                    .child(label),
                            )
                            .into_any_element(),
                        HistoryListItem::Entry(row) => {
                            let HistoryListEntry {
                                history,
                                source: _,
                                title,
                                thumbnail_key,
                                reading_label,
                                source_exists,
                            } = *row;
                            let path = history.path;
                            let exists = source_exists;
                            let thumb = thumbnail_key
                                .as_ref()
                                .and_then(|key| input.images.get(key))
                                .cloned()
                                .map(|image| {
                                    img(image)
                                        .w(px(52.))
                                        .h(px(72.))
                                        .object_fit(ObjectFit::Contain)
                                        .into_any_element()
                                })
                                .unwrap_or_else(|| {
                                    div()
                                        .w(px(52.))
                                        .h(px(72.))
                                        .rounded_sm()
                                        .bg(crate::gpui_port::theme::color(
                                            cx,
                                            crate::gpui_port::theme::UiColor::Surface,
                                        ))
                                        .into_any_element()
                                });
                            let title_area_width = (input.pane_width() - 102.).max(16.);
                            let title_font_size: f32 = 14.;
                            let title_line_height: f32 = 17.;
                            let badge_font_size = input.hud_font_size();
                            let badge_line_height = (badge_font_size + 2.).max(14.);
                            let title_font = library_hud_font(window);
                            let badge = reading_label.as_ref().map(|label| {
                                let text_width = measured_hud_text_width(
                                    window,
                                    &title_font,
                                    badge_font_size,
                                    label,
                                );
                                let max_width = (title_area_width * 0.62).max(24.);
                                let badge_width = (text_width + 12.).clamp(24., max_width);
                                let badge_height = (badge_line_height + 8.).clamp(16., 40.);
                                let (badge_background, badge_foreground) = card_hud_palette(
                                    input.hud_style,
                                    LibraryCardSelectionStyle::Default,
                                    false,
                                    165,
                                );
                                let badge = div()
                                    .absolute()
                                    .top(px(5.))
                                    .right(px(5.))
                                    .w(px(badge_width))
                                    .h(px(badge_height))
                                    .rounded(px(4.))
                                    .bg(rgba(badge_background))
                                    .child(
                                        div()
                                            .absolute()
                                            .left(px(6.))
                                            .right(px(6.))
                                            .top(px(4.))
                                            .h(px(badge_line_height))
                                            .whitespace_nowrap()
                                            .text_size(px(badge_font_size))
                                            .line_height(px(badge_line_height))
                                            .text_color(rgb(badge_foreground))
                                            .child(label.clone()),
                                    );
                                (badge_width, badge.into_any_element())
                            });
                            let reserved_badge_width =
                                badge.as_ref().map(|(width, _)| width + 9.).unwrap_or(0.);
                            div()
                                .id(("history-row", index))
                                .w_full()
                                .h(px(HISTORY_ROW_HEIGHT))
                                .flex()
                                .items_center()
                                .gap_2()
                                .rounded_md()
                                .px_2()
                                .hover(|style| {
                                    style.bg(crate::gpui_port::theme::color(
                                        cx,
                                        crate::gpui_port::theme::UiColor::Muted,
                                    ))
                                })
                                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                    if event.click_count() >= 2 && exists && path.exists() {
                                        this.emit(
                                            LibraryHistoryEvent::OpenPath(path.clone()),
                                            cx,
                                        );
                                    }
                                }))
                                .child(thumb)
                                .child(
                                    div()
                                        .id(("history-entry", index))
                                        .relative()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .h_full()
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .w_full()
                                                .h(px(title_line_height * 4.))
                                                .flex()
                                                .flex_col()
                                                .flex_shrink_0()
                                                .overflow_hidden()
                                                .pr(px(reserved_badge_width))
                                                .whitespace_normal()
                                                .line_clamp(4)
                                                .text_ellipsis()
                                                .text_size(px(title_font_size))
                                                .line_height(px(title_line_height))
                                                .text_color(crate::gpui_port::theme::color(
                                                    cx,
                                                    if exists {
                                                        crate::gpui_port::theme::UiColor::Foreground
                                                    } else {
                                                        crate::gpui_port::theme::UiColor::MutedForeground
                                                    },
                                                ))
                                                .child(title),
                                        )
                                        .children(badge.map(|(_, badge)| badge)),
                                )
                                .into_any_element()
                        }
                    })
                    .collect::<Vec<_>>()
            },
        )
        .with_scroll_handle(&self.scroll);
        history_list.style().overflow.y = Some(gpui_kit::Overflow::Scroll);
        history_list.style().restrict_scroll_to_axis = Some(true);
        let history_list = history_list
            .track_scroll(&self.scroll)
            .flex_1()
            .min_h(px(0.));
        let history_list_host = div().relative().flex_1().min_h(px(0.)).child(history_list);
        let scrollbar_visible = self.scroll.base_handle().max_offset().y > px(0.);
        let mut scroll_row = div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .on_scroll(cx.listener(|this, _, _, cx| {
                this.emit(LibraryHistoryEvent::Scrolled, cx);
            }))
            .child(history_list_host);
        if scrollbar_visible {
            scroll_row = scroll_row.child(
                div().relative().w(px(14.)).h_full().flex_shrink_0().child(
                    Scrollbar::vertical(&self.scroll)
                        .mode(ScrollbarMode::Always)
                        .viewport_from_layout(),
                ),
            );
        }

        let scroll = self.scroll.clone();
        let history_entity = cx.entity().downgrade();
        let viewport_measurement = gpui_kit::canvas(
            |_, _, _| (),
            move |_, _, _, cx| {
                let viewport_bounds = scroll.base_handle().bounds();
                let height = viewport_bounds.size.height / px(1.);
                if height.is_finite() {
                    let _ = history_entity.update(cx, |this, cx| {
                        let changed = this
                            .measured_viewport_height
                            .is_none_or(|previous| (previous - height).abs() > 0.5);
                        if changed {
                            this.measured_viewport_height = Some(height);
                            this.emit(LibraryHistoryEvent::ViewportMeasured(height), cx);
                        }
                    });
                }
            },
        );

        div()
            .w_full()
            .h_full()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .child(history_tabs)
            .child(scroll_row)
            .child(viewport_measurement)
    }
}
