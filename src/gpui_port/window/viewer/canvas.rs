use super::*;

#[derive(Clone)]
pub(super) struct ViewerCanvasPage {
    pub(super) resolved: ResolvedViewerPage,
    pub(super) upload_key: GpuUploadFailureKey,
    pub(super) retrying: bool,
    pub(super) terminal_error: Option<String>,
}

impl ViewerCanvasPage {
    fn image_id(&self) -> Option<usize> {
        self.resolved.image.as_ref().map(|image| image.id.0)
    }

    fn same_as(&self, other: &Self) -> bool {
        self.resolved.page == other.resolved.page
            && self.image_id() == other.image_id()
            && self.resolved.signature == other.resolved.signature
            && self.resolved.revision == other.resolved.revision
            && self.resolved.content_revision == other.resolved.content_revision
            && self.resolved.animation_revision == other.resolved.animation_revision
            && self.upload_key == other.upload_key
            && self.retrying == other.retrying
            && self.terminal_error == other.terminal_error
    }
}

#[derive(Clone, Copy)]
struct ViewerCanvasHitRegion {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
}

impl ViewerCanvasHitRegion {
    fn contains(self, x: f32, y: f32) -> bool {
        x >= self.left && x < self.left + self.width && y >= self.top && y < self.top + self.height
    }
}

#[derive(Clone)]
pub(super) struct ViewerCanvasWarmup {
    pub(super) page: u32,
    pub(super) image: Arc<RenderImage>,
    pub(super) key: PageRenderSignatureKey,
    pub(super) revision: Option<L1FrameRevision>,
    pub(super) upload_key: GpuUploadFailureKey,
    pub(super) retrying: bool,
    pub(super) terminal_error: bool,
}

impl ViewerCanvasWarmup {
    fn same_as(&self, other: &Self) -> bool {
        self.page == other.page
            && self.image.id == other.image.id
            && self.key == other.key
            && self.revision == other.revision
            && self.upload_key == other.upload_key
            && self.retrying == other.retrying
            && self.terminal_error == other.terminal_error
    }
}

#[derive(Clone)]
pub(super) struct BoundaryPreviewSnapshot {
    pub(super) direction: BoundaryPreviewDirection,
    pub(super) image: Arc<RenderImage>,
    pub(super) label: String,
    pub(super) title: String,
    pub(super) card_x: f32,
    pub(super) card_y: f32,
    pub(super) card_width: f32,
    pub(super) card_height: f32,
    pub(super) thumb_width: f32,
    pub(super) thumb_height: f32,
    pub(super) title_height: f32,
    pub(super) hud_font_size: f32,
    pub(super) line_height: f32,
}

impl BoundaryPreviewSnapshot {
    fn same_as(&self, other: &Self) -> bool {
        self.direction == other.direction
            && self.image.id == other.image.id
            && self.label == other.label
            && self.title == other.title
            && self.card_x == other.card_x
            && self.card_y == other.card_y
            && self.card_width == other.card_width
            && self.card_height == other.card_height
            && self.thumb_width == other.thumb_width
            && self.thumb_height == other.thumb_height
            && self.title_height == other.title_height
            && self.hud_font_size == other.hud_font_size
            && self.line_height == other.line_height
    }
}

#[derive(Clone)]
pub(super) struct ViewerCanvasInput {
    pub(super) pages: Vec<ViewerCanvasPage>,
    pub(super) warmups: Vec<ViewerCanvasWarmup>,
    pub(super) page_layout: ViewerPagesLayout,
    pub(super) retained_book_display: bool,
    pub(super) slideshow_active: bool,
    pub(super) pending_placeholder_visible: bool,
    pub(super) display_error: Option<String>,
    pub(super) language: UiLanguage,
    pub(super) range_start: Option<u32>,
    pub(super) range_end: Option<u32>,
    pub(super) boundary_preview: Option<BoundaryPreviewSnapshot>,
}

impl Default for ViewerCanvasInput {
    fn default() -> Self {
        Self {
            pages: Vec::new(),
            warmups: Vec::new(),
            page_layout: ViewerPagesLayout::default(),
            retained_book_display: false,
            slideshow_active: false,
            pending_placeholder_visible: false,
            display_error: None,
            language: UiLanguage::English,
            range_start: None,
            range_end: None,
            boundary_preview: None,
        }
    }
}

