use super::*;

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content_has_overflow = self.content_scroll.max_offset().y > px(0.);
        #[cfg(target_os = "windows")]
        {
            let allow_caption_menu =
                !window.has_active_dialog(cx) && !self.library_action_pending(cx);
            crate::platform::windows_window::install_caption_keyboard_menu_handler(
                window,
                allow_caption_menu,
            );
        }

        let lang = self.settings.ui_language;
        let rows = self.render_setting_rows(lang, cx);
        let tab_title = self.active_tab.label(lang);
        let tab_sections = self.render_tab_sections(lang, cx);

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
            .child(footer);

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
            .capture_key_down(cx.listener(|this, _, window, cx| {
                if this.cache_dialog.is_some()
                    || window.has_active_dialog(cx)
                    || this.library_action_pending(cx)
                {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .capture_key_up(cx.listener(|this, _, window, cx| {
                if this.cache_dialog.is_some()
                    || window.has_active_dialog(cx)
                    || this.library_action_pending(cx)
                {
                    cx.stop_propagation();
                }
            }))
            .on_key_down(
                cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                    if !event.is_held && event.keystroke.key.eq_ignore_ascii_case("escape") {
                        this.close(window, cx);
                    }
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
    pub(super) fn open_cache_dialog(
        &mut self,
        error: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::gpui_port::components::{dialog_action_row, sized_dialog_button};

        let initial_focus = cx.focus_handle();
        let primary_focus = initial_focus.clone();
        let cancel_focus = cx.focus_handle();
        let dialog = Rc::new(());
        self.cache_dialog = Some(dialog.clone());
        let panel = cx.weak_entity();
        let lang = self.settings.ui_language;
        window.open_dialog(cx, move |shell, _, cx| {
            let cancel_panel = panel.clone();
            let cancel_dialog = dialog.clone();
            let close_panel = panel.clone();
            let close_dialog = dialog.clone();
            let title = if error {
                TextKey::CacheClearFailed
            } else {
                TextKey::CacheClearConfirmTitle
            };
            let mut shell = shell
                .title(tr(lang, title))
                .width(px(520.))
                .centered()
                .entrance(DialogEntrance::None)
                .overlay(error)
                .overlay_closable(false)
                .on_ok(|_, _, cx| {
                    // The focused Kit button owns activation, including the title close button.
                    cx.propagate();
                    false
                })
                .on_cancel(move |_, window, cx| {
                    window.has_active_dialog(cx)
                        && cancel_panel.upgrade().is_some_and(|panel| {
                            panel.update(cx, |this, cx| this.owns_cache_dialog(&cancel_dialog, cx))
                        })
                })
                .on_close(move |_, _, cx| {
                    let _ = close_panel.update(cx, |this, cx| {
                        if this.owns_cache_dialog(&close_dialog, cx) {
                            this.cache_dialog = None;
                            cx.notify();
                        }
                    });
                });

            let mut actions = if error {
                div().flex()
            } else {
                dialog_action_row([primary_focus.clone(), cancel_focus.clone()])
            }
            .justify_end();
            if !error {
                let panel = panel.clone();
                let dialog = dialog.clone();
                actions = actions.child(
                    sized_dialog_button(Button::new("confirm-cache-clear"), 132.)
                        .track_focus(&primary_focus)
                        .danger()
                        .label(tr(lang, TextKey::CacheClearConfirmAction))
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            let _ = panel.update(cx, |this, cx| {
                                if !this.owns_cache_dialog(&dialog, cx)
                                    || !window.has_active_dialog(cx)
                                    || this.library_action_pending(cx)
                                {
                                    return;
                                }
                                let result = this.perform_clear_cache(cx);
                                // Explicit close restores the trigger synchronously. Opening the
                                // error immediately afterward captures that same return focus.
                                window.close_dialog(cx);
                                this.cache_dialog = None;
                                if result.is_err() {
                                    this.open_cache_dialog(true, window, cx);
                                } else {
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            let panel = panel.clone();
            let dialog = dialog.clone();
            let dismiss = if error {
                sized_dialog_button(Button::new("dismiss-cache-clear-error"), 132.)
                    .track_focus(&primary_focus)
                    .primary()
                    .label(tr(lang, TextKey::Close))
            } else {
                sized_dialog_button(Button::new("cancel-cache-clear"), 132.)
                    .track_focus(&cancel_focus)
                    .secondary()
                    .label(tr(lang, TextKey::Cancel))
            };
            actions = actions.child(dismiss.on_click(move |_, window, cx| {
                cx.stop_propagation();
                let _ = panel.update(cx, |this, cx| {
                    if this.owns_cache_dialog(&dialog, cx) && window.has_active_dialog(cx) {
                        window.close_dialog(cx);
                        this.cache_dialog = None;
                        cx.notify();
                    }
                });
            }));

            shell = if error {
                shell.child(
                    div()
                        .text_color(crate::gpui_port::theme::color(
                            cx,
                            crate::gpui_port::theme::UiColor::Destructive,
                        ))
                        .child(tr(lang, TextKey::CacheClearFailed)),
                )
            } else {
                shell.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .text_size(px(13.))
                        .child(
                            div()
                                .flex()
                                .items_start()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .child(Icon::new(AssetIconName::RefreshCw).size(px(22.))),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(tr(lang, TextKey::CacheClearConfirmQuestion)),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(crate::gpui_port::theme::color(
                                    cx,
                                    crate::gpui_port::theme::UiColor::MutedForeground,
                                ))
                                .child(tr(lang, TextKey::CacheClearConfirmDescription)),
                        ),
                )
            };
            shell.footer(actions)
        });
        window.focus(&initial_focus, cx);
        cx.notify();
    }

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
                        .track_focus(&self.clear_cache_button_focus)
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
