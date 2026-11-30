use super::*;

#[derive(Clone, PartialEq)]
pub(super) struct ExternalToolButtonInput {
    pub(super) index: usize,
    pub(super) name: String,
    pub(super) label: String,
    pub(super) state: u8,
}

#[derive(Clone, PartialEq)]
pub(super) struct ViewerToolbarInput {
    pub(super) language: UiLanguage,
    pub(super) fullscreen: bool,
    pub(super) windowed_windows_layout: bool,
    pub(super) show_library_actions: bool,
    pub(super) interaction_blocked: bool,
    pub(super) favorite_state: ViewerFavoriteState,
    pub(super) favorite_pending: bool,
    pub(super) direction_default_label: String,
    pub(super) direction_is_default: bool,
    pub(super) direction_button_label: String,
    pub(super) effective_direction: ReadingDirection,
    pub(super) opposite_direction: ReadingDirection,
    pub(super) opposite_direction_label: String,
    pub(super) quality_override: Option<ViewerQuality>,
    pub(super) external_buttons: Vec<ExternalToolButtonInput>,
    pub(super) display_spread_setting: Option<SpreadMode>,
    pub(super) spread: String,
    pub(super) document_present: bool,
    pub(super) spread_selected: bool,
    pub(super) cover_blank_active: bool,
    pub(super) slideshow_active: bool,
    pub(super) slideshow_interval_secs: f32,
}

pub(super) struct ViewerToolbar {
    viewer: WeakEntity<ViewerWindow>,
    header: Entity<ViewerHeader>,
    input: ViewerToolbarInput,
}

impl ViewerToolbar {
    pub(super) fn new(
        viewer: WeakEntity<ViewerWindow>,
        header: Entity<ViewerHeader>,
        input: ViewerToolbarInput,
    ) -> Self {
        Self {
            viewer,
            header,
            input,
        }
    }

    pub(super) fn update_input(&mut self, input: ViewerToolbarInput, cx: &mut Context<Self>) {
        if self.input != input {
            self.input = input;
            cx.notify();
        }
    }

    pub(super) fn invalidate_theme(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }

    fn action(
        &self,
        callback: impl Fn(&mut ViewerWindow, &mut Window, &mut Context<ViewerWindow>) + 'static,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let viewer = self.viewer.clone();
        move |_, window, cx| {
            let _ = viewer.update(cx, |this, cx| callback(this, window, cx));
        }
    }

