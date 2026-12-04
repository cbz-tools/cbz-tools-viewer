use super::*;

impl ViewerWindow {
    pub(super) fn render_fullscreen_activity(
        &self,
        fullscreen: bool,
        top_hover_end: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !fullscreen {
            return None;
        }
        let viewer = cx.entity();
        Some(
            gpui_kit::canvas(
                |_, _, _| (),
                move |_, _, window, _| {
                    let viewer = viewer.clone();
                    window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
                        if !phase.capture() {
                            return;
                        }
                        let height = window.viewport_size().height / px(1.);
                        let y = window.mouse_position().y / px(1.);
                        let near_overlay = y >= 0.
                            && y < height
                            && (y <= top_hover_end
                                || y >= height - VIEWER_FULLSCREEN_BOTTOM_REGION);
                        viewer.update(cx, |this, cx| {
                            if !this.current_fullscreen || this.delete_dialog.is_some() {
                                return;
                            }
                            let was_near = this.fullscreen_pointer_near_overlay;
                            let changed = was_near != near_overlay;
                            this.fullscreen_pointer_near_overlay = near_overlay;
                            if near_overlay || (was_near && !near_overlay) {
                                this.fullscreen_overlay_until =
                                    Some(Instant::now() + Duration::from_secs(1));
                                this.schedule_fullscreen_overlay_expiry(cx);
                            }
                            if changed {
                                cx.notify();
                            }
                        });
                    });
                },
            )
            .absolute()
            .inset_0()
            .into_any_element(),
        )
    }
}
