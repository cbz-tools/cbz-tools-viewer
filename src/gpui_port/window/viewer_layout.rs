use super::*;
pub(super) fn scan_entry_identity_changed(
    old_entries: &[LibraryEntry],
    new_entries: &[LibraryEntry],
) -> bool {
    let old_keys = old_entries
        .iter()
        .map(|entry| {
            (
                entry.path().to_path_buf(),
                matches!(entry, LibraryEntry::Folder(_) | LibraryEntry::FolderBook(_)),
            )
        })
        .collect::<HashSet<_>>();
    let new_keys = new_entries
        .iter()
        .map(|entry| {
            (
                entry.path().to_path_buf(),
                matches!(entry, LibraryEntry::Folder(_) | LibraryEntry::FolderBook(_)),
            )
        })
        .collect::<HashSet<_>>();
    old_keys != new_keys
}

pub(super) fn scan_has_entry_changes(
    old_entries: &[LibraryEntry],
    new_entries: &[LibraryEntry],
    old_snapshots: &HashMap<BookId, SourceSnapshot>,
    new_snapshots: &HashMap<BookId, SourceSnapshot>,
) -> bool {
    scan_entry_identity_changed(old_entries, new_entries)
        || old_snapshots.len() != new_snapshots.len()
        || old_snapshots.iter().any(|(id, old)| {
            new_snapshots.get(id).is_none_or(|new| {
                old.path.as_ref() != new.path.as_ref()
                    || old.size != new.size
                    || old.modified != new.modified
            })
        })
}

pub(super) fn viewer_page_label(
    document: &ViewerDocument,
    page: u32,
    language: UiLanguage,
) -> String {
    if document.page_count == 0 {
        return "…".to_owned();
    }
    let pages = document.display_pages();
    let label = if document.leading_cover_blank_spread_for(page) && document.page_count > 1 {
        "1-2".to_owned()
    } else {
        match (pages.iter().min(), pages.iter().max()) {
            (Some(first), Some(last)) if first != last => {
                format!("{}-{}", first + 1, last + 1)
            }
            (Some(page), _) => (page + 1).to_string(),
            _ => "…".to_owned(),
        }
    };
    format_page_count_label(language, &label, document.page_count)
}

pub(super) fn progress_physical_page(document: &ViewerDocument, visual_value: f32) -> u32 {
    let max_page = document.page_count.saturating_sub(1);
    let visual_page = ((visual_value.clamp(0., 1000.) / 1000.) * max_page as f32).round() as u32;
    if document.direction == ReadingDirection::RightToLeft {
        max_page.saturating_sub(visual_page)
    } else {
        visual_page
    }
}

pub(super) fn fit_page_slot(
    dimensions: (f32, f32),
    area_width: f32,
    area_height: f32,
) -> (f32, f32) {
    let (width, height) = dimensions;
    let scale = (area_width / width).min(area_height / height);
    (width * scale, height * scale)
}

pub(super) fn spread_page_slots(
    left_dimensions: (f32, f32),
    right_dimensions: (f32, f32),
    area_width: f32,
    area_height: f32,
) -> ((f32, f32), (f32, f32), f32) {
    let left_width_at_height = left_dimensions.0 * (area_height / left_dimensions.1);
    let right_width_at_height = right_dimensions.0 * (area_height / right_dimensions.1);
    let total_width = left_width_at_height + right_width_at_height;
    let scale = if total_width > area_width {
        area_width / total_width
    } else {
        1.
    };
    let left_width = left_width_at_height * scale;
    let right_width = right_width_at_height * scale;
    let page_height = area_height * scale;
    let divider_x = (area_width - left_width - right_width) * 0.5 + left_width;
    (
        (left_width, page_height),
        (right_width, page_height),
        divider_x,
    )
}

#[derive(Clone, Default, PartialEq)]
pub(super) struct ViewerPagesLayout {
    pub(super) page_slots: Vec<(f32, f32)>,
    pub(super) blank_slot: Option<(usize, (f32, f32))>,
    pub(super) divider_x: Option<f32>,
}