impl ViewerCanvasInput {
    fn same_as(&self, other: &Self) -> bool {
        self.pages.len() == other.pages.len()
            && self
                .pages
                .iter()
                .zip(&other.pages)
                .all(|(left, right)| left.same_as(right))
            && self.warmups.len() == other.warmups.len()
            && self
                .warmups
                .iter()
                .zip(&other.warmups)
                .all(|(left, right)| left.same_as(right))
            && self.page_layout == other.page_layout
            && self.retained_book_display == other.retained_book_display
            && self.slideshow_active == other.slideshow_active
            && self.pending_placeholder_visible == other.pending_placeholder_visible
            && self.display_error == other.display_error
            && self.language == other.language
            && self.range_start == other.range_start
            && self.range_end == other.range_end
            && match (
                self.boundary_preview.as_ref(),
                other.boundary_preview.as_ref(),
            ) {
                (None, None) => true,
                (Some(left), Some(right)) => left.same_as(right),
                _ => false,
            }
    }
}

pub(super) struct ViewerCanvas {
    viewer: WeakEntity<ViewerWindow>,
    input: ViewerCanvasInput,
    hit_test_generation: u64,
    occlusion_hit_regions: Vec<ViewerCanvasHitRegion>,
}

impl ViewerCanvas {
    pub(super) fn new(viewer: WeakEntity<ViewerWindow>, input: ViewerCanvasInput) -> Self {
        Self {
            viewer,
            input,
            hit_test_generation: 0,
            occlusion_hit_regions: Vec::new(),
        }
    }

    pub(super) fn update_input(&mut self, input: ViewerCanvasInput, cx: &mut Context<Self>) {
        if self.input.same_as(&input) {
            self.input = input;
            return;
        }
        self.input = input;
        self.hit_test_generation = self.hit_test_generation.wrapping_add(1);
        self.occlusion_hit_regions.clear();
        cx.notify();
    }

    pub(super) fn page_on_reading_area_side(
        &self,
        x: f32,
        y: f32,
        reading_area: (f32, f32, f32, f32),
    ) -> Option<u32> {
        if self.input.pending_placeholder_visible
            || self
                .occlusion_hit_regions
                .iter()
                .any(|region| region.contains(x, y))
        {
            return None;
        }
        if let Some(preview) = self.input.boundary_preview.as_ref() {
            let preview_region = ViewerCanvasHitRegion {
                left: reading_area.0 + preview.card_x,
                top: reading_area.1 + preview.card_y,
                width: preview.card_width,
                height: preview.card_height,
            };
            if preview_region.contains(x, y) {
                return None;
            }
        }

        let reading_area_region = ViewerCanvasHitRegion {
            left: reading_area.0,
            top: reading_area.1,
            width: reading_area.2,
            height: reading_area.3,
        };
        if !reading_area_region.contains(x, y) || self.input.pages.len() != 2 {
            return None;
        }
        // Canvas input pages are in rendered left-to-right order; the divider splits their slots.
        let divider_x = reading_area_region.left + self.input.page_layout.divider_x?;
        let rendered_page_index = if x < divider_x { 0 } else { 1 };
        self.input
            .pages
            .get(rendered_page_index)
            .map(|page| page.resolved.page)
    }

    fn record_occlusion_hit_region(&mut self, generation: u64, region: ViewerCanvasHitRegion) {
        if self.hit_test_generation != generation {
            return;
        }
        if let Some(current) = self.occlusion_hit_regions.first_mut() {
            *current = region;
        } else {
            self.occlusion_hit_regions.push(region);
        }
    }

