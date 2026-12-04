use super::*;
#[derive(Clone, Copy)]
pub(super) enum CardAction {
    Open,
    Favorite,
    SetGroup,
    Rename,
    Move,
    Copy,
    Delete,
    Explorer,
    Properties,
    ResetBookSettings,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum LibraryMenuIcon {
    FolderOpen,
    FileOpen,
    Folder,
    Star,
    Label,
    Refresh,
    Edit,
    Copy,
    Delete,
    Info,
}

impl LibraryMenuIcon {
    pub(super) fn asset(self) -> AssetIconName {
        match self {
            Self::FolderOpen => AssetIconName::FolderOpen,
            Self::FileOpen => AssetIconName::BookOpen,
            Self::Folder => AssetIconName::Folder,
            Self::Star => AssetIconName::Star,
            Self::Label => AssetIconName::Tag,
            Self::Refresh => AssetIconName::RefreshCw,
            Self::Edit => AssetIconName::Pencil,
            Self::Copy => AssetIconName::Copy,
            Self::Delete => AssetIconName::Trash,
            Self::Info => AssetIconName::Info,
        }
    }
}

pub(super) fn popup_icon_item(
    label: impl Into<String>,
    icon: AssetIconName,
    size: f32,
    color: Hsla,
) -> PopupMenuItem {
    let label = label.into();
    PopupMenuItem::element(move |_, _| {
        div()
            .w_full()
            .min_h(px(26.))
            .flex()
            .items_center()
            .text_size(px(size))
            .text_color(color)
            .child(label.clone())
    })
    .icon(Icon::new(icon).size(px(size)).text_color(color))
}

pub(super) const FOLDER_PLUS_ICON_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 10v6"/><path d="M9 13h6"/><path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-8l-2-3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2h2h14z"/></svg>"#;

pub(super) fn folder_plus_icon(size: f32, color: Hsla) -> Icon {
    Icon::default()
        .data(FOLDER_PLUS_ICON_SVG)
        .size(px(size))
        .text_color(color)
}

pub(super) fn popup_folder_plus_item(
    label: impl Into<String>,
    size: f32,
    color: Hsla,
) -> PopupMenuItem {
    let label = label.into();
    PopupMenuItem::element(move |_, _| {
        div()
            .w_full()
            .min_h(px(26.))
            .flex()
            .items_center()
            .text_size(px(size))
            .text_color(color)
            .child(label.clone())
    })
    .icon(folder_plus_icon(size, color))
}

pub(in crate::gpui_port) fn dialog_close_icon(size: f32, cx: &App) -> AnyElement {
    crate::gpui_port::components::icon(
        AssetIconName::Close,
        size,
        crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Foreground),
    )
}

#[derive(Clone, Copy)]
pub(super) enum LibraryToolbarGlyph {
    Pane,
    Menu,
    Back,
    Forward,
    Up,
    Reload,
    Search,
    Close,
}

pub(super) fn library_toolbar_icon_button(button: Button) -> Button {
    crate::gpui_port::components::toolbar_icon_button(button)
}

pub(super) fn library_filter_button(button: Button, selected: bool) -> Button {
    button
        .xsmall()
        .w_full()
        .h(px(24.))
        .p_0()
        .selected(selected)
        .focus_ring(true)
}

pub(super) fn library_add_button(button: Button, cx: &App) -> Button {
    let background = crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Surface);
    let foreground =
        crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Foreground);
    let border = crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Border);
    let hover = crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Hover);
    button
        .w_full()
        .h(px(32.))
        .p_0()
        .border_1()
        .border_color(border)
        .bg(background)
        .text_color(foreground)
        .custom(
            ButtonCustomVariant::new(cx)
                .color(background)
                .foreground(foreground)
                .hover(hover)
                .active(hover),
        )
        .focus_ring(true)
}

pub(super) fn library_filter_button_style(selected: bool, cx: &App) -> ButtonCustomVariant {
    let foreground =
        crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Foreground);
    let hover = crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Hover);
    let selected_background =
        crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Selected);
    ButtonCustomVariant::new(cx)
        .color(if selected {
            selected_background
        } else {
            rgba(0x00000000).into()
        })
        .foreground(if selected {
            crate::gpui_port::theme::selected_foreground(cx)
        } else {
            foreground
        })
        .hover(if selected { selected_background } else { hover })
        .active(if selected { selected_background } else { hover })
}

