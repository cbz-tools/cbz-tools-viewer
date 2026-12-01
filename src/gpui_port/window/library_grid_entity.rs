use super::*;
use std::hash::{Hash, Hasher};

pub(super) struct LibraryGridItem {
    title: gpui_kit::SharedString,
    is_folder: bool,
    is_video: bool,
    hover_needs_delay: bool,
    hud_badge: Option<String>,
    id: Option<BookId>,
    cell_in_selection: bool,
    drag_paths: Option<Arc<Vec<PathBuf>>>,
    cover: Option<Arc<RenderImage>>,
    favorite: bool,
    thumbnail_failed: bool,
    reading_label: Option<String>,
    page_map_failed: bool,
}

#[derive(Clone)]
pub(super) struct LibraryGridInput {
    signature: Option<u64>,
    geometry: Option<LibraryGridGeometry>,
    visible: usize,
    visible_revision: u64,
    selection_revision: u64,
    rows: usize,
    row_sizes: Option<LibraryGridRowSizes>,
    scrollbar_visible: bool,
    displayed: bool,
    preview_active: bool,
    preview_image_visible: bool,
    drag_allowed: bool,
    selected_archives: Option<Arc<Vec<PathBuf>>>,
    hud_enabled: bool,
    hud_font_size: f32,
    selection_style: LibraryCardSelectionStyle,
    hud_style: LibraryHudStyle,
    language: UiLanguage,
}

pub(super) enum LibraryGridEvent {
    Select {
        id: BookId,
        visible_revision: u64,
        extend: bool,
        toggle: bool,
    },
    Open {
        id: BookId,
        visible_revision: u64,
    },
    Hover {
        id: BookId,
        visible_revision: u64,
        hovered: bool,
        delayed: bool,
    },
    PointerMove {
        id: BookId,
        visible_revision: u64,
        x: f32,
        y: f32,
    },
}

pub(super) struct LibraryGrid {
    input: LibraryGridInput,
    scroll: VirtualListScrollHandle,
    library: WeakEntity<LibraryWindow>,
}

impl EventEmitter<LibraryGridEvent> for LibraryGrid {}

impl LibraryGrid {
    pub(super) fn empty_input(settings: &AppSettings) -> LibraryGridInput {
        LibraryGridInput {
            signature: None,
            geometry: None,
            visible: 0,
            visible_revision: 0,
            selection_revision: 0,
            rows: 0,
            row_sizes: None,
            scrollbar_visible: false,
            displayed: false,
            preview_active: false,
            preview_image_visible: false,
            drag_allowed: false,
            selected_archives: None,
            hud_enabled: settings.library_hud_mode == LibraryHudMode::On,
            hud_font_size: settings.library_hud_font_size(),
            selection_style: settings.library_card_selection_style,
            hud_style: settings.library_hud_style,
            language: settings.ui_language,
        }
    }

    pub(super) fn new(
        input: LibraryGridInput,
        scroll: VirtualListScrollHandle,
        library: WeakEntity<LibraryWindow>,
    ) -> Self {
        Self {
            input,
            scroll,
            library,
        }
    }

    pub(super) fn update_input(&mut self, input: LibraryGridInput, cx: &mut Context<Self>) {
        if self.input.signature == input.signature {
            return;
        }
        self.input = input;
        cx.notify();
    }

    fn emit(&self, event: LibraryGridEvent, cx: &mut Context<Self>) {
        cx.emit(event);
    }

