//! The Maps view: the wayfinder map index as flat rows — every `Kind::Map`
//! row of the frontier derivation, one per line, with its classification tag
//! and child count. A wayfinder surface for maps; a plain bd user never has to
//! select it (Board is the home context).

use crate::app::App;
use crate::bd::types::Bead;
use crate::frontier::{self, Row};
use crate::ui::theme;
use crate::ui::widgets::truncate_soft;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::Frame;

const ID_W: usize = 13;

fn row_line(w: usize, row: &Row, b: &Bead, map_children: usize) -> Line<'static> {
    let mut spans: Vec<Span> = Vec::new();
    let mut fixed = 0usize;

    spans.push(Span::raw("  "));
    fixed += 2;

    spans.push(Span::styled(
        format!("[{}]", row.tag.label()),
        Style::default().fg(theme::MAUVE),
    ));
    fixed += 11 + 1;

    spans.push(Span::styled(
        format!("{} ", theme::priority_glyph(b.priority)),
        Style::default().fg(theme::priority_color(b.priority)),
    ));
    fixed += 3;

    spans.push(Span::styled(
        format!("{} ", truncate_soft(&b.id, ID_W)),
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

    Line::from(spans)
}

pub fn render(f: &mut Frame, area: Rect, app: &mut App) {
    let w = area.width as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut ids: Vec<Option<String>> = Vec::new();

    let maps = app.maps_visible();
    let mut child_counts: std::collections::HashMap<String, usize> = Default::default();
    for r in frontier::frontier_rows(&app.beads) {
        if r.kind == frontier::Kind::Child {
            if let Some(m) = r.map.as_deref() {
                *child_counts.entry(m.to_owned()).or_insert(0) += 1;
            }
        }
    }

    for row in &maps {
        let Some(b) = app.beads.iter().find(|x| x.id == row.id) else {
            continue;
        };
        let children = child_counts.get(&row.id).copied().unwrap_or(0);
        lines.push(row_line(w, row, b, children));
        ids.push(Some(row.id.clone()));
    }

    if !maps.is_empty() {
        lines.push(Line::from(vec![Span::styled(
            "  Space / L: launch wayfinder · Enter: detail",
            Style::default().fg(theme::OVERLAY0),
        )]));
        ids.push(None);
    }

    if maps.is_empty() {
        lines.push(Line::from(Span::styled(
            "  no wayfinder maps - tag an epic wayfinder:map to map the work",
            Style::default().fg(theme::OVERLAY0),
        )));
        ids.push(None);
    }

    super::render_lines(f, area, app, lines, ids);
}
