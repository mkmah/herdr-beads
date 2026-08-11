# TUI Layout Survey for herdr-beads

**Purpose:** Find layout patterns worth prototyping for the herdr-beads board, beyond the three already reviewed (openapi-tui, television, yozefu).

**Method:** Surveyed task managers, data browsers, system monitors, and file managers in the terminal, then distilled them into distinct *layout patterns* (not just apps) and ranked them by fit for herdr-beads.

**herdr-beads constraints (recap):**
- Board of beads grouped by status (open / in_progress / closed / …)
- Each bead: id, title, priority, status, type, assignee, labels, description, notes, comments, dependencies
- CRUD: create / edit / claim / close / set status / set priority / add note / add comment
- A Frontier mode: wayfinder maps → child tickets → other ready → folded done/blocked
- A launch flow: pick agent + surface, send `/wayfinder {id}` or `/implement {id}`
- Two surfaces: dock (split) and popup (floating)
- **Current pain:** too many modal layers; too many keys doing different things in different views

---

## TL;DR — Ranked recommendations

Three alternative patterns are worth prototyping, in priority order:

| # | Pattern | Source apps | Why it's worth a prototype | Difficulty |
|---|---------|-------------|----------------------------|------------|
| 1 | **Side-stack of contexts + large main + screen modes** | lazygit, lazydocker | Persistent context nav eliminates modal stacking; screen-mode zoom replaces "open detail in a modal." Most battle-tested pattern (lazygit: 81k★). | Medium |
| 2 | **Single scrollable board + bottom bar + inline expand** | csvlens, taskwarrior-tui | One surface, one set of keys — the most direct attack on "too many modal layers / too many key meanings." Detail unfolds in place. | Easy–Med |
| 3 | **Three-column drill-down (group → list → detail)** | ranger, joshuto, yazi | Adds the *grouping dimension* as a first-class column — fits a status-grouped board naturally. | Medium |

**Recommendation:** prototype **#1 and #2** first. They are the most different from each other and from yozefu, so they will surface the user's real preference quickly. Prototype #3 only if the user wants to keep a master-detail feel but with better group navigation.

---

## Pattern 1 — Side-stack of contexts + large main + screen modes

