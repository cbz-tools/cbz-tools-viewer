//! Library and Viewer context-menu element builders.
use super::*;

pub(super) fn popup_item_with_shortcut(
    label: String,
    icon: Option<LibraryMenuIcon>,
    shortcut: Option<String>,
    icon_color: Option<u32>,
    disabled: bool,
    cx: &App,
) -> PopupMenuItem {
    let icon_color = if disabled {
        crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Disabled)
    } else if icon_color.is_some() {
        crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Destructive)
    } else {
        crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Foreground)
    };
    let icon = icon
        .map(|icon| Icon::new(icon.asset()).size(px(15.)).text_color(icon_color))
        .unwrap_or_else(Icon::empty);
    PopupMenuItem::element(move |_, cx| {
        let shortcut_color = crate::gpui_port::theme::color(
            cx,
            if disabled {
                crate::gpui_port::theme::UiColor::Disabled
            } else {
                crate::gpui_port::theme::UiColor::MutedForeground
            },
        );
        let mut row = div()
            .w_full()
            .min_h(px(26.))
            .flex()
            .items_center()
            .text_size(px(13.))
            .child(div().flex_1().min_w(px(0.)).child(label.clone()));
        if let Some(shortcut) = shortcut.as_ref() {
            row = row.child(
                div()
                    .ml(px(12.))
                    .text_size(px(10.5))
                    .text_color(shortcut_color)
                    .child(shortcut.clone()),
            );
        }
        row
    })
    .icon(icon)
}

