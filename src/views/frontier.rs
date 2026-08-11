//! The Frontier view: the frontier index (src/frontier.rs) as screen rows,
//! derived from the same loaded beads as the board with zero extra bd calls.
//!
//! Layout top to bottom: map beads (with their frontier children indented),
//! standalone ready work under an "Other ready" section, then the closed /
//! blocked rows under a "Blocked / Done" section shown only when the
//! Frontier-local C toggle is on. Every row carries its classification tag so
//! the kind of work is legible at a glance. h/l folds/unfolds a selected
//! map's children; Enter opens the existing detail.

use crate::app::App;
use crate::bd::types::Bead;
use crate::frontier::{self, Kind, Row, Tag};
use crate::ui::theme;
use crate::ui::widgets::{truncate, truncate_soft};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::Frame;

/// Fixed column widths (like the list's id column) so tags and ids align down
/// the view. `[prototype]` — the widest tag — is 11 cells.
const TAG_W: usize = 11;
const ID_W: usize = 13;

fn tag_style(tag: Tag) -> Style {
    Style::default().fg(match tag {
        Tag::Map => theme::MAUVE,
        Tag::Research => theme::SKY,
        Tag::Grilling => theme::PEACH,
        Tag::Prototype => theme::YELLOW,
        Tag::Task => theme::SUBTEXT,
        Tag::Spec => theme::GREEN,
    })
}

fn push_header(
    lines: &mut Vec<Line<'static>>,
    ids: &mut Vec<Option<String>>,
    label: &str,
    n: usize,
) {
    lines.push(Line::from(vec![Span::styled(
        format!("   {label} ({n})"),
        Style::default()
            .fg(theme::OVERLAY1)
            .add_modifier(Modifier::BOLD),
    )]));
    ids.push(None);
}

/// One frontier row: fixed tag + id columns, then the title taking the rest.
fn row_line(w: usize, row: &Row, b: &Bead, app: &App, map_children: usize) -> Line<'static> {
    let mut spans: Vec<Span> = Vec::new();
    let mut fixed = 0usize;

    match row.kind {
        Kind::Map => {
            let arrow = if app.frontier_collapsed.contains(&row.id) {
                "▸"
            } else {
                "▾"
            };
            spans.push(Span::raw("  "));
            spans.push(Span::styled(arrow, Style::default().fg(theme::OVERLAY1)));
            spans.push(Span::raw(" "));
            fixed += 4;

            spans.push(Span::styled(
                truncate(&format!("[{}]", row.tag.label()), TAG_W),
                tag_style(row.tag),
            ));
            fixed += TAG_W + 1;

            spans.push(Span::styled(
                format!("{} ", theme::priority_glyph(b.priority)),
                Style::default().fg(theme::priority_color(b.priority)),
            ));
            fixed += 3;

            spans.push(Span::styled(
                format!("{} ", truncate(&b.id, ID_W)),
                Style::default().fg(theme::OVERLAY1),
            ));
            fixed += ID_W + 1;

            let suffix = format!(" ({map_children})");
            fixed += suffix.chars().count();
            let title_w = w.saturating_sub(fixed).max(3);
            spans.push(Span::styled(
                truncate_soft(&b.title, title_w),
                Style::default()
                    .fg(theme::TEXT)
                    .add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(suffix, Style::default().fg(theme::OVERLAY0)));
        }
        Kind::Child | Kind::Other | Kind::Folded => {
            let indent = if row.kind == Kind::Child { 4 } else { 2 };
            spans.push(Span::raw(" ".repeat(indent)));
            fixed += indent;

            spans.push(Span::styled(
                truncate(&format!("[{}]", row.tag.label()), TAG_W),
                tag_style(row.tag),
            ));
            fixed += TAG_W + 1;

            spans.push(Span::styled(
                format!("{} ", truncate(&b.id, ID_W)),
                Style::default().fg(theme::OVERLAY1),
            ));
            fixed += ID_W + 1;

            let mut suffix = "";
            let mut suffix_style = Style::default();
            if row.kind == Kind::Folded {
                // Closed rows read as done (✓); only open-but-blocked rows show
                // the red blocked dot, matching the "Blocked / Done" header.
                if b.is_closed() {
                    suffix = " ✓";
                    suffix_style = Style::default().fg(theme::GREEN);
                } else {
                    suffix = " ●";
                    suffix_style = Style::default().fg(theme::RED);
                }
                fixed += suffix.chars().count();
            }

            let title_style = if row.kind == Kind::Folded {
                Style::default().fg(theme::OVERLAY1)
            } else {
                Style::default().fg(theme::TEXT)
            };
            let title_w = w.saturating_sub(fixed).max(3);
            spans.push(Span::styled(truncate_soft(&b.title, title_w), title_style));
            if row.kind == Kind::Folded {
                spans.push(Span::styled(suffix, suffix_style));
            }
        }
    }

    Line::from(spans)
}