**Source apps:** [lazygit](https://github.com/jesseduffield/lazygit) (81k★, Go), [lazydocker](https://github.com/jesseduffield/lazydocker) (52k★, Go)

### Layout description

```
┌─────────────┬──────────────────────────────────┐
│ Board       │                                  │
│ Frontier  ▸ │       MAIN VIEW                  │
│ Search      │   (board / detail / diff)        │
│ ───────     │                                  │
│ Files       │                                  │
│ Stash       │                                  │
└─────────────┴──────────────────────────────────┘
<context-sensitive key hints>                [+/= zoom]
```

- **Left:** a vertical stack of "context" panels. Only one is active at a time; the active one's selection drives the main view. In lazygit these are Files / Branches / Commits / Stash.
- **Right (main):** a large, flexible area that renders whatever the active context needs — a list, a diff, a graph, a form. It is always one coherent thing, never a tiled grid.
- **Bottom:** a one-line bar showing context-sensitive key hints, doubling as a command/filter input (`/` filters the current list).
- **The key innovation — screen modes:** cycle between "half" (side + main both visible) and "full" (main fills the whole screen, side panels hidden). In lazygit, `+`/`_` cycle; the rich commit graph only renders in full mode because it needs the width. This is *not* a modal — it's a layout toggle.

Navigation is `<tab>`/`<hjkl>` to move focus between the side stack and the main view; within a panel, list navigation. Actions (commit, rebase, etc.) pop up as small centered menus, not full-screen overlays.

### Fit for herdr-beads: **High**

- The side-stack maps cleanly to the modes herdr needs: **Board**, **Frontier**, **Search**, **Maps**. No modal stacking — switching modes is just selecting a different side panel.
- The main view is free to be a status-grouped board, a single bead's detail, or a Frontier map, depending on context.
- **Screen-mode zoom directly replaces "open detail in a modal."** Selecting a bead and zooming fills the screen with its detail (description, notes, comments, deps); zooming back returns to the board at the same scroll position. This kills the modal-layer pain.
- CRUD actions become small centered menus (lazygit-style), consistent everywhere.
- The launch flow (`/implement {id}`) fits naturally as an action menu off the selected bead.
- Dock vs popup surfaces map to "half" vs "full" screen modes.

### Unique advantage over master-detail (yozefu)
Yozefu is a fixed two-zone list+detail. This pattern adds (a) a persistent **context navigator** so you never lose your place when switching between Board/Frontier/Search, and (b) **screen-mode zoom** so detail can be either a peek (half) or full-focus (full) without a modal stack. The main view is also more flexible — it isn't locked to "detail of selected row"; it can be a board, a graph, a form.

### Prototype difficulty: **Medium**
- Side stack = a `List` constrained to a narrow left column, with a selected-index for which context is active.
- Main view = a match on active context, rendering different widgets.
- Screen modes = two `Layout` variants toggled by a flag; re-render. The trickiest part is the smoothness of the zoom (preserve scroll position).
- Bottom hint bar = a `Paragraph` in a 1-line footer.

### References
- lazygit README & demo GIFs: https://github.com/jesseduffield/lazygit
- lazygit screen modes / keybindings: https://github.com/jesseduffield/lazygit/blob/master/docs/keybindings
- lazydocker (same author, same model, tabbed sub-views in the main panel): https://github.com/jesseduffield/lazydocker

---

## Pattern 2 — Single scrollable board + bottom bar + inline expand

**Source apps:** [csvlens](https://github.com/YS-L/csvlens) (3.9k★, ratatui), [taskwarrior-tui](https://github.com/kdheepak/taskwarrior-tui) (2.1k★, ratatui)

### Layout description

```
┌──────────────────────────────────────────────┐
│ ## open                                      │
│   ▸ #42  Fix launch flow           P=high    │
│   ▸ #41  Frontier grouping         P=med     │
│ ## in_progress                               │
│   ▾ #39  Redesign board layout    P=high     │
│       type: feature  assignee: me  labels:…  │
│       ──────────────────────────────────     │
│       Description: …                         │
│       Notes / Comments: …                    │
│   ▸ #38  …                                   │
│ ## closed (folded)                           │
└──────────────────────────────────────────────┘
status: 3 open  2 in_progress   / filter  : cmd
```

- **One continuous scrollable surface.** The whole UI is the board: beads grouped under status headings (`## open`, `## in_progress`, …), exactly like a `less`-style document. There are no separate panes.
- **Inline expand (accordion).** Selecting a bead *unfolds* its detail in place, pushing the rows below it down. Collapsing restores the compact row. You never leave your scroll position. This is the csvlens "the data IS the view" idea applied to a board.
- **A single bottom bar** is both status line and command input: `/` filters beads across all groups, `:cmd` runs a command, group headings can fold (`## closed` is folded by default).
- **Keys are always the same.** `j/k` move, `Enter` toggles expand, `/` filters, `:` commands. There are no view-modes, so no key ever means two things.

taskwarrior-tui uses a milder version of this: the task table is the dominant, always-present element with a live filter/context bar at the bottom and an overlay editor for input. csvlens pushes it further by making filtering/finding/selection-modes the entire interaction model with no separate editor view at all.

### Fit for herdr-beads: **High (and the best attack on the stated pain)**

- "Too many modal layers" → this pattern has *zero* modals. Detail is inline expand; editing a field is a one-line inline edit or a tiny centered input (like csvlens's `&` filter prompt), not a full overlay.
- "Too many keys doing different things in different views" → there is only one view, so there is only one key map. This is the strongest possible answer to that pain.
- Status grouping is literally document section headings — trivially natural. Folded groups (`## closed`) keep the board short; the Frontier "ready → children → folded done/blocked" structure maps to the same fold mechanism.
- The launch flow and CRUD live in the bottom `:` command bar (e.g. `:claim #42`, `:implement #39`) — a command-palette vibe without a separate palette UI.
- Popup surface = a focused overlay for big-text editing (description, comment); dock surface = the board itself.

### Unique advantage over master-detail (yozefu)
Master-detail splits list and detail into fixed panes, so the detail is always a side panel of limited width and you maintain two cursors (list + detail scroll). Here, **detail lives where the bead lives** — it gets the full width when expanded, and the board reflows around it. You keep a single cursor and a single mental model. There's also no "which pane am I in?" ambiguity, which is half the source of modal-layer fatigue.

### Prototype difficulty: **Easy–Medium**
- A single scrollable `List`-like custom widget where items are either "group headers," "compact rows," or "expanded blocks" of variable height.
- The variable-height inline expand is the only mildly novel piece; ratatui's `List` with a custom item renderer, or a hand-rolled scrollable paragraph, both work.
- Bottom bar = a 1-line `Paragraph` + a small input state machine for `/` and `:`.
- Folding groups = a render-time filter on which items to show.

### Caveat
- Inline expand competes for vertical space; on short terminals an expanded bead can push most of the board off-screen. The screen-mode zoom from Pattern 1 is a good fallback to combine here ("expand inline, or `z` to zoom full-screen").
- Bulk actions across many beads are slightly less obvious than in a fixed list+detail; rely on the `:` command bar + multi-select.

### References
- csvlens (single-surface + bottom bar + selection modes): https://github.com/YS-L/csvlens
- taskwarrior-tui (dominant list + context bar): https://github.com/kdheepak/taskwarrior-tui

---

## Pattern 3 — Three-column drill-down (group → list → detail)

**Source apps:** [ranger](https://github.com/ranger/ranger), [joshuto](https://github.com/kamiyaa/joshuto) (ratatui), [yazi](https://github.com/sxyazi/yazi) (ratatui)

### Layout description

```
┌─────────────┬──────────────────────┬──────────────────┐
│ open        │ #42  Fix launch flow │ #42 Fix launch…  │
│ in_progress │ #41  Frontier group  │ priority: high   │
│ closed      │ #40  …               │ status: open     │
│ ─────────   │ #39  Redesign board  │ type: feature    │
│ Frontier    │ #38  …               │ ─────────────    │
│  map: v1    │                      │ Description: …   │
│  map: v2    │                      │ Notes: …         │
│ ─────────   │                      │ Comments: …      │
│ Search      │                      │ Deps: #12 #18    │
└─────────────┴──────────────────────┴──────────────────┘
```

- **Left column:** the grouping dimension — status groups, Frontier maps, or a saved Search. Moving here re-filters the middle column.
- **Middle column:** the beads in the selected group. Moving here changes the right column.
- **Right column:** live preview/detail of the bead under the middle cursor. Always visible, always full bead.
- Descending "into" a group shifts the columns left (ranger's miller-columns feel); the rightmost column is always the focused item's detail.

### Fit for herdr-beads: **Medium–High**

- Maps very naturally onto "board grouped by status" — the group dimension is first-class and always visible, which fixed master-detail (yozefu) lacks.
- Frontier mode fits cleanly: left column = maps, middle = child tickets, right = detail.
- Detail is always on screen (good for beads with lots of metadata), which inline-expand (Pattern 2) cannot guarantee.
- **Downside:** three narrow columns can feel cramped for long markdown descriptions and comments; you'd often want to zoom the right column to full width. This is the same width problem master-detail has, just with one more column.

### Unique advantage over master-detail (yozefu)
Yozefu is two columns (list + detail); switching *which group* you're browsing typically means typing a filter or backing out. Here, **the group axis is a permanent, navigable column** — you move between "open," "in_progress," and a Frontier map with `h/l`, and the list/detail follow instantly. For a board whose primary structure *is* the grouping, this is a better fit than flat master-detail.

### Prototype difficulty: **Medium**
- Three `List`/`Paragraph` widgets in a horizontal `Layout` with fixed-ish constraints (e.g. `20%/40%/40%`).
- State: `selected_group`, `selected_bead` (per group, cached), derived `current_detail`.
- The "miller columns shift" animation is optional polish; a static three-pane version is the easy first cut.
- Combine with Pattern 1's screen-mode zoom to let the detail column go full-width on demand.

### References
- joshuto (ratatui, ranger-like): https://github.com/kamiyaa/joshuto
- yazi (ratatui, async file manager): https://yazi-rs.github.io
- ranger (the original miller-columns file manager): https://github.com/ranger/ranger

---

## Patterns considered but **not** recommended for the primary layout

These are useful as *techniques* to fold into one of the three above, but not as the primary board layout.

### Multi-panel with explicit focus-switching (rainfrog)
[rainfrog](https://github.com/achristmascarl/rainfrog) (5.3k★, ratatui) uses 5 named panels (menu / editor / results / history / favorites) you switch between with `Alt+1..5`. Each panel has its own keybindings (vim in the editor, table-nav in results). **This is close to the openapi-tui multi-pane model the user already rejected**, and it reintroduces "different keys in different panes." *Not recommended as primary.* Worth borrowing from: the inline SQL-completion and the clean `Alt+N` focus shortcuts could inspire a lighter version inside Pattern 1's main view.

### Zoomable widget grid (bottom / btop)
[bottom](https://github.com/ClementTsang/bottom) (13.9k★, ratatui) and btop lay out independent widgets in a grid and let you "expand" one to fill the screen. Good for *independent* data (CPU + memory + network), but a beads board's parts (list, detail, frontier) are *not* independent — they're tightly coupled by selection. A grid fights that coupling. **The zoom technique itself is worth stealing** (it's what Pattern 1's screen modes do), but the grid layout is not.

### Single-screen fuzzy finder (fzf / television)
Already rejected by the user. The fzf "list + preview + input" split is just a lightweight, ephemeral master-detail — fine as an *invoked* search surface (e.g. a `/`-triggered bead picker that returns to the board), not as the board itself.

### Command-palette-primary (VS Code Cmd+K / `:` mode)
Treating a command palette as the *only* interaction (minimal chrome, everything via `:`) is elegant but probably too minimal as a *primary* layout for a data-rich board — you still want to see beads grouped at a glance. **Strongly recommended as an augmentation** to Patterns 1 and 2: a `:` command bar for CRUD and launch (`:claim #42`, `:implement #39`, `:wayfinder map-v1`) dramatically cuts the number of keys to memorize and directly serves the launch flow.

---

## Techniques worth borrowing into any chosen pattern

These are small, composable ideas that showed up repeatedly across the survey and that directly address herdr's stated pains:

1. **Screen-mode zoom (lazygit `+`/`_`).** Let any selection expand to full-screen and back, preserving scroll. Replaces "open in modal." Highest-value single technique for killing modal layers.
2. **A persistent bottom command/filter bar (csvlens, taskwarrior-tui).** One bar, dual-purpose: status + `/filter` + `:command`. Gives you a command-palette feel and a home for the launch flow without extra UI.
3. **Context-sensitive key hints in the footer (lazygit, gitui).** Always shows the 5–8 keys that are valid *right now*. Directly mitigates "too many keys doing different things" — the user never has to remember; the bar tells them.
4. **Inline selection modes (csvlens `TAB` cycles row/col/cell).** Same keys, different target, no view change. If herdr ever needs to act on a field vs. a whole bead, this beats a separate "field editor" view.
5. **Foldable groups as first-class objects.** `## closed` folds away; Frontier's "done/blocked" folds away. Keeps a long board short without a separate filter step.
6. **`:` command palette for CRUD + launch.** `:claim`, `:close`, `:priority high`, `:implement #42`, `:wayfinder map-v1`. Removes a large class of dedicated keys and modes.

---

## What to prototype first

**Build two throwaway prototypes and compare:**

1. **Pattern 1 (lazygit-style side-stack + screen modes).** Tests whether a persistent context navigator + zoom-to-detail feels better than modals. This is the lower-risk, highly-proven option.
2. **Pattern 2 (csvlens-style single board + inline expand + `:` bar).** Tests the radical "one surface, one keymap" hypothesis. This is the one most likely to *eliminate* the modal-layer pain entirely, and it's the cheapest to rough out.

Build **Pattern 3 (three-column drill-down)** only if the user reacts to 1 and 2 with "I still want a persistent detail pane." It's the natural evolution of the yozefu master-detail they already like, with the grouping dimension promoted.

In all prototypes, include the bottom `:` command bar and the footer key-hints from day one — they're cheap and they're the features that most directly address the stated pains.
