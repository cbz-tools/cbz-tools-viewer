[日本語](operation.ja.md)

# CBZ Viewer Operation Guide

## GUI

### Getting started

When the app starts, the Library screen appears.

Enter the folder you want to browse in the path field at the top of the Library screen.

You can specify a folder by:

* Typing a path
* Choosing a folder from the dialog
* Dragging and dropping a folder

The books inside the selected folder are listed.
Folders with images directly under them are also shown as books.

Double-click a book to open the Viewer.

### Settings

Press the Settings (gear) button at the top of the Library to open the following menu.

* `Preferences...` opens the Settings window.
* `Language: EN ⇔ JP` switches between English and Japanese.
* Separator
* `About CBZ Viewer...` shows the application name and current version. `GitHub` and `Check for latest version` open GitHub in the default browser.

Settings use **six categories in a left navigation pane**, with the controls on the right, rather than five tabs across the top. Scroll the right content pane to reach additional settings. Changing categories preserves the current edits, and closing Settings saves them as before. Settings that apply immediately and performance settings that take effect the next time Viewer starts retain their existing behavior.

| Left navigation | Settings |
| --- | --- |
| Appearance | Theme, card size, HUD font size, HUD style, card selection style |
| Library | Mouse-wheel speed, opening image folders as books |
| Viewer | Default quality and reading direction, resume reading, operation help |
| Performance | Background workers, L1/L2 caches, PC resources, disk cache, Danger Zone, SPAD ratio |
| External Tools | External program definitions and execution modes |
| Web Search | Browser, open mode, search destinations |

The menu has one level. Each category contains sections with their existing controls. Numeric settings expose their applicable input, slider, and reset-to-default controls on a single row. Value ranges and when settings take effect are unchanged.

Language changes take effect immediately without restarting. Use the Library toolbar's Language menu when opening Settings from Library. When Settings is launched on its own, the existing language setting is shown under Appearance.

### Appearance settings

* **Theme:** Choose from the eight existing themes, including Default Light. The selected theme affects the Library, Viewer, and Settings appearance.
* **Card size:** Set the Library thumbnail display width from 120 to 660 px in 20 px steps (200 px by default).
* **HUD font size:** Adjust the size of the thumbnail HUD text.
* **HUD style:** Choose the appearance of the thumbnail HUD.
* **Card selection style:** Choose the appearance of selected card highlighting.

For numeric settings such as card size and HUD font size, type a value or use the slider, then use `Default` to restore the initial value. Units appear next to the number. The saved settings and their schema are unchanged; moving these controls out of Library affects only their location in the UI.

### Library settings

* **Wheel speed:** Set the scrolling speed of the Library grid with the numeric input, slider, or `Default` control. This does not change wheel navigation in the Viewer.
* **Image folders:** Choose whether folders containing images directly can open as books.

Existing value ranges, steps, immediate application, and persistence are unchanged.

### Viewer settings

* **Display:** Choose the global default Viewer quality.
* **Reading direction:** Choose the default right-to-left or left-to-right page order.
* **Startup:** Choose whether to open at the last reading position. The Viewer records the last displayed page when a regular standalone Viewer closes, even when resume is off; this setting controls the next start page only.
* **Show operation help** (setting key: `viewer_show_operation_help`): This checkbox is on by default. In a windowed Viewer, it shows operation keys and their actions at the lower left. It is hidden in fullscreen, while a delete dialog is open, and when there is no page to display. Closing Settings saves the change. An already-open Viewer reloads the saved value the next time it opens a book; a newly started Viewer uses it at startup.

### External Tools settings

Select External Tools on the left. All three tool slots remain visible and editable in place. Each slot includes Name, Shortcut, Start mode (Background or Normal), Executable, and Arguments. Set Executable to the program to start. In Arguments, `{path}` becomes the target book's full path, `{name_ext}` its filename with extension, and `{name}` its filename without extension. Edit or clear the fields to configure a slot or leave it unused.

In Library, run a tool for the selected books from its toolbar button or by pressing its configured shortcut with the book grid focused. You can also use the right-click External Tools menu. In Viewer, use the External Tools toolbar or the same configured shortcut. Up to three tools with a non-empty Name and Executable appear; each button shows its configured shortcut and uses the tool name as its tooltip. The app starts the configured executable with the target path; it does not provide or install the external tool.

### Web Search settings

Select Web Search on the left to choose a browser (Chrome, Edge, or Firefox), an open mode (Tab or New Window), and up to five search destinations. Each destination has Display and Link fields. Both must be non-empty, and Link must contain `%s`, which is replaced with the URL-encoded selected token. Incomplete destinations are not shown in the token menu. If there are no valid destinations, Filter and Copy remain available; Clear Filter appears only while the keyword filter is active.

