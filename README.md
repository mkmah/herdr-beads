# herdr-beads

[![ci](https://github.com/mkmah/herdr-beads/actions/workflows/ci.yml/badge.svg)](https://github.com/mkmah/herdr-beads/actions/workflows/ci.yml)
![Rust](https://img.shields.io/badge/rust-edition%202021-orange.svg)
![herdr 0.7+](https://img.shields.io/badge/herdr-0.7%2B-8a2be2)
![platforms: linux, macOS](https://img.shields.io/badge/platforms-linux%2C%20macOS-informational)
![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)

<p align="center">
  <a href="#quick-start">quick start</a> ·
  <a href="#features">features</a> ·
  <a href="#keys">keys</a> ·
  <a href="#keybindings">keybindings</a> ·
  <a href="#how-it-works">how it works</a> ·
  <a href="#configuration">configuration</a>
</p>

A [beads](https://github.com/steveyegge/beads) (`bd`) task board for [herdr](https://herdr.dev). Your `bd` issues as a **List** or a **Kanban**, with a side stack of contexts (Board · Frontier · Maps), docked as a narrow sidebar beside your agents or floating as a full-screen popup. One small Rust/ratatui binary: keyboard-first, mouse-optional, and transparent so your terminal shows through.

`bd` is where the work lives; herdr-beads is the window onto it. Cards are `bd` issues, columns are `bd` statuses, and every edit runs a `bd` command. The board never invents its own store.

## Quick start

**Prerequisites.** You need all three on your `PATH`:

- [**herdr**](https://herdr.dev) **0.7.0+** (0.7.5+ recommended — loads the plugin in every session automatically)
- a **Rust toolchain** (the plugin builds from source on install)
- [**`bd`**](https://github.com/steveyegge/beads) **(beads)**, with at least one repo that already has a `.beads/` database (`bd` tracks issues per-repo). Run `bd list` in your project to confirm there are issues to show.

**1. Install the plugin.**

```bash
herdr plugin install mkmah/herdr-beads
```

Plugins load at server start, so restart your herdr server afterward (a `herdr server live-handoff`, then reattach). On 0.7.5+ it is then available in every session.

**2. Bind the two surfaces** in `~/.config/herdr/config.toml` (the herdr prefix is `ctrl+b`) — see [Keybindings](#keybindings) for the full block:

```toml
[[keys.command]]
key = "prefix+shift+b"          # toggle the docked beads sidebar
type = "plugin_action"
command = "herdr-beads.open-dock"
```

**3. Open it.** Press your toggle key, or run **Beads: toggle dock** / **Beads: open floating board** from herdr's command palette. You'll land on the **Board** — your `bd` issues grouped under status headings (open, in progress, blocked, …), one bead per row with a priority chip and a type glyph.

**4. Try the keys.** `j`/`k` move, `z` (or `Enter`) zooms a bead's full detail, `c` opens the action menu, `?` lists every key. That's enough to drive the whole board.

**Sanity check (no herdr needed).** The bd bridge is fully testable headless — point the binary at any beads repo:

```bash
cargo test                                                       # unit tests
cd /path/to/a/repo/with/beads
/path/to/herdr-beads/target/release/herdr-beads --selftest       # prints the board · frontier · maps
```

## Features

- **One shell, three contexts** — a persistent left side-stack selects the active surface:
  - **Board** (the home screen): status-grouped list with foldable group headings and a priority chip per row, or **Kanban** columns (a display mode of the same board, toggled with `Shift+K`).
  - **Frontier**: the wayfinder index — maps, their ready children, other ready work, and a folded done/blocked section.
  - **Maps**: the wayfinder map epics.
- **Zoom replaces the modal** (`z` or `Enter`): a bead's full Detail — description, notes, dependencies, comments — fills the whole screen. `z`/`Esc` returns to the exact scroll position you left. No stacked modal, no detail pane.
- **Two surfaces from the same binary**, each a single toggle key:
  - **Docked sidebar**: pinned to the left of the tab, narrowed to a sidebar column.
  - **Floating popup**: a wide, full board over your layout.
- **Two action doors, no per-key actions**: every bead edit goes through the centered `c` action menu or the `:` command bar (`:claim`, `:close <reason>`, `:priority 0-4`, `:status <s>`, `:note`, `:comment`, `:create`, `:edit`, `:launch [<id>]`).
- **Create & edit from the doors**: `:create` / `:edit` or the `c` menu opens a compact centered form (Type, Priority, Title, Description, Assignee, Parent epic, Labels, and a start-in-backlog toggle) that keeps the board visible.
- **Types at a glance**: each row carries a type tag (epic, bug `B`, feature `F`, chore `C`, spike `S`, story `Y`, decision `D`, task), colored so epics stand out.
- **Wayfinder launch**: from a Frontier or Maps row, `Space`/`L` (or the `c` menu / `:launch`) opens a launch picker that hands a `/wayfinder <id>` or `/implement <id>` prompt to a new agent tab or pane.
- **Repo-scoped automatically**: the board reads the `bd` database of the herdr window's project. `g` flips to `--global` if you run a shared-server bd database.
- **Transparent**: no solid background. Your terminal theme, image, or blur shows through. Selection and the active context keep an accent for legibility.
- **Mouse-optional**: click the side-stack contexts, click a card or row, scroll. Everything also has a key.

## Keys

Mouse works everywhere; every action also has a key. The footer always shows the 5–8 keys valid in the current context; `?` opens the full list.

**Everywhere**

| Key | Action |
| --- | --- |
| `Tab` | move focus: side stack ⇄ main board |
| `j` `k` `↑` `↓` | move selection (side: context · main: row) |
| `z` / `Enter` | zoom a bead's full Detail (`z` / `Esc` back) |
| `c` | centered action menu on the selected bead |
| `:` | command bar — `:claim` · `:close <reason>` · `:priority 0-4` · `:status <s>` · `:note` · `:comment` · `:create` · `:edit` · `:launch [<id>]` |
| `/` | filter (`Esc` clears it) |
| `g` | toggle scope repo ⇄ global |
| `r` | refresh from `bd` |
| `?` | key help overlay |
| `q` | quit (`Esc` only backs out a layer, never quits) |

**Board**

| Key | Action |
| --- | --- |
| `Shift+K` | toggle list ⇄ kanban |
| `h` `l` `←` `→` | kanban: move selection across columns |
| `1`–`9` `[` `]` | jump to status group N / prev · next |
| `F` | focus: show only this status group |
| `C` | show or hide closed beads |

**Frontier**

| Key | Action |
| --- | --- |
| `h` `l` `←` `→` | fold / unfold the selected map's children |
| `Space` / `L` | launch the selected row (map → wayfinder, else implement) |
| `C` | toggle the done/blocked fold |

**Maps**

| Key | Action |
| --- | --- |
| `Space` / `L` | launch the selected map |

**Zoom (full-screen Detail)**

| Key | Action |
| --- | --- |
| `j` `k` `↑` `↓` `PgUp` `PgDn` | scroll the detail |
| `f` | focus the next linked bead (Parent / Blocked by / Blocks) |
| `Enter` | jump to the focused linked bead (or engage focus) |
| `y` | copy the shown bead's id |

## Local development

Clone and link it instead of installing from the registry:

```bash
git clone https://github.com/mkmah/herdr-beads
cd herdr-beads
herdr plugin link .
```

## Keybindings

Bind the two surfaces in `~/.config/herdr/config.toml` (the herdr prefix is `ctrl+b`):

```toml
[[keys.command]]
key = "prefix+shift+b"          # toggle the docked beads sidebar
type = "plugin_action"
command = "herdr-beads.open-dock"

[[keys.command]]
key = "prefix+shift+k"          # toggle the floating beads board
type = "plugin_action"
command = "herdr-beads.open-board"
```

Both keys toggle: press to open, press again to close. The floating popup is session-modal, so while it is focused it grabs all keys. Dismiss it with `q` (the only quit key; `Esc` only backs out of a layer and never quits); the toggle key also closes it from any other pane.

The plugin also exposes its actions in herdr's command palette: **Beads: toggle dock**, **Beads: open floating board**, and **Beads: redeploy panes** (closes every beads pane so they respawn on a fresh build).

## How it works

- **bd bridge.** Every read (`bd list`, `bd ready`, `bd show`) and write (`bd update --status`, `--claim`, `bd close -r`, `bd priority`, `bd note`, `bd comment`, `bd create`) is a subprocess call built as an argv vector, never a shell string, so titles, notes, and reasons cannot be shell-injected. Writes are local; syncing (`bd dolt push`) stays your deliberate step.
- **Repo resolution.** herdr runs the pane in the plugin's directory, so the binary asks herdr (`HERDR_WORKSPACE_ID` plus `herdr pane list`) for the focused pane's working directory and runs `bd` there. The board scopes to the project the window is on, with no configuration.
- **Columns are statuses.** The board's groups and columns are `bd`'s statuses (`open`, `in_progress`, `blocked`, `deferred`, `closed`, `pinned`, `hooked`, plus any custom ones). Closed is hidden until you press `C`.
- **In-process contexts.** Board, Frontier, and Maps are three renderers over one selection, kept by bead id, so the selection survives context switches and reloads.

### Data model

| Board | bd |
| --- | --- |
| Column or group | issue **status** |
| Card | a `bd` issue (`bd list`, `bd ready`) |
| Retag a status | `bd update <id> --status <s>` (`:status` / `c` menu) |
| Claim, close, priority | `bd update --claim`, `bd close -r`, `bd priority` |
| Note, comment | `bd note`, `bd comment` |
| New bead (epic parent, labels, and more) | `bd create -t ... -p ... --parent ... -l ...` |

## Configuration

- **Keybindings** live in `~/.config/herdr/config.toml` (see above).
- **Scope**: `g` toggles between the window's repo `.beads` and `bd --global`. Global requires a bd shared-server database (`BEADS_DOLT_SHARED_SERVER=1`); without one the board says so and stays on repo scope.
- **Theme**: a fixed Catppuccin-Macchiato accent palette on a transparent background, so it blends with any terminal theme.

## Uninstall

```bash
herdr plugin uninstall herdr-beads
```

## License

[MIT](LICENSE).
