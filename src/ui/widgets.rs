//! Shared UI helpers: activity bar, side stack, status bar, input prompt,
//! help overlay.

use crate::app::{App, Hits};
use crate::config::{Config, Surface as ConfigSurface};
use crate::form::CreateForm;
use crate::input::InputKind;
use crate::keys::help_lines;
use crate::model::{Context, Focus, Surface};
use crate::ui::theme;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;

pub fn truncate(s: &str, w: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= w {
        let mut out: String = chars.into_iter().collect();
        while out.chars().count() < w {
            out.push(' ');
        }
        out
    } else if w == 0 {
        String::new()
    } else {
        let mut out: String = chars.into_iter().take(w.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

pub fn truncate_soft(s: &str, w: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= w {
        s.to_string()
    } else if w == 0 {
        String::new()
    } else {
        let mut out: String = chars.into_iter().take(w.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// The activity bar: active context + display mode on the left, scope/counts
/// on the right. The context navigation surface is the side stack, not tabs.
pub fn render_activity_bar(f: &mut Frame, area: Rect, app: &mut App) {
    let mut spans: Vec<Span> = Vec::new();
    spans.push(Span::styled(" ", Style::default()));

    let name = match app.surface() {
        Surface::BoardKanban => "Board · Kanban",
        Surface::BoardList => "Board · List",
        Surface::Frontier => "Frontier",
        Surface::Maps => "Maps",
    };
    spans.push(Span::styled(
        format!(" {name} "),
        Style::default()
            .fg(theme::BASE)
            .bg(theme::MAUVE)
            .add_modifier(Modifier::BOLD),
    ));

    // right side: scope, count, filter, focus
    let mut right = format!("  scope:{}", app.scope.label());
    if app.show_closed {
        right.push_str(" +closed");
    }
    if !app.filter.is_empty() {
        right.push_str(&format!("  /{}", app.filter));
    }
    right.push_str(if app.focus == Focus::Side {
        "  [side-stack]"
    } else {
        ""
    });
    spans.push(Span::styled(right, Style::default().fg(theme::OVERLAY1)));

    let bar = Paragraph::new(Line::from(spans)).style(Style::default().bg(Color::Reset));
    f.render_widget(bar, area);
}

/// The persistent side stack: the three contexts (Board / Frontier / Maps),
/// the active one highlighted, the focused one marked. Records each context's
/// rect into `hits.contexts` for mouse switching.
pub fn render_side_stack(f: &mut Frame, area: Rect, app: &mut App) {
    let w = area.width as usize;
    for (y, c) in (area.y..area.y + area.height).zip(Context::ALL) {
        let active = c == app.context;
        let focused = active && app.focus == Focus::Side;
        let marker = if active { "▸" } else { " " };
        let title = format!("{marker} {}", c.title());
        let style = if active {
            Style::default()
                .fg(if focused { theme::TEXT } else { theme::SUBTEXT })
                .bg(theme::SURFACE1)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme::OVERLAY0).bg(Color::Reset)
        };
        let rect = Rect::new(area.x, y, w as u16, 1);
        f.buffer_mut().set_stringn(rect.x, rect.y, title, w, style);
        app.hits.contexts.push((c, rect));
    }
    // Faint scope line below the context rows when there is room.
    if area.height >= 5 {
        let rect = Rect::new(area.x, area.y + 4, w as u16, 1);
        f.buffer_mut().set_stringn(
            rect.x,
            rect.y,
            format!("  {}", app.scope.label()),
            w,
            Style::default().fg(theme::OVERLAY0),
        );
    }
}

pub fn render_status_bar(f: &mut Frame, area: Rect, app: &App) {
    let hint = crate::keys::footer_hints(app)
        .into_iter()
        .map(|(k, d)| format!("{k} {d}"))
        .collect::<Vec<_>>()
        .join(" · ");
    let left = Span::styled(
        format!(" {} ", app.status_msg),
        Style::default().fg(theme::GREEN),
    );
    let right = Span::styled(hint, Style::default().fg(theme::OVERLAY0));
    let line = Line::from(vec![left, Span::raw("  "), right]);
    f.render_widget(
        Paragraph::new(line).style(Style::default().bg(Color::Reset)),
        area,
    );
}

pub fn centered_rect(px: u16, py: u16, area: Rect) -> Rect {
    let v = Layout::vertical([
        Constraint::Percentage((100 - py) / 2),
        Constraint::Percentage(py),
        Constraint::Percentage((100 - py) / 2),
    ])
    .split(area);
    Layout::horizontal([
        Constraint::Percentage((100 - px) / 2),
        Constraint::Percentage(px),
        Constraint::Percentage((100 - px) / 2),
    ])
    .split(v[1])[1]
}

/// Bottom-bar text prompt, drawn over the status line: the `/` filter, the `:`
/// command bar, and the door-fed prompts (close-reason / priority / status /
/// note / comment) all share this one style. The buffer's tail stays visible
/// so the cursor never walks off the terminal edge.
pub fn render_input(f: &mut Frame, area: Rect, app: &App) {
    let Some(inp) = app.input.as_ref() else {
        return;
    };
    let prefix = match inp.kind {
        InputKind::Command => " : ".to_string(),
        _ => format!(" {}: ", inp.title),
    };
    let full = format!("{prefix}{}█", inp.buffer);
    let w = area.width as usize;
    let chars: Vec<char> = full.chars().collect();
    let start = chars.len().saturating_sub(w);
    let shown: String = chars[start..].iter().collect();
    let rect = Rect::new(
        area.x,
        area.y.saturating_add(area.height).saturating_sub(1),
        area.width,
        1,
    );
    // Clear the whole line first: the status bar's key hints are still in the
    // buffer underneath, and the prompt must not sit on top of them.
    f.render_widget(Clear, rect);
    f.buffer_mut().set_stringn(
        rect.x,
        rect.y,
        shown,
        rect.width.into(),
        Style::default()
            .fg(theme::MAUVE)
            .add_modifier(Modifier::BOLD),
    );
}

/// The error toast modal: a small centered box carrying the last error, with a
/// red rounded border. Informational only — it never swallows keys, auto-
/// dismisses after [`crate::app::TOAST_SECS`], and any keypress clears it.
pub fn render_error_toast(f: &mut Frame, area: Rect, toast: &crate::app::Toast) {
    let text: String = toast.msg.chars().take(200).collect();
    let w = 64u16.min(area.width.saturating_sub(4)).max(20);
    let inner_w = w.saturating_sub(2) as usize;
    // Estimate the wrapped row count so the box hugs the message: each line
    // holds ~`inner_w` chars; add borders + a pad line.
    let rows = text.chars().count().div_ceil(inner_w.max(1)).max(1) as u16;
    let h = (rows + 3).min(area.height.saturating_sub(4)).max(3);
    let rect = Rect::new(
        area.x + area.width.saturating_sub(w) / 2,
        area.y + area.height.saturating_sub(h) / 2,
        w,
        h,
    );
    f.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme::RED))
        .title(Span::styled(
            " error ",
            Style::default().fg(theme::RED).add_modifier(Modifier::BOLD),
        ))
        .style(Style::default().bg(Color::Reset));
    f.render_widget(
        Paragraph::new(text).block(block).wrap(Wrap { trim: true }),
        rect,
    );
}

/// The centered `c` action menu on the selected bead: every bead action in one
/// small popup. j/k pick, Enter runs, Esc closes — keyboard-only (see the key
/// dispatch in keys.rs).
pub fn render_action_menu(f: &mut Frame, area: Rect, app: &App) {
    let Some(menu) = app.action_menu.as_ref() else {
        return;
    };
    let Some(b) = app.selected_bead() else {
        return;
    };
    let items = crate::app::action_menu_items(app);
    let h = items.len() as u16 + 5; // content lines + both borders
    let w = 38u16.min(area.width);
    let h = h.min(area.height);
    let rect = Rect::new(
        area.x + (area.width.saturating_sub(w)) / 2,
        area.y + area.height.saturating_sub(h).saturating_sub(1) / 2,
        w,
        h,
    );
    f.render_widget(Clear, rect);

    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(vec![
        Span::styled(
            format!(" actions · {} ", menu.bead),
            Style::default()
                .fg(theme::MAUVE)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" {}", truncate_soft(&b.title, 20)),
            Style::default().fg(theme::OVERLAY1),
        ),
    ]));
    lines.push(Line::raw(""));
    for (i, (label, _)) in items.iter().enumerate() {
        let sel = i == menu.cursor;
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(
                if sel { "▶" } else { " " },
                Style::default().fg(if sel { theme::MAUVE } else { theme::OVERLAY0 }),
            ),
            Span::raw(" "),
            Span::styled(
                label.as_str(),
                Style::default().fg(if sel { theme::TEXT } else { theme::OVERLAY1 }),
            ),
        ]));
    }
    lines.push(Line::from(Span::styled(
        "  j/k pick · Enter run · Esc close",
        Style::default().fg(theme::OVERLAY0),
    )));

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme::MAUVE))
        .title(Span::styled(
            " c ",
            Style::default()
                .fg(theme::MAUVE)
                .add_modifier(Modifier::BOLD),
        ))
        .style(Style::default().bg(Color::Reset));
    f.render_widget(Paragraph::new(lines).block(block), rect);
}

