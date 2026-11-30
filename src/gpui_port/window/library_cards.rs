use super::*;

impl LibraryWindow {
    pub(super) fn handle_grid_hover(
        &mut self,
        id: &BookId,
        hovered: bool,
        delayed: bool,
        cx: &mut Context<Self>,
    ) {
        if hovered {
            if self.preview.hovered.as_ref() == Some(id) {
                return;
            }
            self.preview.advance_hover_generation();
            if self.preview.target.is_some() {
                self.stop_preview(cx);
            }
            self.preview.enter_hover(
                id.clone(),
                (-(self.grid_scroll.offset().y / px(1.))).max(0.0),
                self.preview.pointer_context.clone(),
            );
            if self.preview.target.as_ref() == Some(id) {
                return;
            }
            if delayed {
                let generation = self.preview.hover_generation;
                let id = id.clone();
                cx.spawn(async move |weak, cx| {
                    cx.background_executor().timer(PREVIEW_HOVER_DELAY).await;
                    let _ = weak.update(cx, |this, cx| {
                        if this.preview.hover_generation == generation
                            && this.preview.hovered.as_ref() == Some(&id)
                            && this.preview.target.as_ref() != Some(&id)
                        {
                            this.start_preview_by_id(&id, cx);
                        }
                    });
                })
                .detach();
            } else {
                self.start_preview_by_id(id, cx);
            }
        } else if self.preview.hovered.as_ref() == Some(id) {
            self.preview.clear_hover();
            if self.preview.target.as_ref() == Some(id) {
                self.stop_preview(cx);
            }
        }
    }
}
