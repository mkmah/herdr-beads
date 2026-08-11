//! Top-level compositor: activity bar, body (side stack + view + optional
//! detail pane), status bar, and the modal/overlay layers.

pub mod theme;
pub mod widgets;

use crate::app::App;
use crate::model::{Context, DisplayMode};
use crate::views;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::Frame;

/// Width of the persistent side stack column (the navigation surface).
pub const SIDE_STACK_W: u16 = 14;

pub fn render(f: &mut Frame, app: &mut App) {
    app.hits.clear();
    let area = f.area();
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

    let want_detail = app.show_detail && !is_kanban(app);
    if want_detail && main_area.width > 70 {
        // wide: detail beside the board
        let detail_w = (main_area.width / 3).clamp(30, 52);
        let cols =
            Layout::horizontal([Constraint::Min(0), Constraint::Length(detail_w)]).split(main_area);
        render_view(f, cols[0], app);
        views::detail::render_side(f, cols[1], app);
    } else if want_detail {
        // narrow sidebar: float the detail on top of the main view (Clear-backed
        // modal) instead of splitting it below, so the full view stays put and
        // the side stack stays visible.
        render_view(f, main_area, app);
        views::detail::render_float(f, main_area, app);
    } else {
        render_view(f, main_area, app);
    }

    widgets::render_status_bar(f, rows[2], app);

    if app.detail_modal {
        views::detail::render_modal(f, area, app);
    }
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

/// True when the Board is rendering as Kanban (the only surface where the
/// detail pane collapses into the modal rather than splitting the layout).
pub fn is_kanban(app: &App) -> bool {
    app.context == Context::Board && app.display == DisplayMode::Kanban
}

fn render_view(f: &mut Frame, area: Rect, app: &mut App) {
    match app.context {
        Context::Board => match app.display {
            DisplayMode::List => views::list::render(f, area, app),
            DisplayMode::Kanban => views::kanban::render(f, area, app),
        },
        Context::Frontier => views::frontier::render(f, area, app),
        Context::Maps => views::maps::render(f, area, app),
    }
}