pub fn render_create_form(f: &mut Frame, area: Rect, form: &mut CreateForm) -> u16 {
    use crate::form::{
        F_ASSIGNEE, F_BACKLOG, F_DESC, F_EPIC, F_LABELS, F_PRIORITY, F_TITLE, F_TYPE,
    };
    // A large centered popup (68% × 84% of the screen — the proportions the
    // edit flow used before the compact 16-row box) so every field fits and a
    // long description wraps and scrolls inside the box instead of clipping.
    let rect = centered_rect(68, 84, area);
    f.render_widget(Clear, rect);
    let title = if form.edit_id.is_some() {
        " Edit bead - Enter save · Esc cancel · PgUp/PgDn scroll "
    } else {
        " New bead - Enter create · Esc cancel · PgUp/PgDn scroll "
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme::MAUVE))
        .title(title)
        .style(Style::default().bg(Color::Reset));

    let cur = form.field;
    let label = |i: u8, name: &str| {
        let style = if i == cur {
            Style::default()
                .fg(theme::MAUVE)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme::OVERLAY1)
        };
        Span::styled(format!("  {name:<13}"), style)
    };
    let cursor = |i: u8| if i == cur { "█" } else { "" };
    let text = |s: &str, ph: &str| {
        if s.is_empty() {
            Span::styled(ph.to_string(), Style::default().fg(theme::OVERLAY0))
        } else {
            Span::styled(s.to_string(), Style::default().fg(theme::TEXT))
        }
    };

    let it = form.issue_type();
    let pname = match form.priority {
        0 => "critical",
        1 => "high",
        2 => "medium",
        3 => "low",
        _ => "backlog",
    };
    let check = if form.deferred { "[x]" } else { "[ ]" };
    let epic_fg = if form.parent_id().is_empty() {
        theme::OVERLAY1
    } else {
        theme::MAUVE
    };

    // Field order in `lines` must match the F_* field indices (lines[field] is
    // the focused row, whose last wrapped line holds the caret).
    let lines = vec![
        Line::from(vec![
            label(F_TYPE, "Type"),
            Span::styled(
                format!("‹ {it} ›"),
                Style::default()
                    .fg(theme::type_color(it))
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            label(F_PRIORITY, "Priority"),
            Span::styled(
                format!("‹ {} · {pname} ›", theme::priority_glyph(form.priority)),
                Style::default()
                    .fg(theme::priority_color(form.priority))
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            label(F_TITLE, "Title"),
            text(&form.title, "what needs doing?"),
            Span::styled(cursor(F_TITLE), Style::default().fg(theme::MAUVE)),
        ]),
        Line::from(vec![
            label(F_DESC, "Description"),
            text(&form.description, "optional details / acceptance"),
            Span::styled(cursor(F_DESC), Style::default().fg(theme::MAUVE)),
        ]),
        Line::from(vec![
            label(F_ASSIGNEE, "Assignee"),
            text(&form.assignee, "unassigned"),
            Span::styled(cursor(F_ASSIGNEE), Style::default().fg(theme::MAUVE)),
        ]),
        Line::from(vec![
            label(F_EPIC, "Parent epic"),
            Span::styled(
                format!("‹ {} ›", form.epic_label()),
                Style::default().fg(epic_fg),
            ),
        ]),
        Line::from(vec![
            label(F_LABELS, "Labels"),
            text(&form.labels, "comma,separated"),
            Span::styled(cursor(F_LABELS), Style::default().fg(theme::MAUVE)),
        ]),
        Line::from(vec![
            label(F_BACKLOG, "Backlog"),
            Span::styled(
                format!("{check} start deferred  (Space)"),
                Style::default().fg(if form.deferred {
                    theme::YELLOW
                } else {
                    theme::OVERLAY0
                }),
            ),
        ]),
        Line::raw(""),
        Line::from(Span::styled(
            "  Tab/↑↓ field · ←→ choose · Space toggle",
            Style::default().fg(theme::OVERLAY0),
        )),
    ];

    // Keep the caret (the last wrapped row of the focused field) on screen, so
    // typing a very long description auto-scrolls instead of clipping.
    let inner = block.inner(rect);
    let width = inner.width as usize;
    let height = inner.height as usize;
    if width > 0 && height > 0 {
        let tops = crate::views::detail::wrapped_tops(&lines, width);
        let fi = form.field as usize;
        let caret_row =
            tops[fi] + crate::views::detail::wrapped_row_count(&lines[fi..fi + 1], width) - 1;
        if caret_row < form.scroll {
            form.scroll = caret_row;
        } else if caret_row >= form.scroll.saturating_add(height) {
            form.scroll = caret_row - height + 1;
        }
    }
    let total = crate::views::detail::wrapped_row_count(&lines, width);
    let overflow = height > 0 && total > height;
    let off = if overflow {
        form.scroll.min(total - height)
    } else {
        0
    };
    form.scroll = off;
    f.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false })
            .scroll((off as u16, 0)),
        rect,
    );
    if overflow && width > 0 {
        let x = inner.x + inner.width - 1;
        let thumb = ((height * height) / total).max(1);
        let start = off * (height - thumb) / (total - height);
        for dy in 0..height {
            let y = inner.y + dy as u16;
            let cell = f
                .buffer_mut()
                .cell_mut((x, y))
                .unwrap_or_else(|| unreachable!("scrollbar column is inside the rendered buffer"));
            if dy >= start && dy < start + thumb {
                cell.set_symbol("▐")
                    .set_style(Style::default().fg(theme::OVERLAY1));
            } else {
                cell.set_symbol("░")
                    .set_style(Style::default().fg(theme::SURFACE2));
            }
        }
    }
    inner.height
}