    fn page_image_element(
        image: Arc<RenderImage>,
        upload_key: GpuUploadFailureKey,
        retrying: bool,
        future_frame_key: Option<PageRenderSignatureKey>,
        viewer: WeakEntity<ViewerWindow>,
    ) -> AnyElement {
        let retry_image = image.clone();
        let image_element_id = image.id.0;
        let open_generation = upload_key.open_generation;
        let painter = gpui_kit::canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let image_bounds = ObjectFit::Contain.get_bounds(bounds, image.size(0));
                let result = window.paint_image(
                    bounds,
                    image_bounds,
                    gpui_kit::Corners::default(),
                    image.clone(),
                    0,
                    false,
                );

                match result {
                    Ok(()) if retrying || future_frame_key.is_some() => {
                        let viewer = viewer.clone();
                        let upload_key = upload_key.clone();
                        let image_id = image.id.0;
                        window.defer(cx, move |_, cx| {
                            let _ = viewer.update(cx, |this, cx| {
                                if let Some(frame_key) = future_frame_key {
                                    this.mark_warmup_image_painted(
                                        frame_key,
                                        image_id,
                                        open_generation,
                                        &upload_key.source,
                                        cx,
                                    );
                                }
                                if retrying {
                                    this.handle_gpu_upload_success(&upload_key, cx);
                                }
                            });
                        });
                    }
                    Ok(()) => {}
                    Err(error) => {
                        let _ = window.drop_image(image.clone());
                        let viewer = viewer.clone();
                        let upload_key = upload_key.clone();
                        let image = retry_image.clone();
                        let error = error.to_string();
                        window.defer(cx, move |window, cx| {
                            let _ = viewer.update(cx, |this, cx| {
                                if future_frame_key.is_some_and(|frame_key| {
                                    !this
                                        .l1_frames
                                        .warmup_frames
                                        .peek(&frame_key)
                                        .is_some_and(|current| current.id.0 == image.id.0)
                                }) {
                                    return;
                                }
                                if future_frame_key.is_none()
                                    && !this.is_current_display_upload_target(&upload_key, &image)
                                {
                                    return;
                                }
                                this.handle_gpu_upload_failure(
                                    upload_key, image, error, window, cx,
                                );
                            });
                        });
                    }
                }
            },
        )
        .size_full();
        div()
            .id(("viewer-page-image", image_element_id))
            .size_full()
            .child(painter)
            .into_any_element()
    }

    fn render_page_element(
        &self,
        slot_index: usize,
        page_snapshot: &ViewerCanvasPage,
        visible_bounds: Option<(u32, u32)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let page = page_snapshot.resolved.page;
        let viewer = self.viewer.clone();
        let page_menu = move |menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>| {
            let Some(viewer) = viewer.upgrade() else {
                return menu;
            };
            let args = viewer.read_with(cx, |this, _| {
                this.context_menu_args(Some(page), viewer.downgrade())
            });
            let dismiss_view = viewer.downgrade();
            let subscription = cx.subscribe_self(move |_, _: &DismissEvent, cx| {
                let _ = dismiss_view.update(cx, |this, _| {
                    this.active_filter_context_menu = None;
                });
            });
            let menu_entity = cx.entity().downgrade();
            let args = args;
            viewer.update(cx, |this, cx| {
                this.context_menu_dismiss_subscription = Some(subscription);
                this.active_filter_context_menu = Some((menu_entity, args.clone()));
                this.request_filter_state(cx);
            });
            add_viewer_context_menu(menu, args, window, cx)
        };
        let input = &self.input;
        let overlay = match (input.range_start, input.range_end) {
            (Some(start), Some(end)) if (start.min(end)..=start.max(end)).contains(&page) => {
                Some((
                    format!("Delete Range: {}p - {}p", start + 1, end + 1),
                    rgb(0xdc2626),
                ))
            }
            (Some(start), None) => visible_bounds.and_then(|(visible_min, visible_max)| {
                let low = start.min(visible_min);
                let high = start.max(visible_max);
                (low..=high).contains(&page).then(|| {
                    if page == start {
                        (format!("Delete Range: Start {}p", start + 1), rgb(0x2563eb))
                    } else {
                        (
                            format!("Delete Range: Start {}p …", start + 1),
                            rgb(0xd97706),
                        )
                    }
                })
            }),
            _ => None,
        };
        let (slot_width, slot_height) = input
            .page_layout
            .page_slots
            .get(slot_index)
            .copied()
            .unwrap_or((1., 1.));
        let image_element = if let Some(error) = page_snapshot.terminal_error.as_ref() {
            let retry_key = page_snapshot.upload_key.clone();
            let viewer = self.viewer.clone();
            div()
                .size_full()
                .flex()
                .flex_col()
                .justify_center()
                .items_center()
                .p(px(12.))
                .gap(px(8.))
                .text_size(px(14.))
                .text_color(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::Destructive,
                ))
                .child(format!("GPU image upload failed: {error}"))
                .child(
                    Button::new(("viewer-gpu-upload-retry", page))
                        .label(match input.language {
                            UiLanguage::English => "Retry GPU upload",
                            UiLanguage::Japanese => "GPUアップロードを再試行",
                        })
                        .on_click(move |_, _, cx| {
                            let _ = viewer.update(cx, |this, cx| {
                                this.l1_frames
                                    .gpu_upload_failure_attempts
                                    .remove(&retry_key);
                                this.l1_frames.gpu_upload_terminal_errors.remove(&retry_key);
                                this.schedule_gpu_warmup_reconcile(cx);
                                cx.notify();
                            });
                        }),
                )
                .into_any_element()
        } else if let Some(image) = page_snapshot.resolved.image.as_ref() {
            Self::page_image_element(
                image.clone(),
                page_snapshot.upload_key.clone(),
                page_snapshot.retrying,
                None,
                self.viewer.clone(),
            )
        } else {
            div().size_full().into_any_element()
        };
        let mut element = div()
            .relative()
            .w(px(slot_width))
            .h(px(slot_height))
            .min_w(px(0.))
            .flex()
            .justify_center()
            .items_center()
            .child(image_element);
        if let Some((label, color)) = overlay {
            element = element.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(48f32.min(slot_height)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(color.alpha(120.0 / 255.0))
                    .text_size(px(24.))
                    .text_color(rgb(0xffffff))
                    .child(label),
            );
        }
        if input.retained_book_display || input.slideshow_active {
            element.into_any_element()
        } else {
            element.context_menu(page_menu).into_any_element()
        }
    }

    fn boundary_preview_element(
        &self,
        preview: &BoundaryPreviewSnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let viewer = self.viewer.clone();
        let canvas = cx.entity().downgrade();
        let hit_test_generation = self.hit_test_generation;
        let mut card = div()
            .id("boundary-preview-card")
            .absolute()
            .top(px(preview.card_y))
            .left(px(preview.card_x))
            .w(px(preview.card_width))
            .h(px(preview.card_height))
            .group("boundary-preview-card")
            .rounded(px(8.))
            .bg(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Background,
            ))
            .border_1()
            .border_color(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Border,
            ))
            .cursor_pointer()
            .hover(|style| {
                style.border_color(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::Border,
                ))
            })
            .on_click(move |_, _, cx| {
                let _ = viewer.update(cx, |this, cx| this.enter_boundary_preview(cx));
            });
        let viewer = self.viewer.clone();
        let close = div()
            .id("close-boundary-preview")
            .w(px(14.))
            .h(px(14.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(3.))
            .text_size(px(11.5))
            .text_color(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Foreground,
            ))
            .group_hover("boundary-preview-card", |style| {
                style
                    .border_1()
                    .border_color(crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::Border,
                    ))
            })
            .hover(|style| {
                style
                    .border_1()
                    .border_color(crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::Border,
                    ))
            })
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                let _ = viewer.update(cx, |this, cx| {
                    this.clear_boundary_preview();
                    cx.notify();
                });
            })
            .child(dialog_close_icon(11.5, cx));
        card = card
            .child(
                div()
                    .absolute()
                    .left(px(8.))
                    .right(px(8.))
                    .top(px(8.))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(14.))
                    .text_color(crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::Foreground,
                    ))
                    .child(preview.label.clone())
                    .child(close),
            )
            .child(
                div()
                    .absolute()
                    .left(px(8.))
                    .top(px(32.))
                    .w(px(preview.thumb_width))
                    .h(px(preview.thumb_height))
                    .rounded(px(4.))
                    .bg(crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::Border,
                    ))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .child(
                        img(preview.image.clone())
                            .size_full()
                            .object_fit(ObjectFit::Contain),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .left(px(8.))
                    .right(px(8.))
                    .top(px(38. + preview.thumb_height))
                    .h(px(preview.title_height))
                    .overflow_hidden()
                    .w_full()
                    .whitespace_normal()
                    .line_clamp(3)
                    .text_ellipsis()
                    .text_size(px(preview.hud_font_size))
                    .line_height(px(preview.line_height))
                    .text_color(crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::Foreground,
                    ))
                    .child(preview.title.clone()),
            );
        let occlusion_measurement = gpui_kit::canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let region = ViewerCanvasHitRegion {
                    left: bounds.origin.x / px(1.),
                    top: bounds.origin.y / px(1.),
                    width: bounds.size.width / px(1.),
                    height: bounds.size.height / px(1.),
                };
                let canvas = canvas.clone();
                window.defer(cx, move |_, cx| {
                    let _ = canvas.update(cx, |canvas, _| {
                        canvas.record_occlusion_hit_region(hit_test_generation, region);
                    });
                });
            },
        )
        .absolute()
        .inset_0();
        card = card.child(occlusion_measurement);
        card.into_any_element()
    }
}

