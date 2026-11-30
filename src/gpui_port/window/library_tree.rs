use super::*;

#[derive(Clone)]
pub(super) struct LibraryTreeInput {
    pub(super) revision: u64,
    pub(super) root: PathBuf,
    pub(super) favorite_dirs: Vec<PathBuf>,
    pub(super) rows: Arc<Vec<TreeRow>>,
    pub(super) language: UiLanguage,
    pub(super) displayed: bool,
}

#[derive(Clone, Debug)]
pub(super) enum LibraryTreeEvent {
    AddFavoriteDirectory,
    Toggle(PathBuf),
    CancelPendingNavigation,
    Navigate(PathBuf),
    ToggleRegistration(PathBuf),
    OpenExplorer(PathBuf),
    OpenFavoriteDirectory(PathBuf),
    OpenFavoriteExplorer(PathBuf),
    UnregisterFavoriteDirectory(PathBuf),
    ReorderFavoriteDirectory {
        source: PathBuf,
        destination: PathBuf,
        after: bool,
    },
}

struct TreeRowLabelContext {
    path: PathBuf,
    key: String,
    registered: bool,
    active: bool,
    label: String,
    tooltip: String,
    status_width: f32,
}

pub(super) struct LibraryTree {
    input: LibraryTreeInput,
    scroll: VirtualListScrollHandle,
}

impl EventEmitter<LibraryTreeEvent> for LibraryTree {}

impl LibraryTree {
    pub(super) fn new(input: LibraryTreeInput, scroll: VirtualListScrollHandle) -> Self {
        Self { input, scroll }
    }

    pub(super) fn update_input(&mut self, input: LibraryTreeInput, cx: &mut Context<Self>) {
        if self.input.revision == input.revision
            && self.input.root == input.root
            && self.input.favorite_dirs == input.favorite_dirs
            && self.input.language == input.language
            && self.input.displayed == input.displayed
        {
            return;
        }
        self.input = input;
        cx.notify();
    }

    fn emit(&self, event: LibraryTreeEvent, cx: &mut Context<Self>) {
        cx.emit(event);
    }

