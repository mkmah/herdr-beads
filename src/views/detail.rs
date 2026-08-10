//! The detail pane/modal: full bead info, enriched by `bd show` when cached.
//! Both the side dock and the floating modal render the same ordered line
//! model through one scrollable helper, so the two surfaces cannot drift. The
//! modal (~85 x 88% of the terminal) and the dock differ only in their scroll
//! source: the modal owns its keys (j/k, ↑/↓, PgUp/PgDn, Home/End, wheel),
//! the dock scrolls on wheel-hover only. A thin right-edge scrollbar renders
//! only when content overflows.

use crate::app::App;
use crate::bd::types::{Bead, Comment, Dependency};
use crate::model::{status_glyph, status_label};
use crate::ui::theme;
use crate::ui::widgets::centered_rect;
use chrono::{DateTime, Datelike, Local, Timelike, Utc};
use ratatui::buffer::CellWidth;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;

/// The copy-id affordance appended to the id line of the Detail modal, and the
/// gap separating it from the id. Shared by `build_content` (renders the chip)
/// and `record_modal_hits` (places its click hit-rect) so the two cannot drift.
const COPY_CHIP: &str = "[copy]";
const COPY_CHIP_GAP: &str = "   ";

/// A section title (Description/Notes/Parent ↑/Blocked by ←/Blocks →): bold
/// blue so it reads as a UI chrome label, distinct from markdown headings
/// rendered in yellow.
fn section_title(title: String) -> Line<'static> {
    Line::from(Span::styled(
        title,
        Style::default()
            .fg(theme::BLUE)
            .add_modifier(Modifier::BOLD),
    ))
}

/// The parent-child edge, if this bead has one. Carries the parent's id
/// (`other_id`); the title is present only when `bd show` expanded the edge.
fn parent_edge(b: &Bead) -> Option<&Dependency> {
    b.dependencies
        .iter()
        .find(|d| d.kind() == Some("parent-child"))
}

/// The beads that block this one: its own `dependencies[]` whose edge kind is
/// `blocks` / `depends-on` / `hard`. The parent-child edge and kindless edges
/// are excluded. (Strict over `Bead::blocking_deps`: the Detail shows precise
/// edge kinds, whereas the board's blocker check stays lenient for legacy
/// data.)
fn blocker_deps(b: &Bead) -> impl Iterator<Item = &Dependency> {
    b.dependencies
        .iter()
        .filter(|d| matches!(d.kind(), Some("blocks") | Some("depends-on") | Some("hard")))
}

/// The beads this one blocks: `dependents[]` whose edge kind is `blocks`.
fn blocking_dependents(b: &Bead) -> impl Iterator<Item = &Dependency> {
    b.dependents.iter().filter(|d| d.kind() == Some("blocks"))
}

/// A linked-bead row in a relationship section: the id, plus `- title` when
/// the edge carried one. Each linked bead is its own line so it can be targeted
/// for selection (see Interactive ticket herdr-beads-eeo.7).
fn linked_bead_row(id: &str, title: Option<&str>) -> Line<'static> {
    let label = match title.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => format!("{id} - {t}"),
        None => id.to_string(),
    };
    Line::from(Span::styled(
        format!("  {label}"),
        Style::default().fg(theme::SUBTEXT),
    ))
}

/// Push a relationship section (title + one row per linked bead + blank line).
/// Edges without a resolvable `other_id` are dropped, and a section with no
/// rows is omitted entirely — so an absent relation renders nothing. Each
/// pushed linked-bead row is also reported in `links` as `(line_index, id)` so
/// the modal can map it to a screen rect for jump targeting (eeo.7).
fn push_section(
    lines: &mut Vec<Line<'static>>,
    links: &mut Vec<(usize, String)>,
    title: &str,
    deps: &[&Dependency],
) {
    let rows: Vec<(&str, Option<&str>)> = deps
        .iter()
        .filter_map(|d| d.other_id().map(|id| (id, d.title.as_deref())))
        .collect();
    if rows.is_empty() {
        return;
    }
    lines.push(section_title(title.to_string()));
    for (id, t) in &rows {
        let idx = lines.len();
        lines.push(linked_bead_row(id, *t));
        links.push((idx, id.to_string()));
    }
    lines.push(Line::raw(""));
}

/// Three-letter weekday abbreviation for a chrono `Weekday`.
fn weekday_short(w: chrono::Weekday) -> &'static str {
    use chrono::Weekday::*;
    match w {
        Mon => "Mon",
        Tue => "Tue",
        Wed => "Wed",
        Thu => "Thu",
        Fri => "Fri",
        Sat => "Sat",
        Sun => "Sun",
    }
}

