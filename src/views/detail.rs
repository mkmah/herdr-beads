//! The detail pane/modal: full bead info, enriched by `bd show` when cached.
//! Both the side dock and the floating modal render the same ordered line
//! model through one scrollable helper, so the two surfaces cannot drift. The
//! modal (~85 x 88% of the terminal) and the dock differ only in their scroll
//! source: the modal owns its keys (j/k, ↑/↓, PgUp/PgDn, Home/End, wheel),
//! the dock scrolls on wheel-hover only. A thin right-edge scrollbar renders
//! only when content overflows.

use crate::app::App;
use crate::bd::types::Bead;
use crate::model::{status_glyph, status_label};
use crate::ui::theme;
use crate::ui::widgets::centered_rect;
use ratatui::buffer::CellWidth;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;

pub fn build_lines(b: &Bead) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(Line::from(Span::styled(
        b.id.clone(),
        Style::default().fg(theme::OVERLAY1),
    )));
    lines.push(Line::from(Span::styled(
        b.title.clone(),
        Style::default()
            .fg(theme::TEXT)
            .add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::raw(""));
    lines.push(Line::from(vec![
        Span::styled(
            format!("{} {}", status_glyph(&b.status), status_label(&b.status)),
            Style::default().fg(theme::status_color(&b.status)),
        ),
        Span::raw("   "),
        Span::styled(
            theme::priority_glyph(b.priority).to_string(),
            Style::default().fg(theme::priority_color(b.priority)),
        ),
        Span::raw("   "),
        Span::styled(b.issue_type.clone(), Style::default().fg(theme::SUBTEXT)),
        Span::raw("   "),
        Span::styled(
            format!("@{}", b.assignee()),
            Style::default().fg(theme::OVERLAY0),
        ),
    ]));
    if let (Some(c), Some(u)) = (&b.created_at, &b.updated_at) {
        lines.push(Line::from(Span::styled(
            format!("created {c} · updated {u}"),
            Style::default().fg(theme::OVERLAY0),
        )));
    }
    lines.push(Line::raw(""));
    if !b.description.is_empty() {
        lines.push(Line::from(Span::styled(
            "Description",
            Style::default().fg(theme::YELLOW),
        )));
        lines.push(Line::from(Span::styled(
            b.description.clone(),
            Style::default().fg(theme::SUBTEXT),
        )));
        lines.push(Line::raw(""));
    }
    if !b.dependencies.is_empty() {
        lines.push(Line::from(Span::styled(
            format!("Dependencies ({})", b.dependencies.len()),
            Style::default().fg(theme::YELLOW),
        )));
        for d in &b.dependencies {
            lines.push(Line::from(Span::styled(
                format!("  • {}", d.label()),
                Style::default().fg(theme::SUBTEXT),
            )));
        }
        lines.push(Line::raw(""));
    }
    lines.push(Line::from(Span::styled(
        format!(
            "deps {} · dependents {} · comments {}",
            b.dependency_count, b.dependent_count, b.comment_count
        ),
        Style::default().fg(theme::OVERLAY0),
    )));
    lines
}

fn lines_for(app: &App) -> Vec<Line<'static>> {
    match app.detail_bead() {
        Some(b) => build_lines(&b),
        None => vec![Line::from(Span::styled(
            "no selection",
            Style::default().fg(theme::OVERLAY0),
        ))],
    }
}