    fn card(
        &self,
        at: usize,
        geometry: LibraryGridGeometry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let visible_revision = self.input.visible_revision;
        let selection_revision = self.input.selection_revision;
        let drag_allowed = self.input.drag_allowed;
        let selected_archives = self.input.selected_archives.clone();
        let hud_enabled = self.input.hud_enabled;
        let Some(item) = self.library.upgrade().and_then(|library| {
            library.read_with(cx, |this, _| {
                if this.model.visible_revision() != visible_revision
                    || this.model.selection_revision() != selection_revision
                {
                    return None;
                }
                let entry = this.model.visible_entry(at)?;
                let id = LibraryModel::selection_id(entry);
                let selected = id
                    .as_ref()
                    .is_some_and(|id| this.model.selected.contains(id));
                let cell_in_selection = selected
                    || id
                        .as_ref()
                        .is_some_and(|id| this.model.primary.as_ref() == Some(id));
                let is_archive = matches!(entry, LibraryEntry::Archive(_));
                let is_folder = matches!(entry, LibraryEntry::Folder(_));
                let is_video = matches!(entry, LibraryEntry::VideoFile(_));
                let drag_paths = (drag_allowed && cell_in_selection && is_archive)
                    .then(|| selected_archives.clone())
                    .flatten();
                let cover = this.cover_image(entry);
                let favorite = this.model.is_favorite(entry);
                let reading_label = if is_folder || is_video {
                    None
                } else {
                    card_reading_label(
                        &this
                            .model
                            .book_settings
                            .get(book_settings_path_ref(entry.path())),
                        this.app_settings.ui_language,
                    )
                };
                let page_map_failed = this.cached_card_page_map_failed(entry);
                let thumbnail_failed = id
                    .as_ref()
                    .is_some_and(|id| this.thumbnail_store.is_failed(id));
                let title = gpui_kit::SharedString::from(match entry {
                    LibraryEntry::Folder(meta) => Arc::clone(&meta.title),
                    LibraryEntry::FolderBook(meta) => Arc::clone(&meta.title),
                    LibraryEntry::ImageFile(meta) => Arc::clone(&meta.title),
                    LibraryEntry::VideoFile(meta) => Arc::clone(&meta.title),
                    LibraryEntry::Archive(meta) => Arc::clone(&meta.title),
                });
                let hover_needs_delay = preview_needs_hover_delay(entry);
                let hud_badge = (hud_enabled && !is_folder)
                    .then(|| card_hud_badge(entry))
                    .flatten();
                Some(LibraryGridItem {
                    title,
                    is_folder,
                    is_video,
                    hover_needs_delay,
                    hud_badge,
                    id,
                    cell_in_selection,
                    drag_paths,
                    cover,
                    favorite,
                    thumbnail_failed,
                    reading_label,
                    page_map_failed,
                })
            })
        }) else {
            return div().flex_1().into_any_element();
        };
        self.render_card_item(at, geometry, item, window, cx)
    }