pub(super) fn library_filter_row(
    id: impl Into<ElementId>,
    icon: Option<AnyElement>,
    label: impl Into<String>,
    count: usize,
    selected: bool,
    indentation: f32,
    cx: &App,
) -> Button {
    let label = label.into();
    let foreground = if selected {
        crate::gpui_port::theme::selected_foreground(cx)
    } else {
        crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Foreground)
    };
    let count_color = if selected {
        crate::gpui_port::theme::selected_foreground(cx)
    } else {
        crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::MutedForeground)
    };
    let accent = crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Accent);
    let mut icon_slot = div()
        .w(px(16.))
        .h(px(16.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center();
    if let Some(icon) = icon {
        icon_slot = icon_slot.child(icon);
    }
    let content = div()
        .w_full()
        .h_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(8.))
        .pl(px(6. + indentation))
        .pr(px(8.))
        .child(div().w(px(2.)).h(px(16.)).rounded(px(1.)).bg(if selected {
            accent
        } else {
            rgba(0x00000000).into()
        }))
        .child(icon_slot)
        .child(
            div()
                .min_w_0()
                .flex_1()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(12.))
                .text_color(foreground)
                .child(label.clone()),
        )
        .child(
            div()
                .w(px(40.))
                .flex_shrink_0()
                .text_right()
                .text_size(px(11.))
                .text_color(count_color)
                .child(count.to_string()),
        );
    Button::new(id)
        .accessibility_label(label)
        .custom(library_filter_button_style(selected, cx))
        .w_full()
        .h(px(28.))
        .rounded(px(0.))
        .p_0()
        .selected(selected)
        .focus_ring(true)
        .child(content)
}

pub(super) fn library_filter_disclosure_button(
    id: impl Into<ElementId>,
    expanded: bool,
    cx: &App,
) -> Button {
    Button::new(id)
        .custom(library_filter_button_style(false, cx))
        .w(px(16.))
        .h(px(28.))
        .rounded(px(0.))
        .p_0()
        .focus_ring(true)
        .accessibility_label(if expanded {
            "Collapse group"
        } else {
            "Expand group"
        })
        .child(
            Icon::new(if expanded {
                AssetIconName::ChevronDown
            } else {
                AssetIconName::ChevronRight
            })
            .size(px(14.))
            .text_color(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::MutedForeground,
            )),
        )
}

pub(super) fn library_filter_content(icon: Option<AnyElement>, label: impl Into<String>) -> Div {
    let has_icon = icon.is_some();
    let mut content = crate::gpui_port::components::button_content_start(
        div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .when_some(icon, |content, icon| {
                content.child(
                    div()
                        .w(px(12.))
                        .h(px(12.))
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .child(icon),
                )
            })
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(12.))
                    .child(label.into()),
            ),
    );
    content = content.pl(px(if has_icon { 4. } else { 10. }));
    content
}

pub(super) fn library_filter_status_icon(
    state: ReadingState,
    color: Hsla,
    foreground: Hsla,
    background: Hsla,
) -> AnyElement {
    let icon = match state {
        ReadingState::Unread => {
            let dash = |x: f32, y: f32, width: f32, height: f32| {
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(width))
                    .h(px(height))
                    .bg(color)
            };
            div()
                .w(px(12.))
                .h(px(12.))
                .relative()
                .child(dash(0., 0., 3., 1.))
                .child(dash(5., 0., 3., 1.))
                .child(dash(9., 0., 3., 1.))
                .child(dash(0., 11., 3., 1.))
                .child(dash(5., 11., 3., 1.))
                .child(dash(9., 11., 3., 1.))
                .child(dash(0., 0., 1., 3.))
                .child(dash(0., 5., 1., 3.))
                .child(dash(0., 9., 1., 3.))
                .child(dash(11., 0., 1., 3.))
                .child(dash(11., 5., 1., 3.))
                .child(dash(11., 9., 1., 3.))
        }
        ReadingState::Reading => div()
            .w(px(12.))
            .h(px(12.))
            .relative()
            .border_1()
            .border_color(color)
            .bg(background)
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(5.))
                    .bg(foreground),
            ),
        ReadingState::Read => div()
            .w(px(12.))
            .h(px(12.))
            .border_1()
            .border_color(color)
            .bg(foreground),
    };
    icon.into_any_element()
}