/// Three-letter month abbreviation for a 1-based month number.
fn month_short(m: u32) -> &'static str {
    match m {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        _ => "Dec",
    }
}

/// Convert a 24-hour (0-23) hour into the 12-hour value and the AM/PM label.
fn to_12h(hour: u32) -> (u32, &'static str) {
    let ampm = if hour < 12 { "AM" } else { "PM" };
    let h12 = match hour {
        0 => 12,
        h if h > 12 => h - 12,
        h => h,
    };
    (h12, ampm)
}

/// Format a local datetime as `Fri Aug 8 · 3:04 PM`. The year is appended
/// only when it differs from the current local year.
fn format_local(dt: &DateTime<Local>, now_year: i32) -> String {
    let wd = weekday_short(dt.weekday());
    let mon = month_short(dt.month());
    let day = dt.day();
    let (h12, ampm) = to_12h(dt.hour());
    let base = format!(
        "{} {} {} · {}:{:02} {}",
        wd,
        mon,
        day,
        h12,
        dt.minute(),
        ampm
    );
    if dt.year() == now_year {
        base
    } else {
        format!("{base} {}", dt.year())
    }
}

/// Parse a UTC RFC3339 timestamp and render it in the user's local timezone,
/// 12-hour AM/PM with weekday: `Fri Aug 8 · 3:04 PM` (year only when it
/// differs from the current year). Returns `None` when the input is not
/// parseable RFC3339.
fn local_time(rfc3339: &str) -> Option<String> {
    let dt = DateTime::parse_from_rfc3339(rfc3339).ok()?;
    let now_year = Local::now().year();
    Some(format_local(&dt.with_timezone(&Local), now_year))
}

/// Relative age of a RFC3339 timestamp, e.g. `3h ago`, `5m ago`, `2d ago`,
/// `just now`. Used to pair recency with the absolute local time in the
/// comments thread. Returns `None` when the input is not parseable RFC3339;
/// a future timestamp (clock skew) reads as `just now`.
fn relative_age(rfc3339: &str) -> Option<String> {
    let then = DateTime::parse_from_rfc3339(rfc3339)
        .ok()?
        .with_timezone(&Utc);
    let secs = (Utc::now() - then).num_seconds();
    if secs < 60 {
        return Some("just now".to_string());
    }
    let m = secs / 60;
    if m < 60 {
        return Some(format!("{m}m ago"));
    }
    let h = m / 60;
    if h < 24 {
        return Some(format!("{h}h ago"));
    }
    let d = h / 24;
    if d < 7 {
        return Some(format!("{d}d ago"));
    }
    let w = d / 7;
    if w < 5 {
        return Some(format!("{w}w ago"));
    }
    let mo = d / 30;
    if mo < 12 {
        return Some(format!("{mo}mo ago"));
    }
    Some(format!("{}y ago", d / 365))
}

/// Render a closed bead's close reason, or a reopened bead's reopened state.
/// Returns `None` when the bead is neither closed-with-reason nor reopened.
/// A bead counts as reopened when it carries a `closed_at` timestamp but its
/// status is no longer `closed` (bd clears `close_reason` on reopen).
fn close_line(b: &Bead) -> Option<(String, Color)> {
    if b.is_closed() {
        let reason = b
            .close_reason
            .clone()
            .filter(|r| !r.trim().is_empty())
            .unwrap_or_else(|| "(no reason recorded)".into());
        Some((format!("Closed: {reason}"), theme::GREEN))
    } else if b.closed_at.is_some() {
        Some(("Reopened".to_string(), theme::YELLOW))
    } else {
        None
    }
}

/// The full content model for a Detail view: the ordered rendered lines plus
/// the linked-bead rows that are jump targets, and the bead's id (used to place
/// the `[copy]` chip). Both the passive surfaces (dock/float) and the
/// interactive modal consume it, so the two surfaces cannot drift.
pub(crate) struct DetailContent {
    pub lines: Vec<Line<'static>>,
    /// `(line_index, bead_id)` for each linked-bead row, in render order.
    pub links: Vec<(usize, String)>,
    pub id: String,
}

