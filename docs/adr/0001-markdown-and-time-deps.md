# Markdown rendering + local-time deps for the Detail panel

The Detail panel renders bead bodies (description, notes, comments) and dates.
We added `pulldown-cmark` (CommonMark parse → styled terminal lines) and
`chrono` (UTC → user-local time, 12-hour AM/PM) — the first two real
dependencies in a repo that otherwise maintains a self-imposed zero-dep ethos
(the clipboard shim, base64, argv-based CLI calls all exist to avoid crates).
We deliberately accepted the deps: the markdown we render is user-authored and
varied (the `wayfinder:*` docs are long-form), so hand-rolling a markdown
parser is a correctness trap we don't want to own; the zero-dep quote in the
code is about avoiding *heavy/transitive* deps, and pulling exactly these two
small, safe, widely-used crates is cheaper than maintaining our own. Swapping
them later (e.g. `comrak` for pulldown-cmark, `jiff` for chrono) is a one-file
change, so this is not a hard lock-in.