pub fn render(f: &mut Frame, area: Rect, app: &mut App) {
    let all = frontier::frontier_rows(&app.beads);
    let visible = app.frontier_visible();

    let mut child_counts: std::collections::HashMap<&str, usize> = Default::default();
    for r in &all {
        if r.kind == Kind::Child {
            // Count only children still on the frontier after the text filter,
            // regardless of the map fold (mirrors List's group count, which
            // survives a collapse). A closed/blocked child is already folded
            // out of the index and never counted.
            let passes = app
                .beads
                .iter()
                .find(|x| x.id == r.id)
                .is_some_and(|b| app.passes_filter(b));
            if passes {
                if let Some(m) = r.map.as_deref() {
                    *child_counts.entry(m).or_insert(0) += 1;
                }
            }
        }
    }

    let other_count = visible.iter().filter(|r| r.kind == Kind::Other).count();
    let folded_count = visible.iter().filter(|r| r.kind == Kind::Folded).count();

    let w = area.width as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut ids: Vec<Option<String>> = Vec::new();

    let mut other_seen = false;
    let mut folded_seen = false;

    for row in &visible {
        let Some(b) = app.beads.iter().find(|x| x.id == row.id) else {
            continue;
        };
        match row.kind {
            Kind::Other if !other_seen => {
                other_seen = true;
                push_header(&mut lines, &mut ids, "Other ready", other_count);
            }
            Kind::Folded if !folded_seen => {
                folded_seen = true;
                push_header(&mut lines, &mut ids, "Blocked / Done", folded_count);
            }
            _ => {}
        }
        let children = child_counts.get(row.id.as_str()).copied().unwrap_or(0);
        lines.push(row_line(w, row, b, app, children));
        ids.push(Some(row.id.clone()));
    }

    // Under the open tickets, a hint for the launch keys (the fold's header is
    // "Blocked / Done" — the launch shortcuts never apply there).
    if visible.iter().any(|r| r.kind != Kind::Folded) {
        lines.push(Line::from(vec![Span::styled(
            "  Space / L: launch a map or child · Enter: detail · h/l: fold a map",
            Style::default().fg(theme::OVERLAY0),
        )]));
        ids.push(None);
    }

    if visible.is_empty() {
        lines.push(Line::from(Span::styled(
            "  no ready beads - C shows this fold's done/blocked · g for global scope",
            Style::default().fg(theme::OVERLAY0),
        )));
        ids.push(None);
    }

    super::render_lines(f, area, app, lines, ids);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use crate::model::{Context, Mode, Scope};
    use ratatui::{backend::TestBackend, Terminal};

    const FIXTURE: &str = include_str!("../../tests/fixtures/frontier.json");

    fn frontier_app() -> App {
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.beads = crate::bd::parse_list(FIXTURE).unwrap();
        app.context = Context::Frontier;
        app
    }

    fn render_text(app: &mut App) -> String {
        let backend = TestBackend::new(90, 30);
        let mut term = Terminal::new(backend).unwrap();
        term.draw(|f| {
            render(f, f.area(), app);
        })
        .unwrap();
        term.backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect()
    }

    #[test]
    fn renders_maps_children_and_other_rows_with_tags() {
        let text = render_text(&mut frontier_app());
        assert!(text.contains("Map E: frontend effort"));
        assert!(text.contains("[map]"));
        assert!(text.contains("Child A of map-e"));
        assert!(text.contains("[task]"));
        assert!(text.contains("Spec without a map"));
        assert!(text.contains("Other ready"));
        // Folded rows stay hidden until the local done toggle is on.
        assert!(!text.contains("Done one"));
        assert!(!text.contains("Blocked / Done"));
    }

    #[test]
    fn local_done_toggle_reveals_the_folded_section() {
        let mut app = frontier_app();
        app.toggle_frontier_done();
        let text = render_text(&mut app);
        assert!(text.contains("Blocked / Done"));
        assert!(text.contains("Done child one"));
    }

    #[test]
    fn empty_state_shows_when_there_are_no_ready_beads() {
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.context = Context::Frontier;
        let text = render_text(&mut app);
        assert!(text.contains("no ready beads"));
    }

    #[test]
    fn folding_a_map_hides_its_children_from_the_render() {
        let mut app = frontier_app();
        app.select("map-e".into());
        app.nav_horiz(-1); // h folds map-e
        let text = render_text(&mut app);
        assert!(!text.contains("Child A of map-e"));
        assert!(text.contains("Map E: frontend effort"));
    }
}