pub(super) fn library_filter_divider(cx: &App) -> AnyElement {
    div()
        .w_full()
        .h(px(1.))
        .my(px(7.))
        .flex_shrink_0()
        .bg(crate::gpui_port::theme::color(
            cx,
            crate::gpui_port::theme::UiColor::Border,
        ))
        .into_any_element()
}

pub(super) fn library_filter_section_header(
    button: Button,
    label: impl Into<String>,
    collapsed: bool,
    cx: &App,
) -> Button {
    let label = label.into();
    let content = div()
        .w_full()
        .h_full()
        .flex()
        .items_center()
        .justify_between()
        .pl(px(8.))
        .pr(px(8.))
        .text_size(px(12.))
        .text_color(crate::gpui_port::theme::color(
            cx,
            crate::gpui_port::theme::UiColor::MutedForeground,
        ))
        .child(label.clone())
        .child(
            Icon::new(if collapsed {
                AssetIconName::ChevronRight
            } else {
                AssetIconName::ChevronDown
            })
            .size(px(14.))
            .text_color(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::MutedForeground,
            )),
        );
    button
        .accessibility_label(label)
        .custom(library_filter_button_style(false, cx))
        .w_full()
        .h(px(32.))
        .rounded(px(0.))
        .p_0()
        .focus_ring(true)
        .child(content)
}

pub(super) fn library_toolbar_icon(icon: LibraryToolbarGlyph, cx: &App) -> Icon {
    let icon = match icon {
        LibraryToolbarGlyph::Pane => AssetIconName::PanelLeft,
        LibraryToolbarGlyph::Menu => AssetIconName::EllipsisVertical,
        LibraryToolbarGlyph::Back => AssetIconName::ArrowLeft,
        LibraryToolbarGlyph::Forward => AssetIconName::ArrowRight,
        LibraryToolbarGlyph::Up => AssetIconName::ArrowUp,
        LibraryToolbarGlyph::Reload => AssetIconName::RefreshCw,
        LibraryToolbarGlyph::Search => AssetIconName::Search,
        LibraryToolbarGlyph::Close => AssetIconName::Close,
    };
    Icon::new(icon)
        .size(px(crate::gpui_port::components::TOOLBAR_ICON_SIZE))
        .text_color(crate::gpui_port::theme::color(
            cx,
            crate::gpui_port::theme::UiColor::Foreground,
        ))
}

#[derive(Clone)]
pub(super) struct CardMenuItem {
    pub(super) label: String,
    pub(super) action: CardAction,
    pub(super) icon: LibraryMenuIcon,
    pub(super) shortcut: Option<String>,
    pub(super) icon_color: Option<u32>,
    pub(super) disabled: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LibraryActionKind {
    Folder,
    FolderBook,
    Archive,
    Image,
    Video,
}

impl LibraryActionKind {
    pub(super) fn is_directory(self) -> bool {
        matches!(self, Self::Folder | Self::FolderBook)
    }