The configured destinations are available from the shared filename-token menu in Library and Viewer. Select a filename token, then open its Web Search submenu and choose a destination. The menu is available in Library, Library-connected Viewer, Standalone Viewer, and Detached Viewer; no IPC is needed for Web Search. Token selection keeps the menu open so Filter, Copy, or Web Search can be used without reopening it. Choosing a destination builds a URL, starts the selected external browser in the configured Tab/New Window mode, then closes the menu. CBZ Viewer does not perform HTTP requests or display search results. Only `http://` and `https://` links are executed. If the browser is unavailable, the app safely leaves the search unopened.

### Performance settings

* **L1 VRAM Cache:** Stores GPU textures for upcoming and recently viewed pages.
* **L2 RAM Cache:** Stores decoded BGRA8 images in system memory. Adjacent-book preloading uses 5% of this setting for each of the next and previous books by default.
* **Background Workers:** Controls background decoding parallelism.
* **PC resources:** Displays reference information about CPU, GPU, and memory.
* **Disk Cache:** Shows usage and provides `Clear thumbnail cache`. Deleted entries are regenerated when displayed. The existing confirmation, cancellation, and failure handling remain.
* **Danger Zone:** Allows manual cache-capacity and worker-count values beyond the normal hardware-based limits, including Adjacent Book Preload RAM (0–30% per adjacent book; the default is 5%). The two-page preload guarantee is separate. Existing safeguards and enable conditions remain.

Changes to cache capacities, worker count, and adjacent-book preload RAM take effect the next time Viewer starts.

---

## Library screen

### Toolbar

The path field, configured External Tools, Viewer opening mode, sorting, search, and settings appear in that order. The path field adjusts to the number of valid tools; no tool area is reserved when none are configured. Run a tool for one or several selected archives at once. Mixed selections include archives only. Shortcuts use a single key without modifiers. Search, path editing, and dialogs suspend tool shortcuts. The buttons are disabled without an archive selection and while a tool is running. Running, success, and failure use the same feedback as Viewer. For Normal mode, success means the process launched; for Background, it means the process finished.

The single Viewer opening mode icon shows the current setting. Click it to switch how the next Viewer opens from Library, windowed or fullscreen. The setting is saved and restored after restart. F11 changes an already open Viewer separately.

The `HUD` button cycles through `HUD on` card view, `HUD off` card view, and `Details`, then returns to `HUD on`. HUD on and off use the same card layout. In Details, this same button shows the GPUI Kit `Menu` icon; card modes keep the existing HUD text and treatment. The selected view is saved and restored after restart. Existing settings that only stored HUD on/off open in the matching card view.

Details shows one item per row with its existing file-kind icon only, filename, date modified, type, size, and reading state. It does not display or request a thumbnail. The filename column uses the remaining width; the other columns have fixed widths and cannot be dragged. Folders show `—` for size; folder sizes are not calculated recursively. Only visible rows are drawn. The reading-state column uses the same unread, progress, and read labels as the card HUD and is display-only.

Click one of the Name, Date modified, Type, or Size headers to sort by that field. Click the active header again to reverse its direction. The Reading state column has no sort action. The arrow identifies the active sortable field, and the toolbar's sort criterion and direction controls stay in sync with the headers. A sort without a matching column, such as Pages restored from an older session, has no header arrow. The toolbar offers Name, Modified, Extension, and Size; Extension sorts without case sensitivity, with filenames in natural ascending order within each extension. Pages remains available only to restore older saved sessions and is not offered in the menu. Sorting uses the shared Library order and preserves ordinary selection by item ID; the existing `Ctrl+A` selection is cleared when the order changes. Switching views keeps the current search, filters, order, and selection.

### Library left pane

The Library left pane has three tabs: `Library`, `Filter`, and `History`.

* `Library` contains the registered Library-folder list and the Directories Tree. Use `Add folder` to register folders, then open a registered folder or use `Remove from Library` in its context menu to manage the list. The Tree scrolls independently; `Add folder`, the registered-folder list, the `Directories` header, and `Reload` remain fixed. It shows real directories only; hidden directories are omitted. Click `▶` / `▼` to expand or collapse a directory, or click a folder name to navigate there. Directory levels are loaded as needed. The Tree follows the shared current Library path through normal navigation, expands needed ancestors, and brings the current directory into view when the path changes.
* `Filter` contains the existing Favorites, Reading status, Extensions, and Groups controls.
* `History` can switch between `Added` and `Read`. Double-click a row to open its book; Library search and scope filters are cleared, and the book is selected in the Library. Read History records books when they are opened; Added History records successful thumbnail generation or regeneration, including during the first scan. Loading a thumbnail from memory or disk cache does not add an entry. Reading status is shown on each row, and successfully deleted books are removed from both lists. Each list keeps the latest 200 entries, and the selected view is restored with the session.