/// The Frontier launch picker modal: the row id in the title, agent dropdown
/// and surface chips, the wrapped command preview with the copy chip right
/// beside the command text (no detached footer button), and a footer spelling
/// out Enter (focused) vs Ctrl+Enter (keep board focus) vs Esc. Mouse hit
/// rects for the picker's interactive bits are recorded in `hits`.
pub fn render_launch_picker(
    f: &mut Frame,
    area: Rect,
    config: &Config,
    hits: &mut Hits,
    picker: &crate::launch::LaunchPicker,
) {
    use crate::launch::{preview_lines, FIELD_AGENT, FIELD_SURFACE};
    // The modal must always fit its content: 10 base rows plus any open agent
    // dropdown, so the footer can never spill past the border on a short dock.
    let popover_h = if picker.agent_popover {
        config.agent.options.len() as u16
    } else {
        0
    };
    let need_h = (10 + popover_h).min(area.height.saturating_sub(2));
    let need_w = ((area.width as u32 * 72 / 100) as u16).max(10);
    let rect = Rect::new(
        area.x + area.width.saturating_sub(need_w) / 2,
        area.y + area.height.saturating_sub(need_h).saturating_sub(2) / 2,
        need_w.min(area.width),
        need_h + 2,
    );
    let inner = Rect::new(
        rect.x + 1,
        rect.y + 1,
        rect.width.saturating_sub(2),
        rect.height.saturating_sub(2),
    );
    f.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme::MAUVE))
        .title(format!(
            " Launch · {} · enter: focus · ctrl+enter: keep · esc: cancel ",
            picker.id
        ))
        .style(Style::default().bg(Color::Reset));
    f.render_widget(block, rect);

    let label_style = |i: u8| {
        if i == picker.field {
            Style::default()
                .fg(theme::MAUVE)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme::OVERLAY1)
        }
    };
    // Fixed value column so chip/dropdown rects are predictable.
    let val_x = inner.x + 14;
    let mut y = inner.y;

    // Row 0: Agent — the chosen option plus a ▾ toggle (opens the dropdown).
    f.buffer_mut()
        .set_string(inner.x, y, "  Agent", label_style(FIELD_AGENT));
    f.buffer_mut().set_string(
        val_x,
        y,
        picker.agent(config),
        Style::default().fg(theme::MAUVE),
    );
    let toggle_rect = Rect::new(
        val_x + picker.agent(config).chars().count() as u16 + 1,
        y,
        3,
        1,
    );
    f.buffer_mut().set_string(
        toggle_rect.x,
        toggle_rect.y,
        "▾",
        Style::default().fg(if picker.agent_popover {
            theme::YELLOW
        } else {
            theme::OVERLAY1
        }),
    );
    hits.agent_popover_toggle = Some(toggle_rect);
    y += 1;

    // Row 1: Surface — two toggle chips, active highlighted; each recorded for
    // a chip click.
    f.buffer_mut()
        .set_string(inner.x, y, "  Surface", label_style(FIELD_SURFACE));
    let mut x = val_x;
    for s in ConfigSurface::all() {
        let active = picker.surface == s;
        let w = (s.as_str().len() + 2) as u16;
        let chip = Rect::new(x, y, w, 1);
        f.buffer_mut().set_stringn(
            chip.x,
            chip.y,
            format!(" {} ", s.as_str()),
            w.into(),
            Style::default()
                .fg(if active { theme::TEXT } else { theme::OVERLAY0 })
                .bg(if active {
                    theme::MAUVE
                } else {
                    theme::SURFACE1
                })
                .add_modifier(Modifier::BOLD),
        );
        hits.surface_chips.push((s, chip));
        x += w + 1;
    }
    y += 2;

    // Agent dropdown popover when open: one line per option, recorded for clicks.
    if picker.agent_popover {
        for (i, a) in config.agent.options.iter().enumerate() {
            let sel = i == picker.agent_idx;
            let row = Rect::new(val_x, y, inner.x + inner.width - val_x, 1);
            f.buffer_mut().set_stringn(
                row.x,
                row.y,
                a,
                row.width.into(),
                Style::default()
                    .fg(if sel { theme::TEXT } else { theme::OVERLAY1 })
                    .bg(if sel { theme::MAUVE } else { theme::SURFACE1 }),
            );
            hits.agent_options.push((i, row));
            y += 1;
        }
    }
    y += 1;

    // Command block: the exact command text on one accent line, with the copy
    // chip right beside it — the text it would copy, not a detached footer.
    let preview = preview_lines(&picker.command, inner.width.saturating_sub(12) as usize, 1);
    let line = preview.first().map(String::as_str).unwrap_or("");
    f.buffer_mut()
        .set_string(inner.x, y, line, Style::default().fg(theme::YELLOW));
    let copy_area = Rect::new(inner.x + inner.width.saturating_sub(10), y, 9, 1);
    f.buffer_mut().set_stringn(
        copy_area.x,
        copy_area.y,
        " [copy] ",
        copy_area.width.into(),
        Style::default()
            .fg(Color::Black)
            .bg(theme::MAUVE)
            .add_modifier(Modifier::BOLD),
    );
    hits.copy_button = Some(copy_area);
    y += 2;

    // Footer: the two launch variants + Esc. Enter submits focused (the new
    // tab/pane takes the focus and the board closes); Ctrl+Enter submits
    // keep-focus (the board stays open). Labels in a fixed column so the
    // descriptions align down the modal.
    let row_kind = if picker.map_row {
        "map row"
    } else {
        "ticket row"
    };
    f.buffer_mut().set_string(
        inner.x,
        y,
        format!(
            "  {row_kind} · into a new {} · copy handy at [copy]",
            picker.surface_label()
        ),
        Style::default().fg(theme::OVERLAY1),
    );
    y += 1;
    let desc_x = inner.x + 14;
    let key_style = Style::default().fg(theme::MAUVE);
    let desc_style = Style::default().fg(theme::SUBTEXT);
    f.buffer_mut().set_string(inner.x, y, " Enter", key_style);
    f.buffer_mut().set_string(
        desc_x,
        y,
        "launch into a new tab/pane & focus it",
        desc_style,
    );
    y += 1;
    f.buffer_mut()
        .set_stringn(inner.x, y, " Ctrl+Enter", 13, key_style);
    f.buffer_mut()
        .set_string(desc_x, y, "launch, keep the board open", desc_style);
    y += 1;
    f.buffer_mut().set_string(inner.x, y, " Esc", key_style);
    f.buffer_mut().set_string(desc_x, y, "cancel", desc_style);
}