    fn render_card_item(
        &self,
        at: usize,
        geometry: LibraryGridGeometry,
        item: LibraryGridItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let thumb_w = geometry.thumb_width;
        let thumb_h = geometry.thumb_height;
        let selection_style = self.input.selection_style;
        let cell_in_selection = item.cell_in_selection;
        let drag_paths = item.drag_paths.clone();
        let drag_label = if drag_paths.as_ref().is_some_and(|paths| paths.len() == 1) {
            drag_paths.as_ref().expect("single drag has paths")[0]
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        } else {
            format!(
                "{} items",
                drag_paths.as_ref().map_or(0, |paths| paths.len())
            )
        };
        let thumb = self
            .render_card_thumbnail(
                &item,
                geometry,
                CardThumbnailState {
                    favorite: item.favorite,
                    hud_enabled: self.input.hud_enabled,
                    hud_font_size: self.input.hud_font_size,
                    selection_style,
                    hud_style: self.input.hud_style,
                    reading_label: item.reading_label.clone(),
                    page_map_failed: item.page_map_failed,
                    cell_in_selection,
                },
                window,
                cx,
            )
            .id(("entry-thumb", at));
        let library = self.library.clone();
        let card_hover_group = format!("library-card-{at}");
        let card_hover_outline =
            crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Accent).alpha(0.7);
        let entry_id = item.id.clone();
        let visible_revision = self.input.visible_revision;
        let selection_revision = self.input.selection_revision;
        let hover_needs_delay = item.hover_needs_delay;
        let card = div()
            .id(("entry", at))
            .relative()
            .group(card_hover_group.clone())
            .w(px(thumb_w))
            .h(px(thumb_h))
            .flex_shrink_0()
            .text_color(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Foreground,
            ))
            .on_click(cx.listener({
                let open_id = entry_id.clone();
                move |this, event: &ClickEvent, _, cx| {
                    if event.is_keyboard() || !event.standard_click() {
                        return;
                    }
                    if let Some(id) = open_id.clone() {
                        if event.click_count() >= 2 {
                            this.emit(
                                LibraryGridEvent::Open {
                                    id,
                                    visible_revision,
                                },
                                cx,
                            );
                        } else {
                        let extend = matches!(event, ClickEvent::Mouse(mouse) if mouse.down.modifiers.shift);
                        let toggle = matches!(event, ClickEvent::Mouse(mouse) if mouse.down.modifiers.control || mouse.down.modifiers.platform);
                            this.emit(
                                LibraryGridEvent::Select {
                                    id,
                                    visible_revision,
                                    extend,
                                    toggle,
                                },
                                cx,
                            );
                        }
                    }
                }
            }))
        .child(self.attach_card_thumbnail_events(
            thumb,
            CardThumbnailInteraction {
                drag_paths: drag_paths.clone(),
                drag_label: drag_label.clone(),
                library: library.clone(),
                entry_id: entry_id.clone(),
                visible_revision,
                selection_revision,
            },
            cx,
        ));
        let mut card = self
            .attach_card_pointer_events(
                card,
                entry_id.clone(),
                visible_revision,
                hover_needs_delay,
                cx,
            )
            .context_menu(move |menu, window, cx| {
                let Some(library_entity) = library.upgrade() else {
                    return menu;
                };
                let id = entry_id.clone();
                let args = library_entity.read_with(cx, |this, _| {
                    id.and_then(|id| {
                        this.card_context_menu_args(id, visible_revision, library_entity.clone())
                    })
                });
                if let Some(args) = args {
                    add_library_card_context_menu(menu, args, window, cx)
                } else {
                    menu
                }
            });
        if !cell_in_selection {
            card = card.child(
                div()
                    .absolute()
                    .left(px(-3.))
                    .top(px(-3.))
                    .w(px(thumb_w + 6.))
                    .h(px(thumb_h + 6.))
                    .rounded(px(5.))
                    .border_2()
                    .border_color(rgba(0x00000000))
                    .group_hover(card_hover_group, move |style| {
                        style.border_color(card_hover_outline)
                    }),
            );
        } else {
            card = card.child(
                div()
                    .absolute()
                    .left(px(-3.))
                    .top(px(-3.))
                    .w(px(thumb_w + 6.))
                    .h(px(thumb_h + 6.))
                    .rounded(px(5.))
                    .border_6()
                    .border_color(rgb(card_selection_border(selection_style))),
            );
        }
        card.into_any_element()
    }

    fn attach_card_thumbnail_events(
        &self,
        thumb: gpui_kit::Stateful<Div>,
        interaction: CardThumbnailInteraction,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Stateful<Div> {
        let CardThumbnailInteraction {
            drag_paths,
            drag_label,
            library,
            entry_id,
            visible_revision,
            selection_revision,
        } = interaction;
        thumb
            .on_click(cx.listener({
                let id = entry_id.clone();
                move |this, event: &ClickEvent, _, cx| {
                if event.is_keyboard()
                    && event.standard_click()
                    && let Some(id) = id.clone()
                {
                    this.emit(
                        LibraryGridEvent::Select {
                            id,
                            visible_revision,
                            extend: false,
                            toggle: false,
                        },
                        cx,
                    );
                }
                }
            }))
            .when(
                drag_paths.as_ref().is_some_and(|paths| !paths.is_empty()),
                |thumb| {
                    let drag_paths = Arc::clone(drag_paths.as_ref().expect("drag paths present"));
                    let drag_label = drag_label.clone();
                    let drag_library = library.clone();
                    let payload_library = library.clone();
                    let drag_id = entry_id.clone();
                    let payload_id = entry_id.clone();
                    thumb
                        .on_drag(Arc::clone(&drag_paths), move |paths, _, window, cx| {
                            let is_current = drag_library
                                .upgrade()
                            .map(|entity| {
                                    entity.read_with(cx, |this, _| {
                                        this.model.visible_revision() == visible_revision
                                            && this.model.selection_revision()
                                                == selection_revision
                                            && drag_id.as_ref().is_some_and(|id| {
                                                this.model
                                                    .visible_index_for_selection(id)
                                                    .is_some()
                                            })
                                    })
                                })
                                .unwrap_or(false);
                            if !is_current {
                                return cx.new(|_| DragPreview(String::new()));
                            }
                            #[cfg(windows)]
                            if let Err(error) = crate::platform::windows_dispatch::queue_file_drag(window, paths.as_ref()) {
                                tracing::error!(
                                    count = paths.len(),
                                    first = %paths.first().map_or_else(String::new, |path| path.display().to_string()),
                                    error = %error,
                                    "external drag failed to queue"
                                );
                            }
                            let label = if paths.len() == 1 {
                                paths[0].file_name().unwrap_or_default().to_string_lossy().into_owned()
                            } else {
                                drag_label.clone()
                            };
                            cx.new(|_| DragPreview(label))
                        })
                        .external_drag_payload(move |paths: &Arc<Vec<PathBuf>>, _, cx| {
                            let is_current = payload_library
                                .upgrade()
                            .map(|entity| {
                                    entity.read_with(cx, |this, _| {
                                        this.model.visible_revision() == visible_revision
                                            && this.model.selection_revision()
                                                == selection_revision
                                            && payload_id.as_ref().is_some_and(|id| {
                                                this.model
                                                    .visible_index_for_selection(id)
                                                    .is_some()
                                            })
                                    })
                                })
                                .unwrap_or(false);
                            (is_current && !paths.is_empty()).then(|| ExternalDragPayload::Files(
                                FileDragPaths::new(paths.iter().map(|path| (path.clone(), path.is_dir())))
                            ))
                        })
                },
            )
    }

    fn attach_card_pointer_events(
        &self,
        card: gpui_kit::Stateful<Div>,
        entry_id: Option<BookId>,
        visible_revision: u64,
        hover_needs_delay: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Stateful<Div> {
        card.on_hover(cx.listener({
            let id = entry_id.clone();
            move |this, hovered: &bool, _, cx| {
                if let Some(id) = id.clone() {
                    this.emit(
                        LibraryGridEvent::Hover {
                            id,
                            visible_revision,
                            hovered: *hovered,
                            delayed: hover_needs_delay,
                        },
                        cx,
                    );
                }
            }
        }))
        .on_mouse_move(cx.listener({
            let id = entry_id.clone();
            move |this, event: &MouseMoveEvent, _, cx| {
                if let Some(id) = id.clone() {
                    this.emit(
                        LibraryGridEvent::PointerMove {
                            id,
                            visible_revision,
                            x: event.position.x / px(1.),
                            y: event.position.y / px(1.),
                        },
                        cx,
                    );
                }
            }
        }))
    }

    fn render_card_thumbnail(
        &self,
        item: &LibraryGridItem,
        geometry: LibraryGridGeometry,
        state: CardThumbnailState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let CardThumbnailState {
            favorite,
            hud_enabled,
            hud_font_size,
            selection_style,
            hud_style,
            reading_label,
            page_map_failed,
            cell_in_selection,
        } = state;
        let thumb_w = geometry.thumb_width;
        let thumb_h = geometry.thumb_height;
        let is_folder = item.is_folder;
        let content: AnyElement = if let Some(image) = &item.cover {
            img(image.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        } else {
            let icon_size =
                (thumb_w.min(thumb_h) * 0.34).clamp(18., 56.) * if is_folder { 1.25 } else { 1. };
            let icon = if is_folder {
                AssetIconName::Folder
            } else if item.thumbnail_failed && item.is_video {
                AssetIconName::Video
            } else if item.thumbnail_failed {
                AssetIconName::CircleAlert
            } else {
                AssetIconName::LoaderCircle
            };
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .bg(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::Border,
                ))
                .child(crate::gpui_port::components::icon(
                    icon,
                    icon_size,
                    crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::MutedForeground,
                    ),
                ))
                .into_any_element()
        };
        let mut thumb = div()
            .h(px(thumb_h))
            .w_full()
            .relative()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .child(content);
        if hud_enabled || is_folder {
            let (title_bg, title_fg) =
                card_hud_palette(hud_style, selection_style, cell_in_selection, 185);
            let line_h = (hud_font_size + 2.).max(14.);
            let title_h = line_h * 3. + 6.;
            thumb = thumb.child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(px(title_h))
                    .overflow_hidden()
                    .rounded_bl(px(5.))
                    .rounded_br(px(5.))
                    .bg(rgba(title_bg))
                    .child(
                        div()
                            .absolute()
                            .left(px(5.))
                            .right(px(5.))
                            .top(px(3.))
                            .h(px(line_h * 3.))
                            .overflow_hidden()
                            .whitespace_normal()
                            .line_clamp(3)
                            .text_ellipsis()
                            .text_color(rgb(title_fg))
                            .text_size(px(hud_font_size))
                            .line_height(px(line_h))
                            .child(item.title.clone()),
                    ),
            );
        }
        if hud_enabled && !is_folder {
            thumb = thumb.children(card_metadata_overlays(
                item.hud_badge.as_deref(),
                CardMetadataContext {
                    thumb_w,
                    thumb_h,
                    favorite,
                    hud_font_size,
                    selection_style,
                    hud_style,
                    reading_label,
                    page_map_failed,
                    cell_in_selection,
                    language: self.input.language,
                },
                window,
            ));
        }
        thumb
    }

    fn grid(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(geometry) = self.input.geometry else {
            return div().flex_1().min_h(px(0.)).into_any_element();
        };
        let cols = geometry.columns;
        let item_count = self.input.visible;
        let rows = self.input.rows;
        let Some(row_sizes) = self.input.row_sizes.as_ref() else {
            return div().flex_1().min_h(px(0.)).into_any_element();
        };
        let row_sizes = Rc::clone(row_sizes);
        let mut list = v_virtual_list(
            cx.entity(),
            "library-content",
            row_sizes,
            move |this, range, window, cx| {
                range
                    .map(|row| {
                        let first = row * cols;
                        let end = (first + cols).min(item_count);
                        library_grid_row_shell(row, geometry, rows)
                            .children((first..end).map(|idx| this.card(idx, geometry, window, cx)))
                    })
                    .collect::<Vec<_>>()
            },
        )
        .with_scroll_handle(&self.scroll);
        list.style().overflow.y = Some(gpui_kit::Overflow::Scroll);
        list.style().restrict_scroll_to_axis = Some(true);
        let list = list.track_scroll(&self.scroll).flex_1();
        let mut content = div()
            .relative()
            .flex_1()
            .min_h(px(0.))
            .min_w(px(0.))
            .flex()
            .child(div().flex_1().min_h(px(0.)).min_w(px(0.)).child(list));
        if self.input.scrollbar_visible {
            content = content.child(
                div()
                    .relative()
                    .w(px(LIBRARY_GRID_SCROLLBAR_WIDTH))
                    .h_full()
                    .flex_shrink_0()
                    .child(
                        Scrollbar::vertical(&self.scroll)
                            .mode(ScrollbarMode::Always)
                            .viewport_from_layout()
                            .styles(|styles| {
                                styles
                                    .track(|style| style.width(px(14.)))
                                    .thumb(|style| {
                                        style.width(px(10.)).inset(px(2.)).min_length(px(12.))
                                    })
                                    .thumb_hover(|style| {
                                        style.width(px(10.)).inset(px(2.)).min_length(px(12.))
                                    })
                            }),
                    ),
            );
        }
        let library = self.library.clone();
        let scroll = self.scroll.clone();
        let move_library = library.clone();
        let bubble_library = library.clone();
        let scroll_library = library.clone();
        content = content.child(
            gpui_kit::canvas(
                |_, _, _| {},
                move |_grid_bounds, _, window, cx| {
                    let _ = library.update(cx, |this, cx| {
                        let height = scroll.base_handle().bounds().size.height / px(1.);
                        if height.is_finite()
                            && this
                                .grid_viewport_height
                                .is_none_or(|previous| (previous - height).abs() > 0.5)
                        {
                            this.grid_viewport_height = Some(height);
                            cx.notify();
                        }
                        if this.grid_geometry.is_some_and(|geometry| {
                            this.visible_artifact_demand_key
                                != Some(this.visible_artifact_demand_key_for(geometry))
                        }) {
                            this.schedule_visible_artifact_reconcile(cx);
                        }
                    });
                    window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                        if phase.capture() {
                            let _ = scroll_library.update(cx, |this, cx| {
                                if this.settings_panel.is_none() {
                                    this.library_wheel(event, window, cx);
                                }
                            });
                        }
                    });
                    window.on_mouse_event(move |_: &MouseMoveEvent, phase, _, cx| {
                        if phase.bubble() {
                            let _ = move_library.update(cx, |this, cx| {
                                this.schedule_visible_artifact_reconcile(cx);
                            });
                        }
                    });
                    window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                        if phase.bubble() {
                            let _ = bubble_library.update(cx, |this, cx| {
                                this.schedule_visible_artifact_reconcile(cx);
                            });
                        }
                    });
                },
            )
            .absolute()
            .inset_0(),
        );
        content.into_any_element()
    }
}

