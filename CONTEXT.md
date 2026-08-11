# herdr-beads

A beads (bd) issue tracker board for herdr terminals. Shows bd issues as a
side-stack shell of contexts (Board · Frontier · Maps), docked as a side panel
or floating popup.

## Language

### Issue model

**Bead**:
An issue tracked by the bd database. One bead is the row unit of every board
view and the subject of the Detail panel.
_Avoid_: issue, task, ticket

**Detail**:
The full record of one bead, enriched by `bd show`, shown via **Zoom**
(`z`/Enter). It renders a bead's header, markdown-rendered description and
notes, its dependency relationships, and its comments.
_Avoid_: detail view, info panel, modal

**Blocked by**:
The beads that block *this* bead — this bead's own `dependencies[]` whose
`#dependency-type` is `blocks` / `depends-on` / `hard`. (Dependency edges are
stored on the dependent: `bd dep add <blocked> <blocker>` puts the edge on the
`<blocked>` bead, pointing at `<blocker>`.) Shown in the Detail panel as the
"Blocked by" section.
_Avoid_: blockers, upstream

**Blocks**:
The beads that *this* bead blocks — `bd show`'s `dependents[]` list (full bead
objects whose `#dependency-type` is `blocks`). Shown in the Detail panel as
the "Blocks" section.
_Avoid_: dependents, downstream

**Parent**:
The bead this bead belongs to, carried on the `parent-child` dependency edge.
Shown in the Detail panel as the "Parent" section.
_Avoid_: epic, umbrella

### Board model

**Context**:
A navigation surface selectable from the side stack (Board, Frontier, Maps)
whose selection drives the large main view. Only one is active at a time.
_Avoid_: tab, mode, view

**Home screen**:
The default Board context — the status-grouped bead listing with foldable
group headings and a priority chip per row.
_Avoid_: list view, main board

**Display mode**:
How a Context renders its data. The Board context has a list display mode
(default) and a Kanban display mode (statuses as columns).
_Avoid_: view

**Zoom**:
Screen-mode view showing a single bead's Detail full-screen, reached with
`z`/Enter from a board row; the only place a bead's rich detail is shown.
_Avoid_: modal, detail view

### Detail-panel content

_Timestamps_: `created_at`, `updated_at`, `closed_at` are UTC; the Detail panel
renders them in the user's local timezone via `chrono::Local`, 12-hour with
AM/PM and a weekday (`Fri Aug 8 · 3:04 PM`).

**Markdown**: bd stores bead descriptions, notes, and comments as markdown;
the Detail panel renders them (via pulldown-cmark) rather than showing raw
text, so code blocks, lists, and emphasis are readable in-terminal.
**Rich open**: opening a Detail panel fetches the full `bd show` payload
(comments + dependents included) in one call and caches it per bead.