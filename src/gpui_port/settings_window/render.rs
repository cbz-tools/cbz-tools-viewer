use super::*;

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content_has_overflow = self.content_scroll.max_offset().y > px(0.);
        #[cfg(target_os = "windows")]
        crate::platform::windows_window::install_caption_keyboard_menu_handler(
            window,
            !self.clear_cache_dialog_open && !self.clear_cache_error_open,
        );

        let cache_dialog_has_focus = self.clear_cache_confirm_focus.is_focused(window)
            || self.clear_cache_cancel_focus.is_focused(window)
            || self.clear_cache_close_focus.is_focused(window);
        let cache_error_has_focus = self.clear_cache_error_focus.is_focused(window)
            || self.clear_cache_error_action_focus.is_focused(window);
        if self.clear_cache_error_open && !cache_error_has_focus {
            window.focus(&self.clear_cache_error_action_focus, cx);
        } else if self.clear_cache_dialog_open && !cache_dialog_has_focus {
            let initial_focus = if self.clear_cache_choice {
                &self.clear_cache_confirm_focus
            } else {
                &self.clear_cache_cancel_focus
            };
            window.focus(initial_focus, cx);
        } else if !self.clear_cache_dialog_open
            && !self.clear_cache_error_open
            && (cache_dialog_has_focus || cache_error_has_focus)
        {
            self.restore_clear_cache_focus(window, cx);
        }
        let lang = self.settings.ui_language;
        let rows = self.render_setting_rows(lang, cx);
        let tab_title = self.active_tab.label(lang);
        let tab_sections = self.render_tab_sections(lang, cx);
        let clear_cache_dialog = self.render_clear_cache_dialog(lang, cx);

        let viewport = window.viewport_size();
        let viewport_w = viewport.width / px(1.);
        let viewport_h = viewport.height / px(1.);
        let panel_width = viewport_w.min(840.);
        let panel_height = viewport_h.min(620.);
        let header = self.render_header(viewport_w, viewport_h, lang, cx);
        let sidebar = self.render_sidebar(panel_width.min(180.), lang, cx);
        let footer = self.render_footer(cx);

        let content = self
            .render_interaction_surface(cx)
            .child(header)
            .child(self.render_settings_body(
                sidebar,
                rows,
                tab_sections,
                tab_title,
                content_has_overflow,
                cx,
            ))
            .child(footer)
            .children(clear_cache_dialog)
            .children(self.render_clear_cache_error_dialog(lang, cx));

        self.render_modal_content(
            content,
            viewport_w,
            viewport_h,
            panel_width,
            panel_height,
            cx,
        )
    }
}