    fn external_buttons(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.input
            .external_buttons
            .iter()
            .map(|input| {
                let mut button = Button::new(("viewer-tool", input.index))
                    .label(input.label.clone())
                    .tooltip(input.name.clone())
                    .accessibility_label(input.name.clone())
                    .xsmall()
                    .w(px(crate::gpui_port::components::TOOLBAR_BUTTON_SIZE))
                    .h(px(crate::gpui_port::components::TOOLBAR_BUTTON_SIZE))
                    .flex_shrink_0()
                    .text_color(crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::Foreground,
                    ))
                    .disabled(self.input.interaction_blocked || self.input.slideshow_active)
                    .focus_ring(true)
                    .selected(false);
                button = match input.state {
                    1 => crate::gpui_port::components::selected_button(
                        button,
                        true,
                        self.input.interaction_blocked || self.input.slideshow_active,
                        cx,
                    ),
                    2 => button
                        .bg(crate::gpui_port::theme::color(
                            cx,
                            crate::gpui_port::theme::UiColor::Success,
                        ))
                        .text_color(crate::gpui_port::theme::color(
                            cx,
                            crate::gpui_port::theme::UiColor::SuccessForeground,
                        )),
                    3 => button
                        .bg(crate::gpui_port::theme::color(
                            cx,
                            crate::gpui_port::theme::UiColor::Destructive,
                        ))
                        .text_color(crate::gpui_port::theme::color(
                            cx,
                            crate::gpui_port::theme::UiColor::DestructiveForeground,
                        )),
                    _ => button,
                };
                let index = input.index;
                let button = button
                    .on_click(self.action(move |this, _, cx| this.run_viewer_tool(index, cx)));
                toolbar_quiet_hover(
                    button,
                    format!("viewer-tool-{}", input.index),
                    input.state == 0
                        && !self.input.interaction_blocked
                        && !self.input.slideshow_active,
                    cx,
                )
                .into_any_element()
            })
            .collect()
    }

    fn render_viewer_controls(&self, cx: &mut Context<Self>) -> (bool, Vec<AnyElement>) {
        let input = &self.input;
        let blocked =
            input.interaction_blocked || !input.document_present || input.slideshow_active;
        let mut controls = Vec::new();
        if input.show_library_actions {
            let favorite_hint = if input.favorite_pending {
                tr(input.language, TextKey::FavoriteUpdating)
            } else if input.favorite_state == ViewerFavoriteState::Unknown {
                tr(input.language, TextKey::FavoriteChecking)
            } else if input.favorite_state == ViewerFavoriteState::On {
                tr(input.language, TextKey::RemoveFromFavorites)
            } else {
                tr(input.language, TextKey::AddToFavorites)
            };
            let favorite_disabled = blocked
                || input.favorite_pending
                || input.favorite_state == ViewerFavoriteState::Unknown;
            let favorite_button = crate::gpui_port::components::selected_button(
                crate::gpui_port::components::toolbar_icon_button(
                    Button::new("toggle-favorite").icon(viewer_toolbar_icon_inherit_color(
                        if input.favorite_state == ViewerFavoriteState::On {
                            AssetIconName::StarFill
                        } else {
                            AssetIconName::Star
                        },
                    )),
                )
                .tooltip(favorite_hint)
                .accessibility_label(favorite_hint)
                .text_color(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::Foreground,
                ))
                .disabled(favorite_disabled)
                .on_click(self.action(|this, _, cx| this.toggle_book_favorite(cx))),
                input.favorite_state == ViewerFavoriteState::On,
                favorite_disabled,
                cx,
            );
            controls.push(toolbar_quiet_hover(
                favorite_button,
                "viewer-favorite".to_owned(),
                input.favorite_state != ViewerFavoriteState::On
                    && !blocked
                    && !input.favorite_pending,
                cx,
            ));
        }

        let spread_icon = match input.display_spread_setting.as_ref() {
            Some(SpreadMode::Auto) => AssetIconName::BookOpenCheck,
            Some(SpreadMode::Single) => AssetIconName::Book,
            Some(SpreadMode::Spread) | None => AssetIconName::BookOpen,
        };
        let spread_content = div()
            .w_full()
            .h_full()
            .min_w_0()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(crate::gpui_port::components::TOOLBAR_ITEM_GAP))
            .child(
                div()
                    .w(px(24.))
                    .h(px(24.))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .child(viewer_toolbar_icon_inherit_color(spread_icon)),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_shrink(1.)
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(input.spread.clone()),
            );
        let spread_hint =
            tr(input.language, TextKey::SpreadModeTooltip).replace("{}", &input.spread);
        let spread_button = crate::gpui_port::components::selected_button(
            crate::gpui_port::components::toolbar_text_button(
                Button::new("spread")
                    .accessibility_label(input.spread.clone())
                    .tooltip(spread_hint)
                    .child(spread_content),
                104.,
            )
            .disabled(blocked)
            .on_click(self.action(|this, _, cx| this.set_spread(cx))),
            input.spread_selected,
            blocked,
            cx,
        );
        controls.push(spread_button.into_any_element());

        let viewer = self.viewer.clone();
        let direction_menu_viewer = self.viewer.clone();
        let default_direction_menu_label = input.direction_default_label.clone();
        let opposite_direction_menu_label = input.opposite_direction_label.clone();
        let direction_is_default = input.direction_is_default;
        let opposite_direction = input.opposite_direction;
        let direction_button = crate::gpui_port::components::toolbar_icon_button(
            Button::new("direction")
                .child(crate::gpui_port::components::reading_direction_icon(
                    input.effective_direction == ReadingDirection::RightToLeft,
                    crate::gpui_port::theme::color(
                        cx,
                        if blocked {
                            crate::gpui_port::theme::UiColor::Disabled
                        } else {
                            crate::gpui_port::theme::UiColor::Foreground
                        },
                    ),
                ))
                .disabled(blocked)
                .focus_ring(true)
                .tooltip(input.direction_button_label.clone())
                .accessibility_label(input.direction_button_label.clone()),
        )
        .dropdown_menu(move |mut menu, _, _| {
            let default_viewer = viewer.clone();
            menu = menu.item(
                PopupMenuItem::new(default_direction_menu_label.clone())
                    .checked(direction_is_default)
                    .on_click(move |_, _, cx| {
                        let _ = default_viewer
                            .update(cx, |this, cx| this.set_direction_choice(None, cx));
                    }),
            );
            let opposite_viewer = viewer.clone();
            menu.item(
                PopupMenuItem::new(opposite_direction_menu_label.clone())
                    .checked(!direction_is_default)
                    .on_click(move |_, _, cx| {
                        let _ = opposite_viewer.update(cx, |this, cx| {
                            this.set_direction_choice(Some(opposite_direction), cx);
                        });
                    }),
            )
        })
        .on_open_change(move |open, _, cx| {
            let _ = direction_menu_viewer.update(cx, |this, _| {
                this.set_viewer_dropdown_menu_open("direction", *open);
            });
        });
        controls.push(direction_button.into_any_element());

        let cover_blank_allowed = input
            .display_spread_setting
            .as_ref()
            .is_some_and(|setting| matches!(setting, SpreadMode::Auto | SpreadMode::Spread));
        let cover_blank_hovered = !blocked && cover_blank_allowed && !input.cover_blank_active;
        let cover_blank_disabled = blocked || !cover_blank_allowed;
        let cover_blank_hint = tr(
            input.language,
            if input.cover_blank_active {
                TextKey::CoverBlankDisable
            } else {
                TextKey::CoverBlankEnable
            },
        );
        let cover_blank_button = crate::gpui_port::components::selected_button(
            crate::gpui_port::components::toolbar_text_button(
                Button::new("cover-blank")
                    .label(tr(input.language, TextKey::CoverBlank))
                    .tooltip(cover_blank_hint)
                    .accessibility_label(tr(input.language, TextKey::CoverBlank))
                    .text_color(crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::Foreground,
                    ))
                    .disabled(cover_blank_disabled)
                    .on_click(self.action(|this, _, cx| this.toggle_cover_blank(cx))),
                88.,
            ),
            input.cover_blank_active,
            cover_blank_disabled,
            cx,
        );
        controls.push(toolbar_quiet_hover(
            cover_blank_button,
            "viewer-cover-blank".to_owned(),
            cover_blank_hovered,
            cx,
        ));

        let quality_label = match input.quality_override {
            None => tr(input.language, TextKey::QualityLabel),
            Some(ViewerQuality::Speed) => tr(input.language, TextKey::QualitySpeed),
            Some(ViewerQuality::Balanced) => tr(input.language, TextKey::QualityBalanced),
            Some(ViewerQuality::Quality) => tr(input.language, TextKey::QualityQuality),
            Some(ViewerQuality::Original) => tr(input.language, TextKey::QualityOriginal),
        };
        let viewer = self.viewer.clone();
        let quality_menu_viewer = self.viewer.clone();
        let quality_override = input.quality_override;
        let language = input.language;
        let quality_button = crate::gpui_port::components::toolbar_text_button(
            Button::new("quality")
                .label(quality_label)
                .tooltip(tr(input.language, TextKey::QualityMenuTooltip))
                .accessibility_label(tr(input.language, TextKey::QualityLabel))
                .disabled(blocked)
                .dropdown_caret(true),
            96.,
        )
        .dropdown_menu(move |mut menu, _, _| {
            for (label, quality) in [
                (tr(language, TextKey::QualityLabel), None),
                (
                    tr(language, TextKey::QualitySpeed),
                    Some(ViewerQuality::Speed),
                ),
                (
                    tr(language, TextKey::QualityBalanced),
                    Some(ViewerQuality::Balanced),
                ),
                (
                    tr(language, TextKey::QualityQuality),
                    Some(ViewerQuality::Quality),
                ),
                (
                    tr(language, TextKey::QualityOriginal),
                    Some(ViewerQuality::Original),
                ),
            ] {
                let viewer = viewer.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .checked(quality == quality_override)
                        .on_click(move |_, _, cx| {
                            let _ =
                                viewer.update(cx, |this, cx| this.set_quality_choice(quality, cx));
                        }),
                );
            }
            menu
        })
        .on_open_change(move |open, _, cx| {
            let _ = quality_menu_viewer.update(cx, |this, _| {
                this.set_viewer_dropdown_menu_open("quality", *open);
            });
        });
        controls.push(quality_button.into_any_element());
        controls.push(crate::gpui_port::components::toolbar_group_separator(cx).into_any_element());
        controls.extend(self.render_slideshow_controls(blocked && !input.slideshow_active, cx));
        (blocked, controls)
    }

    fn render_slideshow_controls(&self, blocked: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let input = &self.input;
        let slideshow_active = input.slideshow_active;
        let slideshow_hint = if slideshow_active {
            tr(input.language, TextKey::SlideshowPause)
        } else {
            tr(input.language, TextKey::SlideshowPlay)
        };
        let slideshow_button = crate::gpui_port::components::selected_button(
            crate::gpui_port::components::toolbar_icon_button(Button::new("slideshow").icon(
                viewer_toolbar_icon_inherit_color(if slideshow_active {
                    AssetIconName::Pause
                } else {
                    AssetIconName::Play
                }),
            ))
            .tooltip(slideshow_hint)
            .accessibility_label(slideshow_hint)
            .text_color(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Foreground,
            ))
            .disabled(blocked)
            .on_click(self.action(|this, _, cx| this.toggle_slideshow(cx))),
            slideshow_active,
            blocked,
            cx,
        );
        let mut controls = vec![
            toolbar_quiet_hover(
                slideshow_button,
                "viewer-slideshow".to_owned(),
                !slideshow_active && !blocked,
                cx,
            )
            .into_any_element(),
        ];
        let selected_interval = input.slideshow_interval_secs;
        let viewer = self.viewer.clone();
        let interval_menu_viewer = self.viewer.clone();
        let language = input.language;
        let interval_button = crate::gpui_port::components::toolbar_text_button(
            Button::new("slide-interval")
                .label(slideshow_interval_label(selected_interval))
                .tooltip(tr(language, TextKey::SlideshowIntervalTooltip))
                .accessibility_label(tr(language, TextKey::SlideshowIntervalTooltip))
                .disabled(blocked)
                .dropdown_caret(true),
            72.,
        )
        .dropdown_menu(move |mut menu, _, _| {
            for seconds in SLIDESHOW_INTERVAL_CHOICES {
                let viewer = viewer.clone();
                menu = menu.item(
                    PopupMenuItem::new(slideshow_interval_label(seconds))
                        .checked((seconds - selected_interval).abs() < 0.01)
                        .on_click(move |_, _, cx| {
                            let _ = viewer.update(cx, |this, cx| {
                                this.set_slideshow_interval(seconds, cx);
                            });
                        }),
                );
            }
            menu
        })
        .on_open_change(move |open, _, cx| {
            let _ = interval_menu_viewer.update(cx, |this, _| {
                this.set_viewer_dropdown_menu_open("interval", *open);
            });
        });
        controls.push(interval_button.into_any_element());
        controls
    }

    fn render_toolbar_layout(
        &self,
        controls: Vec<AnyElement>,
        external_buttons: Vec<AnyElement>,
        delete_button: AnyElement,
        fullscreen_button: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let input = &self.input;
        let has_external_buttons = !external_buttons.is_empty();
        let mut row = div()
            // A cached view lays out this root independently from its outer allocation.
            // Fill that allocation so the fixed right action group and shrinking left group
            // share the same width contract in cached and uncached layouts.
            .w_full()
            .h(px(crate::gpui_port::components::TOOLBAR_HEIGHT))
            .relative()
            .flex()
            .items_center()
            .when(input.windowed_windows_layout, |row| row.px(px(10.)))
            .gap(px(if input.fullscreen || input.windowed_windows_layout {
                crate::gpui_port::components::TOOLBAR_GROUP_GAP
            } else {
                crate::gpui_port::components::TOOLBAR_ITEM_GAP
            }))
            .bg(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Surface,
            ))
            .text_color(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::SurfaceForeground,
            ));
        let header = self.header.clone();
        if input.windowed_windows_layout {
            let mut actions = div()
                .h_full()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(crate::gpui_port::components::TOOLBAR_ITEM_GAP))
                .children(controls);
            if has_external_buttons {
                actions = actions
                    .child(crate::gpui_port::components::toolbar_group_separator(cx))
                    .children(external_buttons);
            }
            let left_controls = div()
                .h_full()
                .min_w(px(0.))
                .flex()
                .flex_grow_1()
                .flex_shrink_1()
                .items_center()
                .gap(px(crate::gpui_port::components::TOOLBAR_ITEM_GAP))
                .child(
                    div()
                        .h_full()
                        .min_w(px(0.))
                        .flex_grow_0()
                        .flex_shrink_1()
                        .overflow_x_scrollbar()
                        .w_auto()
                        .child(actions),
                )
                .child(crate::gpui_port::components::toolbar_group_separator(cx))
                .child(header);
            row = row.child(left_controls);
            let mut right_controls = div()
                .h_full()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(crate::gpui_port::components::TOOLBAR_ITEM_GAP));
            if input.show_library_actions {
                right_controls = right_controls.child(delete_button);
            }
            row = row.child(right_controls.child(fullscreen_button));
        } else if input.fullscreen {
            let mut left_contents = div()
                .h_full()
                .w_auto()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(crate::gpui_port::components::TOOLBAR_ITEM_GAP))
                .children(controls);
            if has_external_buttons {
                left_contents = left_contents
                    .child(crate::gpui_port::components::toolbar_group_separator(cx))
                    .children(external_buttons);
            }
            left_contents = left_contents
                .child(crate::gpui_port::components::toolbar_group_separator(cx))
                .child(header);
            let left_scroll = div()
                .h_full()
                .flex_1()
                .min_w(px(0.))
                .overflow_x_scrollbar()
                .child(left_contents);
            let mut right_actions = div()
                .h_full()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(crate::gpui_port::components::TOOLBAR_ITEM_GAP));
            if input.show_library_actions {
                right_actions = right_actions.child(delete_button);
            }
            row = row
                .child(left_scroll)
                .child(right_actions.child(fullscreen_button));
        } else {
            row = row.children(controls);
            if has_external_buttons {
                row = row
                    .child(crate::gpui_port::components::toolbar_group_separator(cx))
                    .children(external_buttons);
            }
            row = row
                .child(crate::gpui_port::components::toolbar_group_separator(cx))
                .child(header)
                .when(input.show_library_actions, |row| row.child(delete_button))
                .child(fullscreen_button);
        }
        let row =
            row.items_center()
                .child(div().absolute().bottom_0().left_0().right_0().h(px(1.)).bg(
                    crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Border),
                ));
        if input.fullscreen || input.windowed_windows_layout {
            row.overflow_hidden().into_any_element()
        } else {
            row.overflow_x_scrollbar().into_any_element()
        }
    }
}

