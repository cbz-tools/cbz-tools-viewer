# CBZ Viewer Danger Zone Recovery

Danger Zone lets you raise cache and worker limits beyond the normal safe range.
If those values prevent the app from starting, restore the safe defaults below.

## Settings file

`%LOCALAPPDATA%\cbz-viewer\settings.json`

On a typical Windows system, this is:

`C:\Users\<UserName>\AppData\Local\cbz-viewer\settings.json`

This procedure changes only the CBZ Viewer settings file shown above.

CBZ Viewer loads recognized settings individually. Unknown fields are ignored,
and missing or invalid fields use their defaults; invalid external-tool and web
search entries are skipped individually. A missing, malformed, unsupported, or
unreadable settings file is not rewritten during loading.

Normal saving accepts supported V1/V2 settings. If unknown or invalid data would
be discarded, CBZ Viewer first preserves the original bytes in a backup and
checks that the settings file has not changed. Saving stops if the backup fails
or the file changes. A supported file without discarded data is saved without a
backup; after a successful save, later saves do not create another backup for
the same data.

Malformed JSON, a missing or unsupported schema, and an invalid JSON root remain
blocked from normal saving. The Settings window offers explicit recovery for
those files after preserving the original bytes in a backup and then writes the
loaded settings in the current V2 format. An unreadable file cannot be saved or
recovered until it becomes readable. If the app cannot start or the file cannot
be edited, use the reset procedure below instead.

## If CBZ Viewer no longer starts

1. Quit CBZ Viewer.
2. Open `settings.json` in a text editor.
3. Lower the L1 cache, L2 cache, and background worker values.
4. Save the file and restart the app.

Safe values to restore:

L1 VRAM cache: 256 MiB
L2 BGRA8 cache: 256 MiB
Background workers: 2
Danger Zone: disabled

The values above are conservative recovery values.
Deleting or renaming `settings.json` recreates hardware-derived defaults for
CBZ Viewer.

## If you cannot edit the file

Delete or rename `settings.json` and start CBZ Viewer again.
The default settings will be recreated on the next launch.

Changing or deleting only `settings.json` does not remove per-book display
settings, history, thumbnails, or favorites.
