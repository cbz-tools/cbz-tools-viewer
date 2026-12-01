use super::*;
#[derive(Clone)]
pub(super) struct FilenameToken {
    pub(super) role: FilenamePartRole,
    pub(super) text: String,
}

pub(super) enum FilenameSegment {
    Text(String),
    Token { index: usize, text: String },
}

pub(super) type FilenameTokenSelectHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;
pub(super) type DividerClickStart = Rc<Cell<Option<(f32, f32, f32, bool)>>>;
#[derive(Clone, Copy)]
pub(super) struct ViewerPageActions {
    pub(super) page: u32,
    pub(super) can_cover: bool,
    pub(super) has_spread: bool,
    pub(super) can_delete_page_range: bool,
    pub(super) range_start: Option<u32>,
    pub(super) range_end: Option<u32>,
    pub(super) language: UiLanguage,
}

pub(super) struct ViewerStartupPlacement {
    pub(super) restore_rect: Option<[f32; 4]>,
    pub(super) outer_position: Option<[f32; 2]>,
    pub(super) fullscreen_windowed_rect: Option<[f32; 4]>,
}

#[derive(Clone)]
pub(super) struct ViewerContextMenuArgs {
    pub(super) tokens: Vec<FilenameToken>,
    pub(super) extension: Option<String>,
    pub(super) path: PathBuf,
    pub(super) searches: Vec<web_search::WebSearchMenuItem>,
    pub(super) can_filter: bool,
    pub(super) show_clear_filter: bool,
    pub(super) language: UiLanguage,
    pub(super) view: WeakEntity<ViewerWindow>,
    pub(super) page_actions: ViewerPageActions,
}

#[derive(Clone)]
pub(super) struct LibraryCardContextMenuArgs {
    pub(super) tokens: Vec<FilenameToken>,
    pub(super) extension: Option<String>,
    pub(super) path: PathBuf,
    pub(super) searches: Vec<web_search::WebSearchMenuItem>,
    pub(super) show_clear_filter: bool,
    pub(super) language: UiLanguage,
    pub(super) view: Entity<LibraryWindow>,
    pub(super) id: BookId,
    pub(super) visible_revision: u64,
    pub(super) action_sections: Vec<Vec<CardMenuItem>>,
    pub(super) show_context_header: bool,
    pub(super) selection_count: usize,
    pub(super) multi_selected: bool,
    pub(super) tool_entries: Vec<(usize, String, String)>,
    pub(super) external_busy: bool,
}

pub(super) struct ExternalToolRunning {
    pub(super) request_id: u64,
    pub(super) tool_index: usize,
    pub(super) tool_name: String,
    pub(super) path: PathBuf,
    pub(super) background: bool,
    pub(super) tool_config_epoch: u64,
}

pub(super) fn parse_filename_tokens(filename: &str) -> Vec<FilenameToken> {
    parse_filename(filename)
        .parts
        .into_iter()
        .filter(|part| !part.text.trim().is_empty())
        .map(|part| FilenameToken {
            role: part.role,
            text: part.text,
        })
        .collect()
}

pub(super) fn viewer_filename_extension(filename: &str) -> Option<String> {
    let dot = filename.rfind('.')?;
    (dot > 0 && dot + 1 < filename.len()).then(|| filename[dot..].to_owned())
}

pub(super) fn default_filename_token(tokens: &[FilenameToken]) -> usize {
    tokens
        .iter()
        .position(|token| token.role == FilenamePartRole::Author)
        .or_else(|| {
            tokens
                .iter()
                .position(|token| token.role == FilenamePartRole::Title)
        })
        .unwrap_or(0)
}

pub(super) fn selected_viewer_filename_token(
    view: &Entity<ViewerWindow>,
    path: &Path,
    tokens: &[FilenameToken],
    cx: &App,
) -> (usize, String) {
    let index = view
        .read(cx)
        .filename_token_selection
        .get(path)
        .copied()
        .filter(|index| *index < tokens.len())
        .unwrap_or_else(|| default_filename_token(tokens));
    (index, tokens[index].text.clone())
}

pub(super) fn selected_library_filename_token(
    view: &Entity<LibraryWindow>,
    path: &Path,
    tokens: &[FilenameToken],
    cx: &App,
) -> (usize, String) {
    let index = view
        .read(cx)
        .filename_token_selection
        .get(path)
        .copied()
        .filter(|index| *index < tokens.len())
        .unwrap_or_else(|| default_filename_token(tokens));
    (index, tokens[index].text.clone())
}

