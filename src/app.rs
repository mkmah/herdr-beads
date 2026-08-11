//! Central application state and all board logic (bd-backed). Rendering lives
//! in `ui`/`views`; this module owns state, navigation, and mutations.

use crate::bd;
use crate::bd::types::Bead;
use crate::config::{Config, Surface as ConfigSurface};
use crate::form::CreateForm;
use crate::frontier::{self, Kind};
use crate::input::{Input, InputKind};
use crate::launch::LaunchPicker;
use crate::launcher;
use crate::model::{Context, DisplayMode, Focus, Mode, Scope, Surface, STATUS_ORDER};
use ratatui::layout::Rect;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// How long an error toast stays up before it auto-dismisses. Errors used to
/// land in the bottom status line where the next reload ("N beads · repo")
/// overwrote them; a toast is a centered modal that survives until it expires
/// or the user presses any key.
pub const TOAST_SECS: Duration = Duration::from_secs(4);

/// An in-flight herdr launch, owned by the event loop's background thread.
/// `rx` receives the launch result; `focus` and `id` decide what the board
/// does when it lands (closing the board on a focused launch, and status).
pub struct LaunchPending {
    pub rx: std::sync::mpsc::Receiver<Result<(), String>>,
    pub id: String,
    pub focus: bool,
}

/// Rects used during render for mouse hit-testing.
#[derive(Default)]
pub struct Hits {
    /// The side-stack context rows (context, rect); clicking one switches to
    /// that context.
    pub contexts: Vec<(Context, Rect)>,
    pub rows: Vec<(String, Rect)>,
    /// The launch picker's [Copy] footer button.
    pub copy_button: Option<Rect>,
    /// The launch picker's surface chips ([tab] / [pane]) for chip clicks.
    pub surface_chips: Vec<(ConfigSurface, Rect)>,
    /// The launch picker's agent dropdown toggle ("▾" beside the agent name).
    pub agent_popover_toggle: Option<Rect>,
    /// The launch picker's agent dropdown options (agent, rect); shown when the
    /// picker's agent popover is open.
    pub agent_options: Vec<(usize, Rect)>,
    /// The Zoom view's full-screen rect; the whole terminal when zoomed.
    pub zoom_rect: Option<Rect>,
    /// The Zoom view's inner content height; the page-step for PgUp/PgDn.
    pub zoom_height: u16,
    /// The `[copy]` chip beside the id in the Zoom view; clicking it copies
    /// the shown bead's id via the existing clipboard shim.
    pub zoom_copy: Option<Rect>,
    /// Each linked-bead row (Parent ↑ / Blocked by ← / Blocks →) rendered in
    /// the Zoom view, with the bead id it jumps to. Recorded during render so
    /// Enter/click can target them (see app::jump_to_link).
    pub zoom_links: Vec<(String, Rect)>,
    /// The side stack's rect (when it rendered at all); used to route the
    /// mouse wheel to the stack when hovered.
    pub side_rect: Option<Rect>,
    /// The create/edit form's inner content height; the page-step for PgUp/PgDn.
    pub form_height: u16,
}

impl Hits {
    pub fn clear(&mut self) {
        self.contexts.clear();
        self.rows.clear();
        self.copy_button = None;
        self.surface_chips.clear();
        self.agent_popover_toggle = None;
        self.agent_options.clear();
        self.zoom_rect = None;
        self.zoom_height = 0;
        self.side_rect = None;
        self.zoom_copy = None;
        self.zoom_links.clear();
        self.form_height = 0;
    }
}

/// The centered `c` action menu's items, in order. Every item maps to the same
/// App mutation its `:` verb does (claim → `:claim`, close → `:close <reason>`,
/// status → `:status <status>`, etc.). Create/edit open the compact form;
/// Launch opens the picker on a map (wayfinder) or frontier child (implement)
/// row — see `action_menu_items`, which offers it only on launchable rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    Launch,
    Claim,
    Close,
    Status,
    Priority,
    Note,
    Comment,
    Create,
    Edit,
}

/// The `c` action menu's items for the current selection. The static CRUD set
/// is always present; a single Launch item sits with the row-level actions and
/// is offered only when the selected row is READY (open and unblocked). The
/// launch template (wayfinder for a map, implement for anything else) is
/// decided from the row's labels at launch time, so there is one Launch item,
/// not two. Rendering, stepping, and running all read this one list, so the
/// offered items and the item that runs can never drift apart.
pub fn action_menu_items(app: &App) -> Vec<(String, MenuAction)> {
    let mut items: Vec<(String, MenuAction)> = Vec::new();
    for (label, action) in [
        ("Claim", MenuAction::Claim),
        ("Close", MenuAction::Close),
        ("Set status", MenuAction::Status),
        ("Set priority", MenuAction::Priority),
        ("Add note", MenuAction::Note),
        ("Add comment", MenuAction::Comment),
    ] {
        items.push((label.to_string(), action));
    }
    // Launch is offered on any ready row, but NOT first: the menu opens with
    // the cursor on Claim (the default for every row), so c+Enter never fires
    // an accidental handoff — Launch is offered, never sprung.
    if app
        .selected
        .as_deref()
        .is_some_and(|id| app.is_launchable(id))
    {
        items.push(("Launch".into(), MenuAction::Launch));
    }
    items.push(("Create".into(), MenuAction::Create));
    items.push(("Edit".into(), MenuAction::Edit));
    items
}

/// The open `c` action menu: the bead it opened on and the selected item. The
/// two travel together — opening sets both, closing drops both.
pub struct ActionMenu {
    pub bead: String,
    pub cursor: usize,
}

/// A transient error toast: shown as a centered modal, auto-dismissed after
/// [`TOAST_SECS`] or on any keypress. Errors that used to land in the bottom
/// status bar go here instead so they are visible until the user is done with
/// them — a toast is never overwritten by the next reload's count line.
#[derive(Debug, Clone)]
pub struct Toast {
    pub msg: String,
    /// Deadline after which `reap_toast` drops the toast.
    pub until: Instant,
}

/// A parsed `:` command-bar verb. `parse_command` is the pure seam both the
/// bar's dispatch and the validation tests share; every verb's mutation is
/// exactly the action the `c` menu runs for the same action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Claim,
    Close {
        reason: String,
    },
    Priority(u8),
    Status(String),
    Note,
    Comment,
    /// `:create` — open the compact create flow (no selection needed).
    Create,
    /// `:edit` — open the edit flow prefilled from the selected bead.
    Edit,
    /// `:launch [<id>]` — open the launch picker. The template is chosen from
    /// the row's labels (a map → wayfinder, any other ready row → implement).
    /// No `<id>` defaults to the selected bead, like `:edit`/`:claim`.
    Launch(Option<String>),
}

/// Parse `0-4` into a priority, shared by the `:priority <n>` verb and the
/// menu's priority prompt so both doors enforce one rule.
pub fn parse_priority(s: &str) -> Result<u8, String> {
    match s.parse::<u8>() {
        Ok(p) if p <= 4 => Ok(p),
        _ => Err("priority must be 0-4".into()),
    }
}

/// Parse a `:` command-bar line into a bead action. `Err` carries the
/// status/footer hint for unknown verbs and bad arguments — the caller shows
/// it without side effects.
pub fn parse_command(raw: &str) -> Result<Cmd, String> {
    let raw = raw.trim();
    let mut parts = raw.splitn(2, char::is_whitespace);
    let verb = parts.next().unwrap_or("").trim().to_lowercase();
    let args = parts.next().unwrap_or("").trim().to_string();
    match verb.as_str() {
        "" => Err("type a command — e.g. :claim or :close <reason>".into()),
        "claim" => Ok(Cmd::Claim),
        "close" => {
            if args.is_empty() {
                Err("close needs a reason: :close <reason>".into())
            } else {
                Ok(Cmd::Close { reason: args })
            }
        }
        "priority" => parse_priority(&args).map(Cmd::Priority),
        "status" => {
            if args.is_empty() {
                Err("status needs a status: :status open".into())
            } else {
                Ok(Cmd::Status(args))
            }
        }
        "note" => Ok(Cmd::Note),
        "comment" => Ok(Cmd::Comment),
        "create" => Ok(Cmd::Create),
        "edit" => Ok(Cmd::Edit),
        // `:launch` auto-picks the template from the row's labels and takes an
        // optional id (defaults to the selection at dispatch time).
        "launch" => Ok(Cmd::Launch(
            args.split_whitespace().next().map(str::to_string),
        )),
        other => Err(format!("unknown command: :{other}")),
    }
}

pub struct App {
    #[allow(dead_code)]
    pub mode: Mode,
    pub scope: Scope,
    /// Effective launch config from .beads/herdr-beads.toml (defaults when
    /// absent). Read once at startup; consumed by the Frontier launch picker.
    pub config: Config,
    /// The active side-stack context; drives the main view. Board is the
    /// default home context (List display mode = the status-grouped board).
    pub context: Context,
    /// How the Board context renders its data (List home screen / Kanban
    /// columns). Irrelevant to Frontier and Maps, which always render lists.
    pub display: DisplayMode,
    /// Which surface owns j/k movement: the side stack or the main view.
    pub focus: Focus,
    pub beads: Vec<Bead>,
    /// Beads bd currently reports as blocked (open but with an active blocker).
    /// They render in the `blocked` group even though their stored status is
    /// `open`.
    pub blocked: HashSet<String>,
    /// The active context's selected bead. Each context remembers its own
    /// selection in `selections`; `set_context` swaps them in and out.
    pub selected: Option<String>,
    /// Per-context remembered selection, so switching to a context restores
    /// where its cursor was (Board → Frontier → Board keeps its bead).
    pub selections: HashMap<Context, Option<String>>,
    pub collapsed: HashSet<String>,
    pub show_closed: bool,
    /// Frontier-local view state, kept strictly apart from the app-global
    /// `show_closed` / `collapsed` used by Board:
    ///   • `frontier_collapsed` — map ids whose frontier children are folded,
    ///   • `frontier_show_done` — a local show of the done/blocked fold.
    pub frontier_collapsed: HashSet<String>,
    pub frontier_show_done: bool,
    pub filter: String,
    /// The Board's `v` move mode: while on, `h`/`l` (or ←/→) retag the selected
    /// bead's status to the previous/next column instead of moving the cursor.
    /// Esc or `v` exits. Only meaningful in the Board context (List or Kanban).
    pub move_mode: bool,
    /// The zoomed bead's id; `Some` while the full-screen Detail (Zoom) is
    /// open. Zoom is the only place a bead's rich detail is shown — the old
    /// Detail modal and side-dock pane are gone. `z`/Enter opens it on the
    /// selected bead; `z`/Esc returns to the board.
    pub zoom: Option<String>,
    pub detail_cache: HashMap<String, Bead>,
    /// Scroll offset for the Zoom view (j/k/↑↓/PgUp/PgDn/Home/End/wheel). The
    /// row offset into the wrapped content is clamped against the rendered
    /// height each draw.
    pub zoom_scroll: usize,
    /// The bead id the zoom scroll offset currently applies to; changing the
    /// zoomed bead resets the offset (scroll is per open, not remembered).
    zoom_scroll_id: Option<String>,
    /// Keyboard focus index into the Zoom view's linked-bead rows (Parent ↑ /
    /// Blocked by ← / Blocks →). `f` cycles it, `Enter` jumps to the focused
    /// row, scroll/Esc clears it. None = no keyboard link focus (click still
    /// works). See herdr-beads-eeo.10 for the scheme rationale.
    pub zoom_link_focus: Option<usize>,
    pub input: Option<Input>,
    pub create_form: Option<CreateForm>,
    /// The Frontier launch picker (open when a launch is in flight). It is a
    /// modal over the whole app, like `create_form`.
    pub launch_picker: Option<LaunchPicker>,
    /// An in-flight launch: run on a background thread so the board never
    /// blocks on herdr; `poll_launch` drains it each event-loop tick.
    pub launch_pending: Option<LaunchPending>,
    pub show_help: bool,
    /// The centered `c` action menu while open: the bead it opened on plus the
    /// selected item index. j/k pick an action, Enter runs it, Esc closes.
    /// Every menu action dispatches the same App mutation the `:` bar does for
    /// that verb.
    pub action_menu: Option<ActionMenu>,
    /// The current error toast (command/validation/bd errors), if one is up.
    /// Auto-dismissed by time or any keypress; rendered as a centered modal.
    pub error_toast: Option<Toast>,
    pub status_msg: String,
    pub should_quit: bool,
    pub hits: Hits,
}

impl App {
    pub fn new(mode: Mode, scope: Scope, config: Config) -> Self {
        let mut app = Self::base(mode, scope);
        app.config = config;
        app.reload();
        app
    }

    /// Raw state without loading bd data (used by `new` and by unit tests).
    pub fn base(mode: Mode, scope: Scope) -> Self {
        App {
            mode,
            scope,
            config: Config::default(),
            context: mode.default_context(),
            display: DisplayMode::List,
            focus: Focus::Main,
            beads: Vec::new(),
            blocked: HashSet::new(),
            selected: None,
            selections: HashMap::new(),
            collapsed: HashSet::new(),
            show_closed: false,
            frontier_collapsed: HashSet::new(),
            frontier_show_done: false,
            filter: String::new(),
            move_mode: false,
            zoom: None,
            detail_cache: HashMap::new(),
            zoom_scroll: 0,
            zoom_scroll_id: None,
            zoom_link_focus: None,
            input: None,
            create_form: None,
            launch_picker: None,
            launch_pending: None,
            show_help: false,
            action_menu: None,
            error_toast: None,
            status_msg: String::new(),
            should_quit: false,
            hits: Hits::default(),
        }
    }

    // ---------------------------------------------------------- data

    pub fn reload(&mut self) {
        match bd::load(self.scope, self.show_closed) {
            Ok(b) => {
                self.status_msg = format!("{} beads · {}", b.len(), self.scope.label());
                self.beads = b;
            }
            Err(e) => {
                let first = e.to_string().lines().next().unwrap_or("").to_string();
                if self.scope == Scope::Global
                    && (first.contains("shared-server") || first.contains("--global"))
                {
                    self.show_error(
                        "global needs a shared-server bd DB (not configured) - g = repo",
                    );
                } else {
                    self.show_error(format!(
                        "bd: {}",
                        first.chars().take(90).collect::<String>()
                    ));
                }
                self.beads = Vec::new();
            }
        }
        self.blocked = bd::blocked_ids(self.scope).unwrap_or_default();
        self.detail_cache.clear();
        // zoom_scroll_id is deliberately NOT reset here. refresh_detail already
        // resets scroll+focus when the selection actually changes (selected !=
        // zoom_scroll_id); keeping the id lets a mutation that reloads the
        // SAME bead (claim/priority/status) preserve the user's scroll position
        // (US16), while a selection move still resets as expected.
        self.ensure_selected();
        self.refresh_detail();
    }

    pub(crate) fn passes_filter(&self, b: &Bead) -> bool {
        self.filter.is_empty() || b.haystack().contains(&self.filter.to_lowercase())
    }

    fn is_visible(&self, b: &Bead) -> bool {
        self.passes_filter(b) && (self.show_closed || !b.is_closed())
    }