    pub(super) fn from_entry(entry: &LibraryEntry) -> (Self, &BookId, Option<SystemTime>) {
        match entry {
            LibraryEntry::Folder(meta) => (Self::Folder, &meta.id, meta.revision_modified),
            LibraryEntry::FolderBook(meta) => (Self::FolderBook, &meta.id, meta.revision_modified),
            LibraryEntry::Archive(meta) => (Self::Archive, &meta.id, Some(meta.modified)),
            LibraryEntry::ImageFile(meta) => (Self::Image, &meta.id, Some(meta.modified)),
            LibraryEntry::VideoFile(meta) => (Self::Video, &meta.id, Some(meta.modified)),
        }
    }
}

pub(super) struct LibraryActionTarget {
    pub(super) id: BookId,
    pub(super) path: PathBuf,
    pub(super) title: String,
    pub(super) kind: LibraryActionKind,
    pub(super) size: u64,
    pub(super) modified: SystemTime,
    pub(super) identity: LibraryPathIdentity,
}

impl LibraryActionTarget {
    pub(super) fn verify_source(&self) -> anyhow::Result<()> {
        let (identity, metadata) = library_path_identity(&self.path, self.kind.is_directory())?;
        let size = if self.kind.is_directory() {
            0
        } else {
            metadata.len()
        };
        anyhow::ensure!(
            identity == self.identity && size == self.size && metadata.modified()? == self.modified,
            "the source was replaced or modified"
        );
        Ok(())
    }
}

pub(super) enum LibraryConfirmation {
    Delete(Vec<LibraryActionTarget>),
    ResetBookSettings(Vec<LibraryActionTarget>),
    UnregisterDirectory(String),
    AddedHistorySaveFailed,
}

#[derive(Clone)]
pub(super) struct FavoriteDirectoryDrag(pub(super) PathBuf);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LibraryTabsInput {
    pub(super) selected: LeftPaneTab,
    pub(super) language: UiLanguage,
    pub(super) displayed: bool,
}

pub(super) struct LibraryTabs {
    pub(super) library: WeakEntity<LibraryWindow>,
    pub(super) input: LibraryTabsInput,
}

impl LibraryTabs {
    pub(super) fn update_input(&mut self, input: LibraryTabsInput, cx: &mut Context<Self>) {
        if self.input == input {
            return;
        }
        self.input = input;
        cx.notify();
    }
}

impl Render for LibraryTabs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab_index = match self.input.selected {
            LeftPaneTab::Library => 0,
            LeftPaneTab::Filter => 1,
            LeftPaneTab::History => 2,
        };
        let tab_view = self.library.clone();
        let tab_buttons = TabBar::new("left-pane-tabs")
            .w_full()
            .h(px(24.))
            .with_size(Size::Small)
            .with_variant(TabVariant::Tab)
            .selected_index(tab_index)
            .on_click(move |index, _, app| {
                let pane = match *index {
                    0 => LeftPaneTab::Library,
                    1 => LeftPaneTab::Filter,
                    _ => LeftPaneTab::History,
                };
                let _ = tab_view.update(app, |this, cx| {
                    if this.model.session.left_pane_tab != pane {
                        this.model.switch_left_pane(pane);
                        cx.notify();
                    }
                });
            })
            .child(
                Tab::new()
                    .flex_1()
                    .label(tr(self.input.language, TextKey::LibraryTab)),
            )
            .child(
                Tab::new()
                    .flex_1()
                    .label(tr(self.input.language, TextKey::FilterTab)),
            )
            .child(
                Tab::new()
                    .flex_1()
                    .label(tr(self.input.language, TextKey::HistoryTab)),
            );
        let accent = crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Accent);
        // Match the Public selection frame without custom painting or input handling.
        let selection_frame = div()
            .absolute()
            .inset_0()
            .flex()
            .children((0..3).map(|index| {
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .when(index == tab_index, |slot| {
                        slot.relative()
                            .child(div().absolute().inset_0().border_1().border_color(accent))
                    })
            }));
        div()
            .w_full()
            .h(px(24.))
            .relative()
            .child(tab_buttons)
            .child(selection_frame)
    }
}

pub(super) struct DragPreview(pub(super) String);

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.0.is_empty() {
            div().w(px(0.)).h(px(0.))
        } else {
            div()
                .rounded_md()
                .p_2()
                .bg(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::Selected,
                ))
                .text_color(crate::gpui_port::theme::selected_foreground(cx))
                .child(self.0.clone())
        }
    }
}

pub(super) fn card_selection_border(style: LibraryCardSelectionStyle) -> u32 {
    match style {
        LibraryCardSelectionStyle::Default => 0x2854de,
        LibraryCardSelectionStyle::Violet => 0x7359d9,
        LibraryCardSelectionStyle::Amber => 0xc68e39,
        LibraryCardSelectionStyle::Rose => 0xc26783,
        LibraryCardSelectionStyle::HighContrast => 0x000000,
    }
}

pub(super) fn library_hud_font(window: &Window) -> Font {
    let text_style = window.text_style();
    Font {
        family: text_style.font_family.clone(),
        features: text_style.font_features.clone(),
        fallbacks: text_style.font_fallbacks.clone(),
        weight: text_style.font_weight,
        style: text_style.font_style,
    }
}

