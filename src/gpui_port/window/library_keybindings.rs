use super::*;
pub(super) fn library_shortcut_binding(key: &'static str, kind: LibraryShortcutKind) -> KeyBinding {
    KeyBinding::new(key, LibraryShortcut { kind }, Some(LIBRARY_KEY_CONTEXT))
}

pub(super) fn library_grid_shortcut_binding(
    key: &'static str,
    kind: LibraryShortcutKind,
) -> KeyBinding {
    KeyBinding::new(
        key,
        LibraryShortcut { kind },
        Some(LIBRARY_GRID_KEY_CONTEXT),
    )
}

pub(super) fn init_library_keybindings(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(
            "enter",
            gpui_kit::NoAction,
            Some("Dialog > LibraryInformationDialogButtons"),
        ),
        KeyBinding::new(
            "enter",
            gpui_kit::NoAction,
            Some("Dialog > LibraryEditDialogButtons"),
        ),
        library_shortcut_binding("ctrl-l", LibraryShortcutKind::BeginPathEdit),
        library_shortcut_binding("alt-d", LibraryShortcutKind::BeginPathEdit),
        library_shortcut_binding("ctrl-f", LibraryShortcutKind::FocusSearch),
        library_shortcut_binding("alt-enter", LibraryShortcutKind::OpenProperties),
        library_shortcut_binding("f5", LibraryShortcutKind::Reload),
    ]);
    cx.bind_keys([
        library_grid_shortcut_binding("ctrl-a", LibraryShortcutKind::SelectAll),
        library_grid_shortcut_binding("f2", LibraryShortcutKind::Rename),
        library_grid_shortcut_binding("delete", LibraryShortcutKind::Delete),
        library_grid_shortcut_binding("alt-left", LibraryShortcutKind::NavigateBack),
        library_grid_shortcut_binding("alt-right", LibraryShortcutKind::NavigateForward),
        library_grid_shortcut_binding("alt-up", LibraryShortcutKind::NavigateParent),
        library_grid_shortcut_binding("enter", LibraryShortcutKind::OpenSelected),
        library_grid_shortcut_binding(
            "up",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::Up,
                extend: false,
            },
        ),
        library_grid_shortcut_binding(
            "shift-up",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::Up,
                extend: true,
            },
        ),
        library_grid_shortcut_binding(
            "w",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::Up,
                extend: false,
            },
        ),
        library_grid_shortcut_binding(
            "shift-w",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::Up,
                extend: true,
            },
        ),
        library_grid_shortcut_binding(
            "down",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::Down,
                extend: false,
            },
        ),
        library_grid_shortcut_binding(
            "shift-down",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::Down,
                extend: true,
            },
        ),
        library_grid_shortcut_binding(
            "s",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::Down,
                extend: false,
            },
        ),
        library_grid_shortcut_binding(
            "shift-s",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::Down,
                extend: true,
            },
        ),
        library_grid_shortcut_binding(
            "left",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::Left,
                extend: false,
            },
        ),
        library_grid_shortcut_binding(
            "shift-left",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::Left,
                extend: true,
            },
        ),
        library_grid_shortcut_binding(
            "a",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::Left,
                extend: false,
            },
        ),
        library_grid_shortcut_binding(
            "shift-a",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::Left,
                extend: true,
            },
        ),
        library_grid_shortcut_binding(
            "right",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::Right,
                extend: false,
            },
        ),
        library_grid_shortcut_binding(
            "shift-right",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::Right,
                extend: true,
            },
        ),
        library_grid_shortcut_binding(
            "d",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::Right,
                extend: false,
            },
        ),
        library_grid_shortcut_binding(
            "shift-d",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::Right,
                extend: true,
            },
        ),
        library_grid_shortcut_binding(
            "pageup",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::PageUp,
                extend: false,
            },
        ),
        library_grid_shortcut_binding(
            "shift-pageup",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::PageUp,
                extend: true,
            },
        ),
        library_grid_shortcut_binding(
            "pagedown",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::PageDown,
                extend: false,
            },
        ),
        library_grid_shortcut_binding(
            "shift-pagedown",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::PageDown,
                extend: true,
            },
        ),
        library_grid_shortcut_binding(
            "home",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::RowStart,
                extend: false,
            },
        ),
        library_grid_shortcut_binding(
            "shift-home",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::RowStart,
                extend: true,
            },
        ),
        library_grid_shortcut_binding(
            "end",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::RowEnd,
                extend: false,
            },
        ),
        library_grid_shortcut_binding(
            "shift-end",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::RowEnd,
                extend: true,
            },
        ),
        library_grid_shortcut_binding(
            "ctrl-home",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::ListStart,
                extend: false,
            },
        ),
        library_grid_shortcut_binding(
            "ctrl-shift-home",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::ListStart,
                extend: true,
            },
        ),
        library_grid_shortcut_binding(
            "ctrl-end",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::ListEnd,
                extend: false,
            },
        ),
        library_grid_shortcut_binding(
            "ctrl-shift-end",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::ListEnd,
                extend: true,
            },
        ),
        library_grid_shortcut_binding(
            "ctrl-left",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::RowStart,
                extend: false,
            },
        ),
        library_grid_shortcut_binding(
            "ctrl-shift-left",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::RowStart,
                extend: true,
            },
        ),
        library_grid_shortcut_binding(
            "ctrl-right",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::RowEnd,
                extend: false,
            },
        ),
        library_grid_shortcut_binding(
            "ctrl-shift-right",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::RowEnd,
                extend: true,
            },
        ),
        library_grid_shortcut_binding(
            "ctrl-up",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::ColumnStart,
                extend: false,
            },
        ),
        library_grid_shortcut_binding(
            "ctrl-shift-up",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::ColumnStart,
                extend: true,
            },
        ),
        library_grid_shortcut_binding(
            "ctrl-down",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::ColumnEnd,
                extend: false,
            },
        ),
        library_grid_shortcut_binding(
            "ctrl-shift-down",
            LibraryShortcutKind::MoveGrid {
                direction: GridSelectionDirection::ColumnEnd,
                extend: true,
            },
        ),
    ]);
}