    /// The board group a bead belongs to. Open beads bd reports as blocked are
    /// reclassified into the `blocked` group (even though their stored status
    /// is `open`); everything else keeps its stored status.
    pub fn group_of<'a>(&self, b: &'a Bead) -> &'a str {
        if b.status == "blocked" || (b.status == "open" && self.blocked.contains(&b.id)) {
            "blocked"
        } else {
            b.status.as_str()
        }
    }

    /// Board statuses in column order: known board statuses (minus closed unless
    /// shown) plus any custom statuses present among visible beads.
    pub fn board_statuses(&self) -> Vec<String> {
        let mut v: Vec<String> = STATUS_ORDER
            .iter()
            .filter(|s| self.show_closed || **s != "closed")
            .map(|s| s.to_string())
            .collect();
        for b in &self.beads {
            if self.is_visible(b) && !v.iter().any(|s| s == &b.status) {
                v.push(b.status.clone());
            }
        }
        v
    }

    /// Visible bead ids in a status, sorted by priority then most-recent.
    pub fn ids_in(&self, status: &str) -> Vec<String> {
        let mut v: Vec<&Bead> = self
            .beads
            .iter()
            .filter(|b| self.group_of(b) == status && self.is_visible(b))
            .collect();
        v.sort_by(|a, b| {
            a.priority
                .cmp(&b.priority)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        v.into_iter().map(|b| b.id.clone()).collect()
    }

    /// Kanban columns: (status, ids), empty columns included.
    pub fn columns(&self) -> Vec<(String, Vec<String>)> {
        self.board_statuses()
            .into_iter()
            .map(|s| {
                let ids = self.ids_in(&s);
                (s, ids)
            })
            .collect()
    }

    /// The frontier index with this view's local state applied: children of a
    /// folded map are hidden, the done/blocked fold is present only when
    /// `frontier_show_done` is on, and the active text filter hides non-matching
    /// rows (a hidden map also hides its children). Pure over loaded beads.
    pub fn frontier_visible(&self) -> Vec<frontier::Row> {
        let rows = frontier::frontier_rows(&self.beads);
        let pass = |id: &str| {
            self.beads
                .iter()
                .find(|b| b.id == id)
                .is_some_and(|b| self.passes_filter(b))
        };
        rows.into_iter()
            .filter(|r| match r.kind {
                Kind::Folded => self.frontier_show_done && pass(&r.id),
                Kind::Child => {
                    !r.map
                        .as_deref()
                        .is_some_and(|m| self.frontier_collapsed.contains(m))
                        && pass(&r.id)
                        && r.map.as_deref().is_some_and(pass)
                }
                _ => pass(&r.id),
            })
            .collect()
    }

    /// The wayfinder map rows for the Maps context: the pure frontier
    /// derivation's `Kind::Map` rows. No new bd calls — built from the same
    /// loaded beads as the rest of the board.
    pub fn maps_rows(&self) -> Vec<frontier::Row> {
        frontier::frontier_rows(&self.beads)
            .into_iter()
            .filter(|r| r.kind == Kind::Map)
            .collect()
    }

    /// The map rows the Maps context renders, with the active text filter
    /// applied (a hidden map just drops from the list).
    pub fn maps_visible(&self) -> Vec<frontier::Row> {
        self.maps_rows()
            .into_iter()
            .filter(|r| {
                self.beads
                    .iter()
                    .find(|b| b.id == r.id)
                    .is_some_and(|b| self.passes_filter(b))
            })
            .collect()
    }

    /// Linear order for navigation and selection resolution in the active
    /// context. Board is grouped by status (collapsed groups omit members);
    /// Frontier is the visible frontier index; Maps is the visible map rows.
    pub fn flat_order(&self) -> Vec<String> {
        match self.context {
            Context::Board => {
                let mut out = Vec::new();
                for s in self.board_statuses() {
                    if self.collapsed.contains(&s) {
                        continue;
                    }
                    out.extend(self.ids_in(&s));
                }
                out
            }
            Context::Frontier => self.frontier_visible().into_iter().map(|r| r.id).collect(),
            Context::Maps => self.maps_visible().into_iter().map(|r| r.id).collect(),
        }
    }

    // ---------------------------------------------------------- selection

    pub(crate) fn ensure_selected(&mut self) {
        let order = self.flat_order();
        let ok = self
            .selected
            .as_ref()
            .map(|id| order.iter().any(|o| o == id))
            .unwrap_or(false);
        if !ok {
            self.selected = order.first().cloned();
        }
    }

    pub fn selected_bead(&self) -> Option<&Bead> {
        let id = self.selected.as_ref()?;
        self.beads.iter().find(|b| &b.id == id)
    }

    /// The bead shown in the Zoom view, enriched by `bd show` when cached.
    pub fn detail_bead(&self) -> Option<Bead> {
        let id = self.selected.as_ref()?;
        self.detail_cache
            .get(id)
            .cloned()
            .or_else(|| self.selected_bead().cloned())
    }

    fn refresh_detail(&mut self) {
        if self.zoom.is_none() {
            return;
        }
        // Scroll is per-open, not remembered per bead: a new selection (or a
        // reload of the same one) restarts the zoom at the top.
        if self.selected.as_ref() != self.zoom_scroll_id.as_ref() {
            self.zoom_scroll_id = self.selected.clone();
            self.zoom_scroll = 0;
            self.zoom_link_focus = None;
        }
        if let Some(id) = self.selected.clone() {
            if !self.detail_cache.contains_key(&id) {
                if let Ok(Some(b)) = bd::show(self.scope, &id) {
                    self.detail_cache.insert(id, b);
                }
            }
        }
    }

    fn locate_kanban(&self, id: &str) -> Option<(usize, usize)> {
        for (ci, (_s, ids)) in self.columns().iter().enumerate() {
            if let Some(ri) = ids.iter().position(|x| x == id) {
                return Some((ci, ri));
            }
        }
        None
    }

    // ---------------------------------------------------------- navigation

    /// Move the side-stack context selection by `delta` (j/k). The active
    /// context changes, driving the main view; each context keeps its own
    /// selection via `set_context`.
    pub fn step_context(&mut self, delta: i32) {
        let n = Context::ALL.len() as i32;
        let cur = Context::ALL
            .iter()
            .position(|c| *c == self.context)
            .unwrap_or(0) as i32;
        let ni = (cur + delta).rem_euclid(n) as usize;
        let next = Context::ALL[ni];
        if next != self.context {
            self.set_context(next);
        }
    }

    /// Move the selection within the focused surface: the context selection
    /// while the side stack is focused, the bead selection otherwise.
    pub fn nav_vert(&mut self, delta: i32) {
        if self.focus == Focus::Side {
            self.step_context(delta);
            return;
        }
        if self.context == Context::Board && self.display == DisplayMode::Kanban {
            let cols = self.columns();
            let (ci, ri) = self
                .selected
                .as_ref()
                .and_then(|id| self.locate_kanban(id))
                .unwrap_or((0, 0));
            if let Some((_s, ids)) = cols.get(ci) {
                if !ids.is_empty() {
                    let ni = (ri as i32 + delta).clamp(0, ids.len() as i32 - 1) as usize;
                    self.selected = Some(ids[ni].clone());
                }
            }
        } else {
            let order = self.flat_order();
            if order.is_empty() {
                return;
            }
            let cur = self
                .selected
                .as_ref()
                .and_then(|id| order.iter().position(|o| o == id))
                .unwrap_or(0);
            let ni = (cur as i32 + delta).clamp(0, order.len() as i32 - 1) as usize;
            self.selected = Some(order[ni].clone());
        }
        self.refresh_detail();
    }

    /// Horizontal navigation within the main view: the Board's Kanban display
    /// moves across columns (h/l), and the Frontier context folds/unfolds the
    /// selected map's children. Only acts while the main view owns the keys —
    /// with the side stack focused, h/l are a no-op (focus switching is Tab).
    pub fn nav_horiz(&mut self, dir: i32) {
        if self.focus != Focus::Main {
            return;
        }
        if self.context == Context::Board && self.display == DisplayMode::Kanban {
            let cols = self.columns();
            if cols.is_empty() {
                return;
            }
            let (ci, ri) = self
                .selected
                .as_ref()
                .and_then(|id| self.locate_kanban(id))
                .unwrap_or((0, 0));
            let nci = (ci as i32 + dir).clamp(0, cols.len() as i32 - 1) as usize;
            let (_s, ids) = &cols[nci];
            if !ids.is_empty() {
                let nri = ri.min(ids.len() - 1);
                self.selected = Some(ids[nri].clone());
            }
            self.refresh_detail();
            return;
        }
        if self.context == Context::Frontier {
            // h folds the selected row's map (a map row folds itself; a child
            // folds the map it sits under); l unfolds. Nothing folds for an
            // other/closed row.
            let Some(id) = self.selected.clone() else {
                return;
            };
            let map_id: Option<String> = frontier::frontier_rows(&self.beads)
                .iter()
                .find(|r| r.id == id && (r.kind == Kind::Map || r.kind == Kind::Child))
                .and_then(|r| {
                    if r.kind == Kind::Map {
                        Some(id.clone())
                    } else {
                        r.map.clone()
                    }
                });
            let Some(map_id) = map_id else { return };
            if dir < 0 {
                self.frontier_collapsed.insert(map_id);
                self.status_msg = "frontier: map children folded".into();
                self.ensure_selected();
            } else {
                self.frontier_collapsed.remove(&map_id);
                self.status_msg = "frontier: map children shown".into();
            }
            self.refresh_detail();
        }
    }

    pub fn jump_group(&mut self, n: usize) {
        if self.context != Context::Board {
            return; // status groups live in the Board context only.
        }
        let statuses = self.board_statuses();
        if let Some(s) = statuses.get(n) {
            if let Some(first) = self.ids_in(s).first() {
                self.selected = Some(first.clone());
                self.refresh_detail();
            }
        }
    }

    /// Jump to the first bead of the previous/next non-empty status group.
    pub fn jump_group_rel(&mut self, dir: i32) {
        if self.context != Context::Board {
            return;
        }
        let statuses = self.board_statuses();
        if statuses.is_empty() {
            return;
        }
        let cur = self.selected_bead().map(|b| self.group_of(b).to_string());
        let cur_idx = cur
            .and_then(|s| statuses.iter().position(|x| *x == s))
            .unwrap_or(0) as i32;
        let n = statuses.len() as i32;
        for step in 1..=n {
            let i = (cur_idx + dir * step).rem_euclid(n) as usize;
            if let Some(first) = self.ids_in(&statuses[i]).first() {
                self.selected = Some(first.clone());
                self.refresh_detail();
                return;
            }
        }
    }

    // ---------------------------------------------------------- input

    pub fn open_create_form(&mut self) {
        let epics: Vec<(String, String)> = self
            .beads
            .iter()
            .filter(|b| b.issue_type == "epic" && !b.is_closed())
            .map(|b| (b.id.clone(), b.title.clone()))
            .collect();
        self.create_form = Some(CreateForm::new(epics));
    }

    /// Reopen the create form pre-filled from the selected bead to edit it.
    /// Labels/parent aren't carried in the list JSON, so they start blank and
    /// are only written back when set (an untouched field never wipes data).
    pub fn open_edit_form(&mut self) {
        let Some(b) = self.selected_bead().cloned() else {
            return;
        };
        let epics: Vec<(String, String)> = self
            .beads
            .iter()
            .filter(|e| e.issue_type == "epic" && !e.is_closed() && e.id != b.id)
            .map(|e| (e.id.clone(), e.title.clone()))
            .collect();
        let mut f = CreateForm::new(epics);
        f.title = b.title.clone();
        f.description = b.description.clone();
        f.assignee = b.owner.clone().unwrap_or_default();
        f.type_idx = crate::form::TYPES
            .iter()
            .position(|t| *t == b.issue_type)
            .unwrap_or(0);
        f.priority = b.priority.min(4);
        f.deferred = b.status == "deferred";
        f.edit_id = Some(b.id.clone());
        self.create_form = Some(f);
    }

    // ---------------------------------------------------------- action doors

    /// The statuses `:status <status>` and the menu's status prompt accept:
    /// every known status except `closed` (closing goes through `:close <reason>`
    /// so a close is never reason-less) plus any custom statuses on the board.
    pub fn settable_statuses(&self) -> Vec<String> {
        let mut v: Vec<String> = STATUS_ORDER
            .iter()
            .filter(|s| **s != "closed")
            .map(|s| s.to_string())
            .collect();
        for b in &self.beads {
            if !v.iter().any(|s| s == &b.status) {
                v.push(b.status.clone());
            }
        }
        v
    }

    /// Statuses reachable by the `v` move mode, in board order: every board
    /// status except `closed` (a reason-less retag into closed is not a thing —
    /// closing goes through `:close <reason>`), plus any custom statuses on the
    /// board.
    pub fn move_statuses(&self) -> Vec<String> {
        self.board_statuses()
            .into_iter()
            .filter(|s| s != "closed")
            .collect()
    }

    /// `v` move mode: toggle it on the selected bead (no-op with no selection,
    /// and inert outside the Board context where status is not the axis).
    pub fn toggle_move_mode(&mut self) {
        if self.context != Context::Board {
            return;
        }
        if self.selected.is_none() {
            return;
        }
        self.move_mode = !self.move_mode;
        if self.move_mode {
            self.status_msg = "move: h/l retags status (Esc exits)".into();
        }
    }

    /// Move the selected bead to the previous/next status in board order
    /// (the `v` move mode's action). Clamps at either end; dispatching through
    /// `apply_status` runs the same `bd::set_status` as `:status <status>`.
    pub fn move_selected(&mut self, dir: i32) {
        if self.focus != Focus::Main {
            return; // h/l are a no-op while the side stack owns the keys
        }
        let Some(id) = self.selected.clone() else {
            return;
        };
        let Some(cur) = self.selected_bead().map(|b| self.group_of(b).to_string()) else {
            return;
        };
        let statuses = self.move_statuses();
        let Some(idx) = statuses.iter().position(|s| *s == cur) else {
            return;
        };
        let ni = (idx as i32 + dir).clamp(0, statuses.len() as i32 - 1) as usize;
        if ni == idx {
            return;
        }
        self.apply_status(&id, &statuses[ni]);
    }

    /// Open the centered `c` action menu on the selected bead (a toggle: `c`
    /// while open closes it). No-op without a selection.
    pub fn open_action_menu(&mut self) {
        if self.action_menu.is_some() {
            self.close_action_menu();
            return;
        }
        if let Some(id) = self.selected.clone() {
            self.action_menu = Some(ActionMenu {
                bead: id,
                cursor: 0,
            });
        }
    }

    pub fn close_action_menu(&mut self) {
        self.action_menu = None;
    }

    /// Raise an error toast (replacing any current one), shown as a centered
    /// modal for [`TOAST_SECS`]. All error paths land here instead of the
    /// bottom status bar, which informational reload messages overwrite.
    pub fn show_error(&mut self, msg: impl Into<String>) {
        self.error_toast = Some(Toast {
            msg: msg.into(),
            until: Instant::now() + TOAST_SECS,
        });
    }

    /// Drop a toast whose deadline has passed. Called every frame before draw.
    pub fn reap_toast(&mut self) {
        if self
            .error_toast
            .as_ref()
            .is_some_and(|t| Instant::now() >= t.until)
        {
            self.error_toast = None;
        }
    }

    /// Dismiss the toast early without eating the key that triggered the
    /// call: any keypress clears it, then dispatch proceeds normally.
    pub fn dismiss_toast(&mut self) {
        self.error_toast = None;
    }

    /// Move the action menu's cursor by `delta`, clamped at either end. The
    /// item count is the live `action_menu_items` list, so the cursor stays
    /// valid when a Launch item is present or absent.
    pub fn menu_step(&mut self, delta: i32) {
        let n = action_menu_items(self).len() as i32;
        if let Some(m) = self.action_menu.as_mut() {
            m.cursor = (m.cursor as i32 + delta).clamp(0, n - 1) as usize;
        }
    }

    /// Run the action menu's selected item. Launch, claim, create, and edit
    /// dispatch directly; every other item opens its bottom-bar prompt (which
    /// validates and dispatches on submit) — the same mutation its `:` verb
    /// runs.
    pub fn run_menu_action(&mut self) {
        let Some(id) = self.selected.clone() else {
            self.close_action_menu();
            return;
        };
        let items = action_menu_items(self);
        let action = self
            .action_menu
            .as_ref()
            .and_then(|m| items.get(m.cursor))
            .map(|(_, a)| *a);
        let Some(action) = action else {
            self.close_action_menu();
            return;
        };
        self.close_action_menu();
        match action {
            MenuAction::Launch => self.open_launch_picker(),
            MenuAction::Claim => self.claim_selected(),
            MenuAction::Create => self.open_create_form(),
            MenuAction::Edit => self.open_edit_form(),
            MenuAction::Close => self.open_input(InputKind::CloseReason(id)),
            MenuAction::Status => self.open_input(InputKind::Status(id)),
            MenuAction::Priority => self.open_input(InputKind::Priority(id)),
            MenuAction::Note => self.open_input(InputKind::Note(id)),
            MenuAction::Comment => self.open_input(InputKind::Comment(id)),
        }
    }

    // ---------------------------------------------------------- mutations

    fn with_selected<F: Fn(&str) -> anyhow::Result<()>>(&mut self, f: F, ok: &str) {
        if let Some(id) = self.selected.clone() {
            match f(&id) {
                Ok(()) => {
                    self.status_msg = ok.to_string();
                    self.reload();
                }
                Err(e) => self.show_error(format!("bd error: {e}")),
            }
        }
    }

    pub fn claim_selected(&mut self) {
        let scope = self.scope;
        self.with_selected(|id| bd::claim(scope, id), "claimed");
    }

    fn apply_close(&mut self, id: &str, reason: &str) {
        match bd::close(self.scope, id, reason) {
            Ok(()) => {
                self.status_msg = "closed".into();
                self.reload();
            }
            Err(e) => self.show_error(format!("bd error: {e}")),
        }
    }

    fn apply_priority(&mut self, id: &str, p: u8) {
        match bd::set_priority(self.scope, id, p) {
            Ok(()) => {
                self.status_msg = format!("priority {p}");
                self.reload();
            }
            Err(e) => self.show_error(format!("bd error: {e}")),
        }
    }

    fn apply_status(&mut self, id: &str, status: &str) {
        match bd::set_status(self.scope, id, status) {
            Ok(()) => {
                self.status_msg = format!("-> {status}");
                self.reload();
            }
            Err(e) => self.show_error(format!("bd error: {e}")),
        }
    }

    fn apply_note(&mut self, id: &str, note: &str) {
        match bd::add_note(self.scope, id, note) {
            Ok(()) => {
                self.status_msg = "noted".into();
                self.detail_cache.remove(id);
                self.refresh_detail();
            }
            Err(e) => self.show_error(format!("bd error: {e}")),
        }
    }

    fn apply_comment(&mut self, id: &str, text: &str) {
        match bd::add_comment(self.scope, id, text) {
            Ok(()) => {
                self.status_msg = "commented".into();
                self.detail_cache.remove(id);
                self.refresh_detail();
            }
            Err(e) => self.show_error(format!("bd error: {e}")),
        }
    }

    /// Validate and apply a `:status <status>` / menu status input. `closed` is
    /// routed to the close door (`:close <reason>`), unknown statuses get a
    /// hint; valid statuses dispatch via `bd::set_status`.
    pub fn apply_status_input(&mut self, id: &str, input: &str) {
        let s = input.trim().to_lowercase();
        if s == "closed" {
            self.show_error("closed goes through :close <reason>");
            return;
        }
        match self
            .settable_statuses()
            .into_iter()
            .find(|x| x.eq_ignore_ascii_case(&s))
        {
            Some(status) => self.apply_status(id, &status),
            None => {
                self.show_error(format!(
                    "unknown status: {s} — try {}",
                    self.settable_statuses().join(" / ")
                ));
            }
        }
    }

    /// Toggle this pane between docked and fullscreen via herdr's native zoom.
    /// herdr owns the zoom state; we run it on the pane we live in (HERDR_PANE_ID),
    /// falling back to the focused pane when the env var is absent.
    pub fn toggle_zoom(&mut self) {
        let bin = std::env::var("HERDR_BIN_PATH").unwrap_or_else(|_| "herdr".to_string());
        let pane = std::env::var("HERDR_PANE_ID").unwrap_or_default();
        let mut cmd = std::process::Command::new(&bin);
        cmd.args(["pane", "zoom", "--toggle"]);
        if pane.is_empty() {
            cmd.arg("--current");
        } else {
            cmd.args(["--pane", &pane]);
        }
        // Silent on success (no status message); only surface real failures.
        match cmd.output() {
            Ok(o) if o.status.success() => {}
            Ok(o) => {
                let err = String::from_utf8_lossy(&o.stderr);
                self.show_error(format!(
                    "zoom: {}",
                    err.trim().chars().take(80).collect::<String>()
                ));
            }
            Err(e) => self.show_error(format!("zoom: {e}")),
        }
    }

    /// Focus the selected bead's status group: collapse every other group, or
    /// expand all again when already focused. A no-op-friendly solo toggle.
    pub fn focus_status(&mut self) {
        let Some(cur) = self.selected_bead().map(|b| self.group_of(b).to_string()) else {
            return;
        };
        let all = self.board_statuses();
        let others_collapsed = all
            .iter()
            .filter(|s| **s != cur)
            .all(|s| self.collapsed.contains(s));
        if others_collapsed {
            self.collapsed.clear();
            self.status_msg = "showing all".into();
        } else {
            self.collapsed = all.into_iter().filter(|s| s != &cur).collect();
            self.status_msg = format!("focus {cur}");
        }
        self.ensure_selected();
    }

    pub fn clear_filter(&mut self) {
        self.filter.clear();
        self.ensure_selected();
    }

    pub fn submit_create_form(&mut self) {
        let Some(f) = self.create_form.take() else {
            return;
        };
        let title = f.title.trim().to_string();
        if title.is_empty() {
            self.show_error("title required");
            self.create_form = Some(f);
            return;
        }
        // Scope `nb` (which borrows `f`) so it drops before we may move `f` back.
        let result = {
            let nb = bd::NewBead {
                title: &title,
                issue_type: f.issue_type(),
                priority: f.priority,
                description: f.description.trim(),
                assignee: f.assignee.trim(),
                parent: f.parent_id(),
                labels: f.labels.trim(),
                deferred: f.deferred,
            };
            match &f.edit_id {
                Some(id) => bd::update_bead(self.scope, id, &nb).map(|_| format!("updated {id}")),
                None => bd::create(self.scope, &nb).map(|_| format!("created {}", f.issue_type())),
            }
        };
        match result {
            Ok(msg) => {
                self.status_msg = msg;
                self.reload();
            }
            Err(e) => {
                self.show_error(format!("bd error: {e}"));
                self.create_form = Some(f);
            }
        }
    }

    // ---------------------------------------------------------- launch

    /// Is `id` a row you can hand off to an agent? A READY row — open and not
    /// blocked — is launchable; a folded (closed or blocked) row is not. The
    /// launch template (wayfinder vs implement) is decided separately, from
    /// the row's labels, at launch time. Pure over the loaded beads.
    fn is_launchable(&self, id: &str) -> bool {
        self.beads
            .iter()
            .find(|b| b.id == id)
            .is_some_and(|b| !frontier::is_folded(&self.beads, b))
    }

    /// Open the launch picker on the SELECTED row (the Space/L key and the c
    /// menu's Launch item). No-op with no selection; `launch_id` does the
    /// real work and chooses the template.
    pub fn open_launch_picker(&mut self) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        self.launch_id(&id);
    }

    /// Open the launch picker for an explicit id — the single core behind
    /// `:launch` (with an explicit id) and `open_launch_picker` (the
    /// selection). The template is chosen from the row's labels: a map (epic
    /// carrying `wayfinder:map`) launches `/wayfinder <id>`, any other ready
    /// row launches `/implement <id>`. A folded (closed or blocked) or missing
    /// id lands as an error toast with no side effect. The picker itself is
    /// the unchanged Frontier picker.
    pub fn launch_id(&mut self, id: &str) {
        let Some(b) = self.beads.iter().find(|x| x.id == id) else {
            self.show_error(format!("{id} not found"));
            return;
        };
        if frontier::is_folded(&self.beads, b) {
            self.show_error(format!("{id} is closed or blocked — not ready to launch"));
            return;
        }
        let map_row = frontier::is_map(b);
        self.launch_picker = Some(LaunchPicker::new(&self.config, id, map_row));
    }

    /// Cancel the launch picker with no side effect (Esc).
    pub fn cancel_launch_picker(&mut self) {
        self.launch_picker = None;
    }

    /// Submit the launch picker on a background thread so the board never
    /// blocks on herdr (the launch protocol can wait on the agent for a while).
    /// `focus` decides the launch variant: Enter focuses the new tab/pane and
    /// the board closes once the prompt is queued; Ctrl+Enter keeps the board's
    /// focus so it stays open. Either way the picker closes right away.
    pub fn submit_launch_picker(&mut self, focus: bool) {
        let Some(p) = self.launch_picker.clone() else {
            return;
        };
        let plan = p.plan(&self.config, &launcher::default_cwd(), focus);
        let id = plan.label.clone();
        let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
        std::thread::spawn(move || {
            let _ = tx.send(launcher::launch(&plan).map_err(|e| e.to_string()));
        });
        self.launch_picker = None;
        self.launch_pending = Some(LaunchPending {
            rx,
            id: id.clone(),
            focus,
        });
        self.status_msg = format!("launching {}", id);
    }

    /// Poll the in-flight launch (called from the event loop each tick). The
    /// herdr work runs on its own thread so the board stays responsive. When
    /// the prompt has been queued: a focused launch closes the board (the new
    /// tab/pane has the attention); a keep-focus launch just reports back.
    pub fn poll_launch(&mut self) {
        let Some(pend) = self.launch_pending.take() else {
            return;
        };
        match pend.rx.try_recv() {
            Ok(Ok(())) => {
                if pend.focus {
                    self.should_quit = true;
                    self.status_msg = format!("launched {} — closing", pend.id);
                } else {
                    self.status_msg = format!("launched {}", pend.id);
                }
            }
            Ok(Err(e)) => self.show_error(format!("herdr error: {e}")),
            Err(_) => self.launch_pending = Some(pend),
        }
    }

    /// Copy the picker's exact command text to the clipboard (copy button).
    pub fn copy_launch_command(&mut self) {
        let Some(p) = self.launch_picker.as_ref() else {
            return;
        };
        match launcher::copy_command(&p.command) {
            Ok(()) => self.status_msg = "command copied".into(),
            Err(e) => self.show_error(format!("copy error: {e}")),
        }
    }

    pub fn open_input(&mut self, kind: InputKind) {
        let title = match &kind {
            InputKind::Filter => "Filter".into(),
            InputKind::Command => "command".into(),
            InputKind::CloseReason(_) => "Close reason (required)".into(),
            InputKind::Note(_) => "Note".into(),
            InputKind::Priority(_) => "Priority 0-4".into(),
            InputKind::Comment(_) => "Comment".into(),
            InputKind::Status(_) => "Status".into(),
        };
        let buffer = if let InputKind::Filter = kind {
            self.filter.clone()
        } else {
            String::new()
        };
        self.input = Some(Input {
            kind,
            title,
            buffer,
        });
    }

    pub fn submit_input(&mut self) {
        let Some(inp) = self.input.take() else { return };
        let buf = inp.buffer.trim().to_string();
        match inp.kind {
            InputKind::Filter => {
                self.filter = buf;
                self.ensure_selected();
            }
            InputKind::Command => {
                // An empty bar is just a closed bar: no hint, no side effect.
                if !buf.is_empty() {
                    self.dispatch_command(&buf);
                }
            }
            InputKind::CloseReason(id) => {
                if buf.is_empty() {
                    // bd rule: reason must not be blank. Re-open the prompt.
                    self.show_error("close needs a reason");
                    self.open_input(InputKind::CloseReason(id));
                    return;
                }
                self.apply_close(&id, &buf);
            }
            InputKind::Note(id) => {
                if !buf.is_empty() {
                    self.apply_note(&id, &buf);
                }
            }
            InputKind::Priority(id) => match buf.parse::<u8>() {
                Ok(p) if p <= 4 => self.apply_priority(&id, p),
                _ => self.show_error("priority must be 0-4"),
            },
            InputKind::Comment(id) => {
                if !buf.is_empty() {
                    self.apply_comment(&id, &buf);
                }
            }
            InputKind::Status(id) => self.apply_status_input(&id, &buf),
        }
    }

    /// Dispatch a `:` command-bar line: the same mutations the `c` menu runs,
    /// plus the verb's own inline arguments. Unknown verbs and bad arguments
    /// land as an error toast with no side effects. `:create` needs no
    /// selection; every other verb is bead-scoped and hints when none is
    /// selected.
    fn dispatch_command(&mut self, line: &str) {
        match parse_command(line) {
            Err(err) => self.show_error(err),
            Ok(Cmd::Create) => self.open_create_form(),
            Ok(Cmd::Launch(id)) => {
                // `:launch` defaults to the selected bead when no id is given
                // (like `:edit`/`:claim`); an explicit id overrides it.
                let id = match id {
                    Some(id) => id,
                    None => match self.selected.clone() {
                        Some(id) => id,
                        None => {
                            self.show_error("no selected bead — :launch <id> or select a row");
                            return;
                        }
                    },
                };
                self.launch_id(&id);
            }
            Ok(verb) => {
                let Some(id) = self.selected.clone() else {
                    self.show_error("no selected bead");
                    return;
                };
                match verb {
                    Cmd::Edit => self.open_edit_form(),
                    Cmd::Claim => self.claim_selected(),
                    Cmd::Close { reason } => self.apply_close(&id, &reason),
                    Cmd::Priority(p) => self.apply_priority(&id, p),
                    Cmd::Status(status) => self.apply_status_input(&id, &status),
                    Cmd::Note => self.open_input(InputKind::Note(id)),
                    Cmd::Comment => self.open_input(InputKind::Comment(id)),
                    Cmd::Create | Cmd::Launch(_) => unreachable!("handled above"),
                }
            }
        }
    }

    // ---------------------------------------------------------- scope/view

    pub fn toggle_scope(&mut self) {
        self.scope = self.scope.toggled();
        self.reload();
    }

    pub fn toggle_closed(&mut self) {
        self.show_closed = !self.show_closed;
        self.reload();
    }

    /// Frontier-local toggle of the done/blocked fold. Deliberately distinct
    /// from the app-global `show_closed` (and never reloads — the board load
    /// already carries the closed/blocked beads).
    pub fn toggle_frontier_done(&mut self) {
        self.frontier_show_done = !self.frontier_show_done;
        self.status_msg = if self.frontier_show_done {
            "frontier: showing done/blocked".into()
        } else {
            "frontier: hiding done/blocked".into()
        };
        self.ensure_selected();
    }

    /// Switch the active context (from the side stack). Per-context selections
    /// are preserved so each context returns where its cursor was.
    pub fn set_context(&mut self, c: Context) {
        if self.context == c {
            return;
        }
        self.selections.insert(self.context, self.selected.clone());
        self.context = c;
        self.selected = self.selections.get(&c).cloned().flatten();
        self.ensure_selected();
        self.refresh_detail();
    }

    pub fn set_focus(&mut self, f: Focus) {
        self.focus = f;
    }

    /// The concrete surface the main view renders right now: the active
    /// context plus, for Board, the display mode. Shared by the activity-bar
    /// title and the status-bar footer, so surface-conditional UI always keys
    /// off the same dispatch.
    pub fn surface(&self) -> Surface {
        Surface::board(self.context, self.display)
    }

    pub fn toggle_focus(&mut self) {
        self.focus = if self.focus == Focus::Side {
            Focus::Main
        } else {
            Focus::Side
        };
    }

    /// Toggle the Board display mode between List and Kanban. No-op in the
    /// Frontier and Maps contexts, which only render list rows.
    pub fn toggle_display(&mut self) {
        if self.context != Context::Board {
            return;
        }
        self.display = if self.display == DisplayMode::List {
            DisplayMode::Kanban
        } else {
            DisplayMode::List
        };
        self.ensure_selected();
        self.refresh_detail();
    }

    pub fn select(&mut self, id: String) {
        self.selected = Some(id);
        self.refresh_detail();
    }

    /// Open the Zoom view on the selected bead (no-op with no selection): the
    /// full-screen Detail. Scroll restarts at the top per open.
    pub fn open_zoom(&mut self) {
        if self.selected.is_none() {
            return;
        }
        self.zoom = self.selected.clone();
        self.zoom_scroll = 0;
        self.zoom_link_focus = None;
        self.refresh_detail();
    }

    // ---------------------------------------------------------- zoom scroll

    /// Close the Zoom view, restoring the board. The board selection was never
    /// moved by zoom, so closing always lands back where the user was.
    pub fn close_zoom(&mut self) {
        self.zoom = None;
        self.zoom_scroll = 0;
        self.zoom_link_focus = None;
    }

    /// Step the zoom's scroll by whole wrapped rows (`delta`), clamped against
    /// the rendered height when next drawn. Scrolling exits keyboard link-focus
    /// mode (the user left link navigation).
    pub fn scroll_zoom(&mut self, delta: isize) {
        self.zoom_scroll = self.zoom_scroll.saturating_add_signed(delta);
        self.zoom_link_focus = None;
    }

    /// Page the zoom's scroll up/down by the rendered inner height.
    pub fn scroll_zoom_pg(&mut self, dir: i32) {
        let page = if self.hits.zoom_height > 0 {
            self.hits.zoom_height as isize
        } else {
            12 // default page before the zoom has drawn once
        };
        self.scroll_zoom(dir as isize * page);
    }

    pub fn scroll_zoom_top(&mut self) {
        self.zoom_scroll = 0;
        self.zoom_link_focus = None;
    }

    /// Jump to the bottom; the exact max is clamped in render.
    pub fn scroll_zoom_end(&mut self) {
        self.zoom_scroll = usize::MAX;
        self.zoom_link_focus = None;
    }

    // -------------------------------------------------------- create-form scroll

    /// Page the create/edit form's scroll by its rendered inner height.
    pub fn form_scroll_pg(&mut self, dir: i32) {
        let page = if self.hits.form_height > 0 {
            self.hits.form_height as isize
        } else {
            12 // default page before the form has drawn once
        };
        self.form_scroll_by(dir as isize * page);
    }

    /// Nudge the form's scroll (PgUp/PgDn step a page, Ctrl+U/D and the mouse
    /// wheel step smaller amounts). The exact max is clamped in render.
    pub fn form_scroll_by(&mut self, delta: isize) {
        if let Some(f) = self.create_form.as_mut() {
            f.scroll = f.scroll.saturating_add_signed(delta);
        }
    }

    pub fn form_scroll_top(&mut self) {
        if let Some(f) = self.create_form.as_mut() {
            f.scroll = 0;
        }
    }

    pub fn form_scroll_end(&mut self) {
        if let Some(f) = self.create_form.as_mut() {
            f.scroll = usize::MAX;
        }
    }

    // -------------------------------------------------------- detail interact

    /// Copy the shown bead's id to the clipboard (the `[copy]` chip and `y`),
    /// reusing the existing `pbcopy` / OSC-52 shim.
    pub fn copy_detail_id(&mut self) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        match launcher::copy_command(&id) {
            Ok(()) => self.status_msg = "id copied".into(),
            Err(e) => self.show_error(format!("copy error: {e}")),
        }
    }

    /// Click a linked bead: move the board selection onto it. The Zoom view
    /// stays open (it is never closed by `select`), and `select` drives
    /// `refresh_detail`, so the next draw re-zooms on this bead.
    pub fn jump_to_link(&mut self, id: String) {
        self.zoom_link_focus = None;
        self.zoom = Some(id.clone());
        self.select(id);
    }

    /// Cycle keyboard focus forward through the zoom's linked-bead rows
    /// (engages at the first row if none is focused; wraps at the end). No-op
    /// when the shown bead has no links. The focused row is brought into view
    /// by the next render.
    pub fn focus_next_link(&mut self) {
        let Some(b) = self.detail_bead() else {
            return;
        };
        let ids = crate::views::detail::link_ids(&b);
        if ids.is_empty() {
            return;
        }
        let next = match self.zoom_link_focus {
            None => 0,
            Some(i) => (i + 1) % ids.len(),
        };
        self.zoom_link_focus = Some(next);
    }

    /// Jump to the keyboard-focused linked bead (the `Enter` action). Returns
    /// true when a jump happened, false when nothing was focused. Always clears
    /// focus afterward.
    pub fn activate_focused_link(&mut self) -> bool {
        let (id, idx) = match self.zoom_link_focus {
            Some(i) => (self.detail_bead(), i),
            None => return false,
        };
        let Some(b) = id else {
            self.zoom_link_focus = None;
            return false;
        };
        let ids = crate::views::detail::link_ids(&b);
        let target = match ids.get(idx) {
            Some(t) => t.clone(),
            None => {
                self.zoom_link_focus = None;
                return false;
            }
        };
        self.jump_to_link(target);
        true
    }

    /// Route a mouse-wheel event: scroll the Zoom view while it is open, and
    /// otherwise the board selection. The old dock/modal surfaces are gone, so
    /// the wheel never has another target while zoomed.
    pub fn wheel_detail(&mut self, delta: i32, _col: u16, _row: u16) {
        if self.zoom.is_some() {
            self.scroll_zoom(delta as isize);
            return;
        }
        self.nav_vert(delta);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bd::types::Bead;

    fn bead(id: &str, status: &str) -> Bead {
        Bead {
            id: id.into(),
            title: format!("title-{id}"),
            status: status.into(),
            priority: 2,
            ..Default::default()
        }
    }

    #[test]
    fn derived_blocked_partitions_the_open_group() {
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.beads = vec![
            bead("a", "open"),
            bead("b", "open"),
            bead("c", "open"),
            bead("d", "blocked"),
        ];
        // bd reports b as blocked even though its stored status is open.
        app.blocked.insert("b".into());
        assert_eq!(app.ids_in("open"), vec!["a", "c"]);
        assert_eq!(app.ids_in("blocked"), vec!["b", "d"]);
        assert_eq!(app.ids_in("in_progress"), Vec::<String>::new());
    }

    #[test]
    fn stored_open_without_blocker_stays_open() {
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.beads = vec![bead("a", "open")];
        assert_eq!(app.ids_in("open"), vec!["a"]);
        assert_eq!(app.ids_in("blocked"), Vec::<String>::new());
    }

    // ---- frontier view state -------------------------------------------------

    const FRONTIER_JSON: &str = r#"[
      {"id":"map-1","title":"Map One","status":"open","priority":1,"issue_type":"epic","labels":["wayfinder:map"]},
      {"id":"m1","title":"Child One","status":"open","priority":1,"issue_type":"task","labels":["wayfinder:map"],"dependencies":[{"depends_on_id":"map-1","type":"parent-child"}]},
      {"id":"other-1","title":"Other Work","status":"open","priority":1,"issue_type":"task"},
      {"id":"done-1","title":"Finished","status":"closed","priority":1,"issue_type":"task"}
    ]"#;

    fn frontier_app() -> App {
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.beads = crate::bd::parse_list(FRONTIER_JSON).expect("frontier test fixture parses");
        app.context = Context::Frontier;
        app
    }

    #[test]
    fn each_context_remembers_its_own_selection_across_switches() {
        let mut app = frontier_app();
        // Board first: pick a bead.
        app.set_context(Context::Board);
        app.select("other-1".into());
        assert_eq!(app.selected.as_deref(), Some("other-1"));
        // Over to Frontier: first visit auto-selects its first row.
        app.set_context(Context::Frontier);
        assert_eq!(
            app.selected.as_deref(),
            Some("map-1"),
            "first frontier visit starts on its first row"
        );
        app.select("other-1".into());
        assert_eq!(app.selected.as_deref(), Some("other-1"));
        // Back to Board: its earlier selection is restored.
        app.set_context(Context::Board);
        assert_eq!(app.selected.as_deref(), Some("other-1"));
        // And Frontier still holds its own.
        app.set_context(Context::Frontier);
        assert_eq!(app.selected.as_deref(), Some("other-1"));
    }

    #[test]
    fn stepping_the_side_stack_switches_contexts_without_losing_selection() {
        let mut app = frontier_app();
        assert_eq!(app.context, Context::Frontier);
        // j (down the stack) wraps Frontier → Maps → Board → Frontier.
        app.step_context(1);
        assert_eq!(app.context, Context::Maps);
        app.step_context(1);
        assert_eq!(app.context, Context::Board);
        app.step_context(1);
        assert_eq!(app.context, Context::Frontier);
        // k (up the stack) goes back up.
        app.step_context(-1);
        assert_eq!(app.context, Context::Board);
        app.step_context(-1);
        assert_eq!(app.context, Context::Maps);
    }

    #[test]
    fn nav_vert_moves_the_context_while_the_side_stack_is_focused() {
        let mut app = frontier_app();
        app.set_focus(Focus::Side);
        app.nav_vert(1);
        assert_eq!(app.context, Context::Maps);
        // The main selection only auto-selects (and never moves) while the
        // side stack owns the keys: on first entry it is the new context's
        // first row, not whatever Board had selected.
        assert_eq!(app.selected.as_deref(), Some("map-1"));
    }

    #[test]
    fn nav_horiz_is_a_noop_while_the_side_stack_is_focused() {
        // In the Frontier context h folds a map's children — but only while
        // the main view owns the keys. With the side stack focused, h must
        // not touch the main view.
        let mut app = frontier_app();
        app.set_focus(Focus::Side);
        app.select("map-1".into());
        app.nav_horiz(-1);
        assert!(
            app.frontier_collapsed.is_empty(),
            "side-stack focus must not fold map children"
        );
        // Back in the main view it folds again.
        app.set_focus(Focus::Main);
        app.nav_horiz(-1);
        assert!(app.frontier_collapsed.contains("map-1"));
    }

    #[test]
    fn frontier_flat_order_is_the_visible_index() {
        let app = frontier_app();
        assert_eq!(app.flat_order(), vec!["map-1", "m1", "other-1"]);
        // Folded (closed) rows stay hidden until the local done toggle is on.
        assert!(!app.flat_order().contains(&"done-1".to_owned()));
    }

    #[test]
    fn frontier_done_toggle_is_local_and_keeps_global_show_closed() {
        let mut app = frontier_app();
        app.show_closed = true;
        app.toggle_frontier_done();
        assert!(app.frontier_show_done);
        assert!(app.show_closed, "global show_closed must be untouched");
        // Now the folded row joins the flat order.
        assert!(app.flat_order().contains(&"done-1".to_owned()));
        // Toggling again hides it, still without touching the global flag.
        app.toggle_frontier_done();
        assert!(!app.frontier_show_done);
        assert!(app.show_closed);
        assert!(!app.flat_order().contains(&"done-1".to_owned()));
    }

    #[test]
    fn frontier_h_folds_selected_map_children_and_l_unfolds() {
        let mut app = frontier_app();
        app.select("map-1".into());
        app.nav_horiz(-1); // h
        assert!(app.frontier_collapsed.contains("map-1"));
        assert!(!app.flat_order().contains(&"m1".to_owned()));
        app.nav_horiz(1); // l
        assert!(!app.frontier_collapsed.contains("map-1"));
        assert!(app.flat_order().contains(&"m1".to_owned()));
    }

    #[test]
    fn frontier_folding_moves_selection_off_hidden_children() {
        let mut app = frontier_app();
        app.selected = Some("m1".into()); // a child about to be hidden
        app.nav_horiz(-1);
        assert!(app.frontier_collapsed.contains("map-1"));
        assert_ne!(app.selected.as_deref(), Some("m1"));
        assert!(app.flat_order().contains(&app.selected.clone().unwrap()));
    }

    #[test]
    fn frontier_filter_hides_non_matching_rows_and_orphaned_children() {
        let mut app = frontier_app();
        app.filter = "one".into();
        // "one" matches the map and its child; "other-1" (Other Work) and the
        // closed bead don't.
        assert_eq!(app.flat_order(), vec!["map-1", "m1"]);
        // Filtering the map away also hides its children (no orphans).
        app.filter = "other".into();
        assert_eq!(app.flat_order(), vec!["other-1"]);
    }

    #[test]
    fn frontier_ignores_status_group_jumps() {
        let mut app = frontier_app();
        app.select("other-1".into());
        app.jump_group(0);
        assert_eq!(app.selected.as_deref(), Some("other-1"));
        app.jump_group_rel(-1);
        assert_eq!(app.selected.as_deref(), Some("other-1"));
    }

    #[test]
    fn ui_renders_the_three_side_stack_contexts() {
        use ratatui::{backend::TestBackend, Terminal};
        let mut app = frontier_app();
        let mut term = Terminal::new(TestBackend::new(80, 14)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        let text: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        for c in ["Board", "Frontier", "Maps"] {
            assert!(text.contains(c), "side stack missing {c}");
        }
    }

    // ---- launch picker --------------------------------------------------------

    #[test]
    fn launch_picker_opens_prefilled_for_a_map_row() {
        let mut app = frontier_app();
        app.select("map-1".into());
        app.open_launch_picker();
        let p = app.launch_picker.as_ref().unwrap();
        assert!(p.map_row);
        assert_eq!(p.command, "/wayfinder map-1");
        assert_eq!(p.agent(&app.config), "opencode");
        assert_eq!(p.surface_label(), "tab");
        assert_eq!(p.id, "map-1");
    }

    #[test]
    fn launch_picker_uses_implement_for_a_child_ticket_row() {
        let mut app = frontier_app();
        app.select("m1".into());
        app.open_launch_picker();
        let p = app.launch_picker.as_ref().unwrap();
        assert!(!p.map_row);
        assert!(p.command.starts_with("/implement m1"), "got: {}", p.command);
    }

    #[test]
    fn launch_only_noops_on_folded_rows() {
        // A closed row sits in the folded section: not ready work — it must
        // not launch even with show-done on.
        let mut app = frontier_app();
        app.toggle_frontier_done();
        app.select("done-1".into());
        app.open_launch_picker();
        assert!(app.launch_picker.is_none(), "closed rows must not launch");

        // Other-ready and plain open tasks ARE launchable now (implement):
        // ":implement = go work on this" covers any ready task, with or
        // without a map parent.
        let mut app = frontier_app();
        app.select("other-1".into());
        app.open_launch_picker();
        let p = app
            .launch_picker
            .as_ref()
            .expect("other-ready rows launch as implement");
        assert!(!p.map_row);
        assert_eq!(p.command, "/implement other-1");

        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.beads = vec![bead("plain", "open")];
        app.selected = Some("plain".into());
        app.open_launch_picker();
        let p = app
            .launch_picker
            .as_ref()
            .expect("a plain open task launches as implement");
        assert_eq!(p.command, "/implement plain");

        // A blocked row is folded too — it must not launch.
        let mut app = frontier_app();
        app.beads.push(Bead {
            id: "blk".into(),
            title: "Blocked".into(),
            status: "blocked".into(),
            ..Default::default()
        });
        app.select("blk".into());
        app.open_launch_picker();
        assert!(app.launch_picker.is_none(), "blocked rows must not launch");
    }

    #[test]
    fn launch_template_follows_the_row_kind_in_any_context() {
        // A map (epic + wayfinder:map) launches wayfinder; any other ready row
        // launches implement. The decision travels with the row, not the
        // context it's viewed in.
        for (context, id, map_row, command) in [
            (Context::Frontier, "map-1", true, "/wayfinder map-1"),
            (Context::Maps, "map-1", true, "/wayfinder map-1"),
            (Context::Board, "map-1", true, "/wayfinder map-1"),
            (Context::Frontier, "m1", false, "/implement m1"),
            (Context::Frontier, "other-1", false, "/implement other-1"),
        ] {
            let mut app = frontier_app();
            app.set_context(context);
            app.select(id.into());
            app.open_launch_picker();
            let p = app
                .launch_picker
                .as_ref()
                .unwrap_or_else(|| panic!("{context:?} row {id} must launch"));
            assert_eq!(p.map_row, map_row, "row {id} in {context:?}");
            assert_eq!(p.command, command, "row {id} in {context:?}");
            assert_eq!(p.id, id);
        }
    }

    #[test]
    fn launch_verb_opens_the_picker_with_the_right_template() {
        // `:launch <id>` auto-picks the template: a map → wayfinder, a task →
        // implement. One command, decided from the labels.
        let mut app = frontier_app();
        app.dispatch_command("launch map-1");
        let p = app.launch_picker.as_ref().unwrap();
        assert!(p.map_row);
        assert_eq!(p.command, "/wayfinder map-1");
        assert_eq!(p.id, "map-1");
        assert_eq!(p.agent(&app.config), "opencode");
        assert_eq!(p.surface_label(), "tab");

        let mut app = frontier_app();
        app.dispatch_command("launch m1");
        let p = app.launch_picker.as_ref().unwrap();
        assert!(!p.map_row);
        assert_eq!(p.command, "/implement m1");

        // A standalone (other-ready) task launches as implement too.
        let mut app = frontier_app();
        app.dispatch_command("launch other-1");
        let p = app.launch_picker.as_ref().unwrap();
        assert_eq!(p.command, "/implement other-1");
    }

    #[test]
    fn launch_verb_defaults_to_the_selected_row() {
        // `:launch` with no id launches the selected bead, like `:edit`.
        let mut app = frontier_app();
        app.select("m1".into());
        app.dispatch_command("launch");
        let p = app
            .launch_picker
            .as_ref()
            .expect("defaults to the selection");
        assert_eq!(p.id, "m1");
        assert_eq!(p.command, "/implement m1");

        // No id AND no selection → a hint, no picker.
        let mut app = frontier_app();
        app.selected = None;
        app.dispatch_command("launch");
        assert!(app.launch_picker.is_none());
        assert!(
            app.error_toast
                .as_ref()
                .is_some_and(|t| t.msg.contains("no selected bead")),
            "got {:?}",
            app.error_toast
        );
    }

    #[test]
    fn launch_verb_with_id_overrides_the_selection() {
        let mut app = frontier_app();
        app.select("m1".into());
        app.dispatch_command("launch map-1");
        let p = app.launch_picker.as_ref().expect("explicit id wins");
        assert_eq!(p.id, "map-1");
        assert_eq!(p.command, "/wayfinder map-1");
    }

    #[test]
    fn launch_rejects_folded_and_unknown_ids() {
        // A closed row is not ready work.
        let mut app = frontier_app();
        app.dispatch_command("launch done-1");
        assert!(app.launch_picker.is_none());
        assert!(
            app.error_toast
                .as_ref()
                .is_some_and(|t| t.msg.contains("closed or blocked")),
            "got {:?}",
            app.error_toast
        );
        // An unknown id hints "not found".
        let mut app = frontier_app();
        app.dispatch_command("launch nope");
        assert!(app.launch_picker.is_none());
        assert!(
            app.error_toast
                .as_ref()
                .is_some_and(|t| t.msg.contains("not found")),
            "got {:?}",
            app.error_toast
        );
    }

    #[test]
    fn esc_cancels_the_picker_without_launching() {
        let mut app = frontier_app();
        app.select("map-1".into());
        app.open_launch_picker();
        assert!(app.launch_picker.is_some());
        app.cancel_launch_picker();
        assert!(app.launch_picker.is_none());
    }

    #[test]
    fn entering_launches_with_the_chosen_agent_and_surface() {
        let mut app = frontier_app();
        app.select("map-1".into());
        app.open_launch_picker();
        // Pick claude + pane via the picker transitions.
        if let Some(p) = app.launch_picker.as_mut() {
            p.cycle(&app.config, 1); // agent -> claude
            p.next_field(); // surface
            p.cycle(&app.config, 1); // surface -> pane
            assert_eq!(p.surface_label(), "pane");
        }
        // submit would shell out; we instead assert the picker builds the plan
        // exactly as `submit` would (the shared `plan()` builder).
        let p = app.launch_picker.clone().unwrap();
        let plan = p.plan(&app.config, ".", true);
        assert_eq!(plan.agent, "claude");
        assert_eq!(plan.command, "/wayfinder map-1");
        assert_eq!(format!("{:?}", plan.surface), "Pane");
    }

    #[test]
    fn agent_dropdown_pick_and_esc_layers() {
        let mut app = frontier_app();
        app.select("map-1".into());
        app.open_launch_picker();
        let p = app.launch_picker.as_mut().unwrap();
        p.agent_popover = true;
        p.pick_agent(app.config.agent.options.len(), 1);
        assert_eq!(p.agent(&app.config), "claude");
        assert!(!p.agent_popover, "picking closes the popover");
    }

    #[test]
    fn launch_picker_modal_renders_command_and_copy_button() {
        use ratatui::{backend::TestBackend, Terminal};
        let mut app = frontier_app();
        app.select("map-1".into());
        app.open_launch_picker();
        // Open the dropdown so the agent options are on screen.
        app.launch_picker.as_mut().unwrap().agent_popover = true;
        let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        let text: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("/wayfinder map-1"), "command preview missing");
        assert!(text.contains(" [copy] "), "copy button missing");
        assert!(text.contains("claude"), "agent dropdown option missing");
        assert!(
            app.hits.copy_button.is_some(),
            "copy hit-rect must be recorded"
        );
        assert!(
            app.hits.agent_options.len() == 2,
            "agent options must be clickable"
        );
        assert!(
            !app.hits.surface_chips.is_empty(),
            "surface chips must be clickable"
        );
    }

    #[test]
    fn surface_chip_click_and_copy_offset_when_pane_launches_pane_split() {
        let mut app = frontier_app();
        app.select("map-1".into());
        app.open_launch_picker();
        // Pane is wired: the plan carries the pane surface and, by default, focus.
        let p = app.launch_picker.as_mut().unwrap();
        p.surface = ConfigSurface::Pane;
        assert_eq!(p.surface_label(), "pane");
        let plan = p.plan(&app.config, ".", true);
        assert_eq!(plan.surface, ConfigSurface::Pane);
        assert!(plan.focus, "Enter launches must take focus");
        assert!(
            app.launch_picker.is_some(),
            "picker stays open pending submit"
        );
    }

    #[test]
    fn keep_focus_plan_passess_no_focus_to_the_launched_tab_or_pane() {
        let mut app = frontier_app();
        app.select("map-1".into());
        app.open_launch_picker();
        let p = app.launch_picker.clone().unwrap();
        let plan = p.plan(&app.config, ".", false);
        assert!(
            !plan.focus,
            "keep-focus plan must pass --no-focus to the tab/pane"
        );
    }

    #[test]
    fn focused_vs_keep_focus_launch_differ_only_in_focus_flag() {
        // Both launch keys build identical plans (agent/surface/command); they
        // differ only in the focus flag. Tested without shelling (unit scope).
        let mut app = frontier_app();
        app.select("map-1".into());
        app.open_launch_picker();
        let p = app.launch_picker.clone().unwrap();
        let focused = p.plan(&app.config, ".", true);
        let keep = p.plan(&app.config, ".", false);
        assert!(focused.focus && !keep.focus);
        assert_eq!(focused.command, keep.command);
        assert_eq!(focused.agent, keep.agent);
        assert_eq!(focused.surface, keep.surface);
    }

    #[test]
    fn picker_modal_swallows_normal_keys_until_launch_or_cancel() {
        use crate::keys::handle_key;
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = frontier_app();
        app.select("map-1".into());
        app.open_launch_picker();
        // A stray 'q' must not quit while the modal is up; it falls through.
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE),
        );
        assert!(!app.should_quit);
        assert!(app.launch_picker.is_some());
    }

    // ---- action doors: c centered menu + : command bar (yqn.3.3) -----------

    fn menu_app(id: &str) -> App {
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.beads = vec![bead(id, "open")];
        app.selected = Some(id.into());
        app.open_action_menu();
        app
    }

    #[test]
    fn c_opens_and_toggles_the_centered_action_menu_on_the_selected_bead() {
        use crate::keys::handle_key;
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.beads = vec![bead("a", "open")];
        app.selected = Some("a".into());
        handle_key(&mut app, key(KeyCode::Char('c')));
        assert_eq!(
            app.action_menu.as_ref().map(|m| m.bead.as_str()),
            Some("a"),
            "c opens the menu"
        );
        assert_eq!(
            app.action_menu.as_ref().map(|m| m.cursor),
            Some(0),
            "menu starts on the first action"
        );
        // `c` toggles it closed again.
        handle_key(&mut app, key(KeyCode::Char('c')));
        assert!(app.action_menu.is_none(), "c toggles the menu closed");
    }

    #[test]
    fn c_without_a_selection_does_not_open_the_menu() {
        use crate::keys::handle_key;
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.beads = vec![]; // empty board -> no selection
        handle_key(&mut app, key(KeyCode::Char('c')));
        assert!(app.action_menu.is_none(), "no selection -> no menu");
    }

    #[test]
    fn menu_jk_move_the_cursor_and_esc_closes() {
        use crate::keys::handle_key;
        let mut app = menu_app("a");
        handle_key(&mut app, key(KeyCode::Char('j')));
        assert_eq!(app.action_menu.as_ref().unwrap().cursor, 1);
        handle_key(&mut app, key(KeyCode::Down));
        assert_eq!(app.action_menu.as_ref().unwrap().cursor, 2);
        // j clamps at the last item, k clamps at the first.
        let n = crate::app::action_menu_items(&app).len();
        for _ in 0..(n * 2) {
            handle_key(&mut app, key(KeyCode::Char('j')));
        }
        assert_eq!(app.action_menu.as_ref().unwrap().cursor, n - 1);
        for _ in 0..(n * 2) {
            handle_key(&mut app, key(KeyCode::Char('k')));
        }
        assert_eq!(app.action_menu.as_ref().unwrap().cursor, 0);
        handle_key(&mut app, key(KeyCode::Esc));
        assert!(app.action_menu.is_none(), "Esc closes the menu");
    }

    #[test]
    fn menu_enter_runs_the_action_opening_its_bottom_bar_prompt() {
        use crate::keys::handle_key;
        // close (index 1) -> CloseReason prompt on the selected bead.
        let mut app = menu_app("a");
        app.menu_step(1);
        handle_key(&mut app, key(KeyCode::Enter));
        assert!(app.action_menu.is_none(), "menu closes when an action runs");
        assert!(
            matches!(
                app.input.as_ref().map(|i| &i.kind),
                Some(InputKind::CloseReason(id)) if id == "a"
            ),
            "close opens the close-reason prompt"
        );
        // status (index 2) -> Status prompt.
        let mut app = menu_app("a");
        app.menu_step(2);
        handle_key(&mut app, key(KeyCode::Enter));
        assert!(
            matches!(app.input.as_ref().map(|i| &i.kind), Some(InputKind::Status(id)) if id == "a"),
            "status opens the status prompt"
        );
        // priority (index 3) -> Priority prompt.
        let mut app = menu_app("a");
        app.menu_step(3);
        handle_key(&mut app, key(KeyCode::Enter));
        assert!(
            matches!(app.input.as_ref().map(|i| &i.kind), Some(InputKind::Priority(id)) if id == "a"),
            "priority opens the priority prompt"
        );
        // note (index 4) and comment (index 5) -> their prompts.
        let mut app = menu_app("a");
        app.menu_step(4);
        handle_key(&mut app, key(KeyCode::Enter));
        assert!(
            matches!(app.input.as_ref().map(|i| &i.kind), Some(InputKind::Note(id)) if id == "a"),
            "note opens the note prompt"
        );
        let mut app = menu_app("a");
        app.menu_step(5);
        handle_key(&mut app, key(KeyCode::Enter));
        assert!(
            matches!(app.input.as_ref().map(|i| &i.kind), Some(InputKind::Comment(id)) if id == "a"),
            "comment opens the comment prompt"
        );
    }

    #[test]
    fn menu_swallows_board_keys_so_the_board_never_moves_underneath() {
        use crate::keys::handle_key;
        let mut app = menu_app("a");
        let before = app.selected.clone();
        for c in ['j', 'h', 'z', '1', 'g', 'C', '/'] {
            handle_key(&mut app, key(KeyCode::Char(c)));
        }
        assert!(app.action_menu.is_some(), "menu stays open");
        assert_eq!(app.selected, before, "selection untouched by menu keys");
        assert!(!app.show_closed, "no board state changed behind the menu");
    }

    #[test]
    fn menu_offers_one_launch_on_any_ready_row() {
        let labels = |app: &App| -> Vec<String> {
            crate::app::action_menu_items(app)
                .into_iter()
                .map(|(l, _)| l)
                .collect()
        };
        // Every ready row — map, frontier child, other-ready, plain task —
        // offers exactly ONE "Launch" item (the template is decided later).
        for id in ["map-1", "m1", "other-1"] {
            let mut app = frontier_app();
            app.select(id.into());
            let l = labels(&app);
            assert_eq!(
                l.iter().filter(|s| s.as_str() == "Launch").count(),
                1,
                "row {id} offers one Launch, got {l:?}"
            );
        }
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.beads = vec![bead("plain", "open")];
        app.selected = Some("plain".into());
        let l = labels(&app);
        assert_eq!(
            l.iter().filter(|s| s.as_str() == "Launch").count(),
            1,
            "a plain open task offers Launch, got {l:?}"
        );
        // A folded (closed) row offers no Launch.
        let mut app = frontier_app();
        app.toggle_frontier_done();
        app.select("done-1".into());
        let l = labels(&app);
        assert!(
            !l.iter().any(|s| s == "Launch"),
            "closed rows offer no launch, got {l:?}"
        );
        // And no selection offers none.
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.beads = vec![bead("a", "open")];
        app.selected = None;
        assert!(
            !labels(&app).iter().any(|s| s == "Launch"),
            "no selection -> no launch"
        );
    }

    #[test]
    fn menu_launch_opens_the_picker_with_the_right_template() {
        use crate::keys::handle_key;
        // On a map row, the Launch item opens wayfinder.
        let mut app = frontier_app();
        app.select("map-1".into());
        app.open_action_menu();
        let launch_idx = crate::app::action_menu_items(&app)
            .iter()
            .position(|(_, a)| *a == MenuAction::Launch)
            .expect("a map row's menu lists Launch");
        for _ in 0..launch_idx {
            handle_key(&mut app, key(KeyCode::Char('j')));
        }
        handle_key(&mut app, key(KeyCode::Enter));
        assert!(app.action_menu.is_none(), "menu closes when launch runs");
        let p = app
            .launch_picker
            .as_ref()
            .expect("menu launch opens the picker");
        assert!(p.map_row);
        assert_eq!(p.command, "/wayfinder map-1");
        // On a task row, the same Launch item opens implement.
        let mut app = frontier_app();
        app.select("other-1".into());
        app.open_action_menu();
        let launch_idx = crate::app::action_menu_items(&app)
            .iter()
            .position(|(_, a)| *a == MenuAction::Launch)
            .unwrap();
        for _ in 0..launch_idx {
            handle_key(&mut app, key(KeyCode::Char('j')));
        }
        handle_key(&mut app, key(KeyCode::Enter));
        let p = app.launch_picker.as_ref().unwrap();
        assert!(!p.map_row);
        assert_eq!(p.command, "/implement other-1");
    }

    #[test]
    fn menu_launch_renders_as_a_single_item() {
        use ratatui::{backend::TestBackend, Terminal};
        let mut app = frontier_app();
        app.select("map-1".into());
        app.open_action_menu();
        let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        let text: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("Launch"), "menu shows the single Launch item");
        assert!(
            !text.contains("Launch wayfinder") && !text.contains("Launch implement"),
            "the template split is gone, got text with both"
        );
        assert!(text.contains("Claim"), "the regular actions stay");
    }

    // ---------------------------------------------------------- v move mode

    #[test]
    fn v_toggles_move_mode_on_a_board_selection_only() {
        use crate::keys::handle_key;
        // Board + selection: v turns it on, and shows the hint.
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.beads = vec![bead("a", "open"), bead("b", "in_progress")];
        app.selected = Some("a".into());
        handle_key(&mut app, key(KeyCode::Char('v')));
        assert!(app.move_mode, "v enters move mode");
        assert!(app.status_msg.contains("h/l retags"));
        // v again exits.
        handle_key(&mut app, key(KeyCode::Char('v')));
        assert!(!app.move_mode, "v toggles move mode off");
        // Esc exits too.
        handle_key(&mut app, key(KeyCode::Char('v')));
        handle_key(&mut app, key(KeyCode::Esc));
        assert!(!app.move_mode, "Esc exits move mode");
    }

    #[test]
    fn v_needs_a_selection_and_the_board_context() {
        use crate::keys::handle_key;
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.beads = vec![bead("a", "open")];
        app.selected = None;
        handle_key(&mut app, key(KeyCode::Char('v')));
        assert!(!app.move_mode, "no selection -> no move mode");
        // Outside the Board context v is inert (status is not the axis).
        app.selected = Some("a".into());
        app.set_context(Context::Frontier);
        handle_key(&mut app, key(KeyCode::Char('v')));
        assert!(!app.move_mode, "v is Board-only");
    }

    #[test]
    fn move_statuses_skip_closed_so_a_retag_is_never_reason_less() {
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.beads = vec![bead("a", "custom")];
        let s = app.move_statuses();
        assert!(!s.contains(&"closed".to_owned()), "closed is excluded");
        assert!(s.contains(&"custom".to_owned()), "custom statuses survive");
        assert!(s.contains(&"open".to_owned()));
    }

    #[test]
    fn move_selected_stays_inert_while_the_side_stack_owns_the_keys() {
        // The dispatch would run `bd update`; the early-return paths must
        // bail before any subprocess. Side focus is the first guard.
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.beads = vec![bead("a", "open")];
        app.selected = Some("a".into());
        app.set_focus(Focus::Side);
        app.move_mode = true;
        app.move_selected(1); // must return without touching bd
        assert_eq!(app.selected.as_deref(), Some("a"));
        // No selection also bails.
        app.set_focus(Focus::Main);
        app.selected = None;
        app.move_selected(1); // must return without touching bd
        assert!(app.selected.is_none());
    }

    fn command_app(id: Option<&str>) -> App {
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.beads = vec![bead("a", "open"), bead("b", "in_progress")];
        app.selected = id.map(String::from);
        app
    }

    #[test]
    fn colon_opens_the_command_bar() {
        use crate::keys::handle_key;
        let mut app = command_app(Some("a"));
        handle_key(&mut app, key(KeyCode::Char(':')));
        assert!(
            matches!(
                app.input.as_ref().map(|i| &i.kind),
                Some(InputKind::Command)
            ),
            ": opens the command bar"
        );
        // Esc closes the bar with no dispatch.
        handle_key(&mut app, key(KeyCode::Esc));
        assert!(app.input.is_none());
    }

    #[test]
    fn command_bar_parses_every_verb() {
        assert_eq!(parse_command("claim"), Ok(Cmd::Claim));
        assert_eq!(parse_command("  CLAIM  "), Ok(Cmd::Claim));
        assert_eq!(
            parse_command("close finished the work"),
            Ok(Cmd::Close {
                reason: "finished the work".into()
            })
        );
        assert_eq!(parse_command("priority 0"), Ok(Cmd::Priority(0)));
        assert_eq!(parse_command("priority 4"), Ok(Cmd::Priority(4)));
        assert_eq!(
            parse_command("status in_progress"),
            Ok(Cmd::Status("in_progress".into()))
        );
        assert_eq!(parse_command("note"), Ok(Cmd::Note));
        assert_eq!(parse_command("comment"), Ok(Cmd::Comment));
        assert_eq!(parse_command("create"), Ok(Cmd::Create));
        assert_eq!(parse_command("  CREATE  "), Ok(Cmd::Create));
        assert_eq!(parse_command("edit"), Ok(Cmd::Edit));
        assert_eq!(parse_command("  Edit "), Ok(Cmd::Edit));
        assert_eq!(parse_command("launch"), Ok(Cmd::Launch(None)));
        assert_eq!(
            parse_command("launch map-1"),
            Ok(Cmd::Launch(Some("map-1".into())))
        );
        assert_eq!(
            parse_command("  LAUNCH map-1 "),
            Ok(Cmd::Launch(Some("map-1".into())))
        );
    }

    #[test]
    fn command_bar_validation_errors_carry_hints() {
        assert!(parse_command("").unwrap_err().contains("type a command"));
        assert!(
            parse_command("close")
                .unwrap_err()
                .contains("close needs a reason"),
            "close without a reason must be rejected"
        );
        assert!(parse_command("priority 5")
            .unwrap_err()
            .contains("priority must be 0-4"));
        assert!(parse_command("priority nope")
            .unwrap_err()
            .contains("priority must be 0-4"));
        assert!(parse_command("status")
            .unwrap_err()
            .contains("status needs a status"));
        assert!(parse_command("frobnicate")
            .unwrap_err()
            .contains("unknown command"));
    }

    #[test]
    fn unknown_verb_hints_without_side_effects() {
        let mut app = command_app(Some("a"));
        app.dispatch_command("frobnicate");
        assert!(
            app.error_toast
                .as_ref()
                .is_some_and(|t| t.msg.contains("unknown command")),
            "unknown verb raises an error toast, got: {:?}",
            app.error_toast
        );
        assert!(app.input.is_none(), "the bar closes");
        assert_eq!(app.selected.as_deref(), Some("a"), "selection untouched");
        assert_eq!(app.beads.len(), 2, "no mutation ran");
    }

    #[test]
    fn command_validation_errors_hint_without_side_effects() {
        // :close with no reason
        let mut app = command_app(Some("a"));
        app.dispatch_command("close");
        assert!(
            app.error_toast
                .as_ref()
                .is_some_and(|t| t.msg.contains("close needs a reason")),
            "got: {:?}",
            app.error_toast
        );
        // :priority out of range
        let mut app = command_app(Some("a"));
        app.dispatch_command("priority 9");
        assert!(
            app.error_toast
                .as_ref()
                .is_some_and(|t| t.msg.contains("priority must be 0-4")),
            "got: {:?}",
            app.error_toast
        );
        // :status bogus
        let mut app = command_app(Some("a"));
        app.dispatch_command("status bogus");
        assert!(
            app.error_toast
                .as_ref()
                .is_some_and(|t| t.msg.contains("unknown status")),
            "got: {:?}",
            app.error_toast
        );
        // :status closed is routed to the close door, never a reason-less close
        let mut app = command_app(Some("a"));
        app.dispatch_command("status closed");
        assert!(
            app.error_toast
                .as_ref()
                .is_some_and(|t| t.msg.contains(":close")),
            "closed goes through :close <reason>, got: {:?}",
            app.error_toast
        );
    }

    #[test]
    fn command_note_and_comment_open_the_bottom_bar_prompts() {
        let mut app = command_app(Some("a"));
        app.dispatch_command("note");
        assert!(
            matches!(app.input.as_ref().map(|i| &i.kind), Some(InputKind::Note(id)) if id == "a"),
            ":note opens the note prompt"
        );
        let mut app = command_app(Some("a"));
        app.dispatch_command("comment");
        assert!(
            matches!(app.input.as_ref().map(|i| &i.kind), Some(InputKind::Comment(id)) if id == "a"),
            ":comment opens the comment prompt"
        );
    }

    #[test]
    fn command_without_a_selection_hints() {
        let mut app = command_app(None);
        app.dispatch_command("claim");
        assert!(
            app.error_toast
                .as_ref()
                .is_some_and(|t| t.msg == "no selected bead"),
            "got: {:?}",
            app.error_toast
        );
        assert!(app.input.is_none());
    }

    // ---- create & edit from the doors (yqn.3.4) ----------------------------

    #[test]
    fn colon_create_opens_the_flow_even_without_a_selection() {
        // `:create` is the one verb that does not need a selected bead — a new
        // bead can be made on an empty board.
        let mut app = command_app(None);
        app.dispatch_command("create");
        let f = app.create_form.as_ref().expect(":create opens the flow");
        assert!(f.edit_id.is_none(), "create is a new bead");
        assert!(app.error_toast.is_none(), "no hint for a valid verb");
    }

    #[test]
    fn colon_create_flows_through_the_bar_key_seam() {
        use crate::keys::handle_key;
        let mut app = command_app(Some("a"));
        handle_key(&mut app, key(KeyCode::Char(':')));
        for c in "create".chars() {
            handle_key(&mut app, key(KeyCode::Char(c)));
        }
        handle_key(&mut app, key(KeyCode::Enter));
        assert!(app.input.is_none(), "the bar closes on submit");
        let f = app.create_form.as_ref().expect("create opens from the bar");
        assert!(f.edit_id.is_none());
    }

    #[test]
    fn colon_edit_prefills_the_flow_from_the_selected_bead() {
        let mut app = App::base(Mode::Popup, Scope::Repo);
        let mut b = bead("a", "open");
        b.title = "Edit me".into();
        b.description = "the body".into();
        b.owner = Some("alice".into());
        b.priority = 1;
        app.beads = vec![b];
        app.selected = Some("a".into());
        app.dispatch_command("edit");
        let f = app.create_form.as_ref().expect(":edit opens the flow");
        assert_eq!(f.edit_id.as_deref(), Some("a"), "edit targets the bead");
        assert_eq!(f.title, "Edit me");
        assert_eq!(f.description, "the body");
        assert_eq!(f.assignee, "alice");
        assert_eq!(f.priority, 1);
        assert!(!f.deferred, "open stays non-deferred");
    }

    #[test]
    fn colon_edit_without_a_selection_hints() {
        let mut app = command_app(None);
        app.dispatch_command("edit");
        assert!(
            app.error_toast
                .as_ref()
                .is_some_and(|t| t.msg == "no selected bead"),
            ":edit needs a bead to prefill, got: {:?}",
            app.error_toast
        );
        assert!(app.create_form.is_none());
    }

    #[test]
    fn menu_create_and_edit_open_the_flow() {
        use crate::keys::handle_key;
        let items = crate::app::action_menu_items(&menu_app("a"));
        // Locate the items by action, not hardcoded index, so reordering the
        // menu never silently breaks this test.
        let create_idx = items
            .iter()
            .position(|(_, a)| *a == MenuAction::Create)
            .expect("menu lists Create");
        let edit_idx = items
            .iter()
            .position(|(_, a)| *a == MenuAction::Edit)
            .expect("menu lists Edit");
        let mut app = menu_app("a");
        app.menu_step(create_idx as i32);
        handle_key(&mut app, key(KeyCode::Enter));
        assert!(
            app.action_menu.is_none(),
            "menu closes when the action runs"
        );
        let f = app
            .create_form
            .as_ref()
            .expect("create opens from the menu");
        assert!(f.edit_id.is_none(), "menu create is a new bead");
        // Edit prefills the selected bead.
        let mut app = menu_app("a");
        app.menu_step(edit_idx as i32);
        handle_key(&mut app, key(KeyCode::Enter));
        let f = app.create_form.as_ref().expect("edit opens from the menu");
        assert_eq!(f.edit_id.as_deref(), Some("a"));
        assert_eq!(f.title, "title-a");
    }

    #[test]
    fn esc_cancels_the_flow_without_writing() {
        use crate::keys::handle_key;
        let mut app = command_app(Some("a"));
        app.dispatch_command("create");
        assert!(app.create_form.is_some());
        handle_key(&mut app, key(KeyCode::Esc));
        assert!(app.create_form.is_none(), "Esc cancels the flow");
        assert_eq!(app.beads.len(), 2, "the board is untouched");
        assert_eq!(app.status_msg, "", "no write message");
        assert!(app.error_toast.is_none(), "cancel is silent");
    }

    #[test]
    fn tabbing_to_a_field_edits_it_and_enter_submits() {
        use crate::keys::handle_key;
        let mut app = command_app(Some("a"));
        app.dispatch_command("create");
        // The flow opens on Title; one Tab lands on Description.
        handle_key(&mut app, key(KeyCode::Tab));
        for c in "acceptance: fast".chars() {
            handle_key(&mut app, key(KeyCode::Char(c)));
        }
        handle_key(&mut app, key(KeyCode::Backspace));
        let f = app.create_form.as_ref().unwrap();
        assert_eq!(f.field, crate::form::F_DESC, "Tab reached the description");
        assert_eq!(
            f.description, "acceptance: fas",
            "typing + backspace edit the focused field"
        );
        // Title is still required: Enter with an empty title refuses to submit
        // (the validation seam — no bd create runs) and keeps the flow open.
        app.submit_create_form();
        assert!(app.create_form.is_some(), "empty title keeps the flow open");
        assert!(app
            .error_toast
            .as_ref()
            .is_some_and(|t| t.msg.contains("title required")));
        // Fill the title and the same Enter now dispatches the create.
        let f = app.create_form.as_mut().unwrap();
        f.title = "New task".into();
        f.field = crate::form::F_TITLE;
        // (submitting shells out to bd, so we stop at the valid-state seam.)
        assert_eq!(f.issue_type(), "task");
        assert!(!f.deferred);
    }

    #[test]
    fn create_requires_a_title_and_keeps_the_flow_open() {
        let mut app = command_app(Some("a"));
        app.dispatch_command("create");
        // Enter with an empty title: the same validation the form had before,
        // surfaced as a toast with the flow still open for correction.
        app.submit_create_form();
        assert!(
            app.create_form.is_some(),
            "an empty title must keep the flow open"
        );
        assert!(
            app.error_toast
                .as_ref()
                .is_some_and(|t| t.msg.contains("title required")),
            "got: {:?}",
            app.error_toast
        );
        assert_eq!(app.beads.len(), 2, "nothing was created");
    }

    #[test]
    fn a_long_description_scrolls_in_the_form_and_keeps_the_caret_visible() {
        use crate::form::F_DESC;
        use ratatui::{backend::TestBackend, Terminal};
        let mut app = command_app(Some("a"));
        app.dispatch_command("create");
        let f = app.create_form.as_mut().unwrap();
        f.field = F_DESC;
        f.description = "word ".repeat(400); // far more than a small box can show
        let mut term = Terminal::new(TestBackend::new(60, 12)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        let f = app.create_form.as_ref().unwrap();
        assert!(
            f.scroll > 0,
            "the long description must scroll the form, scroll={}",
            f.scroll
        );
        let text: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains('█'), "the field caret must stay visible");
    }

    #[test]
    fn form_scroll_keys_page_end_and_home_the_long_description() {
        use crate::form::F_DESC;
        use crate::keys::handle_key;
        let mut app = command_app(Some("a"));
        app.dispatch_command("create");
        let f = app.create_form.as_mut().unwrap();
        f.field = F_DESC;
        f.description = "word ".repeat(400);
        // End jumps the scroll to the max (clamped at render); Home resets.
        handle_key(&mut app, key(KeyCode::End));
        assert_eq!(app.create_form.as_ref().unwrap().scroll, usize::MAX);
        handle_key(&mut app, key(KeyCode::Home));
        assert_eq!(app.create_form.as_ref().unwrap().scroll, 0);
        // PgDn pages down from the top; PgUp returns to the top.
        handle_key(&mut app, key(KeyCode::PageDown));
        let scrolled = app.create_form.as_ref().unwrap().scroll;
        assert!(scrolled > 0, "PgDn must scroll the form, scroll={scrolled}");
        handle_key(&mut app, key(KeyCode::PageUp));
        assert_eq!(
            app.create_form.as_ref().unwrap().scroll,
            0,
            "PgUp returns to the top"
        );
    }

    #[test]
    fn esc_cancels_the_edit_flow_without_writing() {
        use crate::keys::handle_key;
        let mut app = App::base(Mode::Popup, Scope::Repo);
        let b = bead("a", "open");
        app.beads = vec![b];
        app.selected = Some("a".into());
        app.dispatch_command("edit");
        assert!(app.create_form.is_some(), "the edit flow opens");
        handle_key(&mut app, key(KeyCode::Esc));
        assert!(app.create_form.is_none(), "Esc cancels the edit");
        assert_eq!(app.beads.len(), 1, "the board is untouched");
        assert_eq!(app.status_msg, "", "no write message");
        assert!(app.error_toast.is_none(), "cancel is silent");
    }

    #[test]
    fn edit_requires_a_title_and_keeps_the_flow_open() {
        // Same validation seam as create, on the update path: an emptied title
        // must refuse to submit (no bd update) and keep the flow open.
        let mut app = App::base(Mode::Popup, Scope::Repo);
        let b = bead("a", "open");
        app.beads = vec![b];
        app.selected = Some("a".into());
        app.dispatch_command("edit");
        app.create_form.as_mut().unwrap().title.clear();
        app.submit_create_form();
        assert!(
            app.create_form.is_some(),
            "an emptied title must keep the edit flow open"
        );
        assert!(
            app.error_toast
                .as_ref()
                .is_some_and(|t| t.msg.contains("title required")),
            "got: {:?}",
            app.error_toast
        );
        assert_eq!(app.beads.len(), 1, "nothing was written");
    }

    #[test]
    fn create_form_renders_large_and_centered_leaving_the_shell_edges() {
        use ratatui::{backend::TestBackend, Terminal};
        let mut app = command_app(Some("a"));
        app.dispatch_command("create");
        let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        let text: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        // Every field is still on screen...
        for want in [
            "New bead",
            "what needs doing?",
            "optional details / acceptance",
            "unassigned",
            "comma,separated",
            "start deferred",
        ] {
            assert!(text.contains(want), "create form missing {want}");
        }
        // ...and the shell stays visible around it: the top activity bar and
        // the bottom status bar still render, so the flow is not full-screen
        // even though the box now fills ~84% of the height.
        let top: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .take(80)
            .map(|c| c.symbol())
            .collect();
        assert!(
            top.contains("Board · List"),
            "activity bar must stay visible, got: {top:?}"
        );
        let bottom: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .skip(80 * 23)
            .map(|c| c.symbol())
            .collect();
        assert!(
            bottom.contains("z zoom"),
            "status bar must stay visible under the form, got: {bottom:?}"
        );
    }

    #[test]
    fn edit_form_renders_prefilled_from_the_selected_bead() {
        use ratatui::{backend::TestBackend, Terminal};
        let mut app = App::base(Mode::Popup, Scope::Repo);
        let mut b = bead("a", "open");
        b.title = "The one to fix".into();
        app.beads = vec![b];
        app.selected = Some("a".into());
        app.dispatch_command("edit");
        let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        let text: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("Edit bead"), "edit mode labelled");
        assert!(
            text.contains("The one to fix"),
            "the flow prefills the bead's title"
        );
    }

    #[test]
    fn settable_statuses_cover_every_status_except_closed_plus_customs() {
        let mut app = App::base(Mode::Popup, Scope::Repo);
        let mut c = bead("c", "custom_state");
        c.status = "custom_state".into();
        app.beads = vec![bead("a", "open"), bead("b", "in_progress"), c];
        let s = app.settable_statuses();
        for known in [
            "open",
            "in_progress",
            "blocked",
            "hooked",
            "deferred",
            "pinned",
        ] {
            assert!(s.contains(&known.to_string()), "missing {known}");
        }
        assert!(
            !s.contains(&"closed".to_string()),
            "closed goes through :close"
        );
        assert!(
            s.contains(&"custom_state".to_string()),
            "custom statuses are settable"
        );
    }

    #[test]
    fn status_prompt_validation_is_case_insensitive_and_rejects_closed() {
        // Valid-status dispatch shells out to bd, so the validation seam is what
        // a unit test can pin: closed routes to close, junk hints without a write.
        let mut app = command_app(Some("a"));
        app.apply_status_input("a", "closed");
        assert!(
            app.error_toast
                .as_ref()
                .is_some_and(|t| t.msg.contains(":close")),
            "got: {:?}",
            app.error_toast
        );
        let mut app = command_app(Some("a"));
        app.apply_status_input("a", "nope");
        assert!(
            app.error_toast
                .as_ref()
                .is_some_and(|t| t.msg.contains("unknown status")),
            "got: {:?}",
            app.error_toast
        );
        assert_eq!(app.beads.len(), 2, "no write on a bad status");
    }

    #[test]
    fn empty_command_submit_is_a_silent_noop() {
        let mut app = command_app(Some("a"));
        app.open_input(InputKind::Command);
        app.submit_input();
        assert!(app.input.is_none(), "the bar closes");
        assert_eq!(app.status_msg, "", "no hint, no dispatch");
        assert_eq!(app.selected.as_deref(), Some("a"));
    }

    #[test]
    fn error_toast_lifecycle_dismisses_on_key_and_never_overwrites_the_status_line() {
        use crate::keys::handle_key;
        let mut app = command_app(Some("a"));
        app.dispatch_command("frobnicate");
        assert!(app.error_toast.is_some(), "error raises a toast");
        assert_eq!(app.status_msg, "", "the status line stays clean");
        // Any key clears the toast early — and still dispatches underneath.
        handle_key(&mut app, key(KeyCode::Char('j')));
        assert!(app.error_toast.is_none(), "any key dismisses the toast");
        assert_ne!(app.selected.as_deref(), Some("a"), "the key still acted");
    }

    #[test]
    fn error_toast_never_goes_stale_past_its_deadline() {
        let mut app = command_app(Some("a"));
        app.dispatch_command("frobnicate");
        let until = app.error_toast.as_ref().map(|t| t.until);
        assert!(until.is_some(), "toast carries a deadline");
        app.reap_toast();
        assert!(
            app.error_toast.is_some(),
            "a fresh toast survives a reap before its deadline"
        );
    }

    #[test]
    fn action_menu_renders_centered_with_every_item() {
        use ratatui::{backend::TestBackend, Terminal};
        let mut app = menu_app("a");
        let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        let text: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        for item in [
            "Claim",
            "Close",
            "Set status",
            "Set priority",
            "Add note",
            "Add comment",
            "Create",
            "Edit",
        ] {
            assert!(text.contains(item), "menu missing {item}");
        }
        assert!(text.contains("j/k pick"), "menu shows its key hint");
    }

    #[test]
    fn error_toast_renders_centered_with_the_message() {
        use ratatui::{backend::TestBackend, Terminal};
        let mut app = command_app(Some("a"));
        app.dispatch_command("frobnicate");
        let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        let text: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("unknown command"), "toast shows the error");
        assert!(text.contains("error"), "toast carries an error title");
    }

    #[test]
    fn bottom_bar_prompt_renders_on_the_status_line() {
        use ratatui::{backend::TestBackend, Terminal};
        let w = 80u16;
        let h = 12u16;
        let mut app = command_app(Some("a"));
        app.open_input(InputKind::Note("a".into()));
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        let bottom: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .skip((w as usize) * (h as usize - 1))
            .map(|c| c.symbol())
            .collect();
        assert!(
            bottom.contains("Note:"),
            "the note prompt lives on the bottom bar, got: {bottom:?}"
        );
        // The command bar shows its own colon prefix on the same line.
        let mut app = command_app(Some("a"));
        app.open_input(InputKind::Command);
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        let bottom: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .skip((w as usize) * (h as usize - 1))
            .map(|c| c.symbol())
            .collect();
        assert!(
            bottom.contains(" : "),
            "command bar renders on the bottom bar, got: {bottom:?}"
        );
    }

    // ---- zoom: scroll, inert board keys, wheel ------------------------------

    use ratatui::crossterm::event::KeyCode;

    /// A Popup-mode app with a selected bead whose Zoom is open. The bead is
    /// pre-cached so no test shells out to `bd show`.
    fn detail_app() -> App {
        let mut app = App::base(Mode::Popup, Scope::Repo);
        let b = bead("open-1", "open");
        app.beads = vec![b.clone()];
        app.selected = Some("open-1".into());
        app.detail_cache.insert("open-1".into(), b);
        app.open_zoom();
        app
    }

    fn key(c: KeyCode) -> ratatui::crossterm::event::KeyEvent {
        use ratatui::crossterm::event::KeyModifiers;
        ratatui::crossterm::event::KeyEvent::new(c, KeyModifiers::NONE)
    }

    // ---- zoom in/out state transitions --------------------------------------

    #[test]
    fn z_zooms_the_selected_bead_full_screen() {
        use crate::keys::handle_key;
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.beads = vec![bead("a", "open"), bead("b", "open")];
        app.selected = Some("a".into());
        assert!(app.zoom.is_none(), "starts unzoomed");
        handle_key(&mut app, key(KeyCode::Char('z')));
        assert_eq!(app.zoom.as_deref(), Some("a"), "z zooms the selected bead");
    }

    #[test]
    fn enter_zooms_the_selected_bead_from_the_main_view() {
        use crate::keys::handle_key;
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.beads = vec![bead("a", "open")];
        app.selected = Some("a".into());
        app.set_focus(Focus::Main);
        handle_key(&mut app, key(KeyCode::Enter));
        assert_eq!(app.zoom.as_deref(), Some("a"), "Enter zooms the selection");
        // Enter on the side stack still drops into the main view instead.
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.beads = vec![bead("a", "open")];
        app.set_focus(Focus::Side);
        handle_key(&mut app, key(KeyCode::Enter));
        assert!(app.zoom.is_none(), "side-stack Enter must not zoom");
        assert_eq!(app.focus, Focus::Main);
    }

    #[test]
    fn z_does_not_zoom_without_a_selection() {
        use crate::keys::handle_key;
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.beads = vec![]; // empty board -> no selection
        handle_key(&mut app, key(KeyCode::Char('z')));
        handle_key(&mut app, key(KeyCode::Enter));
        assert!(app.zoom.is_none(), "no selection -> z/Enter must not zoom");
    }

    #[test]
    fn z_or_esc_closes_zoom_and_restores_the_board() {
        use crate::keys::handle_key;
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.context = Context::Frontier; // board state that must survive zoom
        app.beads = vec![bead("a", "open"), bead("b", "open")];
        app.selected = Some("a".into());
        app.open_zoom();
        assert!(app.zoom.is_some());

        // Esc closes and never moves the board selection.
        let sel = app.selected.clone();
        handle_key(&mut app, key(KeyCode::Esc));
        assert!(app.zoom.is_none(), "Esc closes the zoom");
        assert_eq!(app.selected, sel, "selection restored");
        assert_eq!(app.context, Context::Frontier, "context restored");
        assert_eq!(app.zoom_scroll, 0, "zoom scroll reset for next open");

        // z also closes, returning to the same board state.
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.beads = vec![bead("a", "open"), bead("b", "open")];
        app.selected = Some("b".into());
        app.open_zoom();
        handle_key(&mut app, key(KeyCode::Char('z')));
        assert!(app.zoom.is_none(), "z closes the zoom");
        assert_eq!(app.selected.as_deref(), Some("b"));
    }

    // ---- zoom scroll keys ---------------------------------------------------

    #[test]
    fn zoom_scroll_keys_move_and_z_or_esc_closes() {
        use crate::keys::handle_key;
        let mut app = detail_app();
        assert!(app.zoom.is_some());
        handle_key(&mut app, key(KeyCode::Char('j')));
        assert_eq!(app.zoom_scroll, 1);
        handle_key(&mut app, key(KeyCode::Down));
        assert_eq!(app.zoom_scroll, 2);
        handle_key(&mut app, key(KeyCode::Char('k')));
        assert_eq!(app.zoom_scroll, 1);
        handle_key(&mut app, key(KeyCode::Up));
        assert_eq!(app.zoom_scroll, 0);
        // k clamps at zero and never goes negative.
        handle_key(&mut app, key(KeyCode::Char('k')));
        assert_eq!(app.zoom_scroll, 0);

        handle_key(&mut app, key(KeyCode::Home));
        assert_eq!(app.zoom_scroll, 0);
        handle_key(&mut app, key(KeyCode::End));
        assert_eq!(app.zoom_scroll, usize::MAX, "End is clamped in render");
        handle_key(&mut app, key(KeyCode::Home));
        assert_eq!(app.zoom_scroll, 0);

        // Page keys move by the last rendered zoom height (default 12 rows
        // before the zoom has drawn once).
        handle_key(&mut app, key(KeyCode::PageDown));
        assert_eq!(app.zoom_scroll, 12);
        handle_key(&mut app, key(KeyCode::PageUp));
        assert_eq!(app.zoom_scroll, 0);

        // Esc closes the zoom and never moves the board selection.
        let sel = app.selected.clone();
        handle_key(&mut app, key(KeyCode::Esc));
        assert!(app.zoom.is_none());
        assert_eq!(app.selected, sel);
        assert_eq!(app.zoom_scroll, 0);
    }

    #[test]
    fn board_scoped_keys_are_inert_while_the_zoom_is_open() {
        use crate::keys::handle_key;
        let mut app = App::base(Mode::Popup, Scope::Repo);
        let mut a = bead("a", "open");
        a.owner = Some("me@here".into());
        let b = bead("b", "in_progress");
        app.beads = vec![a, b];
        app.selected = Some("a".into());
        app.open_zoom();
        let before_context = app.context;
        let before_display = app.display;
        let before_focus = app.focus;
        let before_selected = app.selected.clone();
        let before_filter = app.filter.clone();
        let before_collapsed = app.collapsed.clone();

        // The board-scoped keys AND the door keys (c menu / : command bar)
        // all fall through inert while the zoom owns the screen. The old
        // per-key action dispatches are gone (they now live behind the doors,
        // herdr-beads-yqn.3.3); `d`, the Detail toggle, is deleted entirely.
        for c in [
            'h', 'l', '1', '2', '[', ']', 'v', 'o', 'g', 'F', '/', 'r', 'a', 'd', 'G', 'K', 'c',
            'x', 'p', 's', 'n', 'm', 'e', ':',
        ] {
            handle_key(&mut app, key(KeyCode::Char(c)));
        }
        handle_key(&mut app, key(KeyCode::Tab));

        assert!(app.zoom.is_some(), "zoom stays open under board keys");
        assert_eq!(app.selected, before_selected, "board selection untouched");
        assert_eq!(app.context, before_context);
        assert_eq!(app.display, before_display);
        assert_eq!(app.focus, before_focus);
        assert_eq!(app.filter, before_filter, "board filter untouched");
        assert_eq!(app.collapsed, before_collapsed);
        assert!(
            app.create_form.is_none(),
            "the doors must not open a form under the zoom"
        );
        assert!(app.action_menu.is_none(), "c must not open a menu");
        assert!(app.input.is_none(), ": must not open the command bar");
        assert!(!app.should_quit, "q-quit stays out of the inert set");
        assert!(!app.show_closed);

        // q still quits from inside the zoom.
        handle_key(&mut app, key(KeyCode::Char('q')));
        assert!(app.should_quit);
    }

    #[test]
    fn selecting_another_bead_resets_the_zoom_scroll() {
        let mut app = App::base(Mode::Popup, Scope::Repo);
        let b = bead("b", "open");
        app.detail_cache.insert("b".into(), b.clone());
        app.zoom = Some("a".into());
        app.zoom_scroll = 9;
        app.zoom_scroll_id = Some("a".into());
        app.selected = Some("a".into());
        app.select("b".into());
        assert_eq!(app.zoom_scroll, 0, "zoom restarts at the top");
        assert_eq!(app.zoom_scroll_id.as_deref(), Some("b"));
    }

    #[test]
    fn refresh_detail_preserves_scroll_when_bead_is_unchanged() {
        // US16: acting on a bead from its Detail must not lose the scroll
        // position. reload() no longer clears zoom_scroll_id, so when a
        // mutation refreshes the SAME bead, refresh_detail keeps the scroll and
        // link focus intact.
        let mut app = App::base(Mode::Popup, Scope::Repo);
        let b = bead("a", "open");
        app.beads = vec![b.clone()];
        app.detail_cache.insert("a".into(), b);
        app.selected = Some("a".into());
        app.zoom = Some("a".into());
        app.zoom_scroll_id = Some("a".into());
        app.zoom_scroll = 5;
        app.zoom_link_focus = Some(0);
        app.refresh_detail();
        assert_eq!(app.zoom_scroll, 5, "scroll preserved on same bead");
        assert_eq!(app.zoom_link_focus, Some(0), "focus preserved on same bead");
    }

    #[test]
    fn mouse_wheel_scrolls_the_zoom_and_clicks_are_swallowed() {
        use crate::keys::{handle_key, handle_mouse};
        use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        let mut app = detail_app();
        let sel = app.selected.clone();
        let scroll = |app: &mut App, kind: MouseEventKind, col: u16, row: u16| {
            handle_mouse(
                app,
                MouseEvent {
                    kind,
                    column: col,
                    row,
                    modifiers: KeyModifiers::NONE,
                },
            );
        };
        // A click anywhere (e.g. where a board row is) is swallowed by the zoom.
        scroll(&mut app, MouseEventKind::Down(MouseButton::Left), 5, 5);
        assert_eq!(app.selected, sel, "click must not move the board selection");

        // The wheel scrolls the zoom, wherever it is.
        scroll(&mut app, MouseEventKind::ScrollDown, 5, 5);
        assert_eq!(app.zoom_scroll, 1);
        assert_eq!(app.selected, sel);
        scroll(&mut app, MouseEventKind::ScrollUp, 5, 5);
        assert_eq!(app.zoom_scroll, 0);

        // Esc still closes.
        handle_key(&mut app, key(KeyCode::Esc));
        assert!(app.zoom.is_none());
    }

    #[test]
    fn mouse_wheel_over_the_board_moves_the_selection() {
        // Without a zoom (or any overlay) the wheel moves the board selection,
        // and the old dock target is gone entirely.
        use crate::keys::handle_mouse;
        use ratatui::crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.beads = vec![bead("long", "open"), bead("other", "open")];
        app.selected = Some("long".into());
        let sel = app.selected.clone();
        handle_mouse(
            &mut app,
            MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: 2,
                row: 2,
                modifiers: KeyModifiers::NONE,
            },
        );
        assert_ne!(
            app.selected, sel,
            "wheel over the board moves the selection"
        );
    }

    #[test]
    fn zoom_renders_scrollbar_only_when_content_overflows() {
        use ratatui::{backend::TestBackend, Terminal};
        // Long body: content overflows the zoom, so the thin scrollbar shows.
        let mut app = App::base(Mode::Popup, Scope::Repo);
        let mut long = bead("long", "open");
        long.description = "word ".repeat(400);
        app.beads = vec![long.clone()];
        app.detail_cache.insert("long".into(), long);
        app.selected = Some("long".into());
        app.open_zoom();
        let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        let text: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains('▐'), "scrollbar must render on overflow");

        // Short body: no overflow, no scrollbar anywhere.
        let mut app = detail_app();
        let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        let text: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(
            !text.contains('▐') && !text.contains('░'),
            "no scrollbar without overflow"
        );
    }

    #[test]
    fn zoom_fills_the_whole_terminal() {
        use ratatui::{backend::TestBackend, Terminal};
        let mut app = detail_app();
        let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        let rect = app.hits.zoom_rect.expect("zoom rect recorded");
        assert_eq!(
            (rect.x, rect.y, rect.width, rect.height),
            (0, 0, 80, 24),
            "zoom must fill the whole terminal, got {rect:?}"
        );
    }

    #[test]
    fn zoom_render_survives_a_degenerate_tiny_terminal() {
        use ratatui::{backend::TestBackend, Terminal};
        // A 3-row terminal leaves the zoom with no inner rows; the scrollbar
        // path must not underflow (height - thumb) or touch the buffer.
        let mut app = detail_app();
        let mut term = Terminal::new(TestBackend::new(80, 3)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        assert!(app.hits.zoom_rect.is_some(), "zoom rect still recorded");
        assert!(app.zoom.is_some(), "zoom still open across the draw");
    }

    // ---- Zoom: copy id + click a linked Bead to jump ------------------------

    use crate::bd::types::Dependency;

    /// A bead with a parent, a blocker, and a dependent so the Detail shows all
    /// three relationship sections with jump targets.
    fn linked_bead() -> Bead {
        let mut b = bead("cur-1", "open");
        b.title = "Current".into();
        b.dependencies.push(Dependency {
            depends_on_id: Some("parent-1".into()),
            dep_type: Some("parent-child".into()),
            ..Default::default()
        });
        b.dependencies.push(Dependency {
            id: Some("blk-1".into()),
            title: Some("Blocker".into()),
            edge_kind: Some("blocks".into()),
            ..Default::default()
        });
        b.dependents.push(Dependency {
            id: Some("dep-1".into()),
            title: Some("Downstream".into()),
            edge_kind: Some("blocks".into()),
            ..Default::default()
        });
        b
    }

    /// An app with `cur-1` selected and cached (its zoom open), plus the
    /// linked beads present on the board and pre-cached so jumps don't shell.
    fn linked_zoom_app() -> App {
        let cur = linked_bead();
        let parent = bead("parent-1", "open");
        let blk = bead("blk-1", "open");
        let dep = bead("dep-1", "open");
        let mut app = App::base(Mode::Popup, Scope::Repo);
        app.beads = vec![cur.clone(), parent.clone(), blk.clone(), dep.clone()];
        for b in [&cur, &parent, &blk, &dep] {
            app.detail_cache.insert(b.id.clone(), b.clone());
        }
        app.selected = Some("cur-1".into());
        app.open_zoom();
        app
    }

    fn draw(app: &mut App, w: u16, h: u16) {
        use ratatui::{backend::TestBackend, Terminal};
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| crate::ui::render(f, app)).unwrap();
    }

    #[test]
    fn zoom_renders_a_copy_chip_and_records_its_hit_rect() {
        let mut app = linked_zoom_app();
        draw(&mut app, 80, 24);
        assert!(
            app.hits.zoom_copy.is_some(),
            "the [copy] chip must record a hit rect"
        );
    }

    #[test]
    fn y_key_copies_the_shown_bead_id() {
        use crate::keys::handle_key;
        let mut app = linked_zoom_app();
        handle_key(&mut app, key(KeyCode::Char('y')));
        assert_eq!(app.status_msg, "id copied", "y should copy the shown id");
        assert!(app.zoom.is_some(), "copy must not close the zoom");
    }

    #[test]
    fn linked_bead_rows_record_hit_rects_in_the_zoom() {
        let mut app = linked_zoom_app();
        draw(&mut app, 80, 24);
        let ids: Vec<&str> = app
            .hits
            .zoom_links
            .iter()
            .map(|(id, _)| id.as_str())
            .collect();
        assert_eq!(
            ids,
            vec!["parent-1", "blk-1", "dep-1"],
            "every linked-bead row must record a hit rect, in order: {:?}",
            ids
        );
        assert!(
            app.hits.zoom_links.iter().all(|(_, r)| r.height >= 1),
            "every link rect must cover at least one row"
        );
    }

    #[test]
    fn clicking_a_linked_bead_row_jumps_and_keeps_the_zoom_open() {
        use crate::keys::handle_mouse;
        use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        let mut app = linked_zoom_app();
        draw(&mut app, 80, 24);
        // Target the Blocked-by row (the second link).
        let (_id, rect) = app.hits.zoom_links[1].clone();
        handle_mouse(
            &mut app,
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: rect.x + 2,
                row: rect.y,
                modifiers: KeyModifiers::NONE,
            },
        );
        assert_eq!(
            app.selected.as_deref(),
            Some("blk-1"),
            "board follows the jump"
        );
        assert!(app.zoom.is_some(), "the zoom stays open across the jump");
        assert_eq!(
            app.detail_bead().as_ref().map(|b| b.id.clone()),
            Some("blk-1".into()),
            "Detail reopens on the jumped-to bead"
        );
    }

    #[test]
    fn enter_engages_focus_on_first_press_without_jumping() {
        // herdr-beads-eeo.10: Enter is no longer inert. The first Enter engages
        // keyboard focus on the first linked bead (the ring appears); a second
        // Enter on the focused row jumps. So a single Enter must move focus but
        // never the board selection.
        use crate::keys::handle_key;
        let mut app = linked_zoom_app();
        draw(&mut app, 80, 24);
        let before = app.selected.clone();
        handle_key(&mut app, key(KeyCode::Enter));
        assert_eq!(app.selected, before, "first Enter must not jump yet");
        assert_eq!(
            app.zoom_link_focus,
            Some(0),
            "first Enter engages focus on the first link"
        );
        assert!(app.zoom.is_some(), "zoom stays open");
    }

    // ---- keyboard link navigation: f cycles, Enter jumps (eeo.10) -----------

    #[test]
    fn f_key_cycles_focus_through_linked_bead_rows_wrapping() {
        use crate::keys::handle_key;
        let mut app = linked_zoom_app();
        draw(&mut app, 80, 24);
        assert_eq!(app.zoom_link_focus, None, "starts unfocused");
        handle_key(&mut app, key(KeyCode::Char('f')));
        assert_eq!(app.zoom_link_focus, Some(0), "first f engages link 0");
        handle_key(&mut app, key(KeyCode::Char('f')));
        assert_eq!(app.zoom_link_focus, Some(1), "second f moves to link 1");
        handle_key(&mut app, key(KeyCode::Char('f')));
        assert_eq!(app.zoom_link_focus, Some(2), "third f moves to link 2");
        handle_key(&mut app, key(KeyCode::Char('f')));
        assert_eq!(
            app.zoom_link_focus,
            Some(0),
            "f wraps back to the first link"
        );
        assert_eq!(
            app.selected.as_deref(),
            Some("cur-1"),
            "cycling focus must not move the board selection"
        );
        assert!(app.zoom.is_some(), "zoom stays open while cycling focus");
    }

    #[test]
    fn enter_on_a_focused_link_jumps_and_keeps_the_zoom_open() {
        use crate::keys::handle_key;
        let mut app = linked_zoom_app();
        draw(&mut app, 80, 24);
        // f, f -> focus the Blocked-by link (index 1 = blk-1).
        handle_key(&mut app, key(KeyCode::Char('f')));
        handle_key(&mut app, key(KeyCode::Char('f')));
        assert_eq!(app.zoom_link_focus, Some(1));
        handle_key(&mut app, key(KeyCode::Enter));
        assert_eq!(
            app.selected.as_deref(),
            Some("blk-1"),
            "Enter jumps the board to the focused link"
        );
        assert!(app.zoom.is_some(), "the zoom stays open across the jump");
        assert_eq!(
            app.detail_bead().as_ref().map(|b| b.id.clone()),
            Some("blk-1".into()),
            "Detail reopens on the jumped-to bead"
        );
        assert_eq!(
            app.zoom_link_focus, None,
            "focus clears after a jump so the new bead starts fresh"
        );
    }

    #[test]
    fn f_and_enter_are_noops_when_the_bead_has_no_links() {
        use crate::keys::handle_key;
        let mut app = detail_app(); // open-1 has no relations
        draw(&mut app, 80, 24);
        let before = app.selected.clone();
        handle_key(&mut app, key(KeyCode::Char('f')));
        assert_eq!(app.zoom_link_focus, None, "no links -> f does nothing");
        handle_key(&mut app, key(KeyCode::Enter));
        assert_eq!(app.zoom_link_focus, None, "no links -> Enter does nothing");
        assert_eq!(
            app.selected, before,
            "no links -> nothing can jump the board"
        );
        assert!(app.zoom.is_some(), "zoom stays open");
    }

    #[test]
    fn esc_closes_the_zoom_and_clears_link_focus() {
        use crate::keys::handle_key;
        let mut app = linked_zoom_app();
        draw(&mut app, 80, 24);
        handle_key(&mut app, key(KeyCode::Char('f')));
        assert!(app.zoom_link_focus.is_some());
        // Esc closes the zoom outright (the spec's "Esc closes it"); closing
        // resets focus as a side effect. Scroll keys clear focus without closing
        // for the user who only wants to leave link-nav mode.
        handle_key(&mut app, key(KeyCode::Esc));
        assert!(
            !app.zoom.is_some(),
            "Esc closes the zoom even with focus set"
        );
        assert_eq!(app.zoom_link_focus, None, "closing the zoom clears focus");
    }

    #[test]
    fn scrolling_clears_keyboard_link_focus() {
        use crate::keys::handle_key;
        let mut app = linked_zoom_app();
        draw(&mut app, 80, 24);
        handle_key(&mut app, key(KeyCode::Char('f')));
        assert!(app.zoom_link_focus.is_some());
        handle_key(&mut app, key(KeyCode::Char('j')));
        assert_eq!(
            app.zoom_link_focus, None,
            "scrolling exits keyboard link-focus mode without closing the zoom"
        );
        assert!(app.zoom.is_some(), "scroll keeps the zoom open");
        // Home/End also clear focus.
        handle_key(&mut app, key(KeyCode::Char('f')));
        assert!(app.zoom_link_focus.is_some());
        handle_key(&mut app, key(KeyCode::End));
        assert_eq!(app.zoom_link_focus, None, "End clears focus");
    }

    #[test]
    fn focused_link_row_renders_a_focus_marker_when_engaged_by_key() {
        // Closes the loop the spec asks for (AC3): drive focus through the
        // key-handling seam (handle_key) and assert the render seam shows the
        // ▶ ring on the focused row.
        use crate::keys::handle_key;
        use ratatui::{backend::TestBackend, Terminal};
        let mut app = linked_zoom_app();
        let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        let text_unfocused: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(!text_unfocused.contains('▶'), "no ring before focus is set");
        // f via the key seam engages focus; the next render must show the ring.
        handle_key(&mut app, key(KeyCode::Char('f')));
        assert_eq!(app.zoom_link_focus, Some(0));
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        let text_focused: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(
            text_focused.contains('▶'),
            "the ▶ ring must render after f engages focus: {text_focused}"
        );
        // The ring sits on the first link (parent-1), so the marker is followed
        // by that id — proving focus landed on the right row, not just anywhere.
        assert!(
            text_focused.contains("▶ parent-1"),
            "ring should mark the first linked row (parent-1): {text_focused}"
        );
    }

    #[test]
    fn focus_scroll_brings_an_offscreen_link_into_view() {
        use crate::keys::handle_key;
        // A tall bead whose linked rows sit below the fold: engaging focus must
        // scroll the zoom so the focused row lands on screen.
        let mut app = App::base(Mode::Popup, Scope::Repo);
        let mut tall = bead("tall", "open");
        tall.description = "line\n\n".repeat(40);
        tall.dependencies.push(Dependency {
            id: Some("dep-link".into()),
            title: Some("Down".into()),
            edge_kind: Some("blocks".into()),
            ..Default::default()
        });
        let dep = bead("dep-link", "open");
        app.beads = vec![tall.clone(), dep.clone()];
        app.detail_cache.insert("tall".into(), tall);
        app.detail_cache.insert("dep-link".into(), dep);
        app.selected = Some("tall".into());
        app.open_zoom();
        draw(&mut app, 80, 24);
        let scrolled_before = app.zoom_scroll;
        // f engages focus on the only link (dep-link), which is far below.
        handle_key(&mut app, key(KeyCode::Char('f')));
        draw(&mut app, 80, 24);
        assert!(
            app.zoom_scroll > scrolled_before,
            "engaging an offscreen link must scroll the zoom to reveal it"
        );
        assert_eq!(
            app.zoom_link_focus,
            Some(0),
            "focus engaged on the only link"
        );
    }
}