Use the `Show / hide library` button at the top left to toggle the left pane. It consumes part of the Library grid width; drag its divider to resize it. Visibility and width are restored with the session. Double-click the divider to reset the width to its default.

### Basic actions

| Action | Result |
| --- | --- |
| Double-click | Open book |
| Enter | Open book |
| Alt+Enter | Show properties for the selected item |
| Delete | Delete selected book |
| F2 | Rename the selected archive. In Details view, edit the name without its extension in the row. Enter saves; Esc cancels. Clicking elsewhere does not save. Card view uses the rename dialog. |
| Ctrl+A | Select all |
| Ctrl+C | Copy path |
| Ctrl+L / Alt+D | Edit the path field |
| Ctrl+F | Focus the search box |
| Configured External Tools key | Run the tool for the selected archives while the book grid has focus |
| Alt+← / Alt+→ | Go back / forward in folder-navigation history |
| Alt+↑ | Go to the parent folder |
| F5 | Reload the current folder |
| Up / Down in Details | Select the previous / next row |
| Ctrl+Wheel Up | Increase thumbnail display size by one step |
| Ctrl+Wheel Down | Decrease thumbnail display size by one step |

### Thumbnail display size

The thumbnail display width can be changed from 120 to 660 px in 20 px steps. The default is 200 px.

* Change it under Settings > Appearance > Card size.
* On the Library grid, Ctrl+Wheel Up / Down increases or decreases the size by 20 px per wheel notch.
* Values changed with Ctrl+Wheel are saved to settings and restored on the next launch.
* Normal wheel input continues to scroll the Library vertically.
* Ctrl+Wheel thumbnail resizing applies to card views; it does not resize the Details rows.
* Thumbnail width itself is not stretched to fill the available row width. Extra horizontal space is distributed evenly across the left edge, right edge, and gaps between columns.
* The existing minimum inter-column gap is always preserved. A partially filled final row keeps the same column positions as the rows above it.

### Video thumbnail preview in card views

In either card view, hovering over a video thumbnail starts a preview after a short delay. Details does not start hover previews or scrubbing and does not request those preview frames.

* Hover outside the filename HUD area to play an automatic preview from 10% to 90% of the video.
* Hover over the filename HUD area and move left or right to scrub through the same 10% to 90% range.
* When the card HUD is hidden, the same bottom area is still used for scrubbing.
* Moving between the preview area and scrub area switches modes immediately.
* Moving the pointer away restores the normal thumbnail.

### Animated-image thumbnail preview in card views

In either card view, Archive, image-folder, and image-file thumbnails play animated WebP / GIF in place after a short hover delay. For books, only the first image is used; changing the Library cover does not change the preview source. APNG is shown as a static thumbnail in the Library. Details does not start hover previews or scrubbing and does not request those preview frames.

* Hover outside the filename HUD area to play the animated WebP / GIF automatically.
* Hover over the filename HUD area and move left or right to immediately show the still frame at that point in the animation.
* A one-page book whose page is an animated WebP / GIF uses the same time scrub. Multi-page books use page scrubbing instead.
* When the card HUD is hidden, the same bottom area is still used for scrubbing.
* Moving between the preview area and scrub area switches modes immediately.
* Moving the pointer away restores the normal thumbnail.

### Static-image thumbnail scrubbing in card views

For multi-page image books with an available Page Map, Static Scrub can be used on Archive, FolderBook, EPUB image book, RAR/CBR, and 7z/CB7 entries. Multi-page books use the page axis even when a page is animated.

* Move left or right in the filename HUD area to scrub through all pages.
* The page at the pointed position is shown in the thumbnail.
* There is no automatic preview.
* When the card HUD is hidden, the same bottom area is still used for scrubbing.
* Moving the pointer outside the scrub area restores the normal thumbnail.
* Static Scrub is not used for image books without a Page Map.

### Search

Use the search box to filter by book title. Separate terms with spaces for an AND search, use uppercase OR for an OR search, and enclose text in double quotes for a phrase search.

### Favorites

You can show only books that are marked as favorites.

### Reading status

You can filter books by Unread / Reading / Read. Counts are shown.