pub fn render_help(f: &mut Frame, area: Rect) {
    let rect = centered_rect(70, 80, area);
    f.render_widget(Clear, rect);
    let mut lines: Vec<Line> = vec![
        Line::from(Span::styled(
            "herdr-beads - keys",
            Style::default()
                .fg(theme::MAUVE)
                .add_modifier(Modifier::BOLD),
        )),
        Line::raw(""),
    ];
    for (k, d) in help_lines() {
        if d.is_empty() {
            // A section header: the key text is the label, no description.
            lines.push(Line::from(Span::styled(
                format!(" {k}"),
                Style::default()
                    .fg(theme::MAUVE)
                    .add_modifier(Modifier::BOLD),
            )));
        } else {
            lines.push(Line::from(vec![
                Span::styled(format!("  {:<10}", k), Style::default().fg(theme::YELLOW)),
                Span::styled(d.to_string(), Style::default().fg(theme::SUBTEXT)),
            ]));
        }
    }
    lines.push(Line::raw(""));
    lines.push(Line::from(Span::styled(
        "  any key to close",
        Style::default().fg(theme::OVERLAY0),
    )));
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme::MAUVE))
        .style(Style::default().bg(Color::Reset));
    f.render_widget(
        Paragraph::new(lines)
            .block(block)
            .alignment(Alignment::Left)
            .wrap(Wrap { trim: false }),
        rect,
    );
}
