use super::*;
impl LibraryWindow {
    pub(super) fn card_menu_action(
        &mut self,
        id: &BookId,
        visible_revision: u64,
        action: CardAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_modal_input_blocker() || window.has_active_dialog(cx) {
            return;
        }
        let Some(at) = self.visible_grid_index_for_id(id, visible_revision) else {
            return;
        };
        let Some(entry) = self.model.visible_entry(at).cloned() else {
            return;
        };
        self.cancel_inline_rename(window, cx, false);
        let path = entry.path().to_path_buf();
        match action {
            CardAction::Open => self.start_book(entry, cx),
            CardAction::Move => {
                if matches!(entry, LibraryEntry::FolderBook(_)) {
                    self.navigate_directory(path, cx);
                }
            }
            CardAction::Favorite => self.favorite(&entry, cx),
            CardAction::SetGroup => self.open_group_dialog(at, window, cx),
            CardAction::Properties => self.open_properties(&entry, window, cx),
            CardAction::Rename => {
                if self.app_settings.library_view_mode == LibraryViewMode::Details {
                    self.begin_inline_rename_for_id(id, visible_revision, window, cx);
                } else {
                    self.open_rename(at, window, cx);
                }
            }
            CardAction::Copy => {
                let indices = self.model.context_target_indices(at);
                let paths = self.archive_paths_at_visible_indices(&indices);
                self.copy_paths(&paths, cx);
            }
            CardAction::Delete => {
                let indices = self.model.context_target_indices(at);
                self.begin_delete_indices(indices, window, cx);
            }
            CardAction::Explorer => self.reveal_path(path, cx),
            CardAction::ResetBookSettings => {
                let indices = self.model.context_target_indices(at);
                self.begin_reset_book_settings(indices, window, cx);
            }
        }
    }

    pub(super) fn apply_library_filter(
        &mut self,
        value: String,
        rebuild_same: bool,
        cx: &mut Context<Self>,
    ) {
        self.stop_preview(cx);
        if rebuild_same && self.model.keyword == value {
            self.model.rebuild_visible();
        } else {
            self.model.set_filter(value);
        }
        self.reset_grid_after_filter();
        self.schedule_visible_artifact_reconcile(cx);
        cx.notify();
    }

    pub(super) fn filter_library_by_token(
        &mut self,
        token: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search
            .update(cx, |state, cx| state.set_value(token, window, cx));
        self.apply_library_filter(token.to_owned(), true, cx);
    }

    pub(super) fn clear_library_keyword(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.apply_library_filter(String::new(), false, cx);
    }

    pub(super) fn reset_grid_after_filter(&mut self) {
        if self
            .filter_scroll_restore_y
            .as_ref()
            .is_some_and(|(root, _)| root != &self.model.root)
        {
            self.filter_scroll_restore_y = None;
        }
        let scroll_y = (-(self.grid_scroll.offset().y / px(1.))).max(0.0);
        if self.model.visible_count() == 0 {
            self.filter_scroll_restore_y
                .get_or_insert((self.model.root.clone(), scroll_y));
        } else if let Some((root, restore_y)) = self.filter_scroll_restore_y.take()
            && root == self.model.root
        {
            self.grid_scroll
                .set_offset(point(px(0.), px(-restore_y.max(0.))));
        }
        self.grid_row_sizes = None;
        self.visible_artifact_demand_key = None;
    }

