use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LibraryToolbarInput {
    pub(super) language: UiLanguage,
    pub(super) root: PathBuf,
    pub(super) active_scope_label: Option<String>,
    pub(super) sort_key: crate::domain::sort::SortKey,
    pub(super) sort_order: crate::domain::sort::SortOrder,
    pub(super) left_pane_visible: bool,
    pub(super) hud_enabled: bool,
    pub(super) viewer_open_mode: ViewerOpenMode,
    pub(super) keyword: String,
    pub(super) path_editing: bool,
    pub(super) search_focused: bool,
    pub(super) path_focused: bool,
}

#[derive(Clone, Debug)]
pub(super) enum LibraryToolbarEvent {
    OpenSettings,
    ToggleLanguage,
    OpenAbout,
    SelectSortKey(crate::domain::sort::SortKey),
    ToggleLeftPane,
    CycleHud,
    NavigateBack,
    NavigateForward,
    NavigateParent,
    Reload,
    SetViewerOpenMode(ViewerOpenMode),
    ReverseSort,
    ClearKeyword,
    NavigateDirectory(PathBuf),
    ClearScope,
    BeginPathEdit,
}

pub(super) struct LibraryToolbar {
    input: LibraryToolbarInput,
    search: Entity<InputState>,
    directory_input: Entity<InputState>,
    settings_menu_focus: FocusHandle,
}

impl EventEmitter<LibraryToolbarEvent> for LibraryToolbar {}

impl LibraryToolbar {
    pub(super) fn new(
        input: LibraryToolbarInput,
        search: Entity<InputState>,
        directory_input: Entity<InputState>,
        settings_menu_focus: FocusHandle,
    ) -> Self {
        Self {
            input,
            search,
            directory_input,
            settings_menu_focus,
        }
    }

    pub(super) fn update_input(&mut self, input: LibraryToolbarInput, cx: &mut Context<Self>) {
        if self.input == input {
            return;
        }
        self.input = input;
        cx.notify();
    }

    fn emit(&self, event: LibraryToolbarEvent, cx: &mut Context<Self>) {
        cx.emit(event);
    }