Reading status updates automatically from Viewer progress. Closing a book before the end marks it as Reading, and closing it after showing the last page marks it as Read. A regular standalone Viewer also saves the last displayed page on normal close, regardless of the resume setting.

### Extensions

You can filter Library items by file extension. Counts are shown, and the filter can be combined with the search box.

### Groups

You can organize books into groups.

See [Book group settings](book-groups.md) for details.

### Right-click menu

| Item | Result |
| --- | --- |
| Open | Open book |
| Open in Explorer | Show in Explorer |
| Add to Favorites / Remove from Favorites | Toggle favorite state |
| Set Group | Assign a group |
| Clear Book Settings | Reset book-specific display settings, Library cover settings, and reading status |
| Rename | Rename |
| Copy | Copy path |
| Delete | Delete |
| Properties | Show details for the selected item |
| External Tools | Run external tools |

When a FolderBook is selected, `Move to folder` is also shown.

The selected book file or folder is deleted, and related thumbnails, Page Map, favorites, and groups are removed.

Some items are hidden or disabled when multiple items are selected.

For a single Archive, the shared filename-token menu provides `Filter: "..."`, `Copy: "..."`, and a `Web Search: "..."` submenu containing the configured destinations. `Clear Filter` is shown only while the keyword filter is active. Token selection keeps the menu open; choosing Filter, Clear Filter, Copy, or a Web Search destination executes it and closes the menu. Library Clear Filter clears the keyword filter and marks the existing filter for refresh.

---

## Viewer screen

The Viewer uses the same filename-token menu and token selection as the Library. `Filter: "..."` is sent through the existing Viewer-to-Library filter IPC only when the Viewer has Library/Snapshot IPC. `Clear Filter` is shown only while the keyword filter is active and the Viewer has Library/Snapshot IPC; Standalone, Detached, and CLI Viewers do not show it. `Copy: "..."` and `Web Search: "..."` do not require IPC and use the local clipboard or external-browser launch described above.

### Page navigation

| Action | Result |
| --- | --- |
| ← / → / A / D | Page navigation |
| PageDown | Next page |
| PageUp | Previous page |
| Wheel down | Next page |
| Wheel up | Previous page |
| Home | First page |
| End | Last page |
| Enter | Open the book shown in the previous/next book preview at a book boundary |

The meaning of ← / → and A / D changes depending on the reading direction.
You can also navigate pages with the progress bar at the bottom.

In a Library-connected Viewer, trying to go to the previous page while the first page is displayed, or to the next page while the last page is displayed, shows an adjacent-book preview when available. This works windowed or fullscreen. Reaching the first or last page alone does not request a preview; slideshow, standalone, snapshot-only, disconnected, and missing-neighbor cases show no card. Click the card or press Enter to open that book; the preview never opens it automatically. Card placement follows the RTL/LTR reading direction. ↑ / W and ↓ / S continue to navigate directly between books.

### Book navigation

| Action | Result |
| --- | --- |
| ↑ / W | Previous book |
| ↓ / S | Next book |

In a Library-connected Viewer, navigation follows the book order shown in the Library.

You can move across a mixed list of books and image folders in the same order.

### Display

| Action | Result |
| --- | --- |
| F11 | Toggle fullscreen |
| Space | Start / stop slideshow |
| ESC | Close, or exit fullscreen when fullscreen is active |

If the Viewer was opened in fullscreen from the Library, ESC closes it. An active range selection or confirmation dialog is cleared first.

### Book actions

| Action | Result |
| --- | --- |
| Delete | Delete the current book |

Book deletion is available in a Library-connected Viewer. Deleting an image folder removes the whole folder.

### Page deletion and archive rebuild

This operation rewrites or replaces the archive.
It is available for ZIP/CBZ, RAR/CBR, and 7z/CB7 books opened in a Library-connected Viewer.
FolderBook, EPUB, and ImageFile are not supported.

When no deletion range is marked, right-click an image page and choose `Delete this page and rebuild archive (p.X)` to remove that exact page, including either side of a spread. It uses the same confirmation as range deletion. After a successful rebuild, the same Viewer reopens at the next surviving page, or the last remaining page when deleting from the tail. The rebuilt CBZ gets a fresh FAST Page Map before display so spread pairing is recalculated. If the archive was replaced but the Viewer cannot reopen it, the message says the archive was updated; do not retry the deletion.

RAR/CBR and 7z/CB7 rebuilds create a CBZ beside the source. If that CBZ already exists, it is left untouched and the rebuild is rejected. The source archive is replaced only for ZIP/CBZ.