pub(super) fn filename_segments(
    tokens: &[FilenameToken],
    extension: Option<&str>,
) -> Vec<FilenameSegment> {
    let mut segments = Vec::new();
    let mut index = 0;
    let mut title_seen = false;
    while index < tokens.len() {
        let token = &tokens[index];
        match token.role {
            FilenamePartRole::Kind => {
                let prefix = if segments.is_empty() { "(" } else { " (" };
                push_filename_text(&mut segments, prefix);
                segments.push(FilenameSegment::Token {
                    index,
                    text: token.text.clone(),
                });
                push_filename_text(&mut segments, ")");
                index += 1;
            }
            FilenamePartRole::Author => {
                let prefix = if segments.is_empty() { "[" } else { " [" };
                push_filename_text(&mut segments, prefix);
                segments.push(FilenameSegment::Token {
                    index,
                    text: token.text.clone(),
                });
                if tokens
                    .get(index + 1)
                    .is_some_and(|next| next.role == FilenamePartRole::AuthorAlias)
                {
                    push_filename_text(&mut segments, " (");
                    index += 1;
                    segments.push(FilenameSegment::Token {
                        index,
                        text: tokens[index].text.clone(),
                    });
                    push_filename_text(&mut segments, ")");
                }
                push_filename_text(&mut segments, "]");
                index += 1;
            }
            FilenamePartRole::Title => {
                let prefix = if segments.is_empty() { "" } else { " " };
                push_filename_text(&mut segments, prefix);
                segments.push(FilenameSegment::Token {
                    index,
                    text: token.text.clone(),
                });
                title_seen = true;
                index += 1;
            }
            FilenamePartRole::Work => {
                push_filename_text(&mut segments, if title_seen { " (" } else { "(" });
                segments.push(FilenameSegment::Token {
                    index,
                    text: token.text.clone(),
                });
                push_filename_text(&mut segments, ")");
                index += 1;
            }
            FilenamePartRole::Edition => {
                let prefix = if segments.is_empty() { "[" } else { " [" };
                push_filename_text(&mut segments, prefix);
                segments.push(FilenameSegment::Token {
                    index,
                    text: token.text.clone(),
                });
                push_filename_text(&mut segments, "]");
                index += 1;
            }
            FilenamePartRole::AuthorAlias | FilenamePartRole::Extra => {
                let prefix = if segments.is_empty() { "" } else { " " };
                push_filename_text(&mut segments, prefix);
                segments.push(FilenameSegment::Token {
                    index,
                    text: token.text.clone(),
                });
                index += 1;
            }
        }
    }
    if let Some(extension) = extension {
        segments.push(FilenameSegment::Text(extension.to_owned()));
    }
    segments
}

pub(super) fn push_filename_text(segments: &mut Vec<FilenameSegment>, text: &str) {
    if !text.is_empty() {
        segments.push(FilenameSegment::Text(text.to_owned()));
    }
}

pub(super) fn filename_token_row(
    segments: &[FilenameSegment],
    selected_index: usize,
    on_select: FilenameTokenSelectHandler,
    cx: &App,
) -> AnyElement {
    let foreground =
        crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Foreground);
    let selected = crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Selected);
    let selected_foreground = crate::gpui_port::theme::selected_foreground(cx);
    let hover = crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Hover);
    let elements = segments.iter().map(|segment| match segment {
        FilenameSegment::Text(text) => div().child(text.clone()).into_any_element(),
        FilenameSegment::Token { index, text } => {
            let token_index = *index;
            let mut token = div()
                .id(format!("filename-token-{token_index}"))
                .child(text.clone());
            if token_index == selected_index {
                token = token
                    .bg(selected)
                    .text_color(selected_foreground)
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .hover(move |style| style.bg(selected).text_color(selected_foreground));
            } else {
                token = token
                    .text_color(foreground)
                    .hover(move |style| style.bg(hover));
            }
            let on_select = on_select.clone();
            token
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    on_select(token_index, window, cx);
                })
                .into_any_element()
        }
    });
    div()
        .id("filename-token-row")
        .w_full()
        .min_w(px(520.))
        .max_w(px(720.))
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(4.))
        .children(elements)
        .on_click(|_, _, cx| cx.stop_propagation())
        .into_any_element()
}