impl SettingsWindow {
    fn render_interaction_surface(&mut self, cx: &mut Context<Self>) -> Div {
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Surface,
            ))
            .text_color(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Foreground,
            ))
            .track_focus(&self.settings_focus_scope)
            // PopupMenu handles Cancel first. Stop that action at the settings
            // boundary so its Escape key is not also delivered to the close handler.
            .on_action(
                cx.listener(|_, _: &gpui_kit::base::actions::Cancel, _, cx| cx.stop_propagation()),
            )
            .on_mouse_move(
                cx.listener(|this, event: &gpui_kit::MouseMoveEvent, _, cx| {
                    let Some((setting, start_x, start_value)) = this.library_number_drag_origin
                    else {
                        return;
                    };
                    if event.pressed_button != Some(gpui_kit::MouseButton::Left) {
                        return;
                    }
                    if let Some((min, max, step)) = this.library_setting_range(setting) {
                        let delta_pixels = (event.position.x / px(1.) - start_x).round() as i32;
                        let step = i32::from(step);
                        let raw_value = i32::from(start_value) + delta_pixels * step;
                        let rounded = ((raw_value + step / 2) / step) * step;
                        let value = rounded.clamp(i32::from(min), i32::from(max)) as u16;
                        if this.library_setting_value(setting) == Some(value) {
                            return;
                        }
                        this.update_library_number(setting, &value.to_string(), cx);
                        this.sync_library_number_input(setting, value, cx);
                    }
                }),
            )
            .on_mouse_up(
                gpui_kit::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.library_number_drag_origin.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_key_down(
                cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                    if this.clear_cache_error_open {
                        match event.keystroke.key.to_ascii_lowercase().as_str() {
                            "escape" => this.dismiss_clear_cache_error(window, cx),
                            "tab" => {
                                let handles = [
                                    &this.clear_cache_error_focus,
                                    &this.clear_cache_error_action_focus,
                                ];
                                crate::gpui_port::components::cycle_dialog_focus_handles(
                                    &handles,
                                    event.keystroke.modifiers.shift,
                                    0,
                                    window,
                                    cx,
                                );
                            }
                            "enter"
                                if this.clear_cache_error_focus.is_focused(window)
                                    || this.clear_cache_error_action_focus.is_focused(window) =>
                            {
                                return;
                            }
                            "enter" => this.dismiss_clear_cache_error(window, cx),
                            _ => {}
                        }
                        window.prevent_default();
                        cx.stop_propagation();
                        return;
                    }
                    if !this.clear_cache_dialog_open {
                        if event.keystroke.key.eq_ignore_ascii_case("escape") {
                            this.close(window, cx);
                        }
                        cx.stop_propagation();
                        return;
                    }
                    match event.keystroke.key.to_ascii_lowercase().as_str() {
                        "escape" => {
                            this.close_clear_cache_dialog(window, cx);
                        }
                        "arrowleft" | "left" => {
                            this.clear_cache_choice = true;
                            window.focus(&this.clear_cache_confirm_focus, cx);
                            cx.notify();
                        }
                        "arrowright" | "right" => {
                            this.clear_cache_choice = false;
                            window.focus(&this.clear_cache_cancel_focus, cx);
                            cx.notify();
                        }
                        "tab" => {
                            let handles = [
                                &this.clear_cache_close_focus,
                                &this.clear_cache_confirm_focus,
                                &this.clear_cache_cancel_focus,
                            ];
                            crate::gpui_port::components::cycle_dialog_focus_handles(
                                &handles,
                                event.keystroke.modifiers.shift,
                                0,
                                window,
                                cx,
                            );
                        }
                        "enter"
                            if this.clear_cache_close_focus.is_focused(window)
                                || this.clear_cache_confirm_focus.is_focused(window)
                                || this.clear_cache_cancel_focus.is_focused(window) =>
                        {
                            return;
                        }
                        "enter" if this.clear_cache_choice => this.perform_clear_cache(window, cx),
                        "enter" => {
                            this.close_clear_cache_dialog(window, cx);
                        }
                        _ => {}
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                }),
            )
    }

    fn render_settings_body(
        &self,
        sidebar: AnyElement,
        rows: Vec<AnyElement>,
        tab_sections: Vec<AnyElement>,
        tab_title: &'static str,
        content_has_overflow: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
                    .w_full()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .child(sidebar)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .w_full()
                                    .px_4()
                                    .pt_3()
                                    .pb_2()
                                    .text_size(px(18.))
                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                    .text_color(crate::gpui_port::theme::color(
                                        cx,
                                        crate::gpui_port::theme::UiColor::Foreground,
                                    ))
                                    .child(tab_title),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_h(px(0.))
                                    .min_w(px(0.))
                                    .flex()
                                    .child(
                                        div()
                                            .id(("settings-content-scroll", self.scroll_reset_generation))
                                            .flex_1()
                                            .min_h(px(0.))
                                            .min_w(px(0.))
                                            .track_scroll(&self.content_scroll)
                                            .flex()
                                            .flex_col()
                                            .overflow_y_scroll()
                                            .lock_scroll_axis()
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .h_auto()
                                                    .min_h_full()
                                                    .px_4()
                                                    .pb_4()
                                                    .children(rows)
                                                    .children(tab_sections),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .relative()
                                            .w(px(14.))
                                            .h_full()
                                            .flex_shrink_0()
                                            .children(content_has_overflow.then(|| {
                                                Scrollbar::vertical(&self.content_scroll)
                                                    .mode(ScrollbarMode::Always)
                                                    .viewport_from_layout()
                                                    .styles(|styles| {
                                                        styles
                                                            .track(|style| style.width(px(10.)))
                                                            .thumb(|style| {
                                                                style
                                                                    .width(px(10.))
                                                                    .inset(px(2.))
                                                                    .radius(px(4.))
                                                                    .min_length(px(40.))
                                                                    .bg(crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::MutedForeground))
                                                            })
                                                            .thumb_hover(|style| {
                                                                style
                                                                    .width(px(10.))
                                                                    .inset(px(2.))
                                                                    .radius(px(4.))
                                                                    .min_length(px(40.))
                                                                    .bg(crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::AccentForeground))
                                                            })
                                                            .thumb_active(|style| {
                                                                style
                                                                    .width(px(10.))
                                                                    .inset(px(2.))
                                                                    .radius(px(4.))
                                                                    .min_length(px(40.))
                                                                    .bg(crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::AccentForeground))
                                                            })
                                                    })
                                            })),
                                    ),
                            ),
                    )
    }

    fn render_modal_content(
        &mut self,
        content: Div,
        viewport_w: f32,
        viewport_h: f32,
        panel_width: f32,
        panel_height: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.library.is_some() {
            let (left, top) = self.modal_position.unwrap_or((
                (viewport_w - panel_width) * 0.5,
                (viewport_h - panel_height) * 0.5,
            ));
            let left = left.clamp(0., (viewport_w - panel_width).max(0.));
            let top = top.clamp(0., (viewport_h - panel_height).max(0.));
            let dragging = self.drag_origin;
            crate::gpui_port::components::modal_input_barrier(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .bg(rgba(0x00000000))
                    .on_mouse_move(cx.listener(
                        move |this, event: &gpui_kit::MouseMoveEvent, _, cx| {
                            let Some((start_x, start_y, offset_x, offset_y)) = dragging else {
                                return;
                            };
                            if event.pressed_button != Some(gpui_kit::MouseButton::Left) {
                                return;
                            }
                            this.modal_position = Some((
                                offset_x + event.position.x / px(1.) - start_x,
                                offset_y + event.position.y / px(1.) - start_y,
                            ));
                            cx.notify();
                        },
                    ))
                    .on_mouse_up(
                        gpui_kit::MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.drag_origin = None;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(left))
                            .top(px(top))
                            .w(px(panel_width))
                            .h(px(panel_height))
                            .border_1()
                            .border_color(crate::gpui_port::theme::color(
                                cx,
                                crate::gpui_port::theme::UiColor::Border,
                            ))
                            .bg(crate::gpui_port::theme::color(
                                cx,
                                crate::gpui_port::theme::UiColor::Surface,
                            ))
                            .child(content),
                    ),
            )
            .into_any_element()
        } else {
            content.into_any_element()
        }
    }
}