    pub(super) fn clear_library_keyword_from_toolbar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_library_keyword(window, cx);
        let handle = self.search.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }

    pub(super) fn selected_context_counts(&self) -> (usize, usize) {
        let mut archive_count = 0;
        let mut settings_count = 0;
        let mut count_entry = |entry: &LibraryEntry| {
            archive_count += usize::from(matches!(entry, LibraryEntry::Archive(_)));
            settings_count += usize::from(matches!(
                entry,
                LibraryEntry::Archive(_) | LibraryEntry::FolderBook(_)
            ));
        };
        for id in &self.model.selected {
            if let Some(entry) = self.model.entry_for_selection(id) {
                count_entry(entry);
            }
        }
        if let Some(primary) = self
            .model
            .primary
            .as_ref()
            .filter(|primary| !self.model.selected.contains(*primary))
            && let Some(entry) = self.model.entry_for_selection(primary)
        {
            count_entry(entry);
        }
        (archive_count, settings_count)
    }

    pub(super) fn card_context_menu_args(
        &self,
        id: BookId,
        visible_revision: u64,
        view: Entity<Self>,
    ) -> Option<LibraryCardContextMenuArgs> {
        let at = self.visible_grid_index_for_id(&id, visible_revision)?;
        let entry = self.model.visible_entry(at)?;
        let cell_in_selection =
            self.model.selected.contains(&id) || self.model.primary.as_ref() == Some(&id);
        let selection_count = self.model.selected.len()
            + usize::from(
                self.model
                    .primary
                    .as_ref()
                    .is_some_and(|primary| !self.model.selected.contains(primary)),
            );
        let multi_selected = selection_count > 1;
        let (context_archive_count, context_settings_count) = if cell_in_selection {
            self.selected_context_counts()
        } else {
            self.model.entry_for_selection(&id).map_or((0, 0), |entry| {
                (
                    usize::from(matches!(entry, LibraryEntry::Archive(_))),
                    usize::from(matches!(
                        entry,
                        LibraryEntry::Archive(_) | LibraryEntry::FolderBook(_)
                    )),
                )
            })
        };
        let path = entry.path().to_path_buf();
        let is_archive = matches!(entry, LibraryEntry::Archive(_));
        let filename = path
            .file_name()
            .and_then(|name| name.to_str())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| entry.title().to_owned());
        let tokens = if is_archive && (!cell_in_selection || !multi_selected) {
            if filename.trim().is_empty() {
                Vec::new()
            } else {
                parse_filename_tokens(&filename)
            }
        } else {
            Vec::new()
        };
        let searches = if tokens.is_empty() {
            Vec::new()
        } else {
            web_search::menu_items(&self.app_settings.web_searches)
        };
        let tool_entries = if context_archive_count > 0 {
            enabled_external_tool_indices(&self.app_settings)
                .into_iter()
                .map(|index| {
                    (
                        index,
                        self.app_settings.external_tools[index].name.clone(),
                        self.app_settings.external_tools[index]
                            .shortcut
                            .as_char()
                            .to_string(),
                    )
                })
                .collect()
        } else {
            Vec::new()
        };
        let language = self.app_settings.ui_language;
        let mut open_actions = Vec::new();
        if !multi_selected {
            open_actions.push(CardMenuItem {
                label: tr(language, TextKey::Open).to_owned(),
                action: CardAction::Open,
                icon: if matches!(entry, LibraryEntry::Folder(_) | LibraryEntry::FolderBook(_)) {
                    LibraryMenuIcon::FolderOpen
                } else {
                    LibraryMenuIcon::FileOpen
                },
                shortcut: Some("Enter".to_owned()),
                icon_color: None,
                disabled: !self.can_start_book(entry),
            });
            open_actions.push(CardMenuItem {
                label: tr(language, TextKey::OpenInExplorer).to_owned(),
                action: CardAction::Explorer,
                icon: LibraryMenuIcon::FolderOpen,
                shortcut: None,
                icon_color: None,
                disabled: false,
            });
            if matches!(entry, LibraryEntry::FolderBook(_)) {
                open_actions.push(CardMenuItem {
                    label: tr(language, TextKey::MoveToFolder).to_owned(),
                    action: CardAction::Move,
                    icon: LibraryMenuIcon::Folder,
                    shortcut: None,
                    icon_color: None,
                    disabled: false,
                });
            }
        }
        let mut favorite_group_actions = Vec::new();
        if entry.is_favorite_target() && !multi_selected {
            favorite_group_actions.push(CardMenuItem {
                label: tr(
                    language,
                    if self.model.is_favorite(entry) {
                        TextKey::RemoveFromFavorites
                    } else {
                        TextKey::AddToFavorites
                    },
                )
                .to_owned(),
                action: CardAction::Favorite,
                icon: LibraryMenuIcon::Star,
                shortcut: None,
                icon_color: None,
                disabled: false,
            });
        }
        if context_archive_count > 0 {
            favorite_group_actions.push(CardMenuItem {
                label: tr(language, TextKey::SetGroup).to_owned(),
                action: CardAction::SetGroup,
                icon: LibraryMenuIcon::Label,
                shortcut: None,
                icon_color: None,
                disabled: false,
            });
        }
        let mut settings_actions = Vec::new();
        if context_settings_count > 0 {
            settings_actions.push(CardMenuItem {
                label: tr(language, TextKey::ClearBookSettings).to_owned(),
                action: CardAction::ResetBookSettings,
                icon: LibraryMenuIcon::Refresh,
                shortcut: None,
                icon_color: None,
                disabled: false,
            });
        }
        let mut rename_copy_delete_actions = Vec::new();
        if !multi_selected && is_archive {
            rename_copy_delete_actions.push(CardMenuItem {
                label: tr(language, TextKey::Rename).to_owned(),
                action: CardAction::Rename,
                icon: LibraryMenuIcon::Edit,
                shortcut: Some("F2".to_owned()),
                icon_color: None,
                disabled: false,
            });
        }
        if context_archive_count > 0 {
            rename_copy_delete_actions.push(CardMenuItem {
                label: tr(language, TextKey::Copy).to_owned(),
                action: CardAction::Copy,
                icon: LibraryMenuIcon::Copy,
                shortcut: Some("Ctrl+C".to_owned()),
                icon_color: None,
                disabled: false,
            });
        }
        rename_copy_delete_actions.push(CardMenuItem {
            label: tr(language, TextKey::Delete).to_owned(),
            action: CardAction::Delete,
            icon: LibraryMenuIcon::Delete,
            shortcut: Some("Del".to_owned()),
            icon_color: Some(0xd32f2f),
            disabled: false,
        });
        let properties_actions = vec![CardMenuItem {
            label: tr(language, TextKey::Properties).to_owned(),
            action: CardAction::Properties,
            icon: LibraryMenuIcon::Info,
            shortcut: Some("Alt+Enter".to_owned()),
            icon_color: None,
            disabled: multi_selected,
        }];
        let action_sections = vec![
            open_actions,
            favorite_group_actions,
            settings_actions,
            rename_copy_delete_actions,
            properties_actions,
        ];
        Some(LibraryCardContextMenuArgs {
            tokens,
            extension: viewer_filename_extension(&filename),
            path,
            searches,
            show_clear_filter: !self.model.keyword.is_empty(),
            language,
            view,
            id,
            visible_revision,
            action_sections,
            show_context_header: cell_in_selection && multi_selected,
            selection_count,
            multi_selected,
            tool_entries,
            external_busy: self.external_tool_running.is_some(),
        })
    }
}
