//! Key and mouse dispatch. Keeps the keymap in one place; App holds the logic.

use crate::app::App;
use crate::input::InputKind;
use crate::model::{Context, Focus, Surface};
use ratatui::crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

/// The status-bar footer for the current surface: the 5-8 keys valid right
/// now in the current context/display mode. Keys that are inert in the current
/// surface are omitted entirely (never greyed out) — Shift+K lists only where
/// the Board can toggle List⇄Kanban, Space/L only in the Frontier, h/l only
/// where a horizontal axis exists (Kanban columns, Frontier map folds). Each
/// surface's set is a literal, importance-ordered list — ordering is part of
/// what the footer says, so there is no shared baseline to factor out. The
/// footer switches with the display mode and the context.
pub fn footer_hints(app: &App) -> Vec<(&'static str, &'static str)> {
    match app.surface() {
        Surface::BoardKanban => vec![
            ("Tab", "focus"),
            ("j/k", "move"),
            ("h/l", "columns"),
            ("Shift+K", "back to list"),
            ("Enter", "detail"),
            ("c", "claim"),
            ("?", "help"),
        ],
        Surface::BoardList => vec![
            ("Tab", "focus"),
            ("j/k", "move"),
            ("Shift+K", "kanban"),
            ("Enter", "detail"),
            ("c", "claim"),
            ("a", "new"),
            ("/", "filter"),
            ("?", "help"),
        ],
        Surface::Frontier => vec![
            ("Tab", "focus"),
            ("j/k", "move"),
            ("h/l", "fold"),
            ("Space/L", "launch"),
            ("Enter", "detail"),
            ("C", "done/blocked"),
            ("?", "help"),
        ],
        Surface::Maps => vec![
            ("Tab", "focus"),
            ("j/k", "move"),
            ("Enter", "detail"),
            ("/", "filter"),
            ("?", "help"),
        ],
    }
}