    fn sort_label(&self) -> &'static str {
        match self.input.sort_key {
            crate::domain::sort::SortKey::NameNatural => {
                tr(self.input.language, TextKey::SortByName)
            }
            crate::domain::sort::SortKey::Modified => {
                tr(self.input.language, TextKey::SortByModified)
            }
            crate::domain::sort::SortKey::Size => tr(self.input.language, TextKey::SortBySize),
            crate::domain::sort::SortKey::PageCount => {
                tr(self.input.language, TextKey::SortByPageCount)
            }
        }
    }

    fn settings_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let language = self.input.language;
        let entity = cx.entity();
        let settings = library_toolbar_icon_button(
            Button::new("settings-menu")
                .icon(library_toolbar_icon(LibraryToolbarGlyph::Menu, cx))
                .tooltip(tr(language, TextKey::Menu))
                .accessibility_label(tr(language, TextKey::Menu))
                .track_focus(&self.settings_menu_focus)
                .text_color(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::Foreground,
                )),
        )
        .dropdown_menu(move |mut menu, _, _| {
            let settings_label = tr(language, TextKey::SettingsMenu);
            menu = menu
                .item(
                    PopupMenuItem::element(move |_, _| {
                        div()
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .child(settings_label)
                    })
                    .icon(Icon::new(AssetIconName::Settings))
                    .on_click({
                        let entity = entity.clone();
                        move |_, _, cx| {
                            entity.update(cx, |this, cx| {
                                this.emit(LibraryToolbarEvent::OpenSettings, cx);
                            });
                        }
                    }),
                )
                .item(
                    PopupMenuItem::element(move |_, _| {
                        div()
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .child(tr(language, TextKey::LanguageMenu))
                    })
                    .icon(Icon::new(AssetIconName::Languages))
                    .on_click({
                        let entity = entity.clone();
                        move |_, _, cx| {
                            entity.update(cx, |this, cx| {
                                this.emit(LibraryToolbarEvent::ToggleLanguage, cx);
                            });
                        }
                    }),
                )
                .separator()
                .item(
                    PopupMenuItem::element(move |_, _| {
                        div()
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .child(tr(language, TextKey::AboutMenu))
                    })
                    .icon(Icon::new(AssetIconName::Info))
                    .on_click({
                        let entity = entity.clone();
                        move |_, _, cx| {
                            entity.update(cx, |this, cx| {
                                this.emit(LibraryToolbarEvent::OpenAbout, cx);
                            });
                        }
                    }),
                );
            menu
        });
        toolbar_quiet_hover(settings, "library-settings-menu".to_owned(), true, cx)
            .into_any_element()
    }

    fn sort_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let language = self.input.language;
        let sort_order_icon = match self.input.sort_order {
            crate::domain::sort::SortOrder::Asc => AssetIconName::ArrowUpNarrowWide,
            crate::domain::sort::SortOrder::Desc => AssetIconName::ArrowDownWideNarrow,
        };
        let selected_sort = self.input.sort_key.clone();
        let entity = cx.entity();
        let sort_label = self.sort_label();
        let accessibility_label = format!(
            "{} {}",
            tr(language, TextKey::SortLabel).trim_end_matches(':'),
            sort_label
        );
        crate::gpui_port::components::toolbar_text_button(
            Button::new("sort-menu")
                .child(crate::gpui_port::components::button_content_start(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(crate::gpui_port::components::TOOLBAR_ITEM_GAP))
                        .child(
                            Icon::new(sort_order_icon)
                                .size(px(crate::gpui_port::components::TOOLBAR_ICON_SIZE))
                                .text_color(crate::gpui_port::theme::color(
                                    cx,
                                    crate::gpui_port::theme::UiColor::Foreground,
                                )),
                        )
                        .child(
                            div()
                                .min_w(px(0.))
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(sort_label),
                        ),
                ))
                .dropdown_caret(true)
                .tooltip(tr(language, TextKey::SortCriterionTooltip))
                .accessibility_label(accessibility_label)
                .text_color(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::Foreground,
                )),
            LIBRARY_TOOLBAR_SORT_CRITERION_WIDTH,
        )
        .dropdown_menu(move |mut menu, _, _| {
            for (label, key) in [
                (
                    tr(language, TextKey::SortByName),
                    crate::domain::sort::SortKey::NameNatural,
                ),
                (
                    tr(language, TextKey::SortByModified),
                    crate::domain::sort::SortKey::Modified,
                ),
                (
                    tr(language, TextKey::SortBySize),
                    crate::domain::sort::SortKey::Size,
                ),
            ] {
                let checked = selected_sort == key;
                let entity = entity.clone();
                menu = menu.item(PopupMenuItem::new(label).checked(checked).on_click(
                    move |_, _, cx| {
                        entity.update(cx, |this, cx| {
                            this.emit(LibraryToolbarEvent::SelectSortKey(key.clone()), cx);
                        });
                    },
                ));
            }
            menu
        })
        .into_any_element()
    }

    fn navigation_group(&self, cx: &mut Context<Self>) -> AnyElement {
        let language = self.input.language;
        let pane_visible = self.input.left_pane_visible;
        let pane_hint = tr(
            language,
            if pane_visible {
                TextKey::HideLibrary
            } else {
                TextKey::ShowLibrary
            },
        );
        let pane_button = crate::gpui_port::components::selected_button(
            library_toolbar_icon_button(
                Button::new("toggle-left-pane")
                    .icon(
                        Icon::new(AssetIconName::PanelLeft)
                            .size(px(crate::gpui_port::components::TOOLBAR_ICON_SIZE)),
                    )
                    .tooltip(pane_hint)
                    .accessibility_label(pane_hint)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.emit(LibraryToolbarEvent::ToggleLeftPane, cx);
                    })),
            ),
            pane_visible,
            false,
            cx,
        );
        let pane_button = toolbar_quiet_hover(
            pane_button,
            "library-pane-toggle".to_owned(),
            !pane_visible,
            cx,
        );
        let hud_hint = tr(
            language,
            if self.input.hud_enabled {
                TextKey::DisableHud
            } else {
                TextKey::EnableHud
            },
        );
        let hud_button = crate::gpui_port::components::selected_button(
            crate::gpui_port::components::toolbar_text_button(
                Button::new("hud-mode")
                    .label("HUD")
                    .tooltip(hud_hint)
                    .accessibility_label(hud_hint)
                    .text_color(crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::Foreground,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.emit(LibraryToolbarEvent::CycleHud, cx);
                    })),
                44.,
            ),
            self.input.hud_enabled,
            false,
            cx,
        );
        let make_nav = |id: &'static str,
                        glyph: LibraryToolbarGlyph,
                        key: LibraryToolbarEvent,
                        tooltip: String,
                        label: &'static str,
                        cx: &mut Context<Self>| {
            toolbar_quiet_hover(
                library_toolbar_icon_button(
                    Button::new(id)
                        .icon(library_toolbar_icon(glyph, cx))
                        .tooltip(tooltip)
                        .accessibility_label(label)
                        .text_color(crate::gpui_port::theme::color(
                            cx,
                            crate::gpui_port::theme::UiColor::Foreground,
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.emit(key.clone(), cx);
                        })),
                ),
                id.to_owned(),
                true,
                cx,
            )
        };
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(crate::gpui_port::components::TOOLBAR_ITEM_GAP))
            .children([
                pane_button.into_any_element(),
                hud_button.into_any_element(),
                make_nav(
                    "navigate-back",
                    LibraryToolbarGlyph::Back,
                    LibraryToolbarEvent::NavigateBack,
                    format!("{} (Alt+←)", tr(language, TextKey::Back)),
                    tr(language, TextKey::Back),
                    cx,
                )
                .into_any_element(),
                make_nav(
                    "navigate-forward",
                    LibraryToolbarGlyph::Forward,
                    LibraryToolbarEvent::NavigateForward,
                    format!("{} (Alt+→)", tr(language, TextKey::Forward)),
                    tr(language, TextKey::Forward),
                    cx,
                )
                .into_any_element(),
                make_nav(
                    "navigate-up",
                    LibraryToolbarGlyph::Up,
                    LibraryToolbarEvent::NavigateParent,
                    format!("{} (Alt+↑)", tr(language, TextKey::ParentFolder)),
                    tr(language, TextKey::ParentFolder),
                    cx,
                )
                .into_any_element(),
                make_nav(
                    "navigate-reload",
                    LibraryToolbarGlyph::Reload,
                    LibraryToolbarEvent::Reload,
                    format!("{} (F5)", tr(language, TextKey::Reload)),
                    tr(language, TextKey::Reload),
                    cx,
                )
                .into_any_element(),
            ])
            .into_any_element()
    }

    fn viewer_mode_group(&self, cx: &mut Context<Self>) -> AnyElement {
        let language = self.input.language;
        let windowed_selected = self.input.viewer_open_mode == ViewerOpenMode::Windowed;
        let fullscreen_selected = self.input.viewer_open_mode == ViewerOpenMode::Fullscreen;
        let button = |id: &'static str,
                      label: &'static str,
                      selected: bool,
                      mode: ViewerOpenMode,
                      tooltip: TextKey,
                      accessibility: TextKey,
                      cx: &mut Context<Self>| {
            crate::gpui_port::components::selected_button(
                crate::gpui_port::components::toolbar_text_button(
                    Button::new(id)
                        .label(label)
                        .tooltip(tr(language, tooltip))
                        .accessibility_label(tr(language, accessibility))
                        .text_color(crate::gpui_port::theme::color(
                            cx,
                            crate::gpui_port::theme::UiColor::Foreground,
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.emit(LibraryToolbarEvent::SetViewerOpenMode(mode), cx);
                        })),
                    if label == "Window" { 64. } else { 52. },
                ),
                selected,
                false,
                cx,
            )
        };
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(crate::gpui_port::components::TOOLBAR_ITEM_GAP))
            .p(px(2.))
            .rounded(px(6.))
            .border_1()
            .border_color(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Border,
            ))
            .child(toolbar_quiet_hover(
                button(
                    "viewer-mode-windowed",
                    "Window",
                    windowed_selected,
                    ViewerOpenMode::Windowed,
                    TextKey::WindowedModeTooltip,
                    TextKey::Windowed,
                    cx,
                ),
                "library-mode-windowed".to_owned(),
                !windowed_selected,
                cx,
            ))
            .child(
                div()
                    .w(px(1.))
                    .h(px(16.))
                    .bg(crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::Border,
                    )),
            )
            .child(toolbar_quiet_hover(
                button(
                    "viewer-mode-fullscreen",
                    "Full",
                    fullscreen_selected,
                    ViewerOpenMode::Fullscreen,
                    TextKey::FullscreenModeTooltip,
                    TextKey::Fullscreen,
                    cx,
                ),
                "library-mode-fullscreen".to_owned(),
                !fullscreen_selected,
                cx,
            ))
            .into_any_element()
    }

    fn search_area(&self, cx: &mut Context<Self>) -> AnyElement {
        let language = self.input.language;
        let search_focused = self.input.search_focused;
        let search_area = div()
            .relative()
            .w(px(LIBRARY_TOOLBAR_SEARCH_WIDTH))
            .min_w(px(LIBRARY_TOOLBAR_SEARCH_MIN_WIDTH))
            .flex_shrink(1.)
            .h(px(crate::gpui_port::components::TOOLBAR_BUTTON_SIZE))
            .flex()
            .items_center()
            .px(px(6.))
            .overflow_hidden()
            .bg(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Background,
            ))
            .border_1()
            .border_color(if search_focused {
                crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Accent)
            } else {
                crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Border)
            })
            .rounded(px(4.))
            .child(
                Input::new(&self.search)
                    .appearance(false)
                    .bordered(false)
                    .focus_bordered(false)
                    .p_0()
                    .pr(px(crate::gpui_port::components::TOOLBAR_BUTTON_SIZE))
                    .w_full()
                    .min_w(px(0.)),
            );
        if !self.input.keyword.is_empty() {
            search_area
                .child(
                    div()
                        .absolute()
                        .right_0()
                        .top_0()
                        .w(px(crate::gpui_port::components::TOOLBAR_BUTTON_SIZE))
                        .h(px(crate::gpui_port::components::TOOLBAR_BUTTON_SIZE))
                        .child(toolbar_quiet_hover(
                            library_toolbar_icon_button(
                                Button::new("clear-filter").icon(
                                    Icon::new(AssetIconName::Close)
                                        .size(px(crate::gpui_port::components::TOOLBAR_ICON_SIZE))
                                        .text_color(crate::gpui_port::theme::color(
                                            cx,
                                            crate::gpui_port::theme::UiColor::Foreground,
                                        )),
                                ),
                            )
                            .text_color(crate::gpui_port::theme::color(
                                cx,
                                crate::gpui_port::theme::UiColor::Foreground,
                            ))
                            .tooltip(tr(language, TextKey::ClearFilter))
                            .accessibility_label(tr(language, TextKey::ClearFilter))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.emit(LibraryToolbarEvent::ClearKeyword, cx);
                            })),
                            "library-filter-clear".to_owned(),
                            true,
                            cx,
                        )),
                )
                .into_any_element()
        } else {
            search_area.into_any_element()
        }
    }

    fn path_area(&self, cx: &mut Context<Self>) -> AnyElement {
        let language = self.input.language;
        let breadcrumbs = breadcrumb_segments(&self.input.root);
        let path_edit_focused = self.input.path_editing && self.input.path_focused;
        let mut path = div()
            .flex_1()
            .min_w(px(0.))
            .flex_shrink(1.)
            .h_full()
            .flex()
            .items_center()
            .gap(px(crate::gpui_port::components::TOOLBAR_ITEM_GAP))
            .px(px(6.))
            .overflow_hidden()
            .bg(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Background,
            ))
            .border_1()
            .border_color(if path_edit_focused {
                crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Accent)
            } else {
                crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Border)
            })
            .rounded(px(4.));
        if self.input.path_editing {
            path = path.child(
                Input::new(&self.directory_input)
                    .appearance(false)
                    .bordered(false)
                    .focus_bordered(false)
                    .p_0()
                    .w_full()
                    .min_w(px(0.)),
            );
        } else {
            if breadcrumbs.is_empty() {
                path = path.child(
                    div()
                        .min_w(px(0.))
                        .flex_shrink(1.)
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(12.))
                        .text_color(crate::gpui_port::theme::color(
                            cx,
                            crate::gpui_port::theme::UiColor::MutedForeground,
                        ))
                        .child(tr(language, TextKey::NoFolder)),
                );
            } else {
                for (index, (label, target)) in breadcrumbs.iter().enumerate() {
                    if index > 0 {
                        path = path.child(
                            div()
                                .flex_shrink_0()
                                .text_color(crate::gpui_port::theme::color(
                                    cx,
                                    crate::gpui_port::theme::UiColor::MutedForeground,
                                ))
                                .child(">"),
                        );
                    }
                    let label = label.clone();
                    let target = target.clone();
                    path = path.child(
                        Button::new(("breadcrumb", index))
                            .child(crate::gpui_port::components::button_content_start(
                                div()
                                    .w_full()
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_left()
                                    .text_color(crate::gpui_port::theme::color(
                                        cx,
                                        crate::gpui_port::theme::UiColor::Foreground,
                                    ))
                                    .child(label.clone()),
                            ))
                            .link()
                            .max_w(px(180.))
                            .min_w(px(0.))
                            .flex_shrink(1.)
                            .tooltip(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.emit(
                                    LibraryToolbarEvent::NavigateDirectory(target.clone()),
                                    cx,
                                );
                            })),
                    );
                }
            }
            if let Some(label) = self.input.active_scope_label.clone() {
                path = path.child(
                    div()
                        .flex()
                        .items_center()
                        .min_w(px(0.))
                        .flex_shrink(1.)
                        .gap(px(crate::gpui_port::components::TOOLBAR_ITEM_GAP))
                        .text_color(crate::gpui_port::theme::color(
                            cx,
                            crate::gpui_port::theme::UiColor::MutedForeground,
                        ))
                        .child("›")
                        .child(
                            div()
                                .min_w_0()
                                .max_w(px(140.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .flex_shrink(1.)
                                .text_color(crate::gpui_port::theme::color(
                                    cx,
                                    crate::gpui_port::theme::UiColor::Foreground,
                                ))
                                .child(label),
                        )
                        .child(library_toolbar_icon_button(
                            Button::new("clear-scope")
                                .icon(library_toolbar_icon(LibraryToolbarGlyph::Close, cx))
                                .tooltip(tr(language, TextKey::ClearFilter))
                                .text_color(crate::gpui_port::theme::color(
                                    cx,
                                    crate::gpui_port::theme::UiColor::Foreground,
                                ))
                                .focus_ring(true)
                                .accessibility_label(tr(language, TextKey::ClearFilter))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.emit(LibraryToolbarEvent::ClearScope, cx);
                                })),
                        )),
                );
            }
            path = path.child(div().flex_1().min_w(px(0.)).h_full().on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.emit(LibraryToolbarEvent::BeginPathEdit, cx);
                }),
            ));
        }
        path.into_any_element()
    }
}

