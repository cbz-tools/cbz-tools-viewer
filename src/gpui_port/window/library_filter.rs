use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LibraryFilterGroupInput {
    name: String,
    count: usize,
    children: Vec<(String, usize)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LibraryFilterInput {
    pub(super) language: UiLanguage,
    pub(super) scope: LibraryScope,
    pub(super) displayed: bool,
    pub(super) favorite_count: usize,
    pub(super) unread_count: usize,
    pub(super) reading_count: usize,
    pub(super) read_count: usize,
    pub(super) extensions: Vec<(String, usize)>,
    pub(super) groups_error: bool,
    pub(super) groups: Vec<LibraryFilterGroupInput>,
    pub(super) uncategorized_count: usize,
}

#[derive(Clone, Debug)]
pub(super) enum LibraryFilterEvent {
    SetScope(LibraryScope),
}

pub(super) struct LibraryFilter {
    input: LibraryFilterInput,
    extensions_collapsed: bool,
    groups_collapsed: bool,
    collapsed_groups: HashSet<String>,
}

impl EventEmitter<LibraryFilterEvent> for LibraryFilter {}

impl LibraryFilter {
    pub(super) fn new(input: LibraryFilterInput) -> Self {
        Self {
            input,
            extensions_collapsed: false,
            groups_collapsed: false,
            collapsed_groups: HashSet::new(),
        }
    }

    pub(super) fn update_input(&mut self, input: LibraryFilterInput, cx: &mut Context<Self>) {
        if self.input == input {
            return;
        }
        self.input = input;
        cx.notify();
    }

    fn emit(&self, event: LibraryFilterEvent, cx: &mut Context<Self>) {
        cx.emit(event);
    }

    fn basic_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let input = &self.input;
        let favorite_selected = input.scope == LibraryScope::Favorites;
        let icon_color =
            crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::MutedForeground);
        let background_color =
            crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Background);
        let foreground_color =
            crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Foreground);
        let mut elements = vec![
            library_filter_row(
                "scope-favorites",
                Some(
                    Icon::new(AssetIconName::StarFill)
                        .size(px(12.))
                        .text_color(if favorite_selected {
                            crate::gpui_port::theme::selected_foreground(cx)
                        } else {
                            icon_color
                        })
                        .into_any_element(),
                ),
                tr(input.language, TextKey::Favorites),
                input.favorite_count,
                favorite_selected,
                0.,
                cx,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let scope = if this.input.scope == LibraryScope::Favorites {
                    LibraryScope::Any
                } else {
                    LibraryScope::Favorites
                };
                this.emit(LibraryFilterEvent::SetScope(scope), cx);
            }))
            .into_any_element(),
            library_filter_divider(cx),
            div()
                .w_full()
                .px(px(8.))
                .pt(px(2.))
                .pb(px(4.))
                .text_size(px(11.))
                .text_color(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::MutedForeground,
                ))
                .child(tr(input.language, TextKey::ReadingSection))
                .into_any_element(),
        ];
        for (id, state, label, count, scope) in [
            (
                "scope-unread",
                ReadingState::Unread,
                tr(input.language, TextKey::Unread),
                input.unread_count,
                LibraryScope::Unread,
            ),
            (
                "scope-reading",
                ReadingState::Reading,
                tr(input.language, TextKey::Reading),
                input.reading_count,
                LibraryScope::Reading,
            ),
            (
                "scope-read",
                ReadingState::Read,
                tr(input.language, TextKey::Read),
                input.read_count,
                LibraryScope::Read,
            ),
        ] {
            let selected = input.scope == scope;
            let status_icon_color = if selected {
                crate::gpui_port::theme::selected_foreground(cx)
            } else {
                icon_color
            };
            elements.push(
                library_filter_row(
                    id,
                    Some(library_filter_status_icon(
                        state,
                        status_icon_color,
                        if selected {
                            crate::gpui_port::theme::selected_foreground(cx)
                        } else {
                            foreground_color
                        },
                        background_color,
                    )),
                    label,
                    count,
                    selected,
                    0.,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let next = if this.input.scope == scope {
                        LibraryScope::Any
                    } else {
                        scope.clone()
                    };
                    this.emit(LibraryFilterEvent::SetScope(next), cx);
                }))
                .into_any_element(),
            );
        }
        elements.push(library_filter_divider(cx));
        elements
    }

    fn extension_rows(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut elements = Vec::new();
        elements.push(
            library_filter_section_header(
                Button::new("extensions-section").on_click(cx.listener(|this, _, _, cx| {
                    this.extensions_collapsed = !this.extensions_collapsed;
                    cx.notify();
                })),
                tr(self.input.language, TextKey::Extensions),
                self.extensions_collapsed,
                cx,
            )
            .into_any_element(),
        );
        if !self.extensions_collapsed {
            for (index, (extension, count)) in self.input.extensions.iter().enumerate() {
                let extension = extension.clone();
                let selected = self.input.scope == LibraryScope::Extension(extension.clone());
                elements.push(
                    library_filter_row(
                        ("file-ext", index),
                        None,
                        extension.clone(),
                        *count,
                        selected,
                        0.,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let next = if this.input.scope == LibraryScope::Extension(extension.clone())
                        {
                            LibraryScope::Any
                        } else {
                            LibraryScope::Extension(extension.clone())
                        };
                        this.emit(LibraryFilterEvent::SetScope(next), cx);
                    }))
                    .into_any_element(),
                );
            }
        }
        elements.push(library_filter_divider(cx));
        elements
    }

    fn group_rows(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut elements = Vec::new();
        let icon_color =
            crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::MutedForeground);
        elements.push(
            library_filter_section_header(
                Button::new("groups-section").on_click(cx.listener(|this, _, _, cx| {
                    this.groups_collapsed = !this.groups_collapsed;
                    cx.notify();
                })),
                tr(self.input.language, TextKey::Groups),
                self.groups_collapsed,
                cx,
            )
            .into_any_element(),
        );
        if self.input.groups_error {
            elements.push(
                div()
                    .text_color(crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::Destructive,
                    ))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(crate::gpui_port::components::icon(
                        AssetIconName::TriangleAlert,
                        13.,
                        crate::gpui_port::theme::color(
                            cx,
                            crate::gpui_port::theme::UiColor::Destructive,
                        ),
                    ))
                    .child(tr(self.input.language, TextKey::KindGroupsError))
                    .into_any_element(),
            );
        } else if !self.groups_collapsed {
            let mut group_index = 0usize;
            for group in self.input.groups.clone() {
                let selected = self.input.scope == LibraryScope::NamedGroup(group.name.clone());
                let expanded = !self.collapsed_groups.contains(&group.name);
                let row = library_filter_row(
                    ("named-group", group_index),
                    Some(
                        Icon::new(if expanded {
                            AssetIconName::ChevronDown
                        } else {
                            AssetIconName::ChevronRight
                        })
                        .size(px(14.))
                        .text_color(if selected {
                            crate::gpui_port::theme::selected_foreground(cx)
                        } else {
                            icon_color
                        })
                        .into_any_element(),
                    ),
                    group.name.clone(),
                    group.count,
                    selected,
                    0.,
                    cx,
                )
                .on_click(cx.listener({
                    let name = group.name.clone();
                    move |this, _, _, cx| {
                        let scope = if this.input.scope == LibraryScope::NamedGroup(name.clone()) {
                            LibraryScope::Any
                        } else {
                            LibraryScope::NamedGroup(name.clone())
                        };
                        this.emit(LibraryFilterEvent::SetScope(scope), cx);
                    }
                }));
                let mut group_row = div().relative().w_full().child(row);
                if !group.children.is_empty() {
                    group_row = group_row.child(
                        library_filter_disclosure_button(
                            ("group-disclosure", group_index),
                            expanded,
                            cx,
                        )
                        .absolute()
                        .left(px(16.))
                        .top_0()
                        .on_click(cx.listener({
                            let name = group.name.clone();
                            move |this, _, _, cx| {
                                if !this.collapsed_groups.remove(&name) {
                                    this.collapsed_groups.insert(name.clone());
                                }
                                cx.notify();
                            }
                        }))
                        .into_any_element(),
                    );
                }
                elements.push(group_row.into_any_element());
                group_index += 1;
                if expanded {
                    for (child, count) in group.children {
                        let selected = self.input.scope == LibraryScope::NamedGroup(child.clone());
                        elements.push(
                            library_filter_row(
                                ("named-group", group_index),
                                None,
                                child.clone(),
                                count,
                                selected,
                                12.,
                                cx,
                            )
                            .on_click(cx.listener({
                                let child = child.clone();
                                move |this, _, _, cx| {
                                    let scope = if this.input.scope
                                        == LibraryScope::NamedGroup(child.clone())
                                    {
                                        LibraryScope::Any
                                    } else {
                                        LibraryScope::NamedGroup(child.clone())
                                    };
                                    this.emit(LibraryFilterEvent::SetScope(scope), cx);
                                }
                            }))
                            .into_any_element(),
                        );
                        group_index += 1;
                    }
                }
            }
            if self.input.uncategorized_count > 0 {
                let selected = self.input.scope == LibraryScope::Uncategorized;
                elements.push(
                    library_filter_row(
                        "group-uncategorized-count",
                        None,
                        tr(self.input.language, TextKey::Uncategorized),
                        self.input.uncategorized_count,
                        selected,
                        0.,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        let scope = if this.input.scope == LibraryScope::Uncategorized {
                            LibraryScope::Any
                        } else {
                            LibraryScope::Uncategorized
                        };
                        this.emit(LibraryFilterEvent::SetScope(scope), cx);
                    }))
                    .into_any_element(),
                );
            }
        }
        elements
    }
}