impl Render for ViewerToolbar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let external_buttons = self.external_buttons(cx);
        let (blocked, controls) = self.render_viewer_controls(cx);
        let delete_button = crate::gpui_port::components::toolbar_icon_button(
            Button::new("delete-book").icon(
                Icon::new(AssetIconName::Trash)
                    .size(px(crate::gpui_port::components::TOOLBAR_ICON_SIZE))
                    .text_color(crate::gpui_port::theme::color(
                        cx,
                        if blocked {
                            crate::gpui_port::theme::UiColor::Disabled
                        } else {
                            crate::gpui_port::theme::UiColor::Destructive
                        },
                    )),
            ),
        )
        .tooltip(tr(self.input.language, TextKey::Delete))
        .accessibility_label(tr(self.input.language, TextKey::Delete))
        .text_color(crate::gpui_port::theme::color(
            cx,
            crate::gpui_port::theme::UiColor::Destructive,
        ))
        .disabled(blocked)
        .focus_ring(true)
        .on_click(self.action(|this, _, cx| this.delete_book(cx)));
        let delete_button =
            toolbar_quiet_hover(delete_button, "viewer-delete-book".to_owned(), !blocked, cx)
                .into_any_element();
        let fullscreen_label = tr(
            self.input.language,
            if self.input.fullscreen {
                TextKey::Windowed
            } else {
                TextKey::Fullscreen
            },
        )
        .to_owned();
        let fullscreen_hint = tr(
            self.input.language,
            if self.input.fullscreen {
                TextKey::SwitchToWindowedModeTooltip
            } else {
                TextKey::SwitchToFullscreenModeTooltip
            },
        );
        let fullscreen_icon = if self.input.fullscreen {
            AssetIconName::Minimize
        } else {
            AssetIconName::Maximize
        };
        let fullscreen_button = crate::gpui_port::components::selected_button(
            crate::gpui_port::components::toolbar_icon_button(
                Button::new("toggle-fullscreen")
                    .icon(viewer_toolbar_icon_inherit_color(fullscreen_icon)),
            )
            .tooltip(fullscreen_hint)
            .accessibility_label(fullscreen_label)
            .text_color(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Foreground,
            ))
            .disabled(self.input.interaction_blocked && !self.input.slideshow_active)
            .on_click(self.action(|this, window, cx| this.toggle_fullscreen(window, cx))),
            self.input.fullscreen,
            self.input.interaction_blocked && !self.input.slideshow_active,
            cx,
        );
        let fullscreen_button = toolbar_quiet_hover(
            fullscreen_button,
            "viewer-fullscreen".to_owned(),
            !self.input.interaction_blocked || self.input.slideshow_active,
            cx,
        )
        .into_any_element();
        self.render_toolbar_layout(
            controls,
            external_buttons,
            delete_button,
            fullscreen_button,
            cx,
        )
    }
}