pub fn help_lines() -> Vec<(&'static str, &'static str)> {
    vec![
        ("Tab", "move focus: side stack ⇄ main board"),
        ("j k ↑ ↓", "move selection (side: context · main: row)"),
        ("h l ← →", "kanban: column · frontier: fold a map"),
        ("Shift+K", "board: toggle list ⇄ kanban"),
        ("1-9", "jump to status group N (Board only)"),
        ("[ ]", "jump to prev / next status group (Board only)"),
        ("Enter", "open detail"),
        ("f / ⏎", "detail modal: focus next linked bead / jump to it"),
        ("Space / L", "frontier: open the launch picker"),
        (
            "Enter · Ctrl+Enter",
            "in the launch picker: launch focused / keep the board (Esc cancels)",
        ),
        ("d", "toggle detail pane / modal"),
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
        ("/", "filter  (Esc clears it)"),
        ("g", "toggle scope repo ⇄ global"),
        ("C", "toggle closed (Board · Frontier: local done/blocked section)"),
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
                return; // the picker modal swallows row/context clicks
            }
            for (c, r) in app.hits.contexts.clone() {
                if hit(&r, ev.column, ev.row) {
                    app.set_context(c);
                    app.set_focus(Focus::Main);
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
            } else if app.show_detail {
                app.show_detail = false;
            }
        }
        KeyCode::Char('?') => app.show_help = true,

        KeyCode::Tab | KeyCode::BackTab => app.toggle_focus(),
        KeyCode::Char('j') | KeyCode::Down => app.nav_vert(1),
        KeyCode::Char('k') | KeyCode::Up => app.nav_vert(-1),
        KeyCode::Char('h') | KeyCode::Left => app.nav_horiz(-1),
        KeyCode::Char('l') | KeyCode::Right => app.nav_horiz(1),
        KeyCode::Home => app.nav_vert(i32::MIN / 2),
        KeyCode::Char('G') | KeyCode::End => app.nav_vert(i32::MAX / 2),

        KeyCode::Char(c @ '1'..='9') => {
            let n = (c as u8 - b'1') as usize;
            app.jump_group(n);
        }
        KeyCode::Char('[') => app.jump_group_rel(-1),
        KeyCode::Char(']') => app.jump_group_rel(1),

        KeyCode::Enter => {
            if app.focus == Focus::Side {
                // Enter on the side stack drops into that context's main view.
                app.set_focus(Focus::Main);
            } else {
                app.open_detail();
            }
        }
        KeyCode::Char('d') => app.toggle_detail(),

        // Shift+K toggles the Board display mode (List ⇄ Kanban).
        KeyCode::Char('K') => app.toggle_display(),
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

        KeyCode::Char('/') => app.open_input(InputKind::Filter),
        KeyCode::Char('g') => app.toggle_scope(),
        KeyCode::Char('C') => {
            if app.context == Context::Frontier {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use crate::model::{DisplayMode, Mode, Scope};

    fn app() -> App {
        App::base(Mode::Popup, Scope::Repo)
    }

    fn key_labels(a: &App) -> Vec<&'static str> {
        footer_hints(a).into_iter().map(|(k, _)| k).collect()
    }

    #[test]
    fn board_list_footer_omits_surface_inert_keys() {
        let mut a = app();
        a.context = Context::Board;
        a.display = DisplayMode::List;
        let keys = key_labels(&a);
        assert!(keys.contains(&"Shift+K"), "board can toggle List→Kanban");
        assert!(keys.contains(&"/"), "list filtering is live");
        assert!(!keys.contains(&"Space/L"), "launch is Frontier-only");
        assert!(!keys.contains(&"h/l"), "no horizontal axis in the list");
        assert!(!keys.contains(&"C"), "done/blocked is Frontier-only");
        assert!(
            (5..=8).contains(&footer_hints(&a).len()),
            "footer stays 5-8 keys, got {}",
            footer_hints(&a).len()
        );
    }

    #[test]
    fn board_kanban_footer_gains_the_horizontal_axis() {
        let mut a = app();
        a.context = Context::Board;
        a.display = DisplayMode::Kanban;
        let keys = key_labels(&a);
        assert!(keys.contains(&"h/l"), "kanban has a horizontal axis");
        assert!(keys.contains(&"Shift+K"), "still lists the way back to list");
        assert!(!keys.contains(&"Space/L"), "launch is Frontier-only");
        assert!((5..=8).contains(&footer_hints(&a).len()));
    }

    #[test]
    fn frontier_footer_lists_launch_and_fold_only_there() {
        let mut a = app();
        a.context = Context::Frontier;
        let keys = key_labels(&a);
        assert!(keys.contains(&"Space/L"), "frontier rows launch");
        assert!(keys.contains(&"h/l"), "frontier folds maps on h/l");
        assert!(keys.contains(&"C"), "done/blocked is a frontier key");
        assert!(!keys.contains(&"Shift+K"), "no List⇄Kanban in frontier");
        assert!(!keys.contains(&"a"), "new-bead key is board-scoped");
        assert!((5..=8).contains(&footer_hints(&a).len()));
    }

    #[test]
    fn maps_footer_stays_minimal_without_board_or_frontier_keys() {
        let mut a = app();
        a.context = Context::Maps;
        let keys = key_labels(&a);
        assert!(keys.contains(&"Enter") && keys.contains(&"/"));
        assert!(!keys.contains(&"Shift+K"), "no board display modes");
        assert!(!keys.contains(&"Space/L"), "no launch in the map index");
        assert!(!keys.contains(&"h/l"), "no horizontal axis in maps");
        assert!(!keys.contains(&"C"));
        assert!((5..=8).contains(&footer_hints(&a).len()));
    }

    #[test]
    fn footer_changes_when_the_display_mode_toggles() {
        let mut a = app();
        a.context = Context::Board;
        a.display = DisplayMode::List;
        let before = key_labels(&a);
        a.toggle_display();
        assert_eq!(a.display, DisplayMode::Kanban);
        let after = key_labels(&a);
        assert_ne!(before, after, "footer must follow the List⇄Kanban toggle");
        assert!(after.contains(&"h/l") && before.contains(&"/"));
    }

    #[test]
    fn footer_changes_when_the_context_changes() {
        let mut a = app();
        a.context = Context::Board;
        a.display = DisplayMode::List;
        let board = key_labels(&a);
        a.set_context(Context::Frontier);
        let frontier = key_labels(&a);
        assert_ne!(board, frontier, "footer must follow the context");
        assert!(frontier.contains(&"Space/L") && board.contains(&"Shift+K"));
    }

    #[test]
    fn status_bar_renders_the_current_surfaces_keys() {
        use ratatui::{backend::TestBackend, Terminal};
        let mut a = app();
        a.context = Context::Frontier;
        let mut term = Terminal::new(TestBackend::new(120, 14)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut a)).unwrap();
        let text: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("Space/L"), "frontier footer shows launch");
        assert!(text.contains("done/blocked"), "frontier footer shows its key");
        assert!(
            !text.contains("Shift+K"),
            "inert board keys are omitted, not greyed"
        );
    }
}