/// Build the ordered content model for a bead. When `chip` is true a `[copy]`
/// affordance is appended to the id line — only the modal asks for it (the
/// dock/float are passive and never show the chip).
fn build_content(b: &Bead, chip: bool) -> DetailContent {
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut links: Vec<(usize, String)> = Vec::new();

    let mut id_spans: Vec<Span<'static>> = vec![Span::styled(
        b.id.clone(),
        Style::default().fg(theme::OVERLAY1),
    )];
    if chip {
        id_spans.push(Span::raw(COPY_CHIP_GAP));
        id_spans.push(Span::styled(
            COPY_CHIP,
            Style::default()
                .fg(theme::MAUVE)
                .add_modifier(Modifier::BOLD),
        ));
    }
    lines.push(Line::from(id_spans));
    lines.push(Line::from(Span::styled(
        b.title.clone(),
        Style::default()
            .fg(theme::TEXT)
            .add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::raw(""));
    let mut status_spans: Vec<Span<'static>> = vec![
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
    ];
    if let Some(c) = b.created_by.as_deref().map(Bead::local_part) {
        if !c.is_empty() {
            status_spans.push(Span::raw("   "));
            status_spans.push(Span::styled(
                format!("by {c}"),
                Style::default().fg(theme::OVERLAY0),
            ));
        }
    }
    lines.push(Line::from(status_spans));
    let mut ts_parts: Vec<String> = Vec::new();
    if let Some(c) = b.created_at.as_deref().and_then(local_time) {
        ts_parts.push(format!("Created {c}"));
    }
    if let Some(u) = b.updated_at.as_deref().and_then(local_time) {
        ts_parts.push(format!("Updated {u}"));
    }
    if let Some(cl) = b.closed_at.as_deref().and_then(local_time) {
        ts_parts.push(format!("Closed {cl}"));
    }
    if !ts_parts.is_empty() {
        lines.push(Line::from(Span::styled(
            ts_parts.join(" · "),
            Style::default().fg(theme::OVERLAY0),
        )));
    }
    if let Some((text, color)) = close_line(b) {
        lines.push(Line::from(Span::styled(
            text,
            Style::default().fg(color).add_modifier(Modifier::BOLD),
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
    let parent = parent_edge(b).into_iter().collect::<Vec<_>>();
    let blocked: Vec<&Dependency> = blocker_deps(b).collect();
    let blocks: Vec<&Dependency> = blocking_dependents(b).collect();
    push_section(&mut lines, &mut links, "Parent ↑", &parent);
    push_section(&mut lines, &mut links, "Blocked by ←", &blocked);
    push_section(&mut lines, &mut links, "Blocks →", &blocks);
    push_comments(&mut lines, &b.comments);
    DetailContent {
        lines,
        links,
        id: b.id.clone(),
    }
}

pub fn build_lines(b: &Bead) -> Vec<Line<'static>> {
    build_content(b, false).lines
}

/// The linked-bead ids in render order (Parent ↑, then Blocked by ←, then
/// Blocks →), the same sequence `build_content` reports as jump targets. The
/// modal's keyboard focus (`f`/`Enter`) indexes this list. Extracted so the App
/// can reason about focus without re-running the full section build.
pub fn link_ids(b: &Bead) -> Vec<String> {
    build_content(b, true)
        .links
        .into_iter()
        .map(|(_, id)| id)
        .collect()
}

/// Render the comment thread: each comment shows its author plus a relative-
/// absolute time pair (`3h ago · Fri Aug 8 · 3:04 PM`), then its body as
/// markdown. An empty thread omits the section entirely.
fn push_comments(lines: &mut Vec<Line<'static>>, comments: &[Comment]) {
    if comments.is_empty() {
        return;
    }
    lines.push(section_title("Comments".to_string()));
    lines.push(Line::raw(""));
    for c in comments {
        let author = c
            .author
            .as_deref()
            .map(|a| Bead::local_part(a.trim()))
            .unwrap_or("-");
        let mut header: Vec<Span<'static>> = vec![Span::styled(
            format!("@{author}"),
            Style::default()
                .fg(theme::BLUE)
                .add_modifier(Modifier::BOLD),
        )];
        let mut time_parts: Vec<String> = Vec::new();
        if let Some(rel) = c.created_at.as_deref().and_then(relative_age) {
            time_parts.push(rel);
        }
        if let Some(abs) = c.created_at.as_deref().and_then(local_time) {
            time_parts.push(abs);
        }
        if !time_parts.is_empty() {
            header.push(Span::raw(" · "));
            header.push(Span::styled(
                time_parts.join(" · "),
                Style::default().fg(theme::OVERLAY0),
            ));
        }
        lines.push(Line::from(header));
        if let Some(text) = c.text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            lines.extend(super::markdown::render_markdown(text));
        }
        lines.push(Line::raw(""));
    }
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
/// Returns the inner content rect (its height is the page-step for PgUp/PgDn,
/// and its origin/width let the modal map linked-bead rows to screen rects).
fn render_scroll_para(
    f: &mut Frame,
    area: Rect,
    lines: Vec<Line<'static>>,
    title: &str,
    border: Style,
    offset: &mut usize,
) -> Rect {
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
    inner
}

/// Cumulative wrapped-row offset of each logical line at `width`: `tops[i]` is
/// the wrapped row where line `i` begins (its top screen row before scroll).
/// Shared by the focus ring (`apply_link_focus`) and the click hit-rect mapper
/// (`record_modal_hits`) so both reason about word-wrap identically.
fn wrapped_tops(lines: &[Line<'_>], width: usize) -> Vec<usize> {
    let mut tops = Vec::with_capacity(lines.len());
    let mut cum = 0usize;
    for line in lines {
        tops.push(cum);
        cum += wrapped_row_count(std::slice::from_ref(line), width);
    }
    tops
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
    let mut content = match app.detail_bead() {
        Some(b) => build_content(&b, true),
        None => DetailContent {
            lines: vec![Line::from(Span::styled(
                "no selection",
                Style::default().fg(theme::OVERLAY0),
            ))],
            links: Vec::new(),
            id: String::new(),
        },
    };
    apply_link_focus(app, &mut content, rect);
    let inner = render_scroll_para(
        f,
        rect,
        content.lines.clone(),
        " Detail - Esc close · j/k ↑/↓ PgUp/PgDn Home/End scroll · y copy · f focus link · ⏎ jump · c/x/p/s/n/m/e act on bead · click a link ",
        Style::default().fg(theme::MAUVE),
        &mut app.detail_modal_scroll,
    );
    app.hits.modal_height = inner.height;
    record_modal_hits(&mut app.hits, inner, app.detail_modal_scroll, &content);
}

/// Apply the keyboard focus ring to the modal content: drop a stale focus index
/// if the shown bead's links no longer reach it, otherwise restyle the focused
/// linked-bead row with a `▶` marker + bg highlight and shift the modal scroll
/// so the focused row stays on screen. Runs at render time (after the pure
/// `build_content`), so the section model stays free of focus state.
fn apply_link_focus(app: &mut App, content: &mut DetailContent, rect: Rect) {
    if app
        .detail_link_focus
        .is_some_and(|i| i >= content.links.len())
    {
        app.detail_link_focus = None;
    }
    let Some(focus) = app.detail_link_focus else {
        return;
    };
    let Some(&(line_idx, _)) = content.links.get(focus) else {
        return;
    };
    let inner_w = rect.width.saturating_sub(2) as usize;
    let inner_h = rect.height.saturating_sub(2) as usize;
    if inner_w < 1 || inner_h < 1 {
        return;
    }
    // Cumulative wrapped-row top of each logical line; shared with
    // `record_modal_hits` so the focus ring and the click hit-rects agree on
    // where word-wrap puts each row.
    let tops = wrapped_tops(&content.lines, inner_w);
    let top_of_focused = *tops.get(line_idx).unwrap_or(&0);
    let rows_focused = content
        .lines
        .get(line_idx)
        .map(|l| wrapped_row_count(std::slice::from_ref(l), inner_w))
        .unwrap_or(1)
        .max(1);
    // Bring the focused row into view: if it sits above the viewport, snap the
    // scroll to its top; if below, push scroll so its bottom meets the viewport
    // bottom. render_scroll_para clamps any overshoot.
    if top_of_focused < app.detail_modal_scroll {
        app.detail_modal_scroll = top_of_focused;
    } else if top_of_focused + rows_focused > app.detail_modal_scroll + inner_h {
        app.detail_modal_scroll = top_of_focused + rows_focused - inner_h;
    }
    if let Some(line) = content.lines.get_mut(line_idx) {
        highlight_focused_line(line);
    }
}

/// Restyle a focused linked-bead row as a `▶` marker + bg-highlighted body.
/// Linked rows render as a single span `  {label}` (see `linked_bead_row`), so
/// the row is rebuilt losslessly: the two-space indent becomes the marker, and
/// the whole row gets a SURFACE0 background so keyboard focus reads at a glance.
fn highlight_focused_line(line: &mut Line<'static>) {
    let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
    let label = text.trim_start();
    let marker = Span::styled(
        "▶ ".to_string(),
        Style::default()
            .fg(theme::YELLOW)
            .add_modifier(Modifier::BOLD)
            .bg(theme::SURFACE0),
    );
    let body = Span::styled(
        label.to_string(),
        Style::default().fg(theme::SUBTEXT).bg(theme::SURFACE0),
    );
    let mut rebuilt = Line::from(vec![marker, body]);
    rebuilt.style = Style::default().bg(theme::SURFACE0);
    *line = rebuilt;
}

/// Map each linked-bead row in `content` to its on-screen rect inside `inner`,
/// accounting for word-wrap and the scroll offset, and record it on `hits` for
/// click hit-testing. Also record the `[copy]` chip rect, but only while the id
/// line is on screen (scroll offset 0); once scrolled past, the chip is gone.
fn record_modal_hits(
    hits: &mut crate::app::Hits,
    inner: Rect,
    off: usize,
    content: &DetailContent,
) {
    hits.detail_links.clear();
    hits.detail_copy = None;
    let width = inner.width as usize;
    if width < 1 || inner.height < 1 {
        return;
    }
    // Cumulative wrapped-row offset of each logical line (its top screen row
    // before the scroll offset is applied).
    let top = wrapped_tops(&content.lines, width);
    let height = inner.height as isize;
    for (idx, id) in &content.links {
        let start = top.get(*idx).copied().unwrap_or(usize::MAX);
        let rows = content
            .lines
            .get(*idx)
            .map(|l| wrapped_row_count(std::slice::from_ref(l), width))
            .unwrap_or(1)
            .max(1);
        let screen_row = start as isize - off as isize;
        if screen_row < 0 || screen_row >= height {
            continue;
        }
        let visible_rows = (rows as isize).min(height - screen_row).max(1) as u16;
        hits.detail_links.push((
            id.clone(),
            Rect::new(
                inner.x,
                inner.y + screen_row as u16,
                inner.width,
                visible_rows,
            ),
        ));
    }
    // The `[copy]` chip sits on the id line (line 0), after the id text and a
    // three-space gap. It is only clickable while that line is visible.
    if off == 0 && !content.id.is_empty() {
        let id_w = content.id.chars().count() as u16;
        let chip_w = COPY_CHIP.chars().count() as u16;
        let gap = COPY_CHIP_GAP.chars().count() as u16;
        let cx = inner.x.saturating_add(id_w).saturating_add(gap);
        if cx.saturating_add(chip_w) <= inner.x.saturating_add(inner.width) {
            hits.detail_copy = Some(Rect::new(cx, inner.y, chip_w, 1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bd::types::{Bead, Comment, Dependency};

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
    fn timestamps_render_in_local_12hr_time_not_raw_rfc3339() {
        let mut b = bead("body", None);
        b.created_at = Some("2026-06-15T12:00:00Z".into());
        b.updated_at = Some("2026-06-15T13:30:00Z".into());
        let s = flat(&build_lines(&b));
        assert!(!s.contains("T12:00:00Z"), "raw created_at leaked: {s}");
        assert!(!s.contains("T13:30:00Z"), "raw updated_at leaked: {s}");
        assert!(s.contains("·"), "expected · separator in timestamps: {s}");
        assert!(
            s.contains("AM") || s.contains("PM"),
            "expected AM/PM in timestamps: {s}"
        );
        let weekdays = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
        assert!(
            weekdays.iter().any(|w| s.contains(w)),
            "expected a weekday abbreviation in timestamps: {s}"
        );
    }

    #[test]
    fn closed_bead_shows_its_close_reason() {
        let mut b = bead("body", None);
        b.status = "closed".into();
        b.close_reason = Some("All criteria met.".into());
        b.closed_at = Some("2026-06-16T09:00:00Z".into());
        let s = flat(&build_lines(&b));
        assert!(
            s.contains("Closed: All criteria met."),
            "expected close reason line: {s}"
        );
    }

    #[test]
    fn reopened_bead_shows_reopened_state() {
        let mut b = bead("body", None);
        b.status = "open".into();
        b.closed_at = Some("2026-06-16T09:00:00Z".into());
        let s = flat(&build_lines(&b));
        assert!(s.contains("Reopened"), "expected Reopened state line: {s}");
    }

    #[test]
    fn created_by_is_visible_in_the_header() {
        let mut b = bead("body", None);
        b.created_by = Some("creator@example.com".into());
        let s = flat(&build_lines(&b));
        assert!(
            s.contains("creator"),
            "expected created_by visible in header: {s}"
        );
        assert!(
            !s.contains("creator@example.com"),
            "email domain should be trimmed like assignee: {s}"
        );
    }

    #[test]
    fn closed_at_renders_in_local_time_when_present() {
        let mut b = bead("body", None);
        b.created_at = Some("2026-06-15T12:00:00Z".into());
        b.updated_at = Some("2026-06-15T13:00:00Z".into());
        b.closed_at = Some("2026-06-16T09:00:00Z".into());
        let s = flat(&build_lines(&b));
        assert!(s.contains("Closed"), "expected a Closed timestamp: {s}");
        assert!(!s.contains("T09:00:00Z"), "raw closed_at leaked: {s}");
        assert!(s.contains("·"), "expected · separator: {s}");
    }

    #[test]
    fn year_shown_only_when_not_current_year() {
        let now_year = chrono::Local::now().year();
        let mut b_curr = bead("body", None);
        b_curr.created_at = Some(format!("{now_year}-06-15T12:00:00Z"));
        b_curr.updated_at = Some(format!("{now_year}-06-15T12:00:00Z"));
        let s_curr = flat(&build_lines(&b_curr));
        assert!(
            !s_curr.contains(&now_year.to_string()),
            "current year should be omitted: {s_curr}"
        );

        let mut b_old = bead("body", None);
        b_old.created_at = Some("2020-06-15T12:00:00Z".into());
        b_old.updated_at = Some("2020-06-15T12:00:00Z".into());
        let s_old = flat(&build_lines(&b_old));
        assert!(
            s_old.contains("2020"),
            "non-current year should be shown: {s_old}"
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

    // ---- relationship sections: Parent ↑ / Blocked by ← / Blocks → ---------

    /// A show-form dependency edge: an expanded issue with `dependency_type`.
    fn dep_show(id: &str, title: &str, kind: &str) -> Dependency {
        Dependency {
            id: Some(id.into()),
            title: Some(title.into()),
            edge_kind: Some(kind.into()),
            ..Default::default()
        }
    }

    /// A list-form dependency edge: `issue_id`/`depends_on_id` with `type`.
    fn dep_edge(other: &str, kind: &str) -> Dependency {
        Dependency {
            depends_on_id: Some(other.into()),
            dep_type: Some(kind.into()),
            ..Default::default()
        }
    }

    #[test]
    fn relationship_sections_render_in_order_parent_blocked_by_blocks() {
        let mut b = bead("body", None);
        b.dependencies.push(dep_edge("parent-1", "parent-child"));
        b.dependencies.push(dep_show("blk-1", "Blocker", "blocks"));
        b.dependents
            .push(dep_show("dep-1", "Depends on me", "blocks"));
        let s = flat(&build_lines(&b));
        let parent = s.find("Parent ↑").expect("Parent section");
        let blocked = s.find("Blocked by ←").expect("Blocked by section");
        let blocks = s.find("Blocks →").expect("Blocks section");
        assert!(parent < blocked, "Parent must precede Blocked by: {s}");
        assert!(blocked < blocks, "Blocked by must precede Blocks: {s}");
    }

    #[test]
    fn absent_relations_omit_their_sections() {
        let s = flat(&build_lines(&bead("body", None)));
        assert!(
            !s.contains("Parent ↑"),
            "no parent → no Parent section: {s}"
        );
        assert!(
            !s.contains("Blocked by ←"),
            "no blockers → no Blocked by section: {s}"
        );
        assert!(
            !s.contains("Blocks →"),
            "no dependents → no Blocks section: {s}"
        );
    }

    #[test]
    fn a_parent_only_bead_shows_only_the_parent_section() {
        let mut b = bead("body", None);
        b.dependencies.push(dep_edge("parent-1", "parent-child"));
        let s = flat(&build_lines(&b));
        assert!(s.contains("Parent ↑"), "Parent section expected: {s}");
        assert!(!s.contains("Blocked by ←"), "no blockers expected: {s}");
        assert!(!s.contains("Blocks →"), "no dependents expected: {s}");
    }

    #[test]
    fn the_top_level_dependent_count_line_is_removed() {
        let mut b = bead("body", None);
        b.dependency_count = 3;
        b.dependent_count = 2;
        b.comment_count = 1;
        let s = flat(&build_lines(&b));
        assert!(!s.contains("deps 3"), "deps count line must be gone: {s}");
        assert!(
            !s.contains("dependents 2"),
            "dependents count line must be gone: {s}"
        );
        assert!(
            !s.contains("deps 3 · dependents 2 · comments 1"),
            "summary line must be gone: {s}"
        );
    }

    #[test]
    fn blocked_by_reads_both_type_and_dependency_type_spellings() {
        let mut b = bead("body", None);
        b.dependencies.push(dep_edge("blk-list", "blocks"));
        b.dependencies
            .push(dep_show("blk-show", "Show Blocker", "blocks"));
        let s = flat(&build_lines(&b));
        assert!(s.contains("blk-list"), "list-spelling blocker missing: {s}");
        assert!(s.contains("blk-show"), "show-spelling blocker missing: {s}");
        assert!(s.contains("Blocked by ←"), "Blocked by header missing: {s}");
    }

    #[test]
    fn parent_edge_is_not_listed_as_a_blocker() {
        let mut b = bead("body", None);
        b.dependencies.push(dep_edge("parent-1", "parent-child"));
        let s = flat(&build_lines(&b));
        assert!(s.contains("Parent ↑"), "Parent section expected: {s}");
        assert!(
            !s.contains("Blocked by ←"),
            "parent-child edge must not appear as a blocker: {s}"
        );
    }

    #[test]
    fn blocks_section_lists_only_blocking_dependents() {
        let mut b = bead("body", None);
        b.dependents
            .push(dep_show("dep-blocks", "Blocks me", "blocks"));
        b.dependents
            .push(dep_show("dep-related", "Related", "depends-on"));
        let s = flat(&build_lines(&b));
        assert!(s.contains("dep-blocks"), "blocks dependent missing: {s}");
        assert!(
            !s.contains("dep-related"),
            "non-blocks dependent must not appear in Blocks: {s}"
        );
    }

    #[test]
    fn linked_beads_render_as_rows_with_id_and_title() {
        let mut b = bead("body", None);
        b.dependencies.push(dep_show("blk-1", "Blocker", "blocks"));
        b.dependents.push(dep_show("dep-1", "Downstream", "blocks"));
        let s = flat(&build_lines(&b));
        assert!(
            s.contains("blk-1 - Blocker"),
            "blocked-by row should show id - title: {s}"
        );
        assert!(
            s.contains("dep-1 - Downstream"),
            "blocks row should show id - title: {s}"
        );
    }

    #[test]
    fn linked_bead_without_title_renders_just_its_id() {
        let mut b = bead("body", None);
        b.dependencies.push(dep_edge("parent-only", "parent-child"));
        let s = flat(&build_lines(&b));
        assert!(s.contains("parent-only"), "parent id should show: {s}");
        assert!(
            !s.contains("parent-only - "),
            "no title → no dangling dash: {s}"
        );
    }

    // ---- link metadata: which rendered rows are jump targets ---------------

    #[test]
    fn build_content_reports_each_linked_row_with_its_line_index_and_id() {
        let mut b = bead("body", None);
        b.dependencies.push(dep_edge("parent-1", "parent-child"));
        b.dependencies.push(dep_show("blk-1", "Blocker", "blocks"));
        b.dependents.push(dep_show("dep-1", "Downstream", "blocks"));
        let content = build_content(&b, false);
        let ids: Vec<&str> = content.links.iter().map(|(_, id)| id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["parent-1", "blk-1", "dep-1"],
            "links must be reported in render order (parent, blocked-by, blocks): {:?}",
            ids
        );
        // Each reported line index must actually be a row whose text carries
        // that id, so render can map it to a screen rect without drifting.
        for (idx, id) in &content.links {
            let row = content
                .lines
                .get(*idx)
                .unwrap_or_else(|| panic!("link line index {idx} out of range"));
            let row_text: String = row.spans.iter().map(|s| s.content.as_ref()).collect();
            assert!(
                row_text.contains(id.as_str()),
                "link row at {idx} should contain id {id}, got {row_text:?}"
            );
        }
    }

    #[test]
    fn build_content_with_chip_appends_a_copy_chip_to_the_id_line() {
        let content = build_content(&bead("body", None), true);
        let id_line: String = content.lines[0]
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert!(
            id_line.contains("[copy]"),
            "modal id line should carry the [copy] chip: {id_line:?}"
        );
        assert!(
            id_line.starts_with("b-1"),
            "id must still lead the line: {id_line:?}"
        );
    }

    #[test]
    fn build_content_without_chip_has_no_copy_chip() {
        let content = build_content(&bead("body", None), false);
        let id_line: String = content.lines[0]
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert!(
            !id_line.contains("[copy]"),
            "passive surfaces must not show the chip: {id_line:?}"
        );
    }

    #[test]
    fn build_content_reports_no_links_when_there_are_no_relations() {
        let content = build_content(&bead("body", None), true);
        assert!(
            content.links.is_empty(),
            "no relations -> no link targets: {:?}",
            content.links
        );
    }

    // ---- comments: thread with author, markdown body, relative time ---------

    /// A comment with author, body, and an RFC3339 timestamp.
    fn comment(author: &str, text: &str, created_at: &str) -> Comment {
        Comment {
            author: Some(author.into()),
            text: Some(text.into()),
            created_at: Some(created_at.into()),
            ..Default::default()
        }
    }

    #[test]
    fn comments_section_renders_author_relative_and_absolute_time() {
        let now = chrono::Utc::now();
        let ts = (now - chrono::Duration::hours(3)).to_rfc3339();
        let mut b = bead("body", None);
        b.comments.push(comment("alice", "Looks good.", &ts));
        let s = flat(&build_lines(&b));
        assert!(s.contains("Comments"), "Comments header missing: {s}");
        assert!(s.contains("@alice"), "author missing: {s}");
        assert!(s.contains("3h ago"), "expected 3h ago relative age: {s}");
        assert!(s.contains("·"), "expected · separator: {s}");
        assert!(
            s.contains("AM") || s.contains("PM"),
            "expected absolute local 12h time: {s}"
        );
        assert!(!s.contains("+00:00"), "raw RFC3339 offset leaked: {s}");
    }

    #[test]
    fn comment_body_renders_as_markdown() {
        let mut b = bead("body", None);
        b.comments.push(comment(
            "bob",
            "## Notes\n\n- one\n- two\n\n`code`",
            "2026-06-15T12:00:00Z",
        ));
        let s = flat(&build_lines(&b));
        assert!(s.contains("Notes"), "heading text should render: {s}");
        assert!(s.contains("• one"), "list bullet should render: {s}");
        assert!(s.contains("• two"), "list bullet should render: {s}");
        assert!(s.contains("code"), "inline code text should render: {s}");
        assert!(!s.contains("##"), "raw heading markers leaked: {s}");
        assert!(!s.contains('`'), "raw code markers leaked: {s}");
    }

    #[test]
    fn multiple_comments_render_in_thread_order() {
        let mut b = bead("body", None);
        b.comments
            .push(comment("alice", "first comment", "2026-06-15T10:00:00Z"));
        b.comments
            .push(comment("bob", "second comment", "2026-06-15T12:00:00Z"));
        let s = flat(&build_lines(&b));
        let first = s.find("first comment").expect("first comment");
        let second = s.find("second comment").expect("second comment");
        assert!(first < second, "comments must keep thread order: {s}");
        assert!(
            s.contains("@alice") && s.contains("@bob"),
            "both authors missing: {s}"
        );
    }

    #[test]
    fn comment_author_trims_email_domain() {
        let mut b = bead("body", None);
        b.comments.push(comment(
            " commenter@example.com ",
            "hi",
            "2026-06-15T12:00:00Z",
        ));
        let s = flat(&build_lines(&b));
        assert!(s.contains("@commenter"), "local-part should show: {s}");
        assert!(
            !s.contains("@commenter@example.com"),
            "email domain should be trimmed: {s}"
        );
    }

    #[test]
    fn absent_comments_omit_the_comments_section() {
        let s = flat(&build_lines(&bead("body", None)));
        assert!(
            !s.contains("Comments"),
            "no comments → no Comments section: {s}"
        );
    }

    #[test]
    fn comment_without_timestamp_still_renders_author_and_body() {
        let mut b = bead("body", None);
        b.comments.push(Comment {
            author: Some("alice".into()),
            text: Some("no timestamp".into()),
            ..Default::default()
        });
        let s = flat(&build_lines(&b));
        assert!(s.contains("@alice"), "author should still show: {s}");
        assert!(s.contains("no timestamp"), "body should still show: {s}");
    }

    /// End-to-end through the section-builder seam using the rich show fixture:
    /// proves the real `bd show` comment shape parses and renders.
    #[test]
    fn comments_render_from_the_rich_show_fixture() {
        let raw = include_str!("../../tests/fixtures/show-rich.json");
        let beads = crate::bd::parse_list(raw).expect("show-rich.json parses");
        let s = flat(&build_lines(&beads[0]));
        assert!(s.contains("Comments"), "Comments header missing: {s}");
        assert!(s.contains("@user"), "comment author missing: {s}");
        assert!(s.contains("Looks good."), "comment body missing: {s}");
        assert!(s.contains("ago"), "relative age missing: {s}");
        assert!(s.contains("·"), "absolute time separator missing: {s}");
        assert!(
            !s.contains("2026-01-02T18:05:00Z"),
            "raw RFC3339 comment timestamp leaked: {s}"
        );
    }
}
