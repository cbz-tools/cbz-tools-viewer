use super::*;
pub(super) fn library_grid_column_count(available_width: f32, thumb_width: f32) -> usize {
    ((available_width.max(0.0) + LIBRARY_GRID_GAP) / (thumb_width + LIBRARY_GRID_GAP))
        .floor()
        .max(1.0) as usize
}

pub(super) fn library_grid_row_height(thumb_height: f32) -> f32 {
    thumb_height + LIBRARY_GRID_GAP
}

pub(super) fn library_grid_row_pitch(thumb_height: f32) -> f32 {
    library_grid_row_height(thumb_height) + LIBRARY_GRID_ROW_SPACING
}

pub(super) fn library_grid_page_rows(viewport_height: f32, row_pitch: f32) -> usize {
    if !viewport_height.is_finite()
        || viewport_height <= 0.0
        || !row_pitch.is_finite()
        || row_pitch <= 0.0
    {
        return 1;
    }
    (viewport_height / row_pitch).floor().max(1.0) as usize
}

pub(super) fn library_prefetch_row_range(
    visible_rows: std::ops::Range<usize>,
    row_count: usize,
    page_rows: usize,
) -> std::ops::Range<usize> {
    let visible_start = visible_rows.start.min(row_count);
    let visible_end = visible_rows.end.min(row_count).max(visible_start);
    visible_start.saturating_sub(page_rows)..visible_end.saturating_add(page_rows).min(row_count)
}

#[derive(Clone, Copy, Debug)]
pub(super) struct LibraryGridGeometry {
    pub(super) columns: usize,
    pub(super) thumb_width: f32,
    pub(super) thumb_height: f32,
    pub(super) side_margin: f32,
    pub(super) horizontal_gap: f32,
    pub(super) row_height: f32,
    pub(super) row_pitch: f32,
}

impl LibraryGridGeometry {
    pub(super) fn new(
        available_width: f32,
        columns: usize,
        thumb_width: f32,
        thumb_height: f32,
    ) -> Self {
        let columns = columns.max(1);
        let thumb_width = if thumb_width.is_finite() {
            thumb_width.max(1.0)
        } else {
            1.0
        };
        let thumb_height = if thumb_height.is_finite() {
            thumb_height.max(1.0)
        } else {
            1.0
        };
        let available_width = if available_width.is_finite() {
            available_width.max(0.0)
        } else {
            0.0
        };
        let base_width =
            thumb_width * columns as f32 + LIBRARY_GRID_GAP * columns.saturating_sub(1) as f32;
        let side_margin = (available_width - base_width).max(0.0) / (columns as f32 + 1.0);
        let row_height = library_grid_row_height(thumb_height);
        Self {
            columns,
            thumb_width,
            thumb_height,
            side_margin,
            horizontal_gap: LIBRARY_GRID_GAP + side_margin,
            row_height,
            row_pitch: row_height + LIBRARY_GRID_ROW_SPACING,
        }
    }

    pub(super) fn row_count(self, item_count: usize) -> usize {
        item_count.div_ceil(self.columns)
    }

    pub(super) fn content_height(self, item_count: usize) -> f32 {
        let rows = self.row_count(item_count);
        if rows == 0 {
            0.0
        } else {
            self.row_height * rows as f32 + LIBRARY_GRID_ROW_SPACING * rows.saturating_sub(1) as f32
        }
    }

    pub(super) fn row_element_height(self, row: usize, row_count: usize) -> f32 {
        self.row_height
            + if row.saturating_add(1) < row_count {
                LIBRARY_GRID_ROW_SPACING
            } else {
                0.0
            }
    }

    pub(super) fn cell_screen_origin(
        self,
        index: usize,
        viewport_left: f32,
        viewport_top: f32,
        scroll_x: f32,
        scroll_y: f32,
    ) -> (f32, f32) {
        let row = index / self.columns;
        let column = index % self.columns;
        (
            viewport_left
                + scroll_x
                + self.side_margin
                + column as f32 * (self.thumb_width + self.horizontal_gap),
            viewport_top + scroll_y + row as f32 * self.row_pitch,
        )
    }

    pub(super) fn index_at_content_point(self, x: f32, y: f32, item_count: usize) -> Option<usize> {
        let column_pitch = self.thumb_width + self.horizontal_gap;
        if item_count == 0
            || !x.is_finite()
            || !y.is_finite()
            || self.row_pitch <= 0.0
            || column_pitch <= 0.0
            || x < self.side_margin
            || y < 0.0
        {
            return None;
        }

        let row = (y / self.row_pitch).floor() as usize;
        let first = row.saturating_mul(self.columns);
        if first >= item_count {
            return None;
        }
        let row_y = y - row as f32 * self.row_pitch;
        if !(0.0..self.thumb_height).contains(&row_y) {
            return None;
        }

        let relative_x = x - self.side_margin;
        let column = (relative_x / column_pitch).floor() as usize;
        if column >= self.columns {
            return None;
        }
        let cell_x = relative_x - column as f32 * column_pitch;
        if !(0.0..self.thumb_width).contains(&cell_x) {
            return None;
        }

        let index = first.saturating_add(column);
        (index < item_count).then_some(index)
    }
}

pub(super) fn library_grid_row_shell(
    row: usize,
    geometry: LibraryGridGeometry,
    row_count: usize,
) -> Div {
    div()
        .w_full()
        .h(px(geometry.row_element_height(row, row_count)))
        .flex()
        .justify_start()
        .gap(px(geometry.horizontal_gap))
        .px(px(geometry.side_margin))
}

pub(super) type VideoThumbnailRequest = (u64, Option<SystemTime>, u64);
