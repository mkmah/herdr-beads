//! View-independent state: the side-stack contexts, the Board display modes,
//! the shell focus (side stack vs main view), the scope (repo vs global), the
//! launch mode (docked vs floating popup), and the bd status vocabulary that
//! drives the Board list groups and Kanban columns.

/// The status columns/groups, in board order. Mirrors bd 1.1.0 built-ins.
/// Unknown/custom statuses are appended after these at render time.
pub const STATUS_ORDER: &[&str] = &[
    "open",
    "in_progress",
    "blocked",
    "hooked",
    "deferred",
    "pinned",
    "closed",
];

/// Glyph + category for a status (category unused for now but kept for parity
/// with `bd statuses`).
pub fn status_glyph(status: &str) -> &'static str {
    match status {
        "open" => "○",
        "in_progress" => "◐",
        "blocked" => "●",
        "deferred" => "❄",
        "closed" => "✓",
        "pinned" => "📌",
        "hooked" => "◇",
        _ => "•",
    }
}

pub fn status_label(status: &str) -> String {
    match status {
        "open" => "Open".into(),
        "in_progress" => "In Progress".into(),
        "blocked" => "Blocked".into(),
        "deferred" => "Deferred".into(),
        "closed" => "Closed".into(),
        "pinned" => "Pinned".into(),
        "hooked" => "Hooked".into(),
        other => {
            // Title-case a custom status for display.
            let mut c = other.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => other.into(),
            }
        }
    }
}

/// Rank a status for ordering; known statuses first (board order), unknowns last.
pub fn status_rank(status: &str) -> usize {
    STATUS_ORDER
        .iter()
        .position(|s| *s == status)
        .unwrap_or(STATUS_ORDER.len())
}

/// The shell's navigation surfaces, selectable from the persistent side stack.
/// Only one is active at a time; its selection drives the large main view.
/// Board is the home screen (its status-grouped list is what the app opens
/// into). Frontier and Maps are wayfinder surfaces that a plain bd user never
/// has to select.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Context {
    Board,
    Frontier,
    /// The wayfinder map index: only the `Kind::Map` rows of the frontier
    /// derivation.
    Maps,
}

impl Context {
    /// The stack order, top to bottom: Board (home) → Frontier → Maps.
    pub const ALL: [Context; 3] = [Context::Board, Context::Frontier, Context::Maps];

    pub fn title(self) -> &'static str {
        match self {
            Context::Board => "Board",
            Context::Frontier => "Frontier",
            Context::Maps => "Maps",
        }
    }
}

/// How a Context renders its data. Only the Board context carries display
/// modes today; Frontier and Maps always render their list rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayMode {
    List,
    Kanban,
}

/// A concrete renderable surface: the active context plus, for Board, the
/// display mode. The single source of "which screen is up", shared by the
/// activity-bar title and the status-bar footer — the footer may only list
/// the keys valid on the surface it is drawn for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    BoardList,
    BoardKanban,
    Frontier,
    Maps,
}

impl Surface {
    /// The surface the given context/display-mode pair renders. Frontier and
    /// Maps ignore the display mode (they always render lists).
    pub fn board(context: Context, display: DisplayMode) -> Surface {
        match (context, display) {
            (Context::Board, DisplayMode::Kanban) => Surface::BoardKanban,
            (Context::Board, _) => Surface::BoardList,
            (Context::Frontier, _) => Surface::Frontier,
            (Context::Maps, _) => Surface::Maps,
        }
    }
}

/// Which surface owns the keyboard's j/k movement: the side stack (its
/// selection is the active context) or the large main view (its selection is
/// a bead row).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Side,
    Main,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stack_orders_board_frontier_then_maps() {
        assert_eq!(Context::ALL.len(), 3);
        assert_eq!(Context::ALL[0], Context::Board);
        assert_eq!(Context::ALL[1], Context::Frontier);
        assert_eq!(Context::ALL[2], Context::Maps);
        assert_eq!(Context::Board.title(), "Board");
        assert_eq!(Context::Frontier.title(), "Frontier");
        assert_eq!(Context::Maps.title(), "Maps");
    }

    #[test]
    fn surface_is_the_active_context_plus_the_board_display_mode() {
        assert_eq!(
            Surface::board(Context::Board, DisplayMode::List),
            Surface::BoardList
        );
        assert_eq!(
            Surface::board(Context::Board, DisplayMode::Kanban),
            Surface::BoardKanban
        );
        assert_eq!(
            Surface::board(Context::Frontier, DisplayMode::Kanban),
            Surface::Frontier
        );
        assert_eq!(
            Surface::board(Context::Maps, DisplayMode::List),
            Surface::Maps
        );
    }

    #[test]
    fn both_launch_modes_open_on_the_board_home_context() {
        assert_eq!(Mode::Dock.default_context(), Context::Board);
        assert_eq!(Mode::Popup.default_context(), Context::Board);
    }
}

/// How the board was launched: a narrow docked side panel, or a wide floating
/// popup. Affects the default view and layout density only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Dock,
    Popup,
}

impl Mode {
    /// Both launch modes open into the Board home context (its List display
    /// mode renders the status-grouped home screen).
    pub fn default_context(self) -> Context {
        Context::Board
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Repo,
    Global,
}

impl Scope {
    pub fn label(self) -> &'static str {
        match self {
            Scope::Repo => "repo",
            Scope::Global => "global",
        }
    }

    pub fn toggled(self) -> Scope {
        match self {
            Scope::Repo => Scope::Global,
            Scope::Global => Scope::Repo,
        }
    }
}