pub(super) fn viewer_pages_layout(
    viewport: (u32, u32),
    pages: &[ResolvedViewerPage],
    leading_cover_blank: bool,
    direction: ReadingDirection,
) -> ViewerPagesLayout {
    let area_width = viewport.0.max(1) as f32;
    let area_height = viewport.1.max(1) as f32;
    let fallback_dimensions = if pages.len() > 1 || leading_cover_blank {
        (area_width * 0.5, area_height)
    } else {
        (area_width, area_height)
    };
    let dimensions = pages
        .iter()
        .map(|page| {
            page.image
                .as_ref()
                .map(|image| image.size(0))
                .and_then(|size| {
                    let width = size.width.0 as f32;
                    let height = size.height.0 as f32;
                    (width > 0. && height > 0.).then_some((width, height))
                })
                .unwrap_or(fallback_dimensions)
        })
        .collect::<Vec<_>>();

    if leading_cover_blank {
        let cover_dimensions = dimensions.first().copied().unwrap_or(fallback_dimensions);
        let (screen_left, screen_right, divider_x) =
            spread_page_slots(cover_dimensions, cover_dimensions, area_width, area_height);
        let (page_slot, blank_slot, blank_index) = match direction {
            ReadingDirection::RightToLeft => (screen_right, screen_left, 0),
            ReadingDirection::LeftToRight => (screen_left, screen_right, 1),
        };
        return ViewerPagesLayout {
            page_slots: if pages.is_empty() {
                Vec::new()
            } else {
                vec![page_slot]
            },
            blank_slot: Some((blank_index, blank_slot)),
            divider_x: Some(divider_x),
        };
    }

    if pages.len() > 1 {
        let (screen_left, screen_right, divider_x) =
            spread_page_slots(dimensions[0], dimensions[1], area_width, area_height);
        ViewerPagesLayout {
            page_slots: vec![screen_left, screen_right],
            blank_slot: None,
            divider_x: Some(divider_x),
        }
    } else {
        ViewerPagesLayout {
            page_slots: dimensions
                .into_iter()
                .map(|dimensions| fit_page_slot(dimensions, area_width, area_height))
                .collect(),
            blank_slot: None,
            divider_x: None,
        }
    }
}

pub(super) fn viewer_toolbar_icon_inherit_color(icon: AssetIconName) -> Icon {
    Icon::new(icon).size(px(crate::gpui_port::components::TOOLBAR_ICON_SIZE))
}

pub(super) fn toolbar_quiet_hover(
    button: impl IntoElement,
    group: String,
    hovered: bool,
    cx: &App,
) -> AnyElement {
    if hovered {
        let border = crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Border);
        div()
            .relative()
            .group(group.clone())
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(rgba(0x00000000))
                    .group_hover(group, move |style| style.border_color(border)),
            )
            .child(button)
            .into_any_element()
    } else {
        button.into_any_element()
    }
}

pub(super) struct ProgressTrackProps<'a> {
    pub(super) state: &'a Entity<SliderState>,
    pub(super) snapshot: Option<ProgressTrackSnapshot<'a>>,
    pub(super) enabled: bool,
    pub(super) visual_value: f32,
    pub(super) dragging: bool,
    pub(super) interaction_committed: bool,
    pub(super) delete_start: Option<u32>,
    pub(super) delete_end: Option<u32>,
    pub(super) label: String,
}

#[derive(Clone, Copy)]
pub(super) struct ProgressTrackSnapshot<'a> {
    pub(super) page_count: u32,
    pub(super) visible_pages: &'a [u32],
    pub(super) visible_current: u32,
    pub(super) direction: ReadingDirection,
}

pub(super) fn progress_physical_page_from_snapshot(
    snapshot: ProgressTrackSnapshot<'_>,
    visual_value: f32,
) -> u32 {
    let max_page = snapshot.page_count.saturating_sub(1);
    let visual_page = ((visual_value.clamp(0., 1000.) / 1000.) * max_page as f32).round() as u32;
    if snapshot.direction == ReadingDirection::RightToLeft {
        max_page.saturating_sub(visual_page)
    } else {
        visual_page
    }
}