pub(super) fn add_library_card_context_menu(
    mut menu: PopupMenu,
    args: LibraryCardContextMenuArgs,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let rebuild_args = args.clone();
    let LibraryCardContextMenuArgs {
        tokens,
        extension,
        path,
        searches,
        show_clear_filter,
        language,
        view,
        id,
        visible_revision,
        action_sections,
        show_context_header,
        selection_count,
        multi_selected,
        tool_entries,
        external_busy,
    } = args;
    if show_context_header {
        let label =
            tr(language, TextKey::SelectedCount).replacen("{}", &selection_count.to_string(), 1);
        menu = menu
            .item(
                PopupMenuItem::element(move |_, cx| {
                    div()
                        .w_full()
                        .min_h(px(26.))
                        .text_size(px(11.5))
                        .text_color(crate::gpui_port::theme::color(
                            cx,
                            crate::gpui_port::theme::UiColor::MutedForeground,
                        ))
                        .child(label.clone())
                })
                .icon(Icon::empty())
                .disabled(true),
            )
            .separator();
    }

    if !tokens.is_empty() {
        let segments = filename_segments(&tokens, extension.as_deref());
        let menu_view = cx.entity();
        let row_view = view.clone();
        let row_path = path.clone();
        let row_tokens = tokens.clone();
        let row_searches = searches.clone();
        let row_menu = menu_view.clone();
        let select_view = row_view.clone();
        let select_menu = row_menu.clone();
        let select_path = row_path.clone();
        let select_id = id.clone();
        let args_for_rebuild = rebuild_args.clone();
        let on_select: FilenameTokenSelectHandler = Rc::new(move |token_index, window, cx| {
            let selected = select_view.update(cx, |this, cx| {
                if this
                    .visible_grid_index_for_id(&select_id, visible_revision)
                    .is_none()
                {
                    return false;
                }
                this.filename_token_selection
                    .insert(select_path.clone(), token_index);
                cx.notify();
                true
            });
            if !selected {
                return;
            }
            let menu = select_menu.clone();
            let args = args_for_rebuild.clone();
            window
                .spawn(cx, async move |cx| {
                    let _ = menu.update_in(cx, |this, window, cx| {
                        this.rebuild(window, cx, move |menu, window, cx| {
                            add_library_card_context_menu(menu, args.clone(), window, cx)
                        });
                    });
                })
                .detach();
        });
        let row_element = PopupMenuItem::element(move |_, cx| {
            let (selected_index, _) =
                selected_library_filename_token(&row_view, &row_path, &row_tokens, cx);
            filename_token_row(&segments, selected_index, on_select.clone(), cx)
        })
        .icon(Icon::empty());
        menu = menu
            .min_w(px(520.))
            .max_w(px(720.))
            .item(row_element)
            .separator();

        let filter_view = view.clone();
        let filter_path = path.clone();
        let filter_tokens = tokens.clone();
        menu = menu.item(
            PopupMenuItem::element(move |_, cx| {
                let (_, token) =
                    selected_library_filename_token(&filter_view, &filter_path, &filter_tokens, cx);
                div()
                    .w_full()
                    .min_h(px(26.))
                    .flex()
                    .items_center()
                    .text_size(px(13.))
                    .text_color(crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::Foreground,
                    ))
                    .child(tr(language, TextKey::FilterTokenCompact).replacen("{}", &token, 1))
            })
            .icon(Icon::empty())
            .on_click({
                let view = view.clone();
                let path = path.clone();
                let tokens = tokens.clone();
                let filter_id = id.clone();
                move |_, window, cx| {
                    let (_, token) = selected_library_filename_token(&view, &path, &tokens, cx);
                    view.update(cx, |this, cx| {
                        if this
                            .visible_grid_index_for_id(&filter_id, visible_revision)
                            .is_some()
                        {
                            this.filter_library_by_token(&token, window, cx)
                        }
                    });
                }
            }),
        );

        let copy_view = view.clone();
        let copy_path = path.clone();
        let copy_tokens = tokens.clone();
        menu = menu.item(
            PopupMenuItem::element(move |_, cx| {
                let (_, token) =
                    selected_library_filename_token(&copy_view, &copy_path, &copy_tokens, cx);
                div()
                    .w_full()
                    .min_h(px(26.))
                    .flex()
                    .items_center()
                    .text_size(px(13.))
                    .text_color(crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::Foreground,
                    ))
                    .child(tr(language, TextKey::CopyTokenCompact).replacen("{}", &token, 1))
            })
            .icon(Icon::empty())
            .on_click({
                let view = view.clone();
                let path = path.clone();
                let tokens = tokens.clone();
                let copy_id = id.clone();
                move |_, _, cx| {
                    let current = view.read_with(cx, |this, _| {
                        this.visible_grid_index_for_id(&copy_id, visible_revision)
                            .is_some()
                    });
                    if !current {
                        return;
                    }
                    let (_, token) = selected_library_filename_token(&view, &path, &tokens, cx);
                    cx.write_to_clipboard(ClipboardItem::new_string(token));
                }
            }),
        );

        if !row_searches.is_empty() {
            let searches = row_searches;
            let search_view = view.clone();
            let search_path = path.clone();
            let search_tokens = tokens.clone();
            let search_root_id = id.clone();
            let (_, selected_token) = selected_library_filename_token(&view, &path, &tokens, cx);
            let search_label =
                tr(language, TextKey::WebSearchTokenCompact).replacen("{}", &selected_token, 1);
            menu = menu.submenu(search_label, window, cx, move |mut search_menu, _, _| {
                for search in &searches {
                    let index = search.search_index;
                    let label = search.display.clone();
                    let view = search_view.clone();
                    let path = search_path.clone();
                    let tokens = search_tokens.clone();
                    let search_id = search_root_id.clone();
                    search_menu =
                        search_menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                            let (_, token) =
                                selected_library_filename_token(&view, &path, &tokens, cx);
                            view.update(cx, |this, _cx| {
                                if this
                                    .visible_grid_index_for_id(&search_id, visible_revision)
                                    .is_some()
                                {
                                    this.search_token(index, &token);
                                }
                            });
                        }));
                }
                search_menu
            });
        }
        if show_clear_filter {
            let clear_view = view.clone();
            let clear_id = id.clone();
            menu = menu.separator().item(
                PopupMenuItem::new(tr(language, TextKey::ClearFilter)).on_click(
                    move |_, window, cx| {
                        clear_view.update(cx, |this, cx| {
                            if this
                                .visible_grid_index_for_id(&clear_id, visible_revision)
                                .is_some()
                            {
                                this.clear_library_keyword(window, cx);
                            }
                        })
                    },
                ),
            );
        }
        menu = menu.separator();
    }

    let mut section_count = 0;
    for section in action_sections.iter().filter(|section| !section.is_empty()) {
        if section_count > 0 {
            menu = menu.separator();
        }
        for item in section {
            let entity = view.clone();
            let action_id = id.clone();
            let action = item.action;
            let disabled =
                item.disabled || (multi_selected && matches!(action, CardAction::Properties));
            let menu_item = popup_item_with_shortcut(
                item.label.clone(),
                Some(item.icon),
                item.shortcut.clone(),
                item.icon_color,
                disabled,
                cx,
            )
            .disabled(disabled)
            .on_click(move |_, window, cx| {
                entity.update(cx, |this, cx| {
                    this.card_menu_action(&action_id, visible_revision, action, window, cx)
                });
            });
            menu = menu.item(menu_item);
        }
        section_count += 1;
    }
    if !tool_entries.is_empty() {
        if section_count > 0 {
            menu = menu.separator();
        }
        let tools = tool_entries.to_vec();
        let submenu = PopupMenu::build(window, cx, move |mut tools_menu, _, menu_cx| {
            for (index, name, shortcut) in &tools {
                let entity = view.clone();
                let index = *index;
                let tool_id = id.clone();
                let menu_item = popup_item_with_shortcut(
                    name.clone(),
                    None,
                    (!shortcut.is_empty()).then(|| shortcut.clone()),
                    None,
                    external_busy,
                    menu_cx,
                )
                .disabled(external_busy)
                .on_click(move |_, _, cx| {
                    entity.update(cx, |this, cx| {
                        this.run_external_tool_for_context(index, &tool_id, visible_revision, cx);
                    });
                });
                tools_menu = tools_menu.item(menu_item);
            }
            tools_menu
        });
        menu = menu.item(
            PopupMenuItem::submenu(tr(language, TextKey::ExternalToolsMenu), submenu)
                .disabled(external_busy),
        );
    }
    menu
}
