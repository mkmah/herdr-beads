//! Key and mouse dispatch. Keeps the keymap in one place; App holds the logic.

use crate::app::App;
use crate::input::InputKind;
use crate::model::{Context, Focus, Surface};
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;

/// The status-bar footer for the current surface: the 5-9 keys valid right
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
            ("Shift+K", "list"),
            ("z", "zoom"),
            ("c", "actions"),
            (":", "cmd"),
            ("?", "help"),
        ],
        Surface::BoardList => vec![
            ("Tab", "focus"),
            ("j/k", "move"),
            ("Shift+K", "kanban"),
            ("z", "zoom"),
            ("c", "actions"),
            (":", "cmd"),
            ("/", "filter"),
            ("?", "help"),
        ],
        Surface::Frontier => vec![
            ("Tab", "focus"),
            ("j/k", "move"),
            ("h/l", "fold"),
            ("Space/L", "launch"),
            ("z", "zoom"),
            ("c", "actions"),
            (":", "cmd"),
            ("C", "done/blocked"),
        ],
        Surface::Maps => vec![
            ("Tab", "focus"),
            ("j/k", "move"),
            ("Space/L", "launch"),
            ("z", "zoom"),
            ("c", "actions"),
            (":", "cmd"),
            ("/", "filter"),
            ("?", "help"),
        ],
    }
}