pub(super) fn progress_range_overlay(
    range: Option<(u32, u32, bool)>,
    max_page: u32,
    direction: ReadingDirection,
    range_color: Hsla,
) -> Option<AnyElement> {
    range.map(|(start, end, single_marker)| {
        let fraction = |page: u32| {
            if max_page == 0 {
                0.
            } else {
                page as f32 / max_page as f32
            }
        };
        let visual_fraction = |page: u32| match direction {
            ReadingDirection::LeftToRight => fraction(page),
            ReadingDirection::RightToLeft => 1. - fraction(page),
        };
        let start_visual = visual_fraction(start);
        let end_visual = visual_fraction(end);
        if single_marker && start == end {
            div()
                .absolute()
                .top(relative(0.5))
                .mt(-px(5.))
                .left(relative(start_visual))
                .ml(-px(0.75))
                .w(px(1.5))
                .h(px(10.))
                .bg(range_color.alpha(0.92))
                .into_any_element()
        } else {
            let left = start_visual.min(end_visual).clamp(0.0, 1.0);
            let right = start_visual.max(end_visual).clamp(0.0, 1.0);
            let span = right - left;
            let range_bar = if left == 0.0 && span < 0.01 {
                div()
                    .absolute()
                    .left_0()
                    .w(px(5.))
                    .top(relative(0.5))
                    .mt(-px(4.5))
                    .h(px(9.))
                    .rounded(px(2.))
                    .bg(range_color.alpha(0.33))
            } else if right == 1.0 && span < 0.01 {
                div()
                    .absolute()
                    .right_0()
                    .w(px(5.))
                    .top(relative(0.5))
                    .mt(-px(4.5))
                    .h(px(9.))
                    .rounded(px(2.))
                    .bg(range_color.alpha(0.33))
            } else {
                div()
                    .absolute()
                    .top(relative(0.5))
                    .mt(-px(4.5))
                    .left(relative(left))
                    .right(relative(1. - right))
                    .min_w(px(5.))
                    .h(px(9.))
                    .rounded(px(2.))
                    .bg(range_color.alpha(0.33))
            };
            div()
                .absolute()
                .inset_0()
                .overflow_hidden()
                .child(range_bar)
                .child(
                    div()
                        .absolute()
                        .top(relative(0.5))
                        .mt(-px(5.))
                        .left(relative(start_visual))
                        .when(start_visual <= 0.0, |mark| mark.ml(px(0.)))
                        .when(start_visual > 0.0 && start_visual < 1.0, |mark| {
                            mark.ml(-px(0.75))
                        })
                        .when(start_visual >= 1.0, |mark| mark.ml(-px(1.5)))
                        .w(px(1.5))
                        .h(px(10.))
                        .bg(range_color.alpha(0.92)),
                )
                .child(
                    div()
                        .absolute()
                        .top(relative(0.5))
                        .mt(-px(5.))
                        .left(relative(end_visual))
                        .when(end_visual <= 0.0, |mark| mark.ml(px(0.)))
                        .when(end_visual > 0.0 && end_visual < 1.0, |mark| {
                            mark.ml(-px(0.75))
                        })
                        .when(end_visual >= 1.0, |mark| mark.ml(-px(1.5)))
                        .w(px(1.5))
                        .h(px(10.))
                        .bg(range_color.alpha(0.92)),
                )
                .into_any_element()
        }
    })
}