impl Render for LibraryGrid {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.grid(cx)
    }
}

struct CardThumbnailInteraction {
    drag_paths: Option<Arc<Vec<PathBuf>>>,
    drag_label: String,
    library: WeakEntity<LibraryWindow>,
    entry_id: Option<BookId>,
    visible_revision: u64,
    selection_revision: u64,
}

struct CardThumbnailState {
    favorite: bool,
    hud_enabled: bool,
    hud_font_size: f32,
    selection_style: LibraryCardSelectionStyle,
    hud_style: LibraryHudStyle,
    reading_label: Option<String>,
    page_map_failed: bool,
    cell_in_selection: bool,
}

struct CardMetadataContext {
    thumb_w: f32,
    thumb_h: f32,
    favorite: bool,
    hud_font_size: f32,
    selection_style: LibraryCardSelectionStyle,
    hud_style: LibraryHudStyle,
    reading_label: Option<String>,
    page_map_failed: bool,
    cell_in_selection: bool,
    language: UiLanguage,
}

fn card_metadata_overlays(
    hud_badge: Option<&str>,
    context: CardMetadataContext,
    window: &mut Window,
) -> Vec<AnyElement> {
    let CardMetadataContext {
        thumb_w,
        thumb_h,
        favorite,
        hud_font_size,
        selection_style,
        hud_style,
        reading_label,
        page_map_failed,
        cell_in_selection,
        language,
    } = context;
    let mut overlays = Vec::new();
    let (badge_bg, badge_fg) = card_hud_palette(hud_style, selection_style, cell_in_selection, 165);
    if let Some(badge) = hud_badge {
        let line_h = (hud_font_size + 2.).max(14.);
        let font = library_hud_font(window);
        let lines = badge.lines().collect::<Vec<_>>();
        let text_width = lines
            .iter()
            .map(|line| measured_hud_text_width(window, &font, hud_font_size, line))
            .fold(0., f32::max);
        let badge_w = (text_width + 12.).clamp(24., thumb_w * 0.62);
        let badge_h = (line_h * lines.len() as f32 + 8.).clamp(16., 40.);
        let badge = lines.iter().enumerate().fold(
            div()
                .absolute()
                .top(px(5.))
                .left(px(5.))
                .w(px(badge_w))
                .h(px(badge_h))
                .rounded(px(4.))
                .bg(rgba(badge_bg)),
            |badge, (line, text)| {
                badge.child(
                    div()
                        .absolute()
                        .left(px(6.))
                        .right(px(6.))
                        .top(px(4. + line as f32 * line_h))
                        .h(px(line_h))
                        .whitespace_nowrap()
                        .text_color(rgb(badge_fg))
                        .text_size(px(hud_font_size))
                        .line_height(px(line_h))
                        .child((*text).to_owned()),
                )
            },
        );
        overlays.push(badge.into_any_element());
    }
    if favorite || reading_label.is_some() {
        let (favorite_bg, favorite_fg) =
            card_hud_palette(hud_style, selection_style, cell_in_selection, 165);
        let line_h = (hud_font_size + 2.).max(14.);
        let star_size = (line_h * 0.96).clamp(11., 19.);
        let font = library_hud_font(window);
        let reading_width = reading_label
            .as_ref()
            .map(|label| measured_hud_text_width(window, &font, hud_font_size, label))
            .unwrap_or(0.);
        let content_width = match (favorite, reading_label.is_some()) {
            (true, true) => reading_width + 6. + star_size,
            (true, false) => star_size,
            (false, true) => reading_width,
            (false, false) => 0.,
        };
        let content_height = if reading_label.is_some() {
            line_h
        } else {
            star_size
        };
        let badge_w = (content_width + 12.).clamp(24., thumb_w * 0.62);
        let badge_h = (content_height.max(star_size) + 8.).clamp(16., 40.);
        let mut badge = div()
            .absolute()
            .top(px(5.))
            .right(px(5.))
            .w(px(badge_w))
            .h(px(badge_h))
            .rounded(px(4.))
            .bg(rgba(favorite_bg));
        if favorite {
            badge = badge.child(
                div()
                    .absolute()
                    .right(px(6.))
                    .top(px((badge_h - star_size) * 0.5))
                    .w(px(star_size))
                    .h(px(star_size))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(crate::gpui_port::components::icon(
                        AssetIconName::StarFill,
                        star_size,
                        rgb(favorite_fg),
                    )),
            );
        }
        if let Some(reading) = reading_label {
            badge = badge.child(
                div()
                    .absolute()
                    .left(px(6.))
                    .right(px(if favorite { star_size + 12. } else { 6. }))
                    .top(px(4.))
                    .h(px(line_h))
                    .whitespace_nowrap()
                    .text_color(rgb(favorite_fg))
                    .text_size(px(hud_font_size))
                    .line_height(px(line_h))
                    .child(reading),
            );
        }
        overlays.push(badge.into_any_element());
    }
    if page_map_failed {
        let (failure_bg, failure_fg) =
            card_hud_palette(hud_style, selection_style, cell_in_selection, 220);
        let failure_label = tr(language, TextKey::PageMapUnavailableHud);
        let max_text_w = (thumb_w - 16.).max(20.);
        let font = library_hud_font(window);
        let line_h = (hud_font_size + 2.).max(14.);
        let run = TextRun {
            len: failure_label.len(),
            font,
            color: rgb(0x222222).into(),
            ..Default::default()
        };
        let failure_lines = window
            .text_system()
            .shape_text(
                failure_label.to_owned().into(),
                px(hud_font_size.clamp(8., 20.)),
                &[run],
                Some(px(max_text_w)),
                Some(2),
            )
            .unwrap_or_default();
        let text_w = failure_lines
            .iter()
            .map(|line| line.size(px(line_h)).width / px(1.))
            .fold(0., f32::max)
            .min(max_text_w);
        let panel_w = (text_w + 14.).clamp(24., thumb_w - 8.);
        let panel_h = line_h * failure_lines.len().max(1) as f32 + 10.;
        let panel = div()
            .absolute()
            .left(px((thumb_w - panel_w) * 0.5))
            .top(px(thumb_h * 0.42 - panel_h * 0.5))
            .w(px(panel_w))
            .h(px(panel_h))
            .rounded(px(4.))
            .bg(rgba(failure_bg))
            .child(
                div()
                    .absolute()
                    .left(px(7.))
                    .right(px(7.))
                    .top(px(5.))
                    .h(px(line_h * 2.))
                    .overflow_hidden()
                    .whitespace_normal()
                    .line_clamp(2)
                    .text_ellipsis()
                    .text_center()
                    .text_color(rgb(failure_fg))
                    .text_size(px(hud_font_size))
                    .line_height(px(line_h))
                    .child(failure_label.to_owned()),
            );
        overlays.push(panel.into_any_element());
    }
    overlays
}

