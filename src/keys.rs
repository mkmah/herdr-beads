//! Key and mouse dispatch. Keeps the keymap in one place; App holds the logic.

use crate::app::App;
use crate::input::InputKind;
use crate::model::View;
use ratatui::crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

pub fn help_lines() -> Vec<(&'static str, &'static str)> {
    vec![
        ("K / Tab", "cycle view (List / Table / Kanban / Frontier)"),
        ("j k ↑ ↓", "move selection"),
        (
            "h l ← →",
            "kanban: column · list: collapse/expand · frontier: fold map's children",
        ),
        ("1-9", "jump to status group N (not in Frontier)"),
        ("[ ]", "jump to prev / next status group (not in Frontier)"),
        ("Enter", "open detail"),
        ("f / ⏎", "detail modal: focus next linked bead / jump to it"),
        ("Space / L", "frontier: open the launch picker"),
        (
            "Enter · Ctrl+Enter",
            "in the launch picker: launch focused / keep the board (Esc cancels)",
        ),
        ("d", "toggle detail pane / modal"),
        ("v", "move mode: then h/l retags status"),
        ("c", "claim (in_progress + assign you)"),
        ("x", "close (prompts for reason)"),
        ("p", "set priority (0-4)"),
        ("n", "add note (bd note)"),
        ("m", "add comment (bd comment)"),
        (
            "a",
            "new bead form (Tab: field · ←→: type/priority · Enter: create)",
        ),
        ("e", "edit selected bead (reopens the form)"),
        ("s", "set status (then pick 1-9)"),
        ("(in Detail modal)", "c/x/p/s/n/m/e act on the shown bead"),
        ("F", "focus: show only this status group"),
        ("o", "table: cycle sort (status/priority/changed)"),
        ("/", "filter  (Esc clears it)"),
        ("g", "toggle scope repo ⇄ global"),
        ("C", "toggle closed (Frontier: local done/blocked section)"),
        ("r", "refresh from bd"),
        ("f", "zoom pane fullscreen (toggle)"),
        ("? ", "this help"),
        ("q", "quit"),
        ("Esc", "back out a layer (never quits)"),
    ]
}

pub(crate) fn hit(r: &Rect, col: u16, row: u16) -> bool {
    col >= r.x
        && col < r.x.saturating_add(r.width)
        && row >= r.y
        && row < r.y.saturating_add(r.height)
}

pub fn handle_mouse(app: &mut App, ev: MouseEvent) {
    match ev.kind {
        MouseEventKind::Down(MouseButton::Left) => {
            if app.detail_modal {
                // The Detail modal owns the screen: clicks on the board behind
                // it are swallowed, but its own interactive bits respond — the
                // [copy] chip and the linked-bead rows (Parent / Blocked by /
                // Blocks).
                if let Some(r) = app.hits.detail_copy {
                    if hit(&r, ev.column, ev.row) {
                        app.copy_detail_id();
                        return;
                    }
                }
                for (id, r) in app.hits.detail_links.clone() {
                    if hit(&r, ev.column, ev.row) {
                        app.jump_to_link(id);
                        return;
                    }
                }
                return;
            }
            if app.launch_picker.is_some() {
                // The picker modal swallows row/tab clicks, but its own
                // interactive bits respond: [Copy], the surface chips, and the
                // agent dropdown (toggle ▾, then pick an option).
                if let Some(r) = app.hits.copy_button {
                    if hit(&r, ev.column, ev.row) {
                        app.copy_launch_command();
                        return;
                    }
                }
                if let Some(p) = app.launch_picker.as_mut() {
                    let opts = app.config.agent.options.len();
                    for (agent, r) in app.hits.agent_options.clone() {
                        if hit(&r, ev.column, ev.row) {
                            p.pick_agent(opts, agent);
                            return;
                        }
                    }
                    for (surface, r) in app.hits.surface_chips.clone() {
                        if hit(&r, ev.column, ev.row) {
                            p.surface = surface;
                            return;
                        }
                    }
                    if app.hits.agent_popover_toggle.is_some() {
                        if let Some(r) = app.hits.agent_popover_toggle {
                            if hit(&r, ev.column, ev.row) {
                                p.toggle_agent_popover();
                                return;
                            }
                        }
                    }
                }
                return; // the picker modal swallows row/tab clicks
            }
            for (v, r) in app.hits.tabs.clone() {
                if hit(&r, ev.column, ev.row) {
                    app.set_view(v);
                    return;
                }
            }
            for (id, r) in app.hits.rows.clone() {
                if hit(&r, ev.column, ev.row) {
                    app.select(id);
                    return;
                }
            }
        }
        MouseEventKind::ScrollDown => app.wheel_detail(1, ev.column, ev.row),
        MouseEventKind::ScrollUp => app.wheel_detail(-1, ev.column, ev.row),
        _ => {}
    }
}

