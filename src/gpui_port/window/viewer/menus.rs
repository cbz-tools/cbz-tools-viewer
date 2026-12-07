//! Viewer context-menu construction and actions.
use super::*;

pub(super) fn add_viewer_context_menu(
    mut menu: PopupMenu,
    args: ViewerContextMenuArgs,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let ViewerContextMenuArgs {
        tokens,
        extension,
        path,
        searches,
        can_filter,
        show_clear_filter,
        language,
        view: view_weak,
        page_actions,
    } = args;
    let Some(view) = view_weak.upgrade() else {
        return menu;
    };
    if tokens.is_empty() {
        return add_viewer_page_actions(menu, page_actions, view, window, cx);
    }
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
    let rebuild_args = ViewerContextMenuArgs {
        tokens: tokens.clone(),
        extension: extension.clone(),
        path: path.clone(),
        searches: searches.clone(),
        can_filter,
        show_clear_filter,
        language,
        view: view.downgrade(),
        page_actions,
    };
    let on_select: FilenameTokenSelectHandler = Rc::new(move |token_index, window, cx| {
        select_view.update(cx, |this, cx| {
            this.filename_token_selection
                .insert(select_path.clone(), token_index);
            cx.notify();
        });
        let menu = select_menu.clone();
        let args = rebuild_args.clone();
        window
            .spawn(cx, async move |cx| {
                let _ = menu.update_in(cx, |this, window, cx| {
                    this.rebuild(window, cx, move |menu, window, cx| {
                        add_viewer_context_menu(menu, args.clone(), window, cx)
                    });
                });
            })
            .detach();
    });
    menu = menu.min_w(px(520.)).max_w(px(720.)).item(
        PopupMenuItem::element(move |_, cx| {
            let (selected_index, _) =
                selected_viewer_filename_token(&row_view, &row_path, &row_tokens, cx);
            filename_token_row(&segments, selected_index, on_select.clone(), cx)
        })
        .icon(Icon::empty()),
    );
    menu = menu.separator();

    let filter_view = view.clone();
    let filter_path = path.clone();
    let filter_tokens = tokens.clone();
    menu = menu.item(
        PopupMenuItem::element(move |_, cx| {
            let (_, token) =
                selected_viewer_filename_token(&filter_view, &filter_path, &filter_tokens, cx);
            div()
                .w_full()
                .min_h(px(28.))
                .flex()
                .items_center()
                .child(tr(language, TextKey::FilterTokenCompact).replacen("{}", &token, 1))
        })
        .icon(Icon::empty())
        .disabled(!can_filter)
        .on_click({
            let view = view.clone();
            let path = path.clone();
            let tokens = tokens.clone();
            move |_, _, cx| {
                let (_, token) = selected_viewer_filename_token(&view, &path, &tokens, cx);
                view.update(cx, |this, cx| this.filter_by_token(&token, cx));
            }
        }),
    );

    let copy_view = view.clone();
    let copy_path = path.clone();
    let copy_tokens = tokens.clone();
    menu = menu.item(
        PopupMenuItem::element(move |_, cx| {
            let (_, token) =
                selected_viewer_filename_token(&copy_view, &copy_path, &copy_tokens, cx);
            div()
                .w_full()
                .min_h(px(28.))
                .flex()
                .items_center()
                .child(tr(language, TextKey::CopyTokenCompact).replacen("{}", &token, 1))
        })
        .icon(Icon::empty())
        .on_click({
            let view = view.clone();
            let path = path.clone();
            let tokens = tokens.clone();
            move |_, _, cx| {
                let (_, token) = selected_viewer_filename_token(&view, &path, &tokens, cx);
                cx.write_to_clipboard(ClipboardItem::new_string(token));
            }
        }),
    );

    if !row_searches.is_empty() {
        let searches = row_searches;
        let search_view = view.clone();
        let search_path = path.clone();
        let search_tokens = tokens.clone();
        let (_, selected_token) = selected_viewer_filename_token(&view, &path, &tokens, cx);
        let search_label =
            tr(language, TextKey::WebSearchTokenCompact).replacen("{}", &selected_token, 1);
        menu = menu.submenu(search_label, window, cx, move |mut search_menu, _, _| {
            for search in &searches {
                let index = search.search_index;
                let label = search.display.clone();
                let view = search_view.clone();
                let path = search_path.clone();
                let tokens = search_tokens.clone();
                search_menu =
                    search_menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                        let (_, token) = selected_viewer_filename_token(&view, &path, &tokens, cx);
                        view.update(cx, |this, _cx| this.search_book(index, &token));
                    }));
            }
            search_menu
        });
    }
    if show_clear_filter {
        let clear_view = view.clone();
        menu = menu.separator().item(
            PopupMenuItem::new(tr(language, TextKey::ClearFilter)).on_click(move |_, _, cx| {
                clear_view.update(cx, |this, cx| {
                    this.clear_library_filter(cx);
                })
            }),
        );
    }
    menu = menu.separator();
    add_viewer_page_actions(menu, page_actions, view, window, cx)
}