impl LibraryWindow {
    pub(super) fn library_grid_input(&mut self) -> LibraryGridInput {
        let signature = self.library_grid_signature();
        if self.grid_input_signature == Some(signature)
            && let Some(input) = self.grid_input_snapshot.as_ref()
        {
            return input.clone();
        }
        let visible = self.model.visible_count();
        let drag_allowed = self.pending_confirmation.is_none()
            && self.settings_panel.is_none()
            && self.rename_dialog.is_none()
            && self.properties_dialog.is_none()
            && self.group_dialog.is_none();
        let selected_archives = drag_allowed.then(|| self.selected_archive_paths());
        self.grid_input_signature = Some(signature);
        let presentation = self
            .presentation_snapshot
            .as_ref()
            .expect("Grid input is published before draw");
        let input = LibraryGridInput {
            signature: Some(signature),
            geometry: presentation.grid_geometry,
            visible,
            visible_revision: self.model.visible_revision(),
            selection_revision: self.model.selection_revision(),
            rows: presentation.grid_rows,
            row_sizes: presentation.grid_row_sizes.clone(),
            scrollbar_visible: presentation.grid_scrollbar_visible,
            displayed: visible > 0,
            preview_active: self.preview.target.is_some(),
            preview_image_visible: self
                .preview
                .image
                .as_ref()
                .is_some_and(|(id, _)| self.preview.target.as_ref() == Some(id)),
            drag_allowed,
            selected_archives,
            hud_enabled: self.app_settings.library_hud_mode == LibraryHudMode::On,
            hud_font_size: self.app_settings.library_hud_font_size(),
            selection_style: self.app_settings.library_card_selection_style,
            hud_style: self.app_settings.library_hud_style,
            language: self.app_settings.ui_language,
        };
        self.grid_input_snapshot = Some(input.clone());
        input
    }