pub fn handle_key(app: &mut App, key: KeyEvent) {
    // 1) Text prompt swallows everything.
    if let Some(inp) = app.input.as_mut() {
        match key.code {
            KeyCode::Enter => app.submit_input(),
            KeyCode::Esc => {
                app.input = None;
            }
            KeyCode::Backspace => inp.backspace(),
            KeyCode::Char(c) => inp.push(c),
            _ => {}
        }
        return;
    }

    // 1b) Create form.
    if let Some(f) = app.create_form.as_mut() {
        match key.code {
            KeyCode::Esc => app.create_form = None,
            KeyCode::Enter => app.submit_create_form(),
            KeyCode::Tab | KeyCode::Down => f.next_field(),
            KeyCode::BackTab | KeyCode::Up => f.prev_field(),
            KeyCode::Left => f.left(),
            KeyCode::Right => f.right(),
            KeyCode::Backspace => f.backspace(),
            KeyCode::Char(c) => f.input_char(c),
            _ => {}
        }
        return;
    }

    // 1c) Launch picker modal.
    if app.launch_picker.is_some() {
        // Esc first closes an open agent dropdown; a second Esc cancels.
        if key.code == KeyCode::Esc {
            if app.launch_picker.as_ref().is_some_and(|p| p.agent_popover) {
                if let Some(p) = app.launch_picker.as_mut() {
                    p.agent_popover = false;
                }
                return;
            }
            app.cancel_launch_picker();
            return;
        }
        match key.code {
            // Enter submits focused; Ctrl+Enter launches keep-focus (Shift+Enter
            // is unreliable across terminals, so keep-focus is Control-based).
            KeyCode::Enter => {
                let focus = !key
                    .modifiers
                    .contains(ratatui::crossterm::event::KeyModifiers::CONTROL);
                app.submit_launch_picker(focus);
            }
            KeyCode::Tab | KeyCode::Down => {
                if let Some(p) = app.launch_picker.as_mut() {
                    p.next_field();
                }
            }
            KeyCode::BackTab | KeyCode::Up => {
                if let Some(p) = app.launch_picker.as_mut() {
                    p.prev_field();
                }
            }
            KeyCode::Left => {
                if let Some(p) = app.launch_picker.as_mut() {
                    p.cycle(&app.config, -1);
                }
            }
            KeyCode::Right => {
                if let Some(p) = app.launch_picker.as_mut() {
                    p.cycle(&app.config, 1);
                }
            }
            KeyCode::Char('y') => app.copy_launch_command(),
            _ => {}
        }
        return;
    }

    // 1d) Status picker: a digit sets the selected bead's status; anything else
    // cancels. Placed ABOVE the Detail modal so an `s` pressed inside the modal
    // (which arms status_pick) captures the next digit before the modal swallows
    // it — the picker is a sub-overlay that stacks over the modal (eeo.8).
    if app.status_pick {
        match key.code {
            KeyCode::Char(c @ '1'..='9') => app.pick_status((c as u8 - b'1') as usize),
            _ => app.status_pick = false,
        }
        return;
    }

    // 1e) Detail modal: while open it owns the nav keys — j/k, ↑/↓, PgUp/PgDn,
    // Home/End scroll it, Esc closes it, q quits, y/[copy] copy the id, f cycles
    // keyboard focus among the linked beads (Parent / Blocked by / Blocks), and
    // Enter jumps to the focused link (or engages focus on the first link if
    // none is focused yet). The action keys c/x/p/s/n/m/e act on the shown bead
    // (eeo.8): each opens its sub-overlay (input prompt / status picker / edit
    // form) which stacks above the modal, and whose Esc returns to the still-open
    // modal. Only the modal's own Esc closes it. Every other board-scoped key
    // (h/l, 1-9, [], K/Tab, v, o, g, F, /, r, a, d, ...) falls through inert so
    // the board never moves behind the modal. The keyboard scheme is chosen in
    // herdr-beads-eeo.10: f/Enter are US18-safe (Tab/K are banned) and
    // collision-free with the eeo.8 action keys. Scroll keys (or f) clear the
    // focus ring without closing.
    if app.detail_modal {
        match key.code {
            KeyCode::Char('q') => app.should_quit = true,
            KeyCode::Esc => app.close_detail(),
            KeyCode::Char('j') | KeyCode::Down => app.scroll_modal(1),
            KeyCode::Char('k') | KeyCode::Up => app.scroll_modal(-1),
            KeyCode::PageDown => app.scroll_modal_pg(1),
            KeyCode::PageUp => app.scroll_modal_pg(-1),
            KeyCode::Home => app.scroll_modal_top(),
            KeyCode::End => app.scroll_modal_end(),
            KeyCode::Char('y') => app.copy_detail_id(),
            KeyCode::Char('f') => app.focus_next_link(),
            KeyCode::Enter => {
                if app.detail_link_focus.is_some() {
                    app.activate_focused_link();
                } else {
                    // Engage focus on the first link so a double-Enter jumps to
                    // it (the common single-link case) without a separate key.
                    app.focus_next_link();
                }
            }
            // ---- action keys (eeo.8): act on the shown bead, keep modal open ----
            KeyCode::Char('c') => app.claim_selected(),
            KeyCode::Char('x') => app.open_bead_input(InputKind::CloseReason),
            KeyCode::Char('p') => app.open_bead_input(InputKind::Priority),
            KeyCode::Char('n') => app.open_bead_input(InputKind::Note),
            KeyCode::Char('m') => app.open_bead_input(InputKind::Comment),
            KeyCode::Char('s') => {
                if app.selected.is_some() {
                    app.status_pick = true;
                }
            }
            KeyCode::Char('e') => app.open_edit_form(),
            _ => {}
        }
        return;
    }

    // 2) Help overlay: any key closes it.
    if app.show_help {
        app.show_help = false;
        return;
    }

    let sel = app.selected.clone();

    match key.code {
        // While a launch is in flight, quitting would kill the background
        // thread mid-send and the prompt would be dropped from the new
        // tab/pane. Block q until the send lands (a focused launch closes the
        // board itself once it queues).
        KeyCode::Char('q') if app.launch_pending.is_some() => {
            app.status_msg =
                "launch in flight — wait for it to queue, then it closes itself".into();
        }
        KeyCode::Char('q') => app.should_quit = true,
        KeyCode::Esc => {
            // Esc never quits (use q) - it only backs out of a layer.
            // (The Detail modal's Esc is handled by the modal branch above.)
            if !app.filter.is_empty() {
                app.clear_filter();
            } else if app.move_mode {
                app.move_mode = false;
            } else if app.show_detail {
                app.show_detail = false;
            }
        }
        KeyCode::Char('?') => app.show_help = true,

        KeyCode::Char('K') | KeyCode::Tab => {
            let v = app.view.next();
            app.set_view(v);
        }
        KeyCode::BackTab => {
            let v = app.view.prev();
            app.set_view(v);
        }

        KeyCode::Char('j') | KeyCode::Down => app.nav_vert(1),
        KeyCode::Char('k') | KeyCode::Up => app.nav_vert(-1),
        KeyCode::Char('h') | KeyCode::Left => {
            if app.move_mode {
                app.retag(-1);
            } else {
                app.nav_horiz(-1);
            }
        }
        KeyCode::Char('l') | KeyCode::Right => {
            if app.move_mode {
                app.retag(1);
            } else {
                app.nav_horiz(1);
            }
        }
        KeyCode::Home => app.nav_vert(i32::MIN / 2),
        KeyCode::Char('G') | KeyCode::End => app.nav_vert(i32::MAX / 2),

        KeyCode::Char(c @ '1'..='9') => {
            let n = (c as u8 - b'1') as usize;
            app.jump_group(n);
        }
        KeyCode::Char('[') => app.jump_group_rel(-1),
        KeyCode::Char(']') => app.jump_group_rel(1),

        KeyCode::Enter => app.open_detail(),
        KeyCode::Char('d') => app.toggle_detail(),

        KeyCode::Char('v') => app.move_mode = !app.move_mode,
        KeyCode::Char('c') => app.claim_selected(),
        KeyCode::Char('x') => {
            if let Some(id) = sel {
                app.open_input(InputKind::CloseReason(id));
            }
        }
        KeyCode::Char('n') => {
            if let Some(id) = sel {
                app.open_input(InputKind::Note(id));
            }
        }
        KeyCode::Char('m') => {
            if let Some(id) = sel {
                app.open_input(InputKind::Comment(id));
            }
        }
        KeyCode::Char('p') => {
            if let Some(id) = sel {
                app.open_input(InputKind::Priority(id));
            }
        }
        KeyCode::Char('a') => app.open_create_form(),
        KeyCode::Char('e') => app.open_edit_form(),
        KeyCode::Char('s') => {
            if app.selected.is_some() {
                app.status_pick = true;
            }
        }
        KeyCode::Char('F') => app.focus_status(),
        KeyCode::Char('o') => {
            if app.view == View::Table {
                app.sort = app.sort.next();
                app.status_msg = format!("sort: {}", app.sort.label());
            }
        }

        KeyCode::Char('/') => app.open_input(InputKind::Filter),
        KeyCode::Char('g') => app.toggle_scope(),
        KeyCode::Char('C') => {
            if app.view == View::Frontier {
                // Frontier-local done/blocked section; never the global toggle.
                app.toggle_frontier_done();
            } else {
                app.toggle_closed();
            }
        }
        KeyCode::Char('r') => app.reload(),
        KeyCode::Char('f') => app.toggle_zoom(),
        KeyCode::Char(' ') => app.open_launch_picker(),
        KeyCode::Char('L') => app.open_launch_picker(),
        _ => {}
    }
}