pub(super) fn add_viewer_page_actions(
    mut menu: PopupMenu,
    actions: ViewerPageActions,
    view: Entity<ViewerWindow>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let ViewerPageActions {
        page,
        can_cover,
        has_spread,
        can_delete_page_range,
        range_start,
        range_end,
        language,
    } = actions;
    if can_cover {
        let cover_view = view.clone();
        menu = menu.submenu_with_icon(
            Some(Icon::empty()),
            tr(language, TextKey::CoverSettings),
            window,
            cx,
            move |mut cover_menu, _, _| {
                let page_view = cover_view.clone();
                cover_menu = cover_menu.item(
                    PopupMenuItem::new(tr(language, TextKey::SetPageAsCover))
                        .on_click(move |_, _, cx| {
                            page_view.update(cx, |this, cx| {
                                this.set_cover_from_page_at(page, cx);
                            })
                        })
                        .icon(Icon::empty()),
                );
                let spread_view = cover_view.clone();
                cover_menu = cover_menu.item(
                    PopupMenuItem::new(tr(language, TextKey::SetSpreadAsCover))
                        .disabled(!has_spread)
                        .icon(Icon::empty())
                        .on_click(move |_, _, cx| {
                            spread_view.update(cx, |this, cx| {
                                this.set_cover_from_spread(cx);
                            })
                        }),
                );
                let reset_view = cover_view.clone();
                cover_menu.item(
                    PopupMenuItem::new(tr(language, TextKey::ResetCoverSetting))
                        .on_click(move |_, _, cx| {
                            reset_view.update(cx, |this, cx| {
                                this.reset_cover_setting(cx);
                            })
                        })
                        .icon(Icon::empty()),
                )
            },
        );
    }
    if can_delete_page_range {
        menu = menu.separator();
        if range_start.is_none() && range_end.is_none() {
            let page_label =
                tr(language, TextKey::DeletePage).replacen("{}", &(page + 1).to_string(), 1);
            let page_view = view.clone();
            menu = menu.item(
                PopupMenuItem::new(page_label)
                    .on_click(move |_, window, cx| {
                        let viewer = page_view.downgrade();
                        window.defer(cx, move |window, cx| {
                            let _ = viewer.update(cx, |this, cx| {
                                this.delete_page_at(page, window, cx);
                            });
                        });
                    })
                    .icon(Icon::empty()),
            );
        }
        match (range_start, range_end) {
            (None, None) => {
                let range_view = view.clone();
                menu = menu.item(
                    PopupMenuItem::new(tr(language, TextKey::DeleteRangeStartHere))
                        .on_click(move |_, _, cx| {
                            range_view.update(cx, |this, cx| {
                                this.mark_delete_start_at(page, cx);
                            })
                        })
                        .icon(Icon::empty()),
                );
            }
            (Some(_), None) => {
                let range_view = view.clone();
                menu = menu.item(
                    PopupMenuItem::new(tr(language, TextKey::DeleteRangeEndHere))
                        .on_click(move |_, _, cx| {
                            range_view.update(cx, |this, cx| {
                                this.mark_delete_end_at(page, cx);
                            })
                        })
                        .icon(Icon::empty()),
                );
                let clear_view = view.clone();
                menu = menu.item(
                    PopupMenuItem::new(tr(language, TextKey::DeleteRangeClear))
                        .on_click(move |_, _, cx| {
                            clear_view.update(cx, |this, cx| {
                                this.clear_delete_range_selection(cx);
                            })
                        })
                        .icon(Icon::empty()),
                );
            }
            (Some(start), Some(end)) => {
                let page_label = if start == end {
                    format!("p.{}", start + 1)
                } else {
                    format!("p.{}-{}", start + 1, end + 1)
                };
                let range_label = format!(
                    "{} ({page_label})",
                    tr(language, TextKey::DeleteRangeRebuild),
                );
                let range_view = view.clone();
                menu = menu.item(
                    PopupMenuItem::new(range_label)
                        .icon(Icon::empty())
                        .on_click(move |_, window, cx| {
                            // Let the menu restore its trigger before Root captures return focus.
                            let viewer = range_view.downgrade();
                            window.defer(cx, move |window, cx| {
                                let _ = viewer.update(cx, |this, cx| {
                                    this.delete_selected_pages(window, cx, false);
                                });
                            });
                        }),
                );
                let clear_view = view.clone();
                menu = menu.item(
                    PopupMenuItem::new(tr(language, TextKey::DeleteRangeClear))
                        .on_click(move |_, _, cx| {
                            clear_view.update(cx, |this, cx| {
                                this.clear_delete_range_selection(cx);
                            })
                        })
                        .icon(Icon::empty()),
                );
            }
            (None, Some(_)) => {}
        }
    }
    menu
}
