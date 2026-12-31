needed-by: v0.2.0 (a person who opens a text file from Files)
decision: Open on a file in the Files app shows it in the Editor: the one new right Files gets, and only for a person's own key or click ("Yes, allow it", the owner, 2026-12-30)
---
Files queues one effect, `shell_edit {path}`, which is no registry row, so no script, no action of the AI's and no package can name it. It counts only from the image's own `files-window` (not an app Kai built, a package or an upload under that name), only when a key or a button in its window caused it, as `comphost` judges from the input itself, and only as the sole effect of that input. The shell checks the app, the mark and that the Files window is still in front before it reads or starts anything. The AI's press of Open through `ui_act` has no mark and does nothing. Its own `editor_open_file` keeps the tier it has.

What it does: one existing text file under `/home/user`, by a path the shell checks as the Editor does (no `..`, no space), is read with the Editor's own right. The Editor then gets the call `editor_open_file` makes, started if it was closed, and comes to the front if it takes the file. It refuses while it holds unsaved text, as it always has. Files learns `opened` or one sentence for the person, and nothing of the file.

There is no choice of app and no "open with". A name with a space is refused, because the Editor refuses it. Files up to 256 KiB pass the shell; one over the Editor's own limit still brings the Editor up, and its status row says why.
