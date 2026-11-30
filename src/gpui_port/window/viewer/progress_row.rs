use super::*;

#[derive(Clone)]
pub(super) struct ViewerProgressRowInput {
    pub(super) open_attempt_id: u64,
    pub(super) fullscreen: bool,
    pub(super) overlay_visible: bool,
    pub(super) seek_enabled: bool,
    pub(super) current: String,
    pub(super) progress_value: f32,
    pub(super) current_page_color: gpui_kit::Hsla,
    pub(super) language: UiLanguage,
    pub(super) page_count: u32,
    pub(super) visible_pages: Vec<u32>,
    pub(super) visible_current: u32,
    pub(super) direction: ReadingDirection,
    pub(super) has_document: bool,
    pub(super) delete_start: Option<u32>,
    pub(super) delete_end: Option<u32>,
    pub(super) navigation_target_page: Option<u32>,
    pub(super) navigation_target_failed: bool,
}

impl PartialEq for ViewerProgressRowInput {
    fn eq(&self, other: &Self) -> bool {
        self.fullscreen == other.fullscreen
            && self.overlay_visible == other.overlay_visible
            && self.seek_enabled == other.seek_enabled
            && self.current == other.current
            && self.progress_value == other.progress_value
            && self.current_page_color == other.current_page_color
            && self.language == other.language
            && self.page_count == other.page_count
            && self.visible_pages == other.visible_pages
            && self.visible_current == other.visible_current
            && self.direction == other.direction
            && self.has_document == other.has_document
            && self.delete_start == other.delete_start
            && self.delete_end == other.delete_end
            && self.navigation_target_page == other.navigation_target_page
            && self.navigation_target_failed == other.navigation_target_failed
    }
}

pub(super) enum ViewerProgressRowEvent {
    DraggingChanged(bool),
    Seek(f32),
}

pub(super) struct ViewerProgressRow {
    input: ViewerProgressRowInput,
    progress: Entity<SliderState>,
    _slider_subscription: Subscription,
    dragging: bool,
    released_target_page: Option<u32>,
}

impl EventEmitter<ViewerProgressRowEvent> for ViewerProgressRow {}

impl ViewerProgressRow {
    pub(super) fn new(input: ViewerProgressRowInput, cx: &mut Context<Self>) -> Self {
        let (progress, slider_subscription) =
            Self::make_slider(input.page_count, input.progress_value, cx);
        Self {
            input,
            progress,
            _slider_subscription: slider_subscription,
            dragging: false,
            released_target_page: None,
        }
    }