pub(super) fn measured_hud_text_width(
    window: &Window,
    font: &Font,
    font_size: f32,
    text: &str,
) -> f32 {
    let run = TextRun {
        len: text.len(),
        font: font.clone(),
        color: rgb(0x222222).into(),
        ..Default::default()
    };
    window
        .text_system()
        .shape_line(
            text.to_owned().into(),
            px(font_size.clamp(8., 20.)),
            &[run],
            None,
        )
        .width()
        / px(1.)
}

pub(super) fn card_hud_palette(
    hud: LibraryHudStyle,
    selection: LibraryCardSelectionStyle,
    selected: bool,
    alpha: u8,
) -> (u32, u32) {
    if selected {
        let border = card_selection_border(selection);
        let background = (border << 8) | u32::from(alpha);
        let foreground = match hud {
            LibraryHudStyle::Default | LibraryHudStyle::Blue => 0xe6e6e6,
            LibraryHudStyle::White => 0x121212,
            LibraryHudStyle::HighContrast => 0xffffff,
            LibraryHudStyle::Amber => 0xfcf5e4,
            LibraryHudStyle::Rose => 0xfbf3f7,
            LibraryHudStyle::Violet => 0xf8f6fd,
        };
        return (background, foreground);
    }
    let (r, g, b, a, foreground) = match hud {
        LibraryHudStyle::Default => (0, 0, 0, 165, 0xe6e6e6),
        LibraryHudStyle::White => (255, 255, 255, 214, 0x1c1c1c),
        LibraryHudStyle::Blue => (74, 144, 226, 196, 0xe6e6e6),
        LibraryHudStyle::HighContrast => (0, 0, 0, 240, 0xffffff),
        LibraryHudStyle::Amber => (152, 106, 42, 214, 0xfaf0dc),
        LibraryHudStyle::Rose => (120, 72, 92, 214, 0xf6e9ef),
        LibraryHudStyle::Violet => (78, 68, 126, 214, 0xf2f0fa),
    };
    let background = (r << 24) | (g << 16) | (b << 8) | a;
    (background, foreground)
}

pub(super) fn card_hud_badge(entry: &LibraryEntry) -> Option<String> {
    let extension = entry
        .path()
        .extension()
        .map(|ext| ext.to_string_lossy().to_ascii_uppercase())
        .filter(|ext| !ext.is_empty());
    match entry {
        LibraryEntry::Archive(meta) => Some(format!(
            "{}\n{}",
            format_file_size(meta.size),
            extension.unwrap_or_else(|| "ARC".into())
        )),
        LibraryEntry::FolderBook(_) => Some("DIR".into()),
        LibraryEntry::ImageFile(_) => Some("IMAGE".into()),
        LibraryEntry::VideoFile(meta) => Some(format!(
            "{}\n{}",
            format_file_size(meta.size),
            extension.unwrap_or_else(|| "VIDEO".into())
        )),
        LibraryEntry::Folder(_) => None,
    }
}

pub(super) fn format_file_size(bytes: u64) -> String {
    let size = bytes as f64;
    if size >= 1_073_741_824.0 {
        format!("{:.1}GB", size / 1_073_741_824.0)
    } else if size >= 1_048_576.0 {
        format!("{:.1}MB", size / 1_048_576.0)
    } else {
        format!("{:.0}KB", (size / 1024.0).max(1.0))
    }
}

pub(super) fn format_property_file_size(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let bytes = bytes as f64;
    if bytes == 0.0 {
        "0 B".into()
    } else if bytes < KIB {
        format!("{bytes:.0} B")
    } else if bytes < MIB {
        format!("{:.0} KB", bytes / KIB)
    } else if bytes < GIB {
        format!("{:.1} MB", bytes / MIB)
    } else {
        format!("{:.1} GB", bytes / GIB)
    }
}

pub(super) fn dialog_action_button(
    id: impl Into<ElementId>,
    width: f32,
    label: impl Into<String>,
    highlighted: bool,
    variant: crate::gpui_port::components::DialogActionVariant,
    cx: &App,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    crate::gpui_port::components::dialog_action_button(
        id,
        width,
        label,
        highlighted,
        variant,
        cx,
        on_click,
    )
}