    fn library_grid_signature(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        let visible = self.model.visible_count();
        visible.hash(&mut hasher);
        self.model.entries_revision().hash(&mut hasher);
        self.model.visible_revision().hash(&mut hasher);
        self.model.selection_revision().hash(&mut hasher);
        self.model.cover_settings_revision().hash(&mut hasher);
        self.model.display_metadata_revision().hash(&mut hasher);
        let drag_allowed = self.pending_confirmation.is_none()
            && self.settings_panel.is_none()
            && self.rename_dialog.is_none()
            && self.properties_dialog.is_none()
            && self.group_dialog.is_none();
        drag_allowed.hash(&mut hasher);
        self.model.primary.hash(&mut hasher);
        self.thumbnail_store
            .thumbnail_cache_revision()
            .hash(&mut hasher);
        self.thumbnail_store
            .display_state_revision()
            .hash(&mut hasher);
        self.page_map_failure_revision.hash(&mut hasher);
        self.preview.target.hash(&mut hasher);
        self.preview
            .image
            .as_ref()
            .map(|(_, image)| image.id)
            .hash(&mut hasher);
        self.app_settings.library_hud_mode.hash(&mut hasher);
        self.app_settings
            .library_hud_font_size()
            .to_bits()
            .hash(&mut hasher);
        format!("{:?}", self.app_settings.library_card_selection_style).hash(&mut hasher);
        format!("{:?}", self.app_settings.library_hud_style).hash(&mut hasher);
        format!("{:?}", self.app_settings.ui_language).hash(&mut hasher);
        if let Some(presentation) = self.presentation_snapshot.as_ref() {
            presentation.grid_scrollbar_visible.hash(&mut hasher);
            presentation.grid_rows.hash(&mut hasher);
            if let Some(geometry) = presentation.grid_geometry {
                geometry.columns.hash(&mut hasher);
                geometry.thumb_width.to_bits().hash(&mut hasher);
                geometry.thumb_height.to_bits().hash(&mut hasher);
                geometry.side_margin.to_bits().hash(&mut hasher);
                geometry.horizontal_gap.to_bits().hash(&mut hasher);
                geometry.row_height.to_bits().hash(&mut hasher);
                geometry.row_pitch.to_bits().hash(&mut hasher);
            }
        }
        hasher.finish()
    }
}
