use super::*;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct ViewerHelpInput {
    pub(super) visible: bool,
    pub(super) can_library: bool,
    pub(super) delete_start: Option<u32>,
    pub(super) delete_end: Option<u32>,
    pub(super) boundary_preview_direction: Option<BoundaryPreviewDirection>,
}

pub(super) struct ViewerHelp {
    input: ViewerHelpInput,
    lines: Vec<String>,
}

impl ViewerHelp {
    pub(super) fn new(input: ViewerHelpInput) -> Self {
        let lines = Self::make_lines(&input);
        Self { input, lines }
    }

    pub(super) fn update_input(&mut self, input: ViewerHelpInput, cx: &mut Context<Self>) {
        if self.input != input {
            self.lines = Self::make_lines(&input);
            self.input = input;
            cx.notify();
        }
    }

    pub(super) fn invalidate_theme(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }

    fn make_lines(input: &ViewerHelpInput) -> Vec<String> {
        let help_row = |key: &str, action: &str| format!("{key:<10}: {action}");
        let mut help_lines = vec![
            help_row("←→ / Wheel", "Page"),
            help_row("Home / End", "First / Last"),
            help_row("Space", "Slideshow"),
            help_row("F11", "Fullscreen"),
        ];
        if input.can_library {
            help_lines.insert(1, help_row("↑↓", "Book"));
            match (input.delete_start, input.delete_end) {
                (None, None) => {
                    help_lines.push(help_row("M", "Mark Start"));
                    help_lines.push(help_row("Del", "Del Book"));
                }
                (Some(_), None) => {
                    help_lines.push(help_row("M", "Mark End"));
                    help_lines.push(help_row("Del", "Del Book"));
                }
                (Some(_), Some(_)) => {
                    help_lines.push(help_row("M", "Restart Range"));
                    help_lines.push(help_row("Del", "Del Range"));
                }
                (None, Some(_)) => {}
            }
            if input.delete_start.is_some() || input.delete_end.is_some() {
                help_lines.push(help_row("Esc", "Clear Range"));
            } else {
                help_lines.push(help_row("Esc", "Library"));
            }
            match (input.delete_start, input.delete_end) {
                (Some(start), Some(end)) => {
                    help_lines.push(help_row("Range", &format!("S={} E={}", start + 1, end + 1)))
                }
                (Some(start), None) => {
                    help_lines.push(help_row("Range", &format!("S={}", start + 1)))
                }
                _ => {}
            }
            if let Some(direction) = input.boundary_preview_direction {
                help_lines.insert(
                    1,
                    if direction == BoundaryPreviewDirection::Previous {
                        help_row("Enter", "Prev Book")
                    } else {
                        help_row("Enter", "Next Book")
                    },
                );
            }
        } else {
            help_lines.push(help_row("Esc", "Close"));
        }
        help_lines
    }
}

impl Render for ViewerHelp {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        if !self.input.visible {
            return div().into_any_element();
        }
        div()
            .absolute()
            .left(px(8.))
            .bottom(px(6.))
            .flex()
            .flex_col()
            .font_family("monospace")
            .text_size(px(11.5))
            .text_color(crate::gpui_port::theme::color(
                _cx,
                crate::gpui_port::theme::UiColor::MutedForeground,
            ))
            .children(self.lines.iter().cloned().map(|line| div().child(line)))
            .into_any_element()
    }
}