impl Render for LibraryToolbar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let language = self.input.language;
        let navigation_group = self.navigation_group(cx);
        let path_area = self.path_area(cx);
        let viewer_mode_group = self.viewer_mode_group(cx);
        let sort_menu = self.sort_menu(cx);
        let sort_order_icon = match self.input.sort_order {
            crate::domain::sort::SortOrder::Asc => AssetIconName::SortAscending,
            crate::domain::sort::SortOrder::Desc => AssetIconName::SortDescending,
        };
        let next_sort_order_label = tr(
            language,
            match self.input.sort_order {
                crate::domain::sort::SortOrder::Asc => TextKey::SortDescending,
                crate::domain::sort::SortOrder::Desc => TextKey::SortAscending,
            },
        );
        let sort_order_button = library_toolbar_icon_button(
            Button::new("order")
                .icon(
                    Icon::new(sort_order_icon)
                        .size(px(crate::gpui_port::components::TOOLBAR_ICON_SIZE))
                        .text_color(crate::gpui_port::theme::color(
                            cx,
                            crate::gpui_port::theme::UiColor::Foreground,
                        )),
                )
                .text_color(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::Foreground,
                ))
                .tooltip(next_sort_order_label)
                .accessibility_label(next_sort_order_label)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.emit(LibraryToolbarEvent::ReverseSort, cx);
                })),
        );
        let sort_group = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(crate::gpui_port::components::TOOLBAR_ITEM_GAP))
            .child(sort_menu)
            .child(sort_order_button);
        let search_area = self.search_area(cx);
        let settings_menu = self.settings_menu(cx);
        let toolbar_trailing_min_width = LIBRARY_TOOLBAR_MODE_GROUP_WIDTH
            + LIBRARY_TOOLBAR_SORT_GROUP_WIDTH
            + LIBRARY_TOOLBAR_SEARCH_MIN_WIDTH
            + crate::gpui_port::components::TOOLBAR_BUTTON_SIZE
            + 3.0 * crate::gpui_port::components::TOOLBAR_GROUP_GAP;
        let toolbar_trailing = div()
            .h_full()
            .min_w(px(toolbar_trailing_min_width))
            .flex()
            .flex_shrink(1.)
            .items_center()
            .gap(px(crate::gpui_port::components::TOOLBAR_GROUP_GAP))
            .child(viewer_mode_group)
            .child(sort_group)
            .child(search_area)
            .child(settings_menu);
        div()
            .w_full()
            .h(px(LIBRARY_TOOLBAR_HEIGHT))
            .relative()
            .flex()
            .flex_shrink_0()
            .px(px(10.))
            .items_center()
            .gap(px(crate::gpui_port::components::TOOLBAR_GROUP_GAP))
            .bg(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Surface,
            ))
            .child(navigation_group)
            .child(path_area)
            .child(toolbar_trailing)
            .child(div().absolute().bottom_0().left_0().right_0().h(px(1.)).bg(
                crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Border),
            ))
            .overflow_hidden()
    }
}