impl Render for ViewerCanvas {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Preview occlusion bounds come from the rendered card, so rebuild them
        // whenever layout paints.
        self.hit_test_generation = self.hit_test_generation.wrapping_add(1);
        self.occlusion_hit_regions.clear();
        let input = &self.input;

        let visible_bounds: Option<(u32, u32)> = input.pages.iter().fold(None, |bounds, page| {
            Some(
                bounds.map_or((page.resolved.page, page.resolved.page), |(low, high)| {
                    (low.min(page.resolved.page), high.max(page.resolved.page))
                }),
            )
        });
        let mut page_elements = input
            .pages
            .iter()
            .enumerate()
            .map(|(slot, page)| self.render_page_element(slot, page, visible_bounds, cx))
            .collect::<Vec<_>>();
        if let Some((blank_index, (slot_width, slot_height))) = input.page_layout.blank_slot {
            let blank_slot = div()
                .w(px(slot_width))
                .h(px(slot_height))
                .min_w(px(0.))
                .bg(rgb(0xffffff))
                .into_any_element();
            page_elements.insert(blank_index.min(page_elements.len()), blank_slot);
        }
        let mut warmup_elements = Vec::with_capacity(input.warmups.len());
        for warmup in &input.warmups {
            let image_element = if warmup.terminal_error {
                div().size_full().into_any_element()
            } else {
                Self::page_image_element(
                    warmup.image.clone(),
                    warmup.upload_key.clone(),
                    warmup.retrying,
                    Some(warmup.key),
                    self.viewer.clone(),
                )
            };
            warmup_elements.push(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w(px(1.))
                    .h(px(1.))
                    .opacity(0.)
                    .child(image_element)
                    .into_any_element(),
            );
        }
        let mut canvas = div()
            .relative()
            .flex_1()
            .min_h(px(0.))
            .min_w(px(0.))
            .flex()
            .justify_center()
            .items_center()
            .children(page_elements)
            .children(warmup_elements)
            .children(input.pending_placeholder_visible.then(|| {
                div()
                    .absolute()
                    .inset_0()
                    .bg(rgb(0xffffff))
                    .into_any_element()
            }))
            .children(
                input
                    .page_layout
                    .divider_x
                    .filter(|_| !input.pending_placeholder_visible)
                    .map(|divider_x| {
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(px(divider_x))
                            .w(px(1.))
                            .bg(crate::gpui_port::theme::color(
                                cx,
                                crate::gpui_port::theme::UiColor::Border,
                            ))
                            .into_any_element()
                    }),
            )
            .children(input.display_error.as_ref().map(|error| {
                div()
                    .absolute()
                    .top(px(12.))
                    .left(px(12.))
                    .right(px(12.))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .rounded(px(4.))
                            .px(px(12.))
                            .py(px(8.))
                            .bg(crate::gpui_port::theme::color(
                                cx,
                                crate::gpui_port::theme::UiColor::Destructive,
                            ))
                            .text_color(rgb(0xffffff))
                            .text_size(px(14.))
                            .child(format!(
                                "{}: {error}",
                                tr(input.language, TextKey::ErrorTitle)
                            )),
                    )
                    .into_any_element()
            }));
        if let Some(preview) = input.boundary_preview.as_ref() {
            canvas = canvas.child(self.boundary_preview_element(preview, cx));
        }
        canvas
    }
}