    fn make_slider(
        page_count: u32,
        initial_value: f32,
        cx: &mut Context<Self>,
    ) -> (Entity<SliderState>, Subscription) {
        let max_page = page_count.saturating_sub(1);
        let step = if max_page > 0 {
            1000. / max_page as f32
        } else {
            1.
        };
        let progress = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(1000.)
                .step(step)
                .default_value(initial_value)
        });
        let subscription =
            cx.subscribe(&progress, |this, _, event: &SliderEvent, cx| match event {
                SliderEvent::Change(_) if this.input.seek_enabled => {
                    if !this.dragging {
                        this.dragging = true;
                        this.released_target_page = None;
                        cx.emit(ViewerProgressRowEvent::DraggingChanged(true));
                        cx.notify();
                    }
                }
                SliderEvent::Release(SliderValue::Single(value))
                | SliderEvent::Release(SliderValue::Range(_, value))
                    if this.input.seek_enabled =>
                {
                    this.dragging = false;
                    this.released_target_page = Some(Self::physical_page(
                        *value,
                        this.input.page_count,
                        this.input.direction,
                    ));
                    cx.emit(ViewerProgressRowEvent::DraggingChanged(false));
                    cx.emit(ViewerProgressRowEvent::Seek(*value));
                    cx.notify();
                }
                _ => {}
            });
        (progress, subscription)
    }

    pub(super) fn update_input(
        &mut self,
        input: ViewerProgressRowInput,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let interaction_context_changed = self.input.open_attempt_id != input.open_attempt_id
            || self.input.direction != input.direction
            || self.input.seek_enabled != input.seek_enabled;
        if interaction_context_changed {
            self.dragging = false;
            self.released_target_page = None;
        }
        let mut released_target_resolved = false;
        if let Some(target) = self.released_target_page {
            let target_is_visible = input.visible_pages.contains(&target);
            let visible_commit_changed = input.visible_current != self.input.visible_current;
            let navigation_target_changed = input.navigation_target_page != Some(target);
            if interaction_context_changed
                || target_is_visible
                || visible_commit_changed
                || navigation_target_changed
                || input.navigation_target_failed
            {
                self.released_target_page = None;
                released_target_resolved = true;
            }
        }
        if self.input.page_count != input.page_count {
            let (progress, subscription) =
                Self::make_slider(input.page_count, input.progress_value, cx);
            self.progress = progress;
            self._slider_subscription = subscription;
            self.dragging = false;
            self.released_target_page = None;
        }
        // The attempt id does not participate in visual equality, but it identifies the
        // interaction context for subsequent events.
        self.input.open_attempt_id = input.open_attempt_id;
        // A retained display is authoritative even if its target snapshot equals the last
        // published input: a drag or a pending seek may have moved SliderState since then.
        // Keep those interactions intact until they resolve, then reconcile from the live
        // SliderState value rather than comparing two presentation snapshots.
        if !self.dragging && self.released_target_page.is_none() {
            let slider_value = self.progress.read(cx).value().end();
            if (slider_value - input.progress_value).abs() >= 0.5 {
                let value = input.progress_value;
                self.progress
                    .update(cx, |state, cx| state.set_value(value, window, cx));
            }
        }
        let input_changed = self.input != input;
        if input_changed {
            self.input = input;
        }
        if input_changed || released_target_resolved {
            cx.notify();
        }
    }

    pub(super) fn reset_interaction(&mut self, cx: &mut Context<Self>) {
        if self.dragging || self.released_target_page.is_some() {
            self.dragging = false;
            self.released_target_page = None;
            cx.notify();
        }
    }

    fn physical_page(value: f32, page_count: u32, direction: ReadingDirection) -> u32 {
        let max_page = page_count.saturating_sub(1);
        let visual_page = ((value.clamp(0., 1000.) / 1000.) * max_page as f32).round() as u32;
        if direction == ReadingDirection::RightToLeft {
            max_page.saturating_sub(visual_page)
        } else {
            visual_page
        }
    }

    pub(super) fn progress_value(&self, cx: &App) -> f32 {
        self.progress.read(cx).value().end()
    }

    pub(super) fn page_count(&self) -> u32 {
        self.input.page_count
    }

    pub(super) fn is_dragging(&self) -> bool {
        self.dragging
    }
}

impl Render for ViewerProgressRow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let input = &self.input;

        let progress_just_released = self.released_target_page.is_some();
        if !input.fullscreen || input.overlay_visible {
            let mut row = div()
                .h(px(if input.fullscreen {
                    VIEWER_FULLSCREEN_PROGRESS_HEIGHT
                } else {
                    VIEWER_WINDOW_PROGRESS_HEIGHT
                }))
                .relative()
                .flex()
                .items_center()
                .gap_2()
                .bg(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::Surface,
                ))
                .text_color(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::SurfaceForeground,
                ));
            if input.has_document && input.page_count > 1 {
                let track = ProgressTrackSnapshot {
                    page_count: input.page_count,
                    visible_pages: &input.visible_pages,
                    visible_current: input.visible_current,
                    direction: input.direction,
                };
                row = row.child(progress_track(
                    ProgressTrackProps {
                        state: &self.progress,
                        snapshot: Some(track),
                        enabled: input.seek_enabled,
                        visual_value: self.progress_value(cx),
                        dragging: self.dragging,
                        interaction_committed: progress_just_released,
                        delete_start: input.delete_start,
                        delete_end: input.delete_end,
                        label: tr(input.language, TextKey::PageCountLabel).to_owned(),
                    },
                    window,
                    cx,
                ));
            } else {
                // Reserve the flexible track column while loading/retaining or for a one-page
                // book so the fixed page label never jumps to the left edge.
                row = row.child(div().flex_1().min_w(px(0.)));
            }
            row = row.child(
                div()
                    .w(px(90.))
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .text_size(px(12.))
                    .text_color(input.current_page_color)
                    .child(input.current.clone()),
            );
            if input.fullscreen {
                row = row.absolute().bottom_0().left_0().right_0().child(
                    div().absolute().top_0().left_0().right_0().h(px(1.)).bg(
                        crate::gpui_port::theme::color(
                            cx,
                            crate::gpui_port::theme::UiColor::Border,
                        ),
                    ),
                );
            } else {
                row = row.mx(px(8.));
            }
            row.into_any_element()
        } else {
            div().into_any_element()
        }
    }
}