You cannot delete all image pages.
If the rebuild stops before replacing the original and the Viewer can confirm that the source is unchanged, the selected range is kept so you can retry. If the result is unconfirmed, check the archive in the Library before trying again.

Actions:

* `M`
  Select the displayed page in single-page mode, regardless of the cursor. In a spread, the cursor over a displayed left or right page area, including its assigned margins, selects that physical page. Outside the page areas, such as over the toolbar or progress bar, use the lower-numbered visible physical page regardless of reading direction.
  With no mark, mark Start on the selected page. With Start only, mark End on the selected page. With Start and End, restart from the selected page.
* `Esc`
  While a range is selected, clear the current mark.
  Otherwise, keep the existing behavior.
* `Delete`
  When Start and End exist, open Delete Pages.
  Otherwise, delete the current book.
* Right-click
  Choose `Delete this page and rebuild archive (p.X)` to remove the clicked image page, or use the clicked page as Start or End for a range. Single-page deletion is hidden while a range is being marked or is fully marked.
* Left-bottom help
  Shows `Range: S=...` / `Range: S=... E=...` while a range is selected.

### Toolbar

The toolbar provides the following actions:

* Favorites
* Display mode: AUTO / Single / Spread
* Reading direction
* Cover blank
* Quality
* Slideshow and playback interval
* Fullscreen
* External Tools
* Book deletion (Library-connected Viewer only)

The display-mode button switches between AUTO, Single, and Spread. AUTO pairs portrait pages into spreads and shows landscape pages individually. Without an available Page Map, it uses single-page view.

Cover blank places a blank beside the first page and changes subsequent spread pairings. It can be set in AUTO / Spread and is disabled in Single. It is a separate setting from the Library cover.

Animated WebP / GIF and APNG (.png) are played back as animations. Spread view is supported, with page navigation just like regular images.

### Right-click menu

Right-click the image display area to access filename-token actions, cover settings, single-page deletion, and page-range deletion. The page deletion actions use the clicked image, including the clicked side of a spread. They appear according to the book type and Viewer mode.

`Set cover` changes the Library cover thumbnail.

| Item | Result |
| --- | --- |
| Set this page as cover | Use the current page; in a spread, use the page on the clicked side |
| Set this spread as cover | Use the two displayed pages in their left/right order; enabled only when two pages are actually displayed as a spread |
| Reset cover setting | Restore the default first image |

ZIP/CBZ, RAR/CBR, 7z/CB7, EPUB image books, and image folders (DIR) are supported in Library-connected / Snapshot Viewers. Standalone, Detached, and CLI Viewers do not show the cover-settings menu. The setting is saved per book without modifying the original archive or image files.

### Reading direction

Right-to-left and Left-to-right control the page-turn direction.

The priority is:

* Per-book setting
* Global default if the book has no override

This setting also affects the left and right keys, the progress bar, and the previous/next book cards.

### Quality

| Mode | Meaning |
| --- | --- |
| Speed | Prioritizes generation speed. |
| Balanced | Balances speed and image quality for normal use. |
| High Quality | Uses high-quality processing for the actual display size. |
| Original | Preserves the source resolution within safe limits. |

With Original, loading time, RAM usage, and GPU memory usage may increase. Fewer pages may fit in the cache.

Animation images do not use some of the quality processing.

### Language

You can switch between English and Japanese.

On the first launch, when no application settings file exists, the app uses the operating system's display language: Japanese for `ja` and English for other languages or when the display language cannot be read. It initializes the default reading direction to right-to-left for Japanese and left-to-right otherwise, then saves both values in the application settings.

After initialization, UI language and default reading direction are independent settings. Changing the operating system language or UI language does not change the saved reading direction. Per-book direction overrides and EPUB/Kindle text reading direction keep their existing behavior.

Changes take effect immediately.

---

## CUI (command line)

### Open a book

```cmd
cbz-viewer.exe "C:\path\to\sample.cbz"
```

### Open a folder of images

```cmd
cbz-viewer.exe "C:\path\to\books"
```

### Open an image file

```cmd
cbz-viewer.exe "C:\path\to\page01.jpg"
```

When you open a single supported image file, CBZ Viewer opens the parent folder as a book and starts from that image.

### Multiple instances

You can run multiple Viewer windows at the same time.

The window title shows the file name of the current book.

---

## Supported formats

### Book

* CBZ
* ZIP
* RAR
* CBR
* 7z
* CB7
* EPUB image books

### Image

* JPEG
* PNG (static / APNG, .png)
* WebP (static / animated)
* AVIF (.avif / .avifs)
* JPEG XL (static only, `.jxl`)
* BMP
* TIFF
* GIF (static / animated)