/// Render a bordered, wrap-scrolling panel of `lines`. Clamps `offset` to the
/// content height (resetting rows past the end), applies it via `Paragraph`
/// scroll, and draws a thin right-edge scrollbar only when content overflows.
/// Returns the inner content height (the page-step for PgUp/PgDn).
fn render_scroll_para(
    f: &mut Frame,
    area: Rect,
    lines: Vec<Line<'static>>,
    title: &str,
    border: Style,
    offset: &mut usize,
) -> u16 {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border)
        .title(title.to_string())
        .style(Style::default().bg(Color::Reset));
    let inner = block.inner(area);
    let total = wrapped_row_count(&lines, inner.width as usize);
    let height = inner.height as usize;
    let overflow = total > height;
    let off = if overflow {
        (*offset).min(total - height)
    } else {
        0
    };
    *offset = off;
    f.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false })
            .scroll((off as u16, 0)),
        area,
    );
    if overflow && height > 0 && inner.width > 0 {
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

/// Count the wrapped rows `Paragraph` will render for `lines` at `width`,
/// mirroring ratatui's word-wrap (a line that fits contributes one row; a
/// longer one is broken at word boundaries, hard-breaking words that still
/// overflow). The exact count is what drives the overflow flag, the End
/// clamp, and the scrollbar thumb; a ±1 skew on exotic wide-char content only
/// shows as one blank row at worst.
fn wrapped_row_count(lines: &[Line<'_>], width: usize) -> usize {
    if width < 1 {
        return 0;
    }
    let mut total = 0usize;
    for line in lines {
        if line.width() <= width {
            total += 1;
            continue;
        }
        let text: String = line.spans.iter().flat_map(|s| s.content.chars()).collect();
        total += wrapped_rows(&text, width);
    }
    total
}

/// Word-wrap a single logical line into `width` rows, matching ratatui's
/// `WordWrapper` in its untrimmed mode. Whitespace separates words; a word
/// that would overflow hard-breaks at the cell that fills the row.
fn wrapped_rows(text: &str, width: usize) -> usize {
    if text.is_empty() {
        return 1; // an empty logical line still renders one row
    }
    let mut rows = 0usize;
    let mut pending = 0usize; // cells already on the current row
    let mut word = 0usize; // cells of the in-flight word
    let mut ws = 0usize; // cells of pending whitespace carried to the next row
    let mut prev_nonws = false;
    for c in text.chars() {
        let w = c.to_string().cell_width() as usize;
        if w > width {
            continue; // ratatui drops symbols wider than the row
        }
        let nonws = !c.is_whitespace();
        let word_found = prev_nonws && !nonws;
        // An empty row whose first word (plus carried spaces) overflows wraps.
        let empty_overflow = pending == 0 && word + ws + w > width;
        if word_found || empty_overflow {
            pending += ws + word;
            ws = 0;
            word = 0;
        }
        let line_full = pending >= width;
        let word_overflow = w > 0 && pending + ws + word >= width;
        if line_full || word_overflow {
            rows += 1;
            pending = 0;
        }
        if nonws {
            word += w;
        } else {
            ws += w;
        }
        prev_nonws = nonws;
    }
    pending += ws + word;
    if pending > 0 {
        rows += 1;
    }
    if rows == 0 {
        rows = 1; // whitespace-only content still renders one row
    }
    rows
}

pub fn render_side(f: &mut Frame, area: Rect, app: &mut App) {
    app.hits.detail_rect = Some(area);
    let lines = lines_for(app);
    render_scroll_para(
        f,
        area,
        lines,
        " Detail ",
        Style::default().fg(theme::SURFACE2),
        &mut app.detail_side_scroll,
    );
}

/// The docked Detail rendered floating over a narrow board (no room to split),
/// still the dock: wheel-hover routes to `detail_rect` / `detail_side_scroll`.
pub fn render_float(f: &mut Frame, area: Rect, app: &mut App) {
    let rect = centered_rect(85, 88, area);
    app.hits.detail_rect = Some(rect);
    f.render_widget(Clear, rect);
    let lines = lines_for(app);
    render_scroll_para(
        f,
        rect,
        lines,
        " Detail - wheel scrolls ",
        Style::default().fg(theme::SURFACE2),
        &mut app.detail_side_scroll,
    );
}

pub fn render_modal(f: &mut Frame, area: Rect, app: &mut App) {
    let rect = centered_rect(85, 88, area);
    app.hits.modal_rect = Some(rect);
    // Mask the board behind the modal so scroll text doesn't mix with it.
    f.render_widget(Clear, rect);
    let lines = lines_for(app);
    let height = render_scroll_para(
        f,
        rect,
        lines,
        " Detail - Esc close · j/k ↑/↓ PgUp/PgDn Home/End scroll ",
        Style::default().fg(theme::MAUVE),
        &mut app.detail_modal_scroll,
    );
    app.hits.modal_height = height;
}
