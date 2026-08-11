//! Top-level compositor: activity bar, body (side stack + view + optional
//! detail pane), status bar, and the modal/overlay layers.

pub mod theme;
pub mod widgets;

use crate::app::App;
use crate::model::Surface;
use crate::views;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::Frame;

/// Width of the persistent side stack column (the navigation surface).
pub const SIDE_STACK_W: u16 = 14;

pub fn render(f: &mut Frame, app: &mut App) {
    app.hits.clear();
    let area = f.area();

    // The Zoom view owns the whole terminal while open: the shell (activity
    // bar, side stack, board, status bar) recedes entirely. The zoom view
    // draws its own full-screen frame. No other overlay can be open at the
    // same time (the zoom swallows every key that could open one).
    if app.zoom.is_some() {
        views::detail::render_zoom(f, area, app);
        return;
    }

    let rows = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .split(area);

    widgets::render_activity_bar(f, rows[0], app);

    let body = rows[1];
    let (side, main_area) = if body.width > SIDE_STACK_W {
        let cols =
            Layout::horizontal([Constraint::Length(SIDE_STACK_W), Constraint::Min(0)]).split(body);
        widgets::render_side_stack(f, cols[0], app);
        (Some(cols[0]), cols[1])
    } else {
        // Too narrow for the stack: render the main view only; the stack is
        // still reachable through the keyboard.
        (None, body)
    };
    app.hits.side_rect = side;

    render_view(f, main_area, app);

    widgets::render_status_bar(f, rows[2], app);

    if let Some(fm) = app.create_form.as_ref() {
        widgets::render_create_form(f, area, fm);
    }
    if let Some(p) = app.launch_picker.as_ref() {
        widgets::render_launch_picker(f, area, &app.config, &mut app.hits, p);
    }
    if app.input.is_some() {
        widgets::render_input(f, area, app);
    }
    if app.show_help {
        widgets::render_help(f, area);
    }
    if app.status_pick {
        widgets::render_status_pick(f, area, app);
    }
}

fn render_view(f: &mut Frame, area: Rect, app: &mut App) {
    match app.surface() {
        Surface::BoardList => views::list::render(f, area, app),
        Surface::BoardKanban => views::kanban::render(f, area, app),
        Surface::Frontier => views::frontier::render(f, area, app),
        Surface::Maps => views::maps::render(f, area, app),
    }
}
