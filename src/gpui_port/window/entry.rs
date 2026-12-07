use super::*;
pub fn run(launch: LaunchOptions) -> Result<()> {
    let initial_library = (launch.mode == StartupMode::Library)
        .then(|| library_lifecycle::LibraryInitialState::load(launch.initial_library_dir.clone()));
    let mut initial_viewer = if launch.mode != StartupMode::Library {
        let path = launch
            .startup_select_path
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Viewer launch requires a positional path"))?;
        let resources = detect_pc_resources();
        let app_settings_revision = AppSettings::settings_file_revision();
        let app = AppSettings::load_with_resources(&resources);
        let open_book = crate::gpui_port::book_access::OpenBook::acquire(&path)
            .map_err(|error| anyhow::anyhow!("{}", error.feedback(app.ui_language, &path)))?;
        let settings = SettingsStore::load();
        let book_settings = settings.get(&path);
        let performance_settings = crate::infra::resolve_performance_settings(&app, &resources);
        let document = ViewerDocument::open(
            path.clone(),
            open_book,
            book_settings,
            ViewerDocumentOpenOptions {
                direction_default: app.reading_direction,
                quality_default: app.viewer_quality,
                background_workers: usize::from(app.viewer_background_worker_count),
                l2_budget_bytes: usize::from(app.viewer_rgba_cache_max_mb)
                    .saturating_mul(1024 * 1024),
                spad_ram_ratio_percent: performance_settings.spad_ram_ratio_percent,
                max_texture_side: SAFE_FALLBACK_MAX_TEXTURE_SIDE,
                // An explicit launch page wins; otherwise use the saved-position setting.
                // A connected Library response can still override before first load.
                resume_enabled: app.resume_from_last_reading_position,
                requested_start_page: launch.viewer_start_page,
                map_make_skip: launch.map_make_skip,
                fresh_cbz_page_map: false,
                snapshot_only: launch.viewer_snapshot_only_ipc,
                prepare_spad_storage: launch.pipe_name.is_some()
                    && !launch.viewer_snapshot_only_ipc,
            },
        )
        .map_err(|error| anyhow::anyhow!("open {}: {error:#}", path.display()))?;
        Some((settings, app, document, resources, app_settings_revision))
    } else {
        None
    };
    application()
        .with_assets(crate::gpui_port::assets::AppAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            if launch.mode == StartupMode::Library {
                cx.set_cursor_hide_mode(gpui_kit::CursorHideMode::Never);
            }
            init_library_keybindings(cx);
            viewer::init_keybindings(cx);
            crate::gpui_port::configure_source_theme(cx);
            let viewer_geometry;
            let geometry = if let Some(initial) = &initial_library {
                &initial.model.session
            } else {
                viewer_geometry = SessionState::load();
                &viewer_geometry
            };
            let is_viewer = launch.mode != StartupMode::Library;
            let [library_x, library_y, library_w, library_h] = geometry.valid_window_geometry();
            let library_rect = [library_x, library_y, library_w, library_h];
            let saved_viewer = if is_viewer {
                geometry.valid_viewer_window_geometry()
            } else {
                None
            };
            let restore_maximized = is_viewer
                && geometry.viewer_window_maximized.unwrap_or(false)
                && !launch.start_fullscreen;
            let startup_restore_rect = if cfg!(windows) && restore_maximized {
                match (
                    geometry.viewer_window_x,
                    geometry.viewer_window_y,
                    geometry.viewer_window_w,
                    geometry.viewer_window_h,
                ) {
                    (Some(x), Some(y), Some(w), Some(h))
                        if w.is_finite() && h.is_finite() && w > 0. && h > 0. =>
                    {
                        Some([x, y, w, h])
                    }
                    _ => None,
                }
            } else {
                None
            };
            let valid_rect = |rect: [f32; 4]| {
                rect[2].is_finite() && rect[3].is_finite() && rect[2] > 1. && rect[3] > 1.
            };
            let saved_monitor = geometry.viewer_monitor_rect_from_saved_geometry();
            let library_monitor = launch.viewer_monitor_rect.filter(|rect| valid_rect(*rect));
            let fullscreen_rect =
                if launch.start_fullscreen && launch.mode == StartupMode::ViewerLibrary {
                    saved_monitor
                        .or_else(|| {
                            launch
                                .viewer_fullscreen_target
                                .filter(|rect| valid_rect(*rect))
                        })
                        .or(library_monitor)
                        .unwrap_or(library_rect)
                } else {
                    library_rect
                };
            let maximized_rect = if restore_maximized {
                saved_monitor
                    .or(library_monitor)
                    .or(saved_viewer)
                    .or_else(|| {
                        launch
                            .viewer_window_pos
                            .map(|[x, y]| [x, y, library_w, library_h])
                    })
                    .unwrap_or(library_rect)
            } else {
                library_rect
            };
            let windowed_rect = if is_viewer {
                saved_viewer
                    .or_else(|| {
                        launch
                            .viewer_window_pos
                            .map(|[x, y]| [x, y, library_w, library_h])
                    })
                    .unwrap_or(library_rect)
            } else {
                library_rect
            };
            let fullscreen_windowed_rect =
                (launch.start_fullscreen && is_viewer).then_some(windowed_rect);
            let startup_outer_position =
                if is_viewer && !launch.start_fullscreen && !restore_maximized {
                    Some([windowed_rect[0], windowed_rect[1]])
                } else {
                    None
                };
            let bounds = if launch.start_fullscreen {
                let [x, y, w, h] = fullscreen_rect;
                WindowBounds::Fullscreen(Bounds::new(point(px(x), px(y)), size(px(w), px(h))))
            } else if restore_maximized {
                let [x, y, w, h] = maximized_rect;
                WindowBounds::Maximized(Bounds::new(point(px(x), px(y)), size(px(w), px(h))))
            } else {
                let [x, y, w, h] = windowed_rect;
                WindowBounds::Windowed(Bounds::new(point(px(x), px(y)), size(px(w), px(h))))
            };
            let target_monitor = if launch.start_fullscreen {
                Some(fullscreen_rect)
            } else if restore_maximized {
                Some(maximized_rect)
            } else {
                Some(windowed_rect)
            };
            let display_id = target_monitor.and_then(|[x, y, w, h]| {
                let center_x = x + w * 0.5;
                let center_y = y + h * 0.5;
                cx.displays()
                    .into_iter()
                    .find(|display| {
                        let bounds = display.bounds();
                        center_x >= bounds.origin.x / px(1.)
                            && center_x < (bounds.origin.x + bounds.size.width) / px(1.)
                            && center_y >= bounds.origin.y / px(1.)
                            && center_y < (bounds.origin.y + bounds.size.height) / px(1.)
                    })
                    .map(|display| display.id())
            });
            let options = WindowOptions {
                window_bounds: Some(bounds),
                titlebar: Some(TitlebarOptions {
                    title: Some(crate::app_identity::PRODUCT_NAME.into()),
                    appears_transparent: false,
                    ..Default::default()
                }),
                app_id: Some(crate::app_identity::APP_ID.into()),
                display_id,
                ..Default::default()
            };
            if is_viewer {
                let launch = launch.clone();
                let (settings, app, document, resources, app_settings_revision) = initial_viewer
                    .take()
                    .expect("initial ViewerDocument is opened before the GPUI window");
                let initial = viewer::ViewerInitialState {
                    settings,
                    app_settings: app,
                    document,
                    resources,
                    app_settings_revision,
                };
                gpui_kit::open_window(options, cx, move |window, cx| {
                    #[cfg(windows)]
                    crate::platform::windows_window::restore_native_titlebar(window);
                    cx.new(move |cx| {
                        ViewerWindow::new(
                            launch,
                            initial,
                            ViewerStartupPlacement {
                                restore_rect: startup_restore_rect,
                                outer_position: startup_outer_position,
                                fullscreen_windowed_rect,
                            },
                            window,
                            cx,
                        )
                    })
                })
                .expect("GPUI Viewer window");
            } else {
                let initial = initial_library.expect("Library state is loaded before GPUI");
                gpui_kit::open_window(options, cx, move |window, cx| {
                    #[cfg(windows)]
                    crate::platform::windows_window::restore_native_titlebar(window);
                    cx.new(|cx| LibraryWindow::new(window, initial, cx))
                })
                .expect("GPUI Library window");
            }
        });
    Ok(())
}