impl Render for LibraryFilter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows = self.basic_rows(cx);
        rows.extend(self.extension_rows(cx));
        rows.extend(self.group_rows(cx));
        div().w_full().flex().flex_col().children(rows)
    }
}

impl LibraryWindow {
    pub(super) fn library_filter_input(&self, displayed: bool) -> LibraryFilterInput {
        library_filter_input_from_model(&self.model, self.app_settings.ui_language, displayed)
    }
}

pub(super) fn library_filter_input_from_model(
    model: &LibraryModel,
    language: UiLanguage,
    displayed: bool,
) -> LibraryFilterInput {
    let mut groups = Vec::new();
    for name in model.top_groups() {
        let mut children = model
            .groups
            .groups
            .get(name)
            .map(|definition| definition.children.clone())
            .unwrap_or_default();
        children.sort();
        groups.push(LibraryFilterGroupInput {
            name: name.clone(),
            count: model.group_count(name),
            children: children
                .into_iter()
                .map(|child| {
                    let count = model.direct_group_count(&child);
                    (child, count)
                })
                .collect(),
        });
    }
    LibraryFilterInput {
        language,
        scope: model.scope.clone(),
        displayed,
        favorite_count: model.favorite_count(),
        unread_count: model.reading_count(ReadingState::Unread),
        reading_count: model.reading_count(ReadingState::Reading),
        read_count: model.reading_count(ReadingState::Read),
        extensions: model.extension_counts().to_vec(),
        groups_error: model.groups_error.is_some(),
        groups,
        uncategorized_count: model.uncategorized_count(),
    }
}