impl SettingsWindow {
    fn render_clear_cache_error_dialog(
        &self,
        lang: UiLanguage,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.clear_cache_error_open.then(|| {
            crate::gpui_port::components::modal_input_barrier(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgba(0x00000066))
                    .track_focus(&self.clear_cache_focus_scope)
                    .child(
                        crate::gpui_port::components::dialog_surface(520., cx)
                            .p_4()
                            .flex()
                            .flex_col()
                            .child(crate::gpui_port::components::dialog_header(
                                tr(lang, TextKey::CacheClearFailed),
                                crate::gpui_port::components::icon_button(
                                    Button::new("dismiss-cache-clear-error-title")
                                        .accessibility_label(tr(lang, TextKey::Close))
                                        .track_focus(&self.clear_cache_error_focus)
                                        .child(crate::gpui_port::window::dialog_close_icon(14., cx)),
                                    24.,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dismiss_clear_cache_error(window, cx)
                                })),
                                cx,
                            ))
                            .child(
                                crate::gpui_port::components::dialog_body(cx)
                                    .mt(px(8.))
                                    .child(
                                        div()
                                            .text_color(crate::gpui_port::theme::color(
                                                cx,
                                                crate::gpui_port::theme::UiColor::Destructive,
                                            ))
                                            .child(tr(lang, TextKey::CacheClearFailed)),
                                    )
                                    .child(crate::gpui_port::components::dialog_actions().child(
                                        crate::gpui_port::components::dialog_action_button_with_focus(
                                            "dismiss-cache-clear-error",
                                            132.,
                                            tr(lang, TextKey::Close),
                                            true,
                                            crate::gpui_port::components::DialogActionVariant::Primary,
                                            false,
                                            Some(&self.clear_cache_error_action_focus),
                                            cx,
                                            cx.listener(|this, _, window, cx| {
                                                this.dismiss_clear_cache_error(window, cx)
                                            }),
                                        ),
                                    )),
                            ),
                    ),
            )
            .into_any_element()
        })
    }
}