impl LibraryWindow {
    pub(super) fn library_toolbar_input(&self, window: &Window, cx: &App) -> LibraryToolbarInput {
        library_toolbar_input_for_state(
            &self.model,
            &self.app_settings,
            self.path_editing,
            self.search.read(cx).focus_handle(cx).is_focused(window),
            self.directory_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window),
        )
    }
}

pub(super) fn library_toolbar_input_for_state(
    model: &LibraryModel,
    app_settings: &AppSettings,
    path_editing: bool,
    search_focused: bool,
    path_focused: bool,
) -> LibraryToolbarInput {
    let language = app_settings.ui_language;
    let active_scope_label = match &model.scope {
        LibraryScope::Any => None,
        LibraryScope::Favorites => Some(tr(language, TextKey::FavoritesScopeLabel).to_owned()),
        LibraryScope::Unread => Some(tr(language, TextKey::Unread).to_owned()),
        LibraryScope::Reading => Some(tr(language, TextKey::Reading).to_owned()),
        LibraryScope::Read => Some(tr(language, TextKey::Read).to_owned()),
        LibraryScope::Extension(extension) => Some(extension.to_ascii_uppercase()),
        LibraryScope::Uncategorized => Some(tr(language, TextKey::Uncategorized).to_owned()),
        LibraryScope::NamedGroup(name) => Some(name.clone()),
    };
    LibraryToolbarInput {
        language,
        root: model.root.clone(),
        active_scope_label,
        sort_key: model.sort_key.clone(),
        sort_order: model.sort_order,
        left_pane_visible: model.session.left_pane_visible,
        hud_enabled: app_settings.library_hud_mode == LibraryHudMode::On,
        viewer_open_mode: app_settings.viewer_open_mode,
        keyword: model.keyword.clone(),
        path_editing,
        search_focused,
        path_focused,
    }
}
