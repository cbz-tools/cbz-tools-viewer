use super::*;

impl SettingsWindow {
    pub(super) fn render_setting_rows(
        &mut self,
        lang: UiLanguage,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let s = &self.settings;
        let mut row_data = tabs::rows_for(self.active_tab, s, lang);
        if self.active_tab == SettingsTab::Appearance && self.library.is_none() {
            row_data.insert(
                0,
                (
                    tr(lang, TextKey::LanguageMenu),
                    match lang {
                        UiLanguage::English => "English",
                        UiLanguage::Japanese => "日本語",
                    }
                    .into(),
                    Setting::Language,
                ),
            );
        }
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut previous_section = None;
        for (name, value, command) in row_data {
            let section = match (self.active_tab, command) {
                (
                    SettingsTab::Appearance,
                    Setting::ThumbnailWidth
                    | Setting::HudFont
                    | Setting::HudStyle
                    | Setting::SelectionStyle,
                ) => Some(TextKey::CardDisplay),
                (SettingsTab::Library, Setting::WheelSpeed) => Some(TextKey::List),
                (SettingsTab::Library, Setting::FolderAsViewer) => Some(TextKey::ImageFolder),
                (SettingsTab::Viewer, Setting::ViewerQuality) => Some(TextKey::Display),
                (SettingsTab::Viewer, Setting::ReadingDirection) => Some(TextKey::ReadingSection),
                (SettingsTab::Viewer, Setting::ResumePage) => Some(TextKey::Startup),
                (SettingsTab::Viewer, Setting::OpenRebuilt) => Some(TextKey::PageDeleteSection),
                (SettingsTab::Viewer, Setting::OperationHelp) => Some(TextKey::HelpSection),
                (SettingsTab::Performance, Setting::WorkerCount) => Some(TextKey::Processing),
                (SettingsTab::Performance, Setting::L1Cache | Setting::L2Cache) => {
                    Some(TextKey::MemoryCache)
                }
                _ => None,
            };
            if section != previous_section {
                if let Some(section) = section {
                    rows.push(
                        div()
                            .w_full()
                            .pt(px(12.))
                            .pb(px(5.))
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(crate::gpui_port::theme::color(
                                        cx,
                                        crate::gpui_port::theme::UiColor::Foreground,
                                    ))
                                    .child(tr(lang, section)),
                            )
                            .child(div().w_full().h(px(1.)).bg(crate::gpui_port::theme::color(
                                cx,
                                crate::gpui_port::theme::UiColor::Border,
                            )))
                            .into_any_element(),
                    );
                }
                previous_section = section;
            }

            let row = if matches!(
                command,
                Setting::WheelSpeed | Setting::HudFont | Setting::ThumbnailWidth
            ) {
                self.numeric_slider_row(name, command, lang, cx)
            } else if matches!(
                command,
                Setting::L1Cache | Setting::L2Cache | Setting::WorkerCount
            ) {
                let candidates = self.performance_candidates(command);
                let selected = self.performance_value(command);
                let default = match command {
                    Setting::WorkerCount => self.resources.bg_default_workers(),
                    Setting::L1Cache => self.resources.l1_default_mib(),
                    Setting::L2Cache => self.resources.l2_default_mib(),
                    _ => unreachable!(),
                };
                let entity = cx.entity();
                let disabled = s.viewer_danger_zone_enabled;
                let summary = match command {
                    Setting::WorkerCount => format!(
                        "{}: {} / {}: {}",
                        tr(lang, TextKey::CacheUpperLimit),
                        self.resources.bg_normal_upper_workers(),
                        tr(lang, TextKey::SizeDefault),
                        self.resources.bg_default_workers()
                    ),
                    Setting::L1Cache => format!(
                        "{}: {} / {}: {}",
                        tr(lang, TextKey::CacheUpperLimit),
                        format_mib_label(self.resources.l1_normal_upper_mib()),
                        tr(lang, TextKey::SizeDefault),
                        format_mib_label(self.resources.l1_default_mib())
                    ),
                    Setting::L2Cache => format!(
                        "{}: {} / {}: {}",
                        tr(lang, TextKey::CacheUpperLimit),
                        format_mib_label(self.resources.l2_normal_upper_mib()),
                        tr(lang, TextKey::SizeDefault),
                        format_mib_label(self.resources.l2_default_mib())
                    ),
                    _ => unreachable!(),
                };
                let choice = Button::new(format!("setting-{command:?}"))
                    .h(px(30.))
                    .label(value)
                    .tooltip(self.setting_tooltip(command, lang))
                    .disabled(disabled)
                    .dropdown_menu(move |mut menu, _, _| {
                        for candidate in candidates.iter().copied() {
                            let entity = entity.clone();
                            let label = performance_value_label(command, candidate);
                            menu = menu.item(
                                PopupMenuItem::new(label)
                                    .checked(candidate == selected)
                                    .on_click(move |_, window, cx| {
                                        entity.update(cx, |this, cx| {
                                            this.select_performance_candidate(
                                                command, candidate, window, cx,
                                            );
                                        });
                                    }),
                            );
                        }
                        menu
                    });
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(crate::gpui_port::theme::color(
                                cx,
                                crate::gpui_port::theme::UiColor::Foreground,
                            ))
                            .child(name),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(choice)
                            .child(div().flex_1())
                            .child(
                                Button::new(format!("reset-{command:?}"))
                                    .label(tr(lang, TextKey::Reset))
                                    .tooltip(match command {
                                        Setting::WorkerCount => {
                                            tr(lang, TextKey::BackgroundWorkersReset).to_owned()
                                        }
                                        Setting::L1Cache | Setting::L2Cache => tr(
                                            lang,
                                            TextKey::CacheResetDefault,
                                        )
                                        .replacen("{}", &format_mib_label(default), 1),
                                        _ => unreachable!(),
                                    })
                                    .disabled(disabled || selected == default)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.reset(command, window, cx)
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_size(px(11.5))
                            .text_color(crate::gpui_port::theme::color(
                                cx,
                                crate::gpui_port::theme::UiColor::MutedForeground,
                            ))
                            .child(summary),
                    )
                    .into_any_element()
            } else if command == Setting::FolderAsViewer {
                Checkbox::new("folder-book-open-as-viewer")
                    .label(name)
                    .tooltip(self.setting_tooltip(command, lang))
                    .checked(s.folder_book_open_as_viewer)
                    .on_change(cx.listener(|this, value, _, cx| {
                        this.settings.folder_book_open_as_viewer = *value;
                        this.apply(cx);
                    }))
                    .into_any_element()
            } else if command == Setting::OperationHelp {
                Checkbox::new("viewer-show-operation-help")
                    .label(name)
                    .tooltip(self.setting_tooltip(command, lang))
                    .checked(s.viewer_show_operation_help)
                    .on_change(cx.listener(|this, value, _, cx| {
                        this.settings.viewer_show_operation_help = *value;
                        this.apply(cx);
                    }))
                    .into_any_element()
            } else if self.choice_index(command, cx).is_some() {
                self.choice_row(name, value, command, lang, cx)
            } else {
                self.row(name, value, command, lang, cx)
            };

            rows.push(
                div()
                    .w_full()
                    .py(px(10.))
                    .border_b_1()
                    .border_color(crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::Border,
                    ))
                    .child(row)
                    .into_any_element(),
            );
        }

        rows
    }
}