pub(super) fn progress_track(
    props: ProgressTrackProps<'_>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let ProgressTrackProps {
        state,
        snapshot,
        enabled,
        visual_value,
        dragging,
        interaction_committed,
        delete_start,
        delete_end,
        label,
    } = props;
    let focus = window
        .use_keyed_state(("slider-focus", state.entity_id()), cx, |_, cx| {
            cx.focus_handle()
        })
        .read(cx)
        .clone();
    let Some(snapshot) = snapshot else {
        return BaseSlider::new(state)
            .track_focus(&focus)
            .accessibility_label(label)
            .disabled(true)
            .flex()
            .flex_1()
            .h(px(24.))
            .into_any_element();
    };
    let max_page = snapshot.page_count.saturating_sub(1);
    let last_page_is_visible = !dragging && snapshot.visible_pages.contains(&max_page);
    let page = if dragging || interaction_committed || !last_page_is_visible {
        progress_physical_page_from_snapshot(snapshot, visual_value).min(max_page)
    } else {
        max_page
    };
    let progress = if max_page == 0 {
        0.
    } else {
        page as f32 / max_page as f32
    };
    let thumb = if snapshot.direction == ReadingDirection::RightToLeft {
        1. - progress
    } else {
        progress
    };
    let direction = snapshot.direction;
    let hover_group = "viewer-progress-track";
    let slider_bar =
        crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::SliderBar);
    let track_color = slider_bar.opacity(0.2);
    let progress_color =
        crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::ProgressBar);
    let thumb_color =
        crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::SliderThumb);
    let range_color = crate::gpui_port::theme::color(
        cx,
        if delete_end.is_some() {
            crate::gpui_port::theme::UiColor::Destructive
        } else {
            crate::gpui_port::theme::UiColor::Warning
        },
    );
    let range = delete_start.map(|start| {
        let provisional_end = delete_end.unwrap_or_else(|| {
            snapshot
                .visible_pages
                .iter()
                .copied()
                .max()
                .unwrap_or(snapshot.visible_current)
        });
        let end = delete_end.unwrap_or(provisional_end);
        (start.min(max_page), end.min(max_page), delete_end.is_none())
    });
    let rail = div()
        .absolute()
        .left_0()
        .right_0()
        .top(relative(0.5))
        .mt(-px(5.))
        .h(px(10.))
        .rounded(px(3.))
        .bg(track_color);
    let progress_fill = (progress > 0.).then(|| {
        let fill = div()
            .absolute()
            .top(relative(0.5))
            .mt(-px(5.))
            .w(relative(progress))
            .h(px(10.))
            .rounded(px(3.))
            .bg(progress_color);
        match direction {
            ReadingDirection::LeftToRight => fill.left_0(),
            ReadingDirection::RightToLeft => fill.right_0(),
        }
    });
    let range_overlay = progress_range_overlay(range, max_page, direction, range_color);
    let hover_outline = div()
        .absolute()
        .left_0()
        .right_0()
        .top(relative(0.5))
        .mt(-px(5.5))
        .h(px(11.))
        .rounded(px(3.5))
        .border_1()
        .border_color(rgba(0x00000000))
        .group_hover(hover_group, |style| {
            style.border_color(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Border,
            ))
        });
    let thumb = gpui_kit::base::SliderThumb::new(state)
        .axis(gpui_kit::Axis::Horizontal)
        .disabled(!enabled)
        .absolute()
        .left(relative(thumb))
        .top(relative(0.5))
        .ml(-px(5.))
        .mt(-px(8.))
        .w(px(10.))
        .h(px(16.))
        .rounded(px(3.))
        .bg(slider_bar)
        .child(
            div()
                .absolute()
                .top(px(2.))
                .right(px(2.))
                .bottom(px(2.))
                .left(px(2.))
                .rounded(px(2.))
                .bg(thumb_color),
        );
    BaseSlider::new(state)
        .track_focus(&focus)
        .accessibility_label(label)
        .disabled(!enabled)
        .flex()
        .flex_1()
        .h(px(24.))
        .items_center()
        .justify_center()
        .child(
            SliderTrack::new(state)
                .axis(gpui_kit::Axis::Horizontal)
                .disabled(!enabled)
                .relative()
                .group(hover_group)
                .w_full()
                .h(px(24.))
                .child(
                    SliderIndicator::new(state)
                        .relative()
                        .w_full()
                        .h(px(24.))
                        .child(hover_outline)
                        .child(rail)
                        .children(progress_fill)
                        .children(range_overlay)
                        .child(thumb),
                ),
        )
        .into_any_element()
}