impl SettingsWindow {
    fn render_clear_cache_dialog(
        &mut self,
        lang: UiLanguage,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.clear_cache_dialog_open.then(|| {
            let clear_selected = self.clear_cache_choice;
            crate::gpui_port::components::modal_input_barrier(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgba(0x00000000))
                    .track_focus(&self.clear_cache_focus_scope)
                    .child(
                        crate::gpui_port::components::dialog_surface(520., cx)
                            .flex()
                            .flex_col()
                            .child(crate::gpui_port::components::dialog_header(
                                tr(lang, TextKey::CacheClearConfirmTitle),
                                crate::gpui_port::components::icon_button(
                                    Button::new("close-cache-clear-confirmation")
                                        .accessibility_label(tr(lang, TextKey::Close))
                                        .track_focus(&self.clear_cache_close_focus)
                                        .child(crate::gpui_port::window::dialog_close_icon(14., cx)),
                                    24.,
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.close_clear_cache_dialog(window, cx)
                                    },
                                )),
                                cx,
                            ))
                            .child(
                                crate::gpui_port::components::dialog_body(cx)
                                    .mt(px(8.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .child(
                                                Icon::new(AssetIconName::RefreshCw)
                                                    .size(px(22.))
                                                    .text_color(crate::gpui_port::theme::color(
                                                        cx,
                                                        crate::gpui_port::theme::UiColor::Foreground,
                                                    )),
                                            )
                                            .child(
                                                div().child(tr(
                                                    lang,
                                                    TextKey::CacheClearConfirmQuestion,
                                                )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .mt(px(8.))
                                            .text_size(px(11.5))
                                            .text_color(crate::gpui_port::theme::color(
                                                cx,
                                                crate::gpui_port::theme::UiColor::MutedForeground,
                                            ))
                                            .child(tr(
                                                lang,
                                                TextKey::CacheClearConfirmDescription,
                                            )),
                                    )
                                    .child(
                                        crate::gpui_port::components::dialog_actions()
                                            .child(
                                                crate::gpui_port::components::dialog_action_button_with_focus(
                                                    "confirm-cache-clear",
                                                    132.,
                                                    tr(lang, TextKey::CacheClearConfirmAction),
                                                    clear_selected,
                                                    crate::gpui_port::components::DialogActionVariant::Danger,
                                                    false,
                                                    Some(&self.clear_cache_confirm_focus),
                                                    cx,
                                                    cx.listener(|this, _, window, cx| {
                                                        this.perform_clear_cache(window, cx)
                                                    }),
                                                ),
                                            )
                                            .child(
                                                crate::gpui_port::components::dialog_action_button_with_focus(
                                                    "cancel-cache-clear",
                                                    132.,
                                                    tr(lang, TextKey::Cancel),
                                                    !clear_selected,
                                                    crate::gpui_port::components::DialogActionVariant::Secondary,
                                                    false,
                                                    Some(&self.clear_cache_cancel_focus),
                                                    cx,
                                                    cx.listener(|this, _, window, cx| {
                                                        this.close_clear_cache_dialog(window, cx)
                                                    }),
                                                ),
                                            ),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
        })
    }
}

impl SettingsWindow {
    fn render_tab_sections(&mut self, lang: UiLanguage, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let web_forms = self.render_web_search_forms(lang, cx);
        let tool_forms = self.render_external_tool_forms(lang, cx);
        let (cache_usage, resource_summary) = self.render_cache_usage_and_resources(lang, cx);
        let (web_section, tool_section) = self.render_custom_tab_sections(web_forms, tool_forms);
        let (clear_cache, disk_cache_header) = self.render_cache_management_sections(lang, cx);
        let (danger_zone_header, danger_zone_controls) = self.render_danger_zone_sections(lang, cx);
        let mut sections = Vec::new();
        sections.extend(
            [
                resource_summary,
                disk_cache_header,
                cache_usage,
                clear_cache,
                danger_zone_header,
                danger_zone_controls,
                web_section,
                tool_section,
            ]
            .into_iter()
            .flatten(),
        );
        sections
    }
}

impl SettingsWindow {
    fn render_cache_usage_and_resources(
        &self,
        lang: UiLanguage,
        cx: &mut Context<Self>,
    ) -> (Option<AnyElement>, Option<AnyElement>) {
        let cache_usage = (self.active_tab == SettingsTab::Performance).then(|| {
            div()
                .w_full()
                .py_2()
                .text_size(px(11.5))
                .text_color(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::MutedForeground,
                ))
                .child(if self.cache_size_mb < 0.0 {
                    format!(
                        "{}: {}",
                        tr(lang, TextKey::CacheUsage),
                        tr(lang, TextKey::Unavailable)
                    )
                } else {
                    format!(
                        "{}: {:.1} MiB",
                        tr(lang, TextKey::CacheUsage),
                        self.cache_size_mb
                    )
                })
                .into_any_element()
        });
        let resource_summary = (self.active_tab == SettingsTab::Performance).then(|| {
            let vram = self
                .resources
                .dedicated_vram_bytes
                .map(format_bytes_label)
                .unwrap_or_else(|| tr(lang, TextKey::GettingUnavailable).to_owned());
            div()
                .w_full()
                .pt_3()
                .pb_2()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(crate::gpui_port::theme::color(
                            cx,
                            crate::gpui_port::theme::UiColor::Foreground,
                        ))
                        .child(tr(lang, TextKey::PcResourcesLabel)),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(crate::gpui_port::theme::color(
                            cx,
                            crate::gpui_port::theme::UiColor::MutedForeground,
                        ))
                        .child(format!(
                            "RAM: {} / VRAM: {} / CPU: {} / GPU: {}",
                            format_bytes_label(self.resources.physical_ram_bytes),
                            vram,
                            self.resources.logical_cpu_count,
                            self.resources
                                .gpu_adapter_name
                                .as_deref()
                                .unwrap_or(tr(lang, TextKey::GettingUnavailable)),
                        )),
                )
                .into_any_element()
        });
        (cache_usage, resource_summary)
    }

    fn render_custom_tab_sections(
        &self,
        web_forms: Vec<AnyElement>,
        tool_forms: Vec<AnyElement>,
    ) -> (Option<AnyElement>, Option<AnyElement>) {
        let web_section = (self.active_tab == SettingsTab::WebSearch).then(|| {
            div()
                .pt_2()
                .flex()
                .flex_col()
                .children(web_forms)
                .into_any_element()
        });
        let tool_section = (self.active_tab == SettingsTab::ExternalTools).then(|| {
            div()
                .pt_2()
                .flex()
                .flex_col()
                .children(tool_forms)
                .into_any_element()
        });
        (web_section, tool_section)
    }

    fn render_cache_management_sections(
        &self,
        lang: UiLanguage,
        cx: &mut Context<Self>,
    ) -> (Option<AnyElement>, Option<AnyElement>) {
        let clear_cache = (self.active_tab == SettingsTab::Performance).then(|| {
            div()
                .w_full()
                .flex()
                .justify_between()
                .items_center()
                .p_2()
                .child(tr(lang, TextKey::CacheClear))
                .child(
                    Button::new("clear-cache")
                        .label(tr(lang, TextKey::CacheClearConfirmAction))
                        .icon(
                            Icon::new(AssetIconName::RefreshCw)
                                .size(px(16.))
                                .text_color(crate::gpui_port::theme::color(
                                    cx,
                                    crate::gpui_port::theme::UiColor::Destructive,
                                )),
                        )
                        .ghost()
                        .text_color(crate::gpui_port::theme::color(
                            cx,
                            crate::gpui_port::theme::UiColor::Destructive,
                        ))
                        .tooltip(tr(lang, TextKey::CacheClearTooltip))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.request_clear_cache(window, cx)),
                        ),
                )
                .into_any_element()
        });
        let disk_cache_header = (self.active_tab == SettingsTab::Performance).then(|| {
            div()
                .w_full()
                .pt(px(14.))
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
                        .child(tr(lang, TextKey::DiskCache)),
                )
                .child(div().w_full().h(px(1.)).bg(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::Border,
                )))
                .into_any_element()
        });
        (clear_cache, disk_cache_header)
    }

    fn render_danger_zone_sections(
        &self,
        lang: UiLanguage,
        cx: &mut Context<Self>,
    ) -> (Option<AnyElement>, Option<AnyElement>) {
        let danger_zone_header = (self.active_tab == SettingsTab::Performance).then(|| {
            div()
                .w_full()
                .pt(px(14.))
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
                        .child(tr(lang, TextKey::DangerZone)),
                )
                .child(div().w_full().h(px(1.)).bg(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::Border,
                )))
                .into_any_element()
        });
        let danger_zone_controls = (self.active_tab == SettingsTab::Performance).then(|| {
            let l1_max = self.resources.l1_danger_upper_mib();
            let l2_max = self.resources.l2_danger_upper_mib();
            let workers_max = self.resources.bg_danger_upper_workers();
            let enabled = self.settings.viewer_danger_zone_enabled;
            let range_separator = if lang == UiLanguage::Japanese {
                "～"
            } else {
                "–"
            };
            let mut content = div()
                .w_full()
                .mt_3()
                .p_3()
                .border_1()
                .border_color(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::Destructive,
                ))
                .rounded_md()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(crate::gpui_port::components::icon(
                            AssetIconName::TriangleAlert,
                            16.,
                            crate::gpui_port::theme::color(
                                cx,
                                crate::gpui_port::theme::UiColor::Destructive,
                            ),
                        ))
                        .child(
                            div()
                                .flex_1()
                                .text_color(crate::gpui_port::theme::color(
                                    cx,
                                    crate::gpui_port::theme::UiColor::Foreground,
                                ))
                                .child(tr(lang, TextKey::DangerZoneTitle)),
                        )
                        .child(
                            Checkbox::new("danger-zone-toggle")
                                .label(tr(lang, TextKey::DangerZoneEnableLabel))
                                .tooltip(self.setting_tooltip(Setting::DangerZone, lang))
                                .checked(enabled)
                                .on_change(cx.listener(|this, value, _, cx| {
                                    if *value != this.settings.viewer_danger_zone_enabled {
                                        this.change(Setting::DangerZone, cx);
                                    }
                                })),
                        ),
                );
            if enabled {
                content = content
                    .child(
                        div()
                            .text_sm()
                            .text_color(crate::gpui_port::theme::color(
                                cx,
                                crate::gpui_port::theme::UiColor::Destructive,
                            ))
                            .child(tr(lang, TextKey::DangerZoneBodyText)),
                    )
                    .child(number_setting_row(
                        tr(lang, TextKey::L1VramCache).to_owned(),
                        Setting::L1Cache,
                        self.danger_l1_input.clone(),
                        NumberSettingHint {
                            unit: tr(lang, TextKey::MiB).to_owned(),
                            range: format!(
                                "{}: {}{}{}",
                                tr(lang, TextKey::InputRangeLabel),
                                format_mib_label(PERFORMANCE_CACHE_MIN_MIB),
                                range_separator,
                                format_mib_label(l1_max)
                            ),
                            tooltip: self.setting_tooltip(Setting::L1Cache, lang),
                        },
                        cx,
                    ))
                    .child(number_setting_row(
                        tr(lang, TextKey::L2RamCache).to_owned(),
                        Setting::L2Cache,
                        self.danger_l2_input.clone(),
                        NumberSettingHint {
                            unit: tr(lang, TextKey::MiB).to_owned(),
                            range: format!(
                                "{}: {}{}{}",
                                tr(lang, TextKey::InputRangeLabel),
                                format_mib_label(PERFORMANCE_CACHE_MIN_MIB),
                                range_separator,
                                format_mib_label(l2_max)
                            ),
                            tooltip: self.setting_tooltip(Setting::L2Cache, lang),
                        },
                        cx,
                    ))
                    .child(number_setting_row(
                        tr(lang, TextKey::AdjacentBookPreloadRam).to_owned(),
                        Setting::SpadRatio,
                        self.danger_spad_input.clone(),
                        NumberSettingHint {
                            unit: "%".to_owned(),
                            range: format!(
                                "{}: {}{}{} %",
                                tr(lang, TextKey::InputRangeLabel),
                                SPAD_RAM_RATIO_MIN_PERCENT,
                                range_separator,
                                SPAD_RAM_RATIO_MAX_PERCENT
                            ),
                            tooltip: self.setting_tooltip(Setting::SpadRatio, lang),
                        },
                        cx,
                    ))
                    .child(number_setting_row(
                        tr(lang, TextKey::BackgroundWorkers).to_owned(),
                        Setting::WorkerCount,
                        self.danger_workers_input.clone(),
                        NumberSettingHint {
                            unit: tr(lang, TextKey::Count).to_owned(),
                            range: format!(
                                "{}: 1{}{}",
                                tr(lang, TextKey::InputRangeLabel),
                                range_separator,
                                workers_max
                            ),
                            tooltip: self.setting_tooltip(Setting::WorkerCount, lang),
                        },
                        cx,
                    ));
            }
            content.into_any_element()
        });
        (danger_zone_header, danger_zone_controls)
    }
}