/// The `?` help overlay: every key that works, grouped by the context it
/// belongs to. Mirrors the new shell — Board (List + Kanban), Frontier, Maps,
/// Zoom, and the shared overlays (launch picker, create/edit form, action
/// menu) — so the user never sees a key that does nothing. Section headers
/// are emitted as `(header, "")` pairs the renderer bolds.
pub fn help_lines() -> Vec<(&'static str, &'static str)> {
    vec![
        ("─ everywhere ─", ""),
        ("Tab", "move focus: side stack ⇄ main board"),
        ("j k ↑ ↓", "move selection (side: context · main: row)"),
        ("z / Enter", "zoom a bead's full Detail (z / Esc back)"),
        ("c", "centered action menu on the selected bead"),
        (
            ":",
            "command bar — :claim · :close <reason> · :priority 0-4 · :status <s> · :note · :comment · :create · :edit · :launch [<id>]",
        ),
        ("/", "filter  (Esc clears it)"),
        ("g", "toggle scope repo ⇄ global"),
        ("r", "refresh from bd"),
        ("? ", "this help"),
        ("q", "quit"),
        ("Esc", "back out a layer (never quits)"),
        ("─ board ─", ""),
        ("Shift+K", "toggle list ⇄ kanban"),
        ("h l ← →", "kanban: move selection across columns"),
        ("1-9  [ ]", "jump to status group N / prev · next"),
        ("F", "focus: show only this status group"),
        ("C", "show or hide closed beads"),
        ("─ frontier ─", ""),
        ("h l ← →", "fold / unfold the selected map's children"),
        ("Space / L", "launch the selected row (map → wayfinder, else implement)"),
        ("C", "toggle the done/blocked fold"),
        ("─ maps ─", ""),
        ("Space / L", "launch the selected map"),
        ("─ zoom (full-screen detail) ─", ""),
        ("j k ↑ ↓ PgUp PgDn", "scroll the detail"),
        ("f", "focus the next linked bead (Parent / Blocked by / Blocks)"),
        ("Enter", "jump to the focused linked bead (or engage focus)"),
        ("y", "copy the shown bead's id"),
        ("─ launch picker ─", ""),
        (
            "Enter · Ctrl+Enter",
            "launch focused (board closes) · launch keep-focus",
        ),
        ("Tab ↑↓ ←→", "move field / cycle agent · surface"),
        ("y", "copy the exact command text"),
        ("─ create & edit ─", ""),
        ("Tab ↑↓", "move between fields"),
        ("← →", "cycle Type · Priority · Parent epic"),
        ("Space", "toggle start-deferred"),
        ("Enter · Esc", "create/save · cancel"),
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
            if app.zoom.is_some() {
                // The Zoom view owns the screen: clicks on the board behind it
                // are swallowed, but its own interactive bits respond — the
                // `[copy]` chip and the linked-bead rows (Parent / Blocked by /
                // Blocks).
                if let Some(r) = app.hits.zoom_copy {
                    if hit(&r, ev.column, ev.row) {
                        app.copy_detail_id();
                        return;
                    }
                }
                for (id, r) in app.hits.zoom_links.clone() {
                    if hit(&r, ev.column, ev.row) {
                        app.jump_to_link(id);
                        return;
                    }
                }
                return;
            }
            // The action menu is keyboard-only: a click never moves the board
            // selection underneath it.
            if app.action_menu.is_some() {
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
        MouseEventKind::ScrollDown => {
            if app.create_form.is_some() {
                app.form_scroll_by(3);
            } else {
                app.wheel_detail(1, ev.column, ev.row);
            }
        }
        MouseEventKind::ScrollUp => {
            if app.create_form.is_some() {
                app.form_scroll_by(-3);
            } else {
                app.wheel_detail(-1, ev.column, ev.row);
            }
        }
        _ => {}
    }
}

pub fn handle_key(app: &mut App, key: KeyEvent) {
    // Any keypress clears the error toast early (it auto-dismisses on its own
    // after TOAST_SECS); the key is not eaten, it dispatches as usual below.
    app.dismiss_toast();

    // 1) Text prompt swallows everything. The `/` filter is realtime: every
    // keystroke re-applies it (see below), and it stays open until Esc — Enter
    // just keeps the bar up (the filter is already live).
    if let Some(inp) = app.input.as_mut() {
        match key.code {
            KeyCode::Enter => {
                if !matches!(inp.kind, InputKind::Filter) {
                    app.submit_input();
                }
            }
            KeyCode::Esc => {
                if matches!(inp.kind, InputKind::Filter) {
                    app.clear_filter();
                }
                app.input = None;
            }
            KeyCode::Backspace => inp.backspace(),
            KeyCode::Char(c) => inp.push(c),
            _ => {}
        }
        // The filter bar's buffer is the live filter: sync it to the board on
        // every edit so the board filters as you type, not on Enter.
        if let Some(inp) = app.input.as_ref() {
            if matches!(inp.kind, InputKind::Filter) {
                app.filter = inp.buffer.clone();
                app.ensure_selected();
            }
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
            KeyCode::PageDown => app.form_scroll_pg(1),
            KeyCode::PageUp => app.form_scroll_pg(-1),
            KeyCode::Home => app.form_scroll_top(),
            KeyCode::End => app.form_scroll_end(),
            KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.form_scroll_by(3)
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.form_scroll_by(-3)
            }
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

    // 1d) Centered action menu: j/k pick an action, Enter runs it, Esc closes.
    // `c` toggles (closes what it opened); `:` jumps straight to the command
    // bar. Every other key is swallowed so the board never moves underneath.
    if app.action_menu.is_some() {
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => app.menu_step(1),
            KeyCode::Char('k') | KeyCode::Up => app.menu_step(-1),
            KeyCode::Enter => app.run_menu_action(),
            KeyCode::Esc => app.close_action_menu(),
            KeyCode::Char('c') => app.close_action_menu(),
            KeyCode::Char(':') => {
                app.close_action_menu();
                app.open_input(InputKind::Command);
            }
            _ => {}
        }
        return;
    }

    // 1e) Zoom: the full-screen Detail owns the screen. z/Esc return to the
    // board; j/k ↑/↓ PgUp/PgDn Home/End scroll it, q quits, y copies the shown
    // id, f cycles keyboard focus among the linked beads (Parent / Blocked by /
    // Blocks), and Enter jumps to the focused link (or engages focus on the
    // first link if none is focused yet). The per-key bead actions are gone —
    // they live behind the doors (c menu / : bar) and the zoom swallows them.
    // Every other board-scoped key falls through inert so the board never
    // moves behind the zoom.
    if app.zoom.is_some() {
        match key.code {
            KeyCode::Char('q') => app.should_quit = true,
            KeyCode::Esc => app.close_zoom(),
            KeyCode::Char('z') => app.close_zoom(),
            KeyCode::Char('j') | KeyCode::Down => app.scroll_zoom(1),
            KeyCode::Char('k') | KeyCode::Up => app.scroll_zoom(-1),
            KeyCode::PageDown => app.scroll_zoom_pg(1),
            KeyCode::PageUp => app.scroll_zoom_pg(-1),
            KeyCode::Home => app.scroll_zoom_top(),
            KeyCode::End => app.scroll_zoom_end(),
            KeyCode::Char('y') => app.copy_detail_id(),
            KeyCode::Char('f') => app.focus_next_link(),
            KeyCode::Enter => {
                if app.zoom_link_focus.is_some() {
                    app.activate_focused_link();
                } else {
                    // Engage focus on the first link so a double-Enter jumps to
                    // it (the common single-link case) without a separate key.
                    app.focus_next_link();
                }
            }
            _ => {}
        }
        return;
    }

    // 2) Help overlay: any key closes it.
    if app.show_help {
        app.show_help = false;
        return;
    }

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
            // (The Zoom view's Esc is handled by the zoom branch above.)
            if !app.filter.is_empty() {
                app.clear_filter();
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
                // Enter on a selected bead zooms its full Detail.
                app.open_zoom();
            }
        }
        KeyCode::Char('z') => app.open_zoom(),

        // Shift+K toggles the Board display mode (List ⇄ Kanban).
        KeyCode::Char('K') => app.toggle_display(),

        // The action doors: `c` opens the centered action menu on the selected
        // bead, `:` opens the command bar. The per-key action dispatches
        // (c claim, x close, p priority, s status, n note, m comment, a create,
        // e edit) are gone — every action goes through the doors now.
        KeyCode::Char('c') => app.open_action_menu(),
        KeyCode::Char(':') => app.open_input(InputKind::Command),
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
        // Space/L is the launch shortcut on the surfaces that show maps and
        // frontier children (Frontier, Maps). Launchability itself is a row
        // property, so the c menu and the :wayfinder/:implement verbs still
        // fire on a map/child row in any context — this key just isn't bound
        // on the Board home screen.
        KeyCode::Char(' ') | KeyCode::Char('L') => {
            if matches!(app.context, Context::Frontier | Context::Maps) {
                app.open_launch_picker();
            }
        }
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

    fn key(c: KeyCode) -> KeyEvent {
        use ratatui::crossterm::event::KeyModifiers;
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn key_labels(a: &App) -> Vec<&'static str> {
        footer_hints(a).into_iter().map(|(k, _)| k).collect()
    }

    #[test]
    fn filter_applies_realtime_and_stays_open_until_esc() {
        use crate::bd::types::Bead;
        let mut a = app();
        a.beads = vec![
            Bead {
                id: "a".into(),
                title: "alpha bead".into(),
                status: "open".into(),
                ..Default::default()
            },
            Bead {
                id: "b".into(),
                title: "beta bead".into(),
                status: "open".into(),
                ..Default::default()
            },
        ];
        a.context = Context::Board;
        handle_key(&mut a, key(KeyCode::Char('/')));
        assert!(a.input.is_some(), "/ opens the filter bar");
        // Two keystrokes filter as you type — no Enter needed.
        handle_key(&mut a, key(KeyCode::Char('a')));
        handle_key(&mut a, key(KeyCode::Char('l')));
        assert_eq!(a.filter, "al", "the buffer is the live filter");
        let alpha = a.beads.iter().find(|b| b.id == "a").unwrap();
        let beta = a.beads.iter().find(|b| b.id == "b").unwrap();
        assert!(a.passes_filter(alpha), "alpha matches 'al'");
        assert!(!a.passes_filter(beta), "beta does not match 'al'");
        // Enter keeps the bar open: the filter is already live and editable.
        handle_key(&mut a, key(KeyCode::Enter));
        assert!(a.input.is_some(), "Enter keeps the filter bar open");
        assert_eq!(a.filter, "al");
        // Esc clears the active filter and closes the bar.
        handle_key(&mut a, key(KeyCode::Esc));
        assert!(a.input.is_none(), "Esc closes the bar");
        assert_eq!(a.filter, "", "Esc clears the filter");
    }

    #[test]
    fn board_list_footer_omits_surface_inert_keys() {
        let mut a = app();
        a.context = Context::Board;
        a.display = DisplayMode::List;
        let keys = key_labels(&a);
        assert!(keys.contains(&"Shift+K"), "board can toggle List→Kanban");
        assert!(!keys.contains(&"v"), "move mode is gone entirely");
        assert!(keys.contains(&"/"), "list filtering is live");
        assert!(!keys.contains(&"Space/L"), "Space/L is Frontier/Maps only");
        assert!(!keys.contains(&"h/l"), "no horizontal axis in the list");
        assert!(!keys.contains(&"C"), "done/blocked is Frontier-only");
        assert!(
            (5..=9).contains(&footer_hints(&a).len()),
            "footer stays 5-9 keys, got {}",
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
        assert!(
            keys.contains(&"Shift+K"),
            "still lists the way back to list"
        );
        assert!(!keys.contains(&"Space/L"), "Space/L is Frontier/Maps only");
        assert!((5..=9).contains(&footer_hints(&a).len()));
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
        assert!(!keys.contains(&"v"), "move mode is gone from every surface");
        assert!(
            !keys.contains(&"a"),
            "create is a door (:create / c menu), not a key"
        );
        assert!((5..=9).contains(&footer_hints(&a).len()));
    }

    #[test]
    fn maps_footer_stays_minimal_without_board_or_kanban_keys() {
        let mut a = app();
        a.context = Context::Maps;
        let keys = key_labels(&a);
        assert!(keys.contains(&"z") && keys.contains(&"/"));
        assert!(keys.contains(&"Space/L"), "maps launch the selected map");
        assert!(!keys.contains(&"Shift+K"), "no board display modes");
        assert!(!keys.contains(&"h/l"), "no horizontal axis in maps");
        assert!(!keys.contains(&"C"));
        assert!((5..=9).contains(&footer_hints(&a).len()));
    }

    #[test]
    fn space_key_launches_in_frontier_and_maps_but_not_board() {
        use crate::bd::types::Bead;
        // A ready map + its frontier child, with a closed bead in the fold.
        fn map_beads() -> Vec<Bead> {
            vec![
                Bead {
                    id: "map-1".into(),
                    title: "Map One".into(),
                    status: "open".into(),
                    issue_type: "epic".into(),
                    labels: vec!["wayfinder:map".into()],
                    ..Default::default()
                },
                Bead {
                    id: "m1".into(),
                    title: "Child One".into(),
                    status: "open".into(),
                    issue_type: "task".into(),
                    labels: vec!["wayfinder:map".into()],
                    dependencies: vec![crate::bd::types::Dependency {
                        depends_on_id: Some("map-1".into()),
                        edge_kind: Some("parent-child".into()),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            ]
        }
        // Space in Frontier on a map row opens the picker prefilled.
        let mut a = app();
        a.beads = map_beads();
        a.context = Context::Frontier;
        a.selected = Some("map-1".into());
        handle_key(&mut a, key(KeyCode::Char(' ')));
        let p = a.launch_picker.as_ref().expect("Space launches a map row");
        assert!(p.map_row);
        assert_eq!(p.command, "/wayfinder map-1");
        // Space in Maps on a map row opens the picker too.
        let mut a = app();
        a.beads = map_beads();
        a.context = Context::Maps;
        a.selected = Some("map-1".into());
        handle_key(&mut a, key(KeyCode::Char(' ')));
        assert_eq!(
            a.launch_picker.as_ref().map(|p| p.id.clone()),
            Some("map-1".into())
        );
        // L does the same.
        let mut a = app();
        a.beads = map_beads();
        a.context = Context::Frontier;
        a.selected = Some("m1".into());
        handle_key(&mut a, key(KeyCode::Char('L')));
        assert_eq!(
            a.launch_picker.as_ref().map(|p| p.map_row),
            Some(false),
            "L launches a frontier child as implement"
        );
        // Space on a standalone (other-ready) task launches it as implement.
        let mut a = app();
        a.beads = map_beads();
        a.beads.push(Bead {
            id: "solo".into(),
            title: "Solo task".into(),
            status: "open".into(),
            issue_type: "task".into(),
            ..Default::default()
        });
        a.context = Context::Frontier;
        a.selected = Some("solo".into());
        handle_key(&mut a, key(KeyCode::Char(' ')));
        let p = a
            .launch_picker
            .as_ref()
            .expect("Space launches a standalone task");
        assert!(!p.map_row);
        assert_eq!(p.command, "/implement solo");
        // Space in Board is inert (launch lives behind the c menu / : bar there).
        let mut a = app();
        a.beads = map_beads();
        a.context = Context::Board;
        a.selected = Some("map-1".into());
        handle_key(&mut a, key(KeyCode::Char(' ')));
        assert!(a.launch_picker.is_none(), "Space is not bound on the Board");
        // ...but the c menu still offers launch on that same Board map row.
        a.open_action_menu();
        assert!(
            crate::app::action_menu_items(&a)
                .iter()
                .any(|(l, _)| l == "Launch"),
            "the c menu offers launch on a Board map row"
        );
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
    fn footer_lists_the_action_doors_on_every_surface() {
        for context in [Context::Board, Context::Frontier, Context::Maps] {
            let mut a = app();
            a.context = context;
            let keys = key_labels(&a);
            assert!(
                keys.contains(&"c") && keys.contains(&":"),
                "{context:?} footer must list the c menu and : bar, got {keys:?}"
            );
        }
        // The doors replace the per-key action verbs in the help, not just the
        // footer: claim/close/priority/status/note/comment are no longer keys,
        // and `v` is unbound entirely (retag goes through :status / c menu).
        for gone in ["x", "p", "s", "n", "m", "v"] {
            assert!(
                !help_lines().iter().any(|(k, _)| *k == gone),
                "the {gone} per-key action must be gone from help"
            );
        }
        assert!(
            help_lines().iter().any(|(k, _)| *k == ":"),
            "the : command bar is documented in help"
        );
        let colon_line = help_lines().iter().find(|(k, _)| *k == ":").unwrap().1;
        assert!(
            colon_line.contains(":launch [<id>]"),
            "help documents the launch verb, got: {colon_line}"
        );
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
        assert!(
            text.contains("done/blocked"),
            "frontier footer shows its key"
        );
        assert!(
            !text.contains("Shift+K"),
            "inert board keys are omitted, not greyed"
        );
    }
}