pub(super) fn breadcrumb_segments(path: &Path) -> Vec<(String, PathBuf)> {
    let mut segments = Vec::new();
    let mut current = PathBuf::new();
    let mut components = path.components().peekable();
    if let Some(Component::Prefix(prefix)) = components.peek().copied() {
        current.push(prefix.as_os_str());
        components.next();
        if matches!(components.peek(), Some(Component::RootDir)) {
            current.push(std::path::MAIN_SEPARATOR_STR);
            components.next();
        }
        segments.push((
            prefix.as_os_str().to_string_lossy().into_owned(),
            current.clone(),
        ));
    } else if matches!(components.peek(), Some(Component::RootDir)) {
        current.push(std::path::MAIN_SEPARATOR_STR);
        components.next();
        segments.push((std::path::MAIN_SEPARATOR.to_string(), current.clone()));
    }
    for component in components {
        if let Component::Normal(part) = component {
            current.push(part);
            segments.push((part.to_string_lossy().into_owned(), current.clone()));
        }
    }
    segments
}

pub(super) fn card_reading_label(
    settings: &crate::domain::archive_settings::FileSettings,
    language: UiLanguage,
) -> Option<String> {
    match settings.reading_state {
        ReadingState::Unread => None,
        ReadingState::Read => Some(tr(language, TextKey::Read).to_owned()),
        ReadingState::Reading => {
            let page_count = settings.reading_page_count.filter(|count| *count > 0);
            let resume_page = settings
                .resume_page
                .filter(|page| page_count.is_some_and(|count| *page < count));
            match (page_count, resume_page) {
                (Some(count), Some(page)) => {
                    Some(format!("{}%", (page + 1).saturating_mul(100) / count))
                }
                _ => Some(tr(language, TextKey::Reading).to_owned()),
            }
        }
    }
}

pub(super) fn enabled_external_tool_indices(settings: &AppSettings) -> Vec<usize> {
    let allowed = AppSettings::external_tool_shortcut_candidates();
    let mut seen = HashSet::new();
    settings
        .external_tools
        .iter()
        .enumerate()
        .filter_map(|(index, tool)| {
            (allowed.contains(&tool.shortcut)
                && seen.insert(tool.shortcut)
                && !tool.name.trim().is_empty()
                && !tool.executable.trim().is_empty())
            .then_some(index)
        })
        .collect()
}

pub(super) fn card_page_map_failed(
    entry: &LibraryEntry,
    cache: Option<&ArtifactFailureDiskCache>,
    model: &LibraryModel,
    memo: &mut HashMap<BookId, (SourceRevision, bool)>,
    memo_revision: &mut u64,
) -> bool {
    let LibraryEntry::Archive(book) = entry else {
        return false;
    };
    let Some(cache) = cache else {
        return false;
    };
    let Some(snapshot) = model.source_snapshots.get(&book.id) else {
        return false;
    };
    let revision = SourceRevision::from_file_state(snapshot.size, snapshot.modified);
    if let Some((cached_revision, failed)) = memo.get(&book.id)
        && *cached_revision == revision
    {
        return *failed;
    }
    let failed = cache.has_failure_for_revision(&book.id, &revision, ArtifactKind::PageMap);
    let value = (revision, failed);
    if memo.get(&book.id) != Some(&value) {
        memo.insert(book.id.clone(), value);
        *memo_revision = memo_revision.wrapping_add(1);
    }
    failed
}

pub(super) fn about_app_icon() -> Option<Arc<RenderImage>> {
    static ICON: OnceLock<Option<Arc<RenderImage>>> = OnceLock::new();
    ICON.get_or_init(|| {
        let image = image::load_from_memory(include_bytes!("../../../assets/viewer_icon_256.png"))
            .ok()?
            .to_rgba8();
        render_image(&[FrameData {
            image: DecodedImage {
                width: image.width(),
                height: image.height(),
                pixels: crate::domain::bgra8::Bgra8Pixels::from_rgba(image.into_raw()).ok()?,
            },
            delay_ms: 0,
        }])
        .ok()
    })
    .clone()
}
