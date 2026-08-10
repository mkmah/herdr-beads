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

/// A section title (Description/Notes/Dependencies): bold blue so it reads as a
/// UI chrome label, distinct from markdown headings rendered in yellow.
fn section_title(title: String) -> Line<'static> {
    Line::from(Span::styled(
        title,
        Style::default()
            .fg(theme::BLUE)
            .add_modifier(Modifier::BOLD),
    ))
}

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
        lines.push(section_title("Description".to_string()));
        lines.push(Line::raw(""));
        lines.extend(super::markdown::render_markdown(&b.description));
        lines.push(Line::raw(""));
    }
    if let Some(n) = b.notes.as_deref().map(str::trim) {
        if !n.is_empty() {
            lines.push(section_title("Notes".to_string()));
            lines.push(Line::raw(""));
            lines.extend(super::markdown::render_markdown(n));
            lines.push(Line::raw(""));
        }
    }
    if !b.dependencies.is_empty() {
        lines.push(section_title(format!(
            "Dependencies ({})",
            b.dependencies.len()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bd::types::Bead;

    /// Flatten every line's spans into one string (newline per line), mirroring
    /// how Paragraph would lay them out.
    fn flat(lines: &[Line<'_>]) -> String {
        lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn bead(description: &str, notes: Option<&str>) -> Bead {
        Bead {
            id: "b-1".into(),
            title: "Title".into(),
            description: description.into(),
            notes: notes.map(String::from),
            ..Default::default()
        }
    }

    #[test]
    fn description_and_notes_render_as_markdown_not_raw_source() {
        let md = "## Question\n\n- alpha\n- beta\n\n`code` and **bold**.";
        let lines = build_lines(&bead(md, None));
        let s = flat(&lines);
        assert!(s.contains("Description"), "{s}");
        assert!(s.contains("Question"), "{s}");
        assert!(s.contains("• alpha"), "{s}");
        assert!(s.contains("• beta"), "{s}");
        assert!(s.contains("code and bold."), "{s}");
        assert!(!s.contains("##"), "raw heading markers leaked: {s}");
        assert!(!s.contains("- alpha"), "raw bullet marker leaked: {s}");
        assert!(!s.contains("**"), "raw strong markers leaked: {s}");
        assert!(!s.contains('`'), "raw code markers leaked: {s}");
    }

    #[test]
    fn notes_render_under_their_own_section() {
        let lines = build_lines(&bead("body", Some("## Note body\n\n- one")));
        let s = flat(&lines);
        assert!(s.contains("Notes"), "{s}");
        assert!(s.contains("Note body"), "{s}");
        assert!(s.contains("• one"), "{s}");
        assert!(!s.contains("##"), "raw heading markers leaked: {s}");
        assert!(s.contains("Description"), "description still first: {s}");
    }

    #[test]
    fn absent_notes_omit_the_notes_section() {
        let lines = build_lines(&bead("body", None));
        assert!(
            !flat(&lines).contains("Notes"),
            "empty notes must not render a section"
        );
    }

    #[test]
    fn fenced_code_block_gets_a_tinted_background() {
        let md = "```rust\nlet x = 1;\n```";
        let lines = build_lines(&bead(md, None));
        let s = flat(&lines);
        assert!(s.contains("let x = 1;"), "{s}");
        assert!(!s.contains("rust"), "language tag must not render: {s}");
        assert!(!s.contains('`'), "fence markers leaked: {s}");
        let code_line = lines
            .iter()
            .find(|l| l.spans.iter().any(|sp| sp.content.contains("let x = 1;")))
            .expect("a code line");
        let code_span = code_line
            .spans
            .iter()
            .find(|sp| sp.content.contains("let x = 1;"))
            .unwrap();
        assert_eq!(
            code_span.style.bg,
            Some(theme::SURFACE1),
            "fenced code needs a tinted background"
        );
    }

    #[test]
    fn description_with_plain_text_still_renders() {
        let s = flat(&build_lines(&bead("Just some words.", None)));
        assert!(s.contains("Just some words."), "{s}");
    }

    #[test]
    fn paragraphs_separated_by_blank_lines_stay_gapped() {
        let lines = build_lines(&bead("first paragraph\n\nsecond paragraph", None));
        let flattened: Vec<String> = lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            })
            .collect();
        let first = flattened
            .iter()
            .position(|l| l.contains("first paragraph"))
            .expect("first paragraph line");
        let second = flattened
            .iter()
            .position(|l| l.contains("second paragraph"))
            .expect("second paragraph line");
        assert!(
            second > first + 1,
            "blank line between paragraphs missing: {flattened:?}"
        );
    }

    #[test]
    fn section_titles_are_followed_by_a_blank_line() {
        let lines = build_lines(&bead("body text", None));
        let flattened: Vec<String> = lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            })
            .collect();
        let title = flattened
            .iter()
            .position(|l| l == "Description")
            .expect("Description title line");
        assert!(
            flattened.get(title + 1).is_some_and(|l| l.is_empty()),
            "blank line after section title missing: {flattened:?}"
        );
    }
}
