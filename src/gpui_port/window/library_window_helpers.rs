use super::*;
pub(super) fn pane_divider_gesture_capture(
    shared_state: Entity<ResizableState>,
    shared_click_start: DividerClickStart,
) -> AnyElement {
    gpui_kit::canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            let state = shared_state.clone();
            let click_start = shared_click_start.clone();
            window.on_mouse_event(move |event: &gpui_kit::MouseDownEvent, phase, window, cx| {
                if !phase.capture() || event.button != MouseButton::Left {
                    return;
                }
                let Some(width) = state.read(cx).sizes().first().map(|width| *width / px(1.))
                else {
                    click_start.set(None);
                    return;
                };
                let viewport_height = window.viewport_size().height / px(1.);
                let x = event.position.x / px(1.);
                let y = event.position.y / px(1.);
                if (x - width).abs() <= LIBRARY_LEFT_PANE_RESET_RADIUS
                    && y >= LIBRARY_TOPBAR_HEIGHT
                    && y <= viewport_height
                {
                    click_start.set(Some((x, y, width, false)));
                    // Kit's handle starts resizing at 2px. Claim this gesture
                    // before it sees the press, preserving the 6px threshold.
                    cx.stop_propagation();
                } else {
                    click_start.set(None);
                }
            });

            let state = shared_state.clone();
            let click_start = shared_click_start.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if !phase.capture() {
                    return;
                }
                let Some((down_x, down_y, start_width, mut resizing)) = click_start.get() else {
                    return;
                };
                if event.pressed_button != Some(MouseButton::Left) {
                    click_start.set(None);
                    return;
                }
                let x = event.position.x / px(1.);
                let y = event.position.y / px(1.);
                let dx = x - down_x;
                let dy = y - down_y;
                if !resizing && dx * dx + dy * dy > LIBRARY_LEFT_PANE_DRAG_THRESHOLD.powi(2) {
                    resizing = true;
                }
                click_start.set(Some((down_x, down_y, start_width, resizing)));
                cx.stop_propagation();
                if resizing {
                    state.update(cx, |state, cx| {
                        state.resize_panel(0, px(start_width + dx), window, cx);
                    });
                }
            });

            let state = shared_state.clone();
            let click_start = shared_click_start.clone();
            window.on_mouse_event(move |event: &gpui_kit::MouseUpEvent, phase, window, cx| {
                if !phase.capture() || event.button != MouseButton::Left {
                    return;
                }
                let Some((down_x, down_y, start_width, resizing)) = click_start.take() else {
                    return;
                };
                cx.stop_propagation();
                if resizing || event.click_count != 2 {
                    return;
                }
                let dx = event.position.x / px(1.) - down_x;
                let dy = event.position.y / px(1.) - down_y;
                if dx * dx + dy * dy > LIBRARY_LEFT_PANE_RESET_RADIUS.powi(2)
                    || (event.position.x / px(1.) - start_width).abs()
                        > LIBRARY_LEFT_PANE_RESET_RADIUS
                {
                    return;
                }
                let viewport_height = window.viewport_size().height / px(1.);
                let event_y = event.position.y / px(1.);
                if event_y < LIBRARY_TOPBAR_HEIGHT || event_y > viewport_height {
                    return;
                }
                let Some(current_width) =
                    state.read(cx).sizes().first().map(|width| *width / px(1.))
                else {
                    return;
                };
                if (current_width - start_width).abs() > 0.5 {
                    return;
                }
                let viewport_width = window.viewport_size().width / px(1.);
                let min_width = LIBRARY_LEFT_PANE_MIN_WIDTH.min(viewport_width);
                let max_width = (viewport_width - LIBRARY_GRID_MIN_WIDTH)
                    .max(min_width)
                    .min(viewport_width);
                let default_width = LIBRARY_LEFT_PANE_DEFAULT_WIDTH.clamp(min_width, max_width);
                state.update(cx, |state, cx| {
                    state.resize_panel(0, px(default_width), window, cx);
                });
            });
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}
