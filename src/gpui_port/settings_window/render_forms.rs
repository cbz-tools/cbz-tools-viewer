use super::*;

impl SettingsWindow {
    pub(super) fn render_web_search_forms(
        &mut self,
        lang: UiLanguage,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        self
            .web_editors
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                let (display_help, link_help) = match lang {
                    UiLanguage::English => (
                        "Name shown in the Web Search menu.",
                        "Search URL template. Put %s where the search text should go. Only HTTP and HTTPS links can be opened.",
                    ),
                    UiLanguage::Japanese => (
                        "WEB検索メニューに表示する名前です。",
                        "WEB検索のURLテンプレートです。検索語を入れる位置に%sを指定してください。HTTPまたはHTTPSのリンクを開けます。",
                    ),
                };
                div()
                    .w_full()
                    .py(px(10.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .border_b_1()
                    .border_color(crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Border))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Foreground))
                            .child(format!(
                                "{} {}",
                                tr(lang, TextKey::WebSearchEntryLabel),
                                i + 1
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(field_label_with_help(
                                ("web-display-help", i),
                                tr(lang, TextKey::DisplayLabel),
                                102.,
                                display_help,
                                cx,
                            ))
                            .child(div().flex_1().child(Input::new(&entry.display))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(field_label_with_help(
                                ("web-link-help", i),
                                tr(lang, TextKey::LinkLabel),
                                102.,
                                link_help,
                                cx,
                            ))
                            .child(div().flex_1().child(Input::new(&entry.url))),
                    )
            })
            .map(|form| form.into_any_element())
            .collect::<Vec<_>>()
    }

    pub(super) fn render_external_tool_forms(
        &mut self,
        lang: UiLanguage,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        self
            .tool_editors
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                let shortcut = entry.shortcut;
                let background = entry.background;
                let (name_help, executable_help, arguments_help, shortcut_help, mode_help) =
                    match lang {
                        UiLanguage::English => (
                            "Name shown for this tool in Viewer menus.",
                            "Executable path launched for this tool; the file must exist.",
                            "Arguments passed to the program. {path} is the full book path, {name_ext} the filename with extension, and {name} the filename without extension.",
                            "Letter used to run this tool from Viewer. Each letter can be assigned to one tool.",
                            "Background waits for the program and captures its output. Normal opens it without showing output.",
                        ),
                        UiLanguage::Japanese => (
                            "Viewerメニューに表示するツール名です。",
                            "ツールとして起動する実行ファイルのパスです。ファイルが存在する必要があります。",
                            "プログラムに渡す引数です。{path}は本のフルパス、{name_ext}は拡張子付きのファイル名、{name}は拡張子なしのファイル名です。",
                            "Viewerからこのツールを起動する1文字です。各文字は1つのツールに割り当てられます。",
                            "Backgroundはプログラムの終了を待って出力を表示します。Normalは出力を表示せずに起動します。",
                        ),
                    };
                let used_shortcuts = self
                    .tool_editors
                    .iter()
                    .enumerate()
                    .filter(|(other, _)| *other != i)
                    .map(|(_, tool)| tool.shortcut)
                    .collect::<std::collections::HashSet<_>>();
                let shortcut_view = cx.entity();
                let shortcut_button = Button::new(("tool-shortcut", i))
                    .label(shortcut.as_char().to_string())
                    .tooltip(shortcut_help)
                    .dropdown_menu(move |mut menu, _, _| {
                        for candidate in AppSettings::external_tool_shortcut_candidates() {
                            let candidate = *candidate;
                            let view = shortcut_view.clone();
                            menu = menu.item(
                                PopupMenuItem::new(candidate.as_char().to_string())
                                    .checked(candidate == shortcut)
                                    .disabled(used_shortcuts.contains(&candidate))
                                    .on_click(move |_, _, cx| {
                                        view.update(cx, |this, cx| {
                                            let collision =
                                                this.tool_editors.iter().enumerate().any(
                                                    |(other, tool)| {
                                                        other != i && tool.shortcut == candidate
                                                    },
                                                );
                                            if collision {
                                                return;
                                            }
                                            if let Some(tool) = this.tool_editors.get_mut(i) {
                                                tool.shortcut = candidate;
                                                this.save_editors(cx);
                                            }
                                        });
                                    }),
                            );
                        }
                        menu
                    });
                let mode_view = cx.entity();
                let mode_button = Button::new(("tool-background", i))
                    .label(if background {
                        tr(lang, TextKey::BackgroundMode)
                    } else {
                        tr(lang, TextKey::NormalMode)
                    })
                    .tooltip(mode_help)
                    .dropdown_menu(move |menu, _, _| {
                        let background_view = mode_view.clone();
                        let normal_view = mode_view.clone();
                        menu.item(
                            PopupMenuItem::new(tr(lang, TextKey::BackgroundMode))
                                .checked(background)
                                .on_click(move |_, _, cx| {
                                    background_view.update(cx, |this, cx| {
                                        if let Some(tool) = this.tool_editors.get_mut(i) {
                                            tool.background = true;
                                            this.save_editors(cx);
                                        }
                                    });
                                }),
                        )
                        .item(
                            PopupMenuItem::new(tr(lang, TextKey::NormalMode))
                                .checked(!background)
                                .on_click(move |_, _, cx| {
                                    normal_view.update(cx, |this, cx| {
                                        if let Some(tool) = this.tool_editors.get_mut(i) {
                                            tool.background = false;
                                            this.save_editors(cx);
                                        }
                                    });
                                }),
                        )
                    });
                div()
                    .w_full()
                    .py(px(10.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .border_b_1()
                    .border_color(crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Border))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Foreground))
                            .child(format!(
                                "{} {}",
                                tr(lang, TextKey::ExternalToolLabel),
                                i + 1
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(field_label_with_help(
                                ("tool-name-help", i),
                                tr(lang, TextKey::NameLabel),
                                92.,
                                name_help,
                                cx,
                            ))
                            .child(div().flex_1().min_w(px(0.)).child(Input::new(&entry.name))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(field_label_with_help(
                                ("tool-executable-help", i),
                                tr(lang, TextKey::ExecutableLabel),
                                92.,
                                executable_help,
                                cx,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .child(Input::new(&entry.executable)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(field_label_with_help(
                                ("tool-arguments-help", i),
                                tr(lang, TextKey::ArgumentsLabel),
                                92.,
                                arguments_help,
                                cx,
                            ))
                            .child(div().flex_1().min_w(px(0.)).child(Input::new(&entry.args))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(tr(lang, TextKey::ShortcutLabel))
                            .child(shortcut_button)
                            .child(div().w(px(16.)))
                            .child(tr(lang, TextKey::StartModeLabel))
                            .child(mode_button),
                    )
            })
            .map(|form| form.into_any_element())
            .collect::<Vec<_>>()
    }
}