    fn row(&self, row: TreeRow, cx: &mut Context<Self>) -> AnyElement {
        let path = row.path.clone();
        let key = path.to_string_lossy().into_owned();
        let registered =
            self.input.favorite_dirs.iter().any(|favorite| {
                crate::util::path_eq::paths_equivalent_for_selection(favorite, &path)
            });
        let active = crate::util::path_eq::paths_equivalent_for_selection(&self.input.root, &path);
        let indent = row.depth as f32 * 14.0;
        let disclosure_icon = if row.expanded {
            AssetIconName::ChevronDown
        } else {
            AssetIconName::ChevronRight
        };
        let label = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let tooltip = row
            .error
            .clone()
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let status_width = if row.loading || row.error.is_some() {
            20.
        } else {
            0.
        };
        let label_region = self.label_region(
            TreeRowLabelContext {
                path: path.clone(),
                key: key.clone(),
                registered,
                active,
                label,
                tooltip,
                status_width,
            },
            cx,
        );
        let mut row_view = div()
            .w_full()
            .h(px(24.))
            .flex()
            .items_center()
            .gap(px(4.))
            .pl(px(indent))
            .child(
                Button::new(format!("tree-disclosure-{key}"))
                    .icon(Icon::new(disclosure_icon).size(px(12.)).text_color(
                        crate::gpui_port::theme::color(
                            cx,
                            crate::gpui_port::theme::UiColor::MutedForeground,
                        ),
                    ))
                    .ghost()
                    .with_size(Size::XSmall)
                    .w(px(22.))
                    .h(px(24.))
                    .text_color(crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::Foreground,
                    ))
                    .tab_stop(false)
                    .on_click(cx.listener({
                        let path = path.clone();
                        move |this, _, _, cx| {
                            this.emit(LibraryTreeEvent::Toggle(path.clone()), cx);
                        }
                    })),
            )
            .child(label_region);
        if row.loading {
            row_view = row_view.child(
                div()
                    .absolute()
                    .right_0()
                    .top_0()
                    .bottom_0()
                    .w(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Spinner::new().with_size(Size::Size(px(12.)))),
            );
        } else if row.error.is_some() {
            row_view = row_view.child(
                div()
                    .absolute()
                    .right_0()
                    .top_0()
                    .bottom_0()
                    .w(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::Destructive,
                    ))
                    .child("!"),
            );
        }
        row_view.into_any_element()
    }

    fn label_region(&self, context: TreeRowLabelContext, cx: &mut Context<Self>) -> AnyElement {
        let TreeRowLabelContext {
            path,
            key,
            registered,
            active,
            label,
            tooltip,
            status_width,
        } = context;
        let entity = cx.entity();
        let menu_path = path.clone();
        let language = self.input.language;
        let icon_color =
            crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Foreground);
        let menu = move |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
            let registration_label = if registered {
                tr(language, TextKey::RemoveTreeFolderFromLibrary)
            } else {
                tr(language, TextKey::AddTreeFolderToLibrary)
            };
            let registration_item = if registered {
                popup_icon_item(
                    registration_label,
                    AssetIconName::FolderMinus,
                    15.,
                    icon_color,
                )
            } else {
                popup_folder_plus_item(registration_label, 15., icon_color)
            };
            let registration_entity = entity.clone();
            let registration_path = menu_path.clone();
            menu.item(registration_item.on_click(move |_, _, cx| {
                let path = registration_path.clone();
                registration_entity.update(cx, |this, cx| {
                    this.emit(LibraryTreeEvent::ToggleRegistration(path), cx);
                });
            }))
            .item(
                popup_icon_item(
                    tr(language, TextKey::OpenInExplorer),
                    AssetIconName::FolderOpen,
                    15.,
                    icon_color,
                )
                .on_click({
                    let entity = entity.clone();
                    let path = menu_path.clone();
                    move |_, _, cx| {
                        let path = path.clone();
                        entity.update(cx, |this, cx| {
                            this.emit(LibraryTreeEvent::OpenExplorer(path), cx);
                        });
                    }
                }),
            )
        };
        let mut label_region = div()
            .id(format!("tree-row-label-{key}"))
            .relative()
            .flex_1()
            .min_w(px(0.))
            .h(px(24.))
            .mr(px(status_width))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.emit(LibraryTreeEvent::CancelPendingNavigation, cx);
                }),
            );
        if active {
            label_region = label_region
                .bg(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::Selected,
                ))
                .border_1()
                .border_color(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::Accent,
                ))
                .text_color(crate::gpui_port::theme::selected_foreground(cx))
                .rounded_sm();
        } else {
            label_region = label_region.hover(|style| {
                style
                    .bg(crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::Hover,
                    ))
                    .border_1()
                    .border_color(crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::Border,
                    ))
                    .rounded_sm()
            });
        }
        label_region = label_region.child(
            Button::new(format!("tree-path-{key}"))
                .accessibility_label(label.clone())
                .child(crate::gpui_port::components::button_content_start(
                    div().w_full().text_left().pl(px(8.)).child(label),
                ))
                .text()
                .with_size(Size::XSmall)
                .w_full()
                .h(px(24.))
                .pr(px(if registered { 10. } else { 0. }))
                .text_color(if active {
                    crate::gpui_port::theme::selected_foreground(cx)
                } else {
                    crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Foreground)
                })
                .tooltip(tooltip)
                .tab_stop(false)
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        this.emit(LibraryTreeEvent::CancelPendingNavigation, cx);
                    }),
                )
                .on_click(cx.listener({
                    let path = path.clone();
                    move |this, _, _, cx| {
                        this.emit(LibraryTreeEvent::Navigate(path.clone()), cx);
                    }
                })),
        );
        if active {
            label_region =
                label_region.child(div().absolute().left_0().top_0().bottom_0().w(px(4.)).bg(
                    crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Accent),
                ));
        }
        if registered {
            let marker_path = path.clone();
            label_region = label_region.child(
                Button::new(format!("tree-registered-{key}"))
                    .text()
                    .w(px(10.))
                    .h(px(24.))
                    .text_color(crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::MutedForeground,
                    ))
                    .tooltip(tr(language, TextKey::TreeFolderRegistered))
                    .tab_stop(false)
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, _, cx| {
                            this.emit(LibraryTreeEvent::CancelPendingNavigation, cx);
                        }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.emit(LibraryTreeEvent::Navigate(marker_path.clone()), cx);
                    }))
                    .child(div().w(px(5.)).h(px(5.)).rounded_full().bg(
                        crate::gpui_port::theme::color(
                            cx,
                            crate::gpui_port::theme::UiColor::MutedForeground,
                        ),
                    ))
                    .absolute()
                    .right_0()
                    .top_0(),
            );
        }
        label_region.context_menu(menu).into_any_element()
    }

    fn favorite_directory_row(
        &self,
        index: usize,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let full_path = path.to_string_lossy().into_owned();
        let entity = cx.entity();
        let language = self.input.language;
        let icon_color =
            crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Foreground);
        let is_current = self.input.root == path;
        let hover_group = format!("favorite-directory-{index}");
        let hover_color =
            crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Hover);
        let border_color =
            crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Border);
        let accent_color =
            crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Accent);
        let row_foreground = if is_current {
            crate::gpui_port::theme::selected_foreground(cx)
        } else {
            crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Foreground)
        };
        let folder_icon = div()
            .ml(px(4.))
            .w(px(12.))
            .h(px(12.))
            .flex()
            .items_center()
            .justify_center()
            .child(
                Icon::new(AssetIconName::Folder)
                    .size(px(12.))
                    .text_color(row_foreground),
            );
        let button_content = div()
            .w_full()
            .h_full()
            .flex()
            .items_center()
            .child(folder_icon)
            .child(
                div()
                    .ml(px(6.))
                    .min_w_0()
                    .text_size(px(14.))
                    .text_color(row_foreground)
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(label),
            );
        let mut favorite_row = div()
            .id(("favorite-directory-drag", index))
            .w_full()
            .h(px(24.))
            .relative()
            .rounded(px(4.))
            .group(hover_group.clone())
            .when(!is_current, move |row| {
                row.hover(move |style| style.bg(hover_color))
            })
            .on_drag(FavoriteDirectoryDrag(path.clone()), move |_, _, _, cx| {
                cx.new(|_| DragPreview(String::new()))
            })
            .child(
                Button::new(("open-dir", index))
                    .custom(
                        ButtonCustomVariant::new(cx)
                            .color(rgba(0x00000000).into())
                            .foreground(row_foreground)
                            .hover(rgba(0x00000000).into())
                            .active(rgba(0x00000000).into()),
                    )
                    .rounded(px(4.))
                    .w_full()
                    .h(px(24.))
                    .p_0()
                    .bg(rgba(0x00000000))
                    .focus_ring(true)
                    .tooltip(full_path)
                    .child(button_content)
                    .on_click(cx.listener({
                        let path = path.clone();
                        move |this, _, _, cx| {
                            this.emit(LibraryTreeEvent::OpenFavoriteDirectory(path.clone()), cx);
                        }
                    })),
            );
        if is_current {
            favorite_row = favorite_row
                .bg(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::Selected,
                ))
                .text_color(crate::gpui_port::theme::selected_foreground(cx))
                .child(div().absolute().left_0().top_0().bottom_0().w(px(4.)).bg(
                    crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Accent),
                ))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top_0()
                        .bottom_0()
                        .border_1()
                        .border_color(crate::gpui_port::theme::color(
                            cx,
                            crate::gpui_port::theme::UiColor::Border,
                        ))
                        .rounded(px(4.)),
                );
        } else {
            favorite_row = favorite_row.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top_0()
                    .bottom_0()
                    .group_hover(hover_group, move |style| {
                        style.border_3().border_color(border_color).rounded(px(4.))
                    }),
            );
        }
        favorite_row = favorite_row
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top_0()
                    .h(px(12.))
                    .drag_over::<FavoriteDirectoryDrag>(move |style, _, _, _| {
                        style.border_t_2().border_color(accent_color)
                    })
                    .on_drop(cx.listener({
                        let destination = path.clone();
                        move |this, drag: &FavoriteDirectoryDrag, _, cx| {
                            this.emit(
                                LibraryTreeEvent::ReorderFavoriteDirectory {
                                    source: drag.0.clone(),
                                    destination: destination.clone(),
                                    after: false,
                                },
                                cx,
                            );
                        }
                    })),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(12.))
                    .bottom_0()
                    .drag_over::<FavoriteDirectoryDrag>(move |style, _, _, _| {
                        style.border_b_2().border_color(accent_color)
                    })
                    .on_drop(cx.listener({
                        let destination = path.clone();
                        move |this, drag: &FavoriteDirectoryDrag, _, cx| {
                            this.emit(
                                LibraryTreeEvent::ReorderFavoriteDirectory {
                                    source: drag.0.clone(),
                                    destination: destination.clone(),
                                    after: true,
                                },
                                cx,
                            );
                        }
                    })),
            );
        favorite_row
            .context_menu(move |menu, _, _| {
                let explorer_entity = entity.clone();
                let remove_entity = entity.clone();
                let explorer_path = path.clone();
                let remove_path = path.clone();
                menu.item(PopupMenuItem::new(path.to_string_lossy().into_owned()).disabled(true))
                    .separator()
                    .item(
                        PopupMenuItem::new(tr(language, TextKey::OpenInExplorer)).on_click(
                            move |_, _, cx| {
                                explorer_entity.update(cx, |this, cx| {
                                    this.emit(
                                        LibraryTreeEvent::OpenFavoriteExplorer(
                                            explorer_path.clone(),
                                        ),
                                        cx,
                                    );
                                });
                            },
                        ),
                    )
                    .separator()
                    .item(
                        popup_icon_item(
                            tr(language, TextKey::RemoveTreeFolderFromLibrary),
                            AssetIconName::FolderMinus,
                            15.,
                            icon_color,
                        )
                        .on_click(move |_, _, cx| {
                            remove_entity.update(cx, |this, cx| {
                                this.emit(
                                    LibraryTreeEvent::UnregisterFavoriteDirectory(
                                        remove_path.clone(),
                                    ),
                                    cx,
                                );
                            });
                        }),
                    )
            })
            .into_any_element()
    }

    fn filesystem_tree(&self, cx: &mut Context<Self>) -> AnyElement {
        let tree_rows = Arc::clone(&self.input.rows);
        let row_sizes = Rc::new(
            (0..tree_rows.len())
                .map(|_| size(px(1.), px(24.)))
                .collect(),
        );
        let scrollbar_visible = self.scroll.base_handle().max_offset().y > px(0.);
        let list = v_virtual_list(
            cx.entity(),
            "library-directory-tree",
            row_sizes,
            move |this, range, _, cx| {
                range
                    .filter_map(|index| tree_rows.get(index).cloned())
                    .map(|row| this.row(row, cx))
                    .collect::<Vec<_>>()
            },
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h(px(0.));
        div()
            .w_full()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .child(div().relative().flex_1().min_h(px(0.)).child(list))
            .children(scrollbar_visible.then(|| {
                div().relative().w(px(14.)).h_full().flex_shrink_0().child(
                    Scrollbar::vertical(&self.scroll)
                        .mode(ScrollbarMode::Always)
                        .viewport_from_layout(),
                )
            }))
            .into_any_element()
    }

    fn library_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let language = self.input.language;
        let mut fixed_rows = vec![
            library_add_button(
                Button::new("pin-directory")
                    .child(
                        div()
                            .w_full()
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_start()
                            .pl(px(8.))
                            .gap(px(8.))
                            .child(folder_plus_icon(
                                18.,
                                crate::gpui_port::theme::color(
                                    cx,
                                    crate::gpui_port::theme::UiColor::Foreground,
                                ),
                            ))
                            .child(tr(language, TextKey::AddFolder)),
                    )
                    .accessibility_label(tr(language, TextKey::AddFolder))
                    .tooltip(tr(language, TextKey::AddFolderHint))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.emit(LibraryTreeEvent::AddFavoriteDirectory, cx);
                    })),
                cx,
            )
            .into_any_element(),
            div()
                .w_full()
                .h(px(1.))
                .my(px(4.))
                .flex_shrink_0()
                .bg(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::Border,
                ))
                .into_any_element(),
        ];
        if self.input.favorite_dirs.is_empty() {
            fixed_rows.push(
                div()
                    .w_full()
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .text_xs()
                    .text_color(crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::MutedForeground,
                    ))
                    .child(tr(language, TextKey::FolderDropHint))
                    .into_any_element(),
            );
        } else {
            fixed_rows.extend(
                self.input
                    .favorite_dirs
                    .iter()
                    .cloned()
                    .enumerate()
                    .map(|(index, dir)| self.favorite_directory_row(index, dir, cx)),
            );
        }
        fixed_rows.push(
            div()
                .w_full()
                .h(px(1.))
                .my(px(4.))
                .flex_shrink_0()
                .bg(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::Border,
                ))
                .into_any_element(),
        );
        fixed_rows.push(
            div()
                .w_full()
                .h(px(24.))
                .flex()
                .items_center()
                .child(
                    div()
                        .text_color(crate::gpui_port::theme::color(
                            cx,
                            crate::gpui_port::theme::UiColor::MutedForeground,
                        ))
                        .child("Directories"),
                )
                .into_any_element(),
        );
        fixed_rows.push(
            div()
                .w_full()
                .h(px(1.))
                .my(px(4.))
                .flex_shrink_0()
                .bg(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::Border,
                ))
                .into_any_element(),
        );
        div()
            .w_full()
            .h_full()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .relative()
            .children(fixed_rows)
            .child(self.filesystem_tree(cx))
            .into_any_element()
    }
}

impl Render for LibraryTree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.library_panel(cx)
    }
}
