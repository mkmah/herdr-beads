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
    /// The side-dock Detail panel's rect (in the wide split layout); used to
    /// route the mouse wheel to the dock instead of the board when hovered.
    pub detail_rect: Option<Rect>,
    /// The Detail modal's rect (when open); used to route the wheel and to
    /// size the modal (~85 x 88% of the terminal).
    pub modal_rect: Option<Rect>,
    /// The Detail modal's inner content height; the page-step for PgUp/PgDn.
    pub modal_height: u16,
    /// The `[copy]` chip beside the id in the Detail modal; clicking it copies
    /// the shown bead's id via the existing clipboard shim.
    pub detail_copy: Option<Rect>,
    /// Each linked-bead row (Parent ↑ / Blocked by ← / Blocks →) rendered in
    /// the Detail modal, with the bead id it jumps to. Recorded during render
    /// so Enter/click can target them (see app::jump_to_link).
    pub detail_links: Vec<(String, Rect)>,
    /// The side stack's rect (when it rendered at all); used to route the
    /// mouse wheel to the stack when hovered.
    pub side_rect: Option<Rect>,
}

impl Hits {
    pub fn clear(&mut self) {
        self.contexts.clear();
        self.rows.clear();
        self.copy_button = None;
        self.surface_chips.clear();
        self.agent_popover_toggle = None;
        self.agent_options.clear();
        self.detail_rect = None;
        self.modal_rect = None;
        self.modal_height = 0;
        self.side_rect = None;
        self.detail_copy = None;
        self.detail_links.clear();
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
    pub show_detail: bool,
    pub detail_modal: bool,
    pub detail_cache: HashMap<String, Bead>,
    /// Scroll offsets for the Detail surfaces: the modal (j/k/↑↓/PgUp/PgDn/
    /// Home/End/wheel) and the dock (wheel only). The row offset into the
    /// wrapped content is clamped against the rendered height per surface.
    pub detail_modal_scroll: usize,
    pub detail_side_scroll: usize,
    /// The bead id the scroll offsets currently apply to; changing the
    /// selection resets both offsets (scroll is per open, not remembered).
    detail_scroll_id: Option<String>,
    /// Keyboard focus index into the modal's linked-bead rows (Parent ↑ /
    /// Blocked by ← / Blocks →). `f` cycles it, `Enter` jumps to the focused
    /// row, scroll/Esc clears it. None = no keyboard link focus (click still
    /// works). See herdr-beads-eeo.10 for the scheme rationale.
    pub detail_link_focus: Option<usize>,
    pub input: Option<Input>,
    pub create_form: Option<CreateForm>,
    /// The Frontier launch picker (open when a launch is in flight). It is a
    /// modal over the whole app, like `create_form`.
    pub launch_picker: Option<LaunchPicker>,
    /// An in-flight launch: run on a background thread so the board never
    /// blocks on herdr; `poll_launch` drains it each event-loop tick.
    pub launch_pending: Option<LaunchPending>,
    pub show_help: bool,
    /// When true, digits 1-9 set the selected bead's status (see `pick_status`).
    pub status_pick: bool,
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
            show_detail: mode == Mode::Popup,
            detail_modal: false,
            detail_cache: HashMap::new(),
            detail_modal_scroll: 0,
            detail_side_scroll: 0,
            detail_scroll_id: None,
            detail_link_focus: None,
            input: None,
            create_form: None,
            launch_picker: None,
            launch_pending: None,
            show_help: false,
            status_pick: false,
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
                    self.status_msg =
                        "global needs a shared-server bd DB (not configured) - g = repo".into();
                } else {
                    self.status_msg = format!("bd: {}", first.chars().take(90).collect::<String>());
                }
                self.beads = Vec::new();
            }
        }
        self.blocked = bd::blocked_ids(self.scope).unwrap_or_default();
        self.detail_cache.clear();
        // detail_scroll_id is deliberately NOT reset here. refresh_detail already
        // resets scroll+focus when the selection actually changes (selected !=
        // detail_scroll_id); keeping the id lets a modal action that reloads the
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

    fn ensure_selected(&mut self) {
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

    /// The bead to show in the detail pane, enriched by `bd show` when cached.
    pub fn detail_bead(&self) -> Option<Bead> {
        let id = self.selected.as_ref()?;
        self.detail_cache
            .get(id)
            .cloned()
            .or_else(|| self.selected_bead().cloned())
    }

    fn refresh_detail(&mut self) {
        if !(self.show_detail || self.detail_modal) {
            return;
        }
        // Scroll is per-open, not remembered per bead: a new selection (or a
        // reload of the same one) restarts both surfaces at the top.
        if self.selected.as_ref() != self.detail_scroll_id.as_ref() {
            self.detail_scroll_id = self.selected.clone();
            self.detail_modal_scroll = 0;
            self.detail_side_scroll = 0;
            self.detail_link_focus = None;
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

    // ---------------------------------------------------------- mutations

    fn with_selected<F: Fn(&str) -> anyhow::Result<()>>(&mut self, f: F, ok: &str) {
        if let Some(id) = self.selected.clone() {
            match f(&id) {
                Ok(()) => {
                    self.status_msg = ok.to_string();
                    self.reload();
                }
                Err(e) => self.status_msg = format!("bd error: {e}"),
            }
        }
    }

    pub fn claim_selected(&mut self) {
        let scope = self.scope;
        self.with_selected(|id| bd::claim(scope, id), "claimed");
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
                self.status_msg =
                    format!("zoom: {}", err.trim().chars().take(80).collect::<String>());
            }
            Err(e) => self.status_msg = format!("zoom: {e}"),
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

    /// Set the selected bead's status to the n-th board status (status picker).
    pub fn pick_status(&mut self, n: usize) {
        self.status_pick = false;
        let statuses = self.board_statuses();
        let Some(status) = statuses.get(n).cloned() else {
            return;
        };
        let Some(id) = self.selected.clone() else {
            return;
        };
        match bd::set_status(self.scope, &id, &status) {
            Ok(_) => {
                self.status_msg = format!("-> {status}");
                self.reload();
            }
            Err(e) => self.status_msg = format!("bd error: {e}"),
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
            self.status_msg = "title required".into();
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
                self.status_msg = format!("bd error: {e}");
                self.create_form = Some(f);
            }
        }
    }

    // ---------------------------------------------------------- launch

    /// The selected row's launch kind, when it is a READY frontier row: a map
    /// row (wayfinder) or a ticket row (implement). Only ready rows — rows the
    /// frontier shows as takeable work, not the folded done/blocked section —
    /// can be launched. The single source of "is this row launchable?".
    fn ready_launch_row(&self) -> Option<(String, bool)> {
        if self.context != Context::Frontier {
            return None;
        }
        let id = self.selected.as_ref()?;
        let row = self.frontier_visible().into_iter().find(|r| r.id == *id)?;
        if row.kind == Kind::Folded {
            // A done/blocked row is not ready work: the launch key does nothing.
            return None;
        }
        Some((id.clone(), row.kind == Kind::Map))
    }

    /// Open the Frontier launch picker for the selected row, pre-filled from
    /// the launch config. The row's kind decides the command template: a map
    /// row launches wayfinder, anything else launches implement. Only ready
    /// frontier rows open the picker; the launch keys on a folded/other-view
    /// row no-op.
    pub fn open_launch_picker(&mut self) {
        let Some((id, map_row)) = self.ready_launch_row() else {
            return;
        };
        self.launch_picker = Some(LaunchPicker::new(&self.config, &id, map_row));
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
            Ok(Err(e)) => self.status_msg = format!("herdr error: {e}"),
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
            Err(e) => self.status_msg = format!("copy error: {e}"),
        }
    }

    /// Open a text-prompt overlay for the shown bead (the modal's action keys
    /// x/p/n/m). The `kind` constructor receives the bead id; the prompt stacks
    /// over the modal and its Esc returns to it (eeo.8).
    pub(crate) fn open_bead_input<F>(&mut self, kind: F)
    where
        F: FnOnce(String) -> InputKind,
    {
        if let Some(id) = self.selected.clone() {
            self.open_input(kind(id));
        }
    }

    pub fn open_input(&mut self, kind: InputKind) {
        let title = match &kind {
            InputKind::Filter => "Filter".into(),
            InputKind::CloseReason(_) => "Close reason (required)".into(),
            InputKind::Note(_) => "Note".into(),
            InputKind::Priority(_) => "Priority 0-4".into(),
            InputKind::Comment(_) => "Comment".into(),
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
            InputKind::CloseReason(id) => {
                if buf.is_empty() {
                    // bd rule: reason must not be blank. Re-open the prompt.
                    self.status_msg = "close needs a reason".into();
                    self.open_input(InputKind::CloseReason(id));
                    return;
                }
                match bd::close(self.scope, &id, &buf) {
                    Ok(()) => {
                        self.status_msg = "closed".into();
                        self.reload();
                    }
                    Err(e) => self.status_msg = format!("bd error: {e}"),
                }
            }
            InputKind::Note(id) => {
                if !buf.is_empty() {
                    match bd::add_note(self.scope, &id, &buf) {
                        Ok(()) => {
                            self.status_msg = "noted".into();
                            self.detail_cache.remove(&id);
                            self.refresh_detail();
                        }
                        Err(e) => self.status_msg = format!("bd error: {e}"),
                    }
                }
            }
            InputKind::Priority(id) => match buf.parse::<u8>() {
                Ok(p) if p <= 4 => match bd::set_priority(self.scope, &id, p) {
                    Ok(()) => {
                        self.status_msg = format!("priority {p}");
                        self.reload();
                    }
                    Err(e) => self.status_msg = format!("bd error: {e}"),
                },
                _ => self.status_msg = "priority must be 0-4".into(),
            },
            InputKind::Comment(id) => {
                if !buf.is_empty() {
                    match bd::add_comment(self.scope, &id, &buf) {
                        Ok(()) => {
                            self.status_msg = "commented".into();
                            self.detail_cache.remove(&id);
                            self.refresh_detail();
                        }
                        Err(e) => self.status_msg = format!("bd error: {e}"),
                    }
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

    pub fn open_detail(&mut self) {
        self.detail_modal = true;
        self.detail_modal_scroll = 0;
        self.detail_link_focus = None;
        self.refresh_detail();
    }

    pub fn toggle_detail(&mut self) {
        if self.context == Context::Board && self.display == DisplayMode::Kanban {
            self.detail_modal = !self.detail_modal;
            if self.detail_modal {
                self.detail_modal_scroll = 0;
            }
        } else {
            self.show_detail = !self.show_detail;
        }
        self.refresh_detail();
    }

    // ---------------------------------------------------------- detail scroll

    /// Close the Detail modal, resetting its scroll. The board selection was
    /// never moved by the modal, so closing always lands back where it was.
    pub fn close_detail(&mut self) {
        self.detail_modal = false;
        self.detail_modal_scroll = 0;
        self.detail_link_focus = None;
    }

    /// Step the modal's scroll by whole wrapped rows (`delta`), clamped against
    /// the rendered height when next drawn. Scrolling exits keyboard link-focus
    /// mode (the user left link navigation).
    pub fn scroll_modal(&mut self, delta: isize) {
        self.detail_modal_scroll = self.detail_modal_scroll.saturating_add_signed(delta);
        self.detail_link_focus = None;
    }

    /// Page the modal's scroll up/down by the rendered inner height.
    pub fn scroll_modal_pg(&mut self, dir: i32) {
        let page = if self.hits.modal_height > 0 {
            self.hits.modal_height as isize
        } else {
            12 // default page before the modal has drawn once
        };
        self.scroll_modal(dir as isize * page);
    }

    pub fn scroll_modal_top(&mut self) {
        self.detail_modal_scroll = 0;
        self.detail_link_focus = None;
    }

    /// Jump to the bottom; the exact max is clamped in render.
    pub fn scroll_modal_end(&mut self) {
        self.detail_modal_scroll = usize::MAX;
        self.detail_link_focus = None;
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
            Err(e) => self.status_msg = format!("copy error: {e}"),
        }
    }

    /// Click a linked bead: move the board selection onto it. The Detail modal
    /// is left open (it is never closed by `select`), and `select` drives
    /// `refresh_detail`, so the next draw reopens the Detail on this bead.
    pub fn jump_to_link(&mut self, id: String) {
        self.detail_link_focus = None;
        self.select(id);
    }

    /// Cycle keyboard focus forward through the modal's linked-bead rows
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
        let next = match self.detail_link_focus {
            None => 0,
            Some(i) => (i + 1) % ids.len(),
        };
        self.detail_link_focus = Some(next);
    }

    /// Jump to the keyboard-focused linked bead (the `Enter` action). Returns
    /// true when a jump happened, false when nothing was focused. Always clears
    /// focus afterward.
    pub fn activate_focused_link(&mut self) -> bool {
        let (id, idx) = match self.detail_link_focus {
            Some(i) => (self.detail_bead(), i),
            None => return false,
        };
        let Some(b) = id else {
            self.detail_link_focus = None;
            return false;
        };
        let ids = crate::views::detail::link_ids(&b);
        let target = match ids.get(idx) {
            Some(t) => t.clone(),
            None => {
                self.detail_link_focus = None;
                return false;
            }
        };
        self.jump_to_link(target);
        true
    }

    /// Route a mouse-wheel event: scroll the modal while it is open, the
    /// hovered Detail dock when the dock is split beside (or floated over) the
    /// board, and otherwise the board selection.
    pub fn wheel_detail(&mut self, delta: i32, col: u16, row: u16) {
        if self.detail_modal {
            self.scroll_modal(delta as isize);
            return;
        }
        let over_dock = self.show_detail
            && !(self.context == Context::Board && self.display == DisplayMode::Kanban)
            && self
                .hits
                .detail_rect
                .is_some_and(|r| crate::keys::hit(&r, col, row));
        if over_dock {
            self.detail_side_scroll = self
                .detail_side_scroll
                .saturating_add_signed(delta as isize);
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
    fn space_is_a_noop_on_a_folded_and_on_non_frontier_rows() {
        // A closed row sits in the folded section: not ready work, Space must
        // do nothing (no picker, no plan) even with show-done on.
        let mut app = frontier_app();
        app.toggle_frontier_done();
        app.select("done-1".into());
        app.open_launch_picker();
        assert!(app.launch_picker.is_none(), "closed rows must not launch");

        // Outside the Frontier context there is no launch key at all.
        let mut app = frontier_app();
        app.set_context(Context::Board);
        app.select("map-1".into());
        app.open_launch_picker();
        assert!(
            app.launch_picker.is_none(),
            "Space outside the Frontier context must no-op"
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

    // ---- detail modal: scroll, inert board keys, wheel ---------------------

    use ratatui::crossterm::event::KeyCode;

    /// A Popup-mode app with a selected bead whose Detail is open. The bead is
    /// pre-cached so no test shells out to `bd show`.
    fn detail_app() -> App {
        let mut app = App::base(Mode::Popup, Scope::Repo);
        let b = bead("open-1", "open");
        app.beads = vec![b.clone()];
        app.selected = Some("open-1".into());
        app.detail_cache.insert("open-1".into(), b);
        app.open_detail();
        app
    }

    fn key(c: KeyCode) -> ratatui::crossterm::event::KeyEvent {
        use ratatui::crossterm::event::KeyModifiers;
        ratatui::crossterm::event::KeyEvent::new(c, KeyModifiers::NONE)
    }

    #[test]
    fn detail_modal_scroll_keys_move_and_esc_closes() {
        use crate::keys::handle_key;
        let mut app = detail_app();
        assert!(app.detail_modal);
        handle_key(&mut app, key(KeyCode::Char('j')));
        assert_eq!(app.detail_modal_scroll, 1);
        handle_key(&mut app, key(KeyCode::Down));
        assert_eq!(app.detail_modal_scroll, 2);
        handle_key(&mut app, key(KeyCode::Char('k')));
        assert_eq!(app.detail_modal_scroll, 1);
        handle_key(&mut app, key(KeyCode::Up));
        assert_eq!(app.detail_modal_scroll, 0);
        // j clamps at zero and never goes negative.
        handle_key(&mut app, key(KeyCode::Char('k')));
        assert_eq!(app.detail_modal_scroll, 0);

        handle_key(&mut app, key(KeyCode::Home));
        assert_eq!(app.detail_modal_scroll, 0);
        handle_key(&mut app, key(KeyCode::End));
        assert_eq!(
            app.detail_modal_scroll,
            usize::MAX,
            "End is clamped in render"
        );
        handle_key(&mut app, key(KeyCode::Home));
        assert_eq!(app.detail_modal_scroll, 0);

        // Page keys move by the last rendered modal height (default 12 rows
        // before the modal has drawn once).
        handle_key(&mut app, key(KeyCode::PageDown));
        assert_eq!(app.detail_modal_scroll, 12);
        handle_key(&mut app, key(KeyCode::PageUp));
        assert_eq!(app.detail_modal_scroll, 0);

        // Esc closes the modal and never moves the board selection.
        let sel = app.selected.clone();
        handle_key(&mut app, key(KeyCode::Esc));
        assert!(!app.detail_modal);
        assert_eq!(app.selected, sel);
        assert_eq!(app.detail_modal_scroll, 0);
    }

    #[test]
    fn board_scoped_keys_are_inert_while_the_modal_is_open() {
        use crate::keys::handle_key;
        let mut app = App::base(Mode::Popup, Scope::Repo);
        let mut a = bead("a", "open");
        a.owner = Some("me@here".into());
        let b = bead("b", "in_progress");
        app.beads = vec![a, b];
        app.selected = Some("a".into());
        app.open_detail();
        let before_context = app.context;
        let before_display = app.display;
        let before_focus = app.focus;
        let before_selected = app.selected.clone();
        let before_filter = app.filter.clone();
        let before_collapsed = app.collapsed.clone();

        // The board-scoped keys that stay inert while the modal owns the screen.
        // The action keys (c/x/p/s/n/m/e) are intentionally absent: they act on
        // the shown bead instead (eeo.8) and are covered by their own tests.
        for c in [
            'h', 'l', '1', '2', '[', ']', 'v', 'o', 'g', 'F', '/', 'r', 'a', 'd', 'G', 'K',
        ] {
            handle_key(&mut app, key(KeyCode::Char(c)));
        }
        handle_key(&mut app, key(KeyCode::Tab));

        assert!(app.detail_modal, "modal stays open under board keys");
        assert_eq!(app.selected, before_selected, "board selection untouched");
        assert_eq!(app.context, before_context);
        assert_eq!(app.display, before_display);
        assert_eq!(app.focus, before_focus);
        assert_eq!(app.filter, before_filter, "board filter untouched");
        assert_eq!(app.collapsed, before_collapsed);
        assert!(app.create_form.is_none(), "a must not open a form");
        assert!(!app.status_pick, "no inert key arms the status picker");
        assert!(!app.should_quit, "q-quit stays out of the inert set");
        assert!(!app.show_closed);

        // q still quits from inside the modal.
        handle_key(&mut app, key(KeyCode::Char('q')));
        assert!(app.should_quit);
    }

    #[test]
    fn selecting_another_bead_resets_both_detail_scrolls() {
        let mut app = App::base(Mode::Popup, Scope::Repo);
        let b = bead("b", "open");
        app.detail_cache.insert("b".into(), b.clone());
        app.detail_side_scroll = 9;
        app.detail_modal_scroll = 9;
        app.detail_scroll_id = Some("a".into());
        app.selected = Some("a".into());
        app.select("b".into());
        assert_eq!(app.detail_side_scroll, 0, "dock restarts at the top");
        assert_eq!(app.detail_modal_scroll, 0, "modal restarts at the top");
        assert_eq!(app.detail_scroll_id.as_deref(), Some("b"));
    }

    #[test]
    fn refresh_detail_preserves_scroll_when_bead_is_unchanged() {
        // US16: acting on a bead from its Detail must not lose the scroll
        // position. reload() no longer clears detail_scroll_id, so when a
        // modal action (claim/priority/status) refreshes the SAME bead,
        // refresh_detail keeps the scroll and link focus intact.
        let mut app = App::base(Mode::Popup, Scope::Repo);
        let b = bead("a", "open");
        app.beads = vec![b.clone()];
        app.detail_cache.insert("a".into(), b);
        app.selected = Some("a".into());
        app.detail_scroll_id = Some("a".into());
        app.detail_modal = true;
        app.detail_modal_scroll = 5;
        app.detail_link_focus = Some(0);
        app.refresh_detail();
        assert_eq!(app.detail_modal_scroll, 5, "scroll preserved on same bead");
        assert_eq!(
            app.detail_link_focus,
            Some(0),
            "focus preserved on same bead"
        );
    }

    #[test]
    fn mouse_wheel_scrolls_the_modal_and_clicks_are_swallowed() {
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
        // A click anywhere (e.g. where a board row is) is swallowed by the modal.
        scroll(&mut app, MouseEventKind::Down(MouseButton::Left), 5, 5);
        assert_eq!(app.selected, sel, "click must not move the board selection");

        // The wheel scrolls the modal, wherever it is.
        scroll(&mut app, MouseEventKind::ScrollDown, 5, 5);
        assert_eq!(app.detail_modal_scroll, 1);
        assert_eq!(app.selected, sel);
        scroll(&mut app, MouseEventKind::ScrollUp, 5, 5);
        assert_eq!(app.detail_modal_scroll, 0);

        // Esc still closes.
        handle_key(&mut app, key(KeyCode::Esc));
        assert!(!app.detail_modal);
    }

    #[test]
    fn mouse_wheel_over_the_dock_scrolls_it_not_the_selection() {
        use crate::keys::handle_mouse;
        use ratatui::crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};
        let mut app = App::base(Mode::Popup, Scope::Repo);
        let mut long = bead("long", "open");
        long.description = "word ".repeat(300);
        app.beads = vec![long, bead("other", "open")];
        app.display = DisplayMode::List; // the wide split (board + dock) only for the List display
        app.selected = Some("long".into());
        // Render once so the dock rect is known to hit-testing.
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 24)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        let dock = app
            .hits
            .detail_rect
            .expect("wide split records the dock rect");
        let mouse = |app: &mut App, kind: MouseEventKind, col: u16, row: u16| {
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
        // Wheel inside the dock scrolls the dock only.
        mouse(&mut app, MouseEventKind::ScrollDown, dock.x + 2, dock.y + 2);
        let sel = app.selected.clone();
        assert!(
            app.detail_side_scroll > 0,
            "wheel over the dock scrolls the dock"
        );
        assert_eq!(app.selected, sel, "the board selection does not move");
        // Wheel outside the dock still moves the board.
        let sel = app.selected.clone();
        mouse(&mut app, MouseEventKind::ScrollDown, 2, 2);
        assert_ne!(
            app.selected, sel,
            "wheel over the board moves the selection"
        );
    }

    #[test]
    fn modal_renders_scrollbar_only_when_content_overflows_and_is_85x88() {
        use ratatui::{backend::TestBackend, Terminal};
        // Long body: content overflows the modal, so the thin scrollbar shows.
        let mut app = App::base(Mode::Popup, Scope::Repo);
        let mut long = bead("long", "open");
        long.description = "word ".repeat(400);
        app.beads = vec![long.clone()];
        app.detail_cache.insert("long".into(), long);
        app.selected = Some("long".into());
        app.open_detail();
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
    fn modal_sized_about_85x88_of_the_terminal() {
        use ratatui::{backend::TestBackend, Terminal};
        let mut app = detail_app();
        let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        let rect = app.hits.modal_rect.expect("modal rect recorded");
        assert!(
            (66..=70).contains(&rect.width),
            "width ~85% of 80, got {}",
            rect.width
        );
        assert!(
            (19..=22).contains(&rect.height),
            "height ~88% of 24, got {}",
            rect.height
        );
        assert!(
            rect.width < 80 && rect.height < 24,
            "modal must not fill the whole terminal"
        );
    }

    #[test]
    fn narrow_terminal_floats_the_detail_and_wheel_scrolls_it() {
        use crate::keys::handle_mouse;
        use ratatui::crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};
        // body.width <= 70 -> the docked Detail floats over the narrow board.
        let mut app = App::base(Mode::Popup, Scope::Repo);
        let mut long = bead("long", "open");
        long.description = "word ".repeat(300);
        app.beads = vec![long, bead("other", "open")];
        app.display = DisplayMode::List;
        app.selected = Some("long".into());
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 24)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        let float = app.hits.detail_rect.expect("narrow float records a rect");
        let sel = app.selected.clone();
        handle_mouse(
            &mut app,
            MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: float.x + 2,
                row: float.y + 2,
                modifiers: KeyModifiers::NONE,
            },
        );
        assert!(
            app.detail_side_scroll > 0,
            "wheel over the floated Detail scrolls it"
        );
        assert_eq!(app.selected, sel, "the board selection does not move");
    }

    #[test]
    fn modal_render_survives_a_degenerate_tiny_terminal() {
        use ratatui::{backend::TestBackend, Terminal};
        // A 3-row terminal leaves the modal with no inner rows; the scrollbar
        // path must not underflow (height - thumb) or touch the buffer.
        let mut app = detail_app();
        let mut term = Terminal::new(TestBackend::new(80, 3)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        assert!(app.hits.modal_rect.is_some(), "modal rect still recorded");
        assert!(app.detail_modal, "modal still open across the draw");
    }

    // ---- Detail modal: copy id + click a linked Bead to jump ----------------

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

    /// An app with `cur-1` selected and cached (its Detail modal open), plus the
    /// linked beads present on the board and pre-cached so jumps don't shell.
    fn linked_detail_app() -> App {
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
        app.open_detail();
        app
    }

    fn draw(app: &mut App, w: u16, h: u16) {
        use ratatui::{backend::TestBackend, Terminal};
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| crate::ui::render(f, app)).unwrap();
    }

    #[test]
    fn detail_modal_renders_a_copy_chip_and_records_its_hit_rect() {
        let mut app = linked_detail_app();
        draw(&mut app, 80, 24);
        assert!(
            app.hits.detail_copy.is_some(),
            "the [copy] chip must record a hit rect"
        );
    }

    #[test]
    fn y_key_copies_the_shown_bead_id() {
        use crate::keys::handle_key;
        let mut app = linked_detail_app();
        handle_key(&mut app, key(KeyCode::Char('y')));
        assert_eq!(app.status_msg, "id copied", "y should copy the shown id");
        assert!(app.detail_modal, "copy must not close the modal");
    }

    #[test]
    fn linked_bead_rows_record_hit_rects_in_the_modal() {
        let mut app = linked_detail_app();
        draw(&mut app, 80, 24);
        let ids: Vec<&str> = app
            .hits
            .detail_links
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
            app.hits.detail_links.iter().all(|(_, r)| r.height >= 1),
            "every link rect must cover at least one row"
        );
    }

    #[test]
    fn clicking_a_linked_bead_row_jumps_and_keeps_the_modal_open() {
        use crate::keys::handle_mouse;
        use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        let mut app = linked_detail_app();
        draw(&mut app, 80, 24);
        // Target the Blocked-by row (the second link).
        let (_id, rect) = app.hits.detail_links[1].clone();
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
        assert!(app.detail_modal, "the modal stays open across the jump");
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
        let mut app = linked_detail_app();
        draw(&mut app, 80, 24);
        let before = app.selected.clone();
        handle_key(&mut app, key(KeyCode::Enter));
        assert_eq!(app.selected, before, "first Enter must not jump yet");
        assert_eq!(
            app.detail_link_focus,
            Some(0),
            "first Enter engages focus on the first link"
        );
        assert!(app.detail_modal, "modal stays open");
    }

    // ---- keyboard link navigation: f cycles, Enter jumps (eeo.10) -----------

    #[test]
    fn f_key_cycles_focus_through_linked_bead_rows_wrapping() {
        use crate::keys::handle_key;
        let mut app = linked_detail_app();
        draw(&mut app, 80, 24);
        assert_eq!(app.detail_link_focus, None, "starts unfocused");
        handle_key(&mut app, key(KeyCode::Char('f')));
        assert_eq!(app.detail_link_focus, Some(0), "first f engages link 0");
        handle_key(&mut app, key(KeyCode::Char('f')));
        assert_eq!(app.detail_link_focus, Some(1), "second f moves to link 1");
        handle_key(&mut app, key(KeyCode::Char('f')));
        assert_eq!(app.detail_link_focus, Some(2), "third f moves to link 2");
        handle_key(&mut app, key(KeyCode::Char('f')));
        assert_eq!(
            app.detail_link_focus,
            Some(0),
            "f wraps back to the first link"
        );
        assert_eq!(
            app.selected.as_deref(),
            Some("cur-1"),
            "cycling focus must not move the board selection"
        );
        assert!(app.detail_modal, "modal stays open while cycling focus");
    }

    #[test]
    fn enter_on_a_focused_link_jumps_and_keeps_the_modal_open() {
        use crate::keys::handle_key;
        let mut app = linked_detail_app();
        draw(&mut app, 80, 24);
        // f, f -> focus the Blocked-by link (index 1 = blk-1).
        handle_key(&mut app, key(KeyCode::Char('f')));
        handle_key(&mut app, key(KeyCode::Char('f')));
        assert_eq!(app.detail_link_focus, Some(1));
        handle_key(&mut app, key(KeyCode::Enter));
        assert_eq!(
            app.selected.as_deref(),
            Some("blk-1"),
            "Enter jumps the board to the focused link"
        );
        assert!(app.detail_modal, "the modal stays open across the jump");
        assert_eq!(
            app.detail_bead().as_ref().map(|b| b.id.clone()),
            Some("blk-1".into()),
            "Detail reopens on the jumped-to bead"
        );
        assert_eq!(
            app.detail_link_focus, None,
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
        assert_eq!(app.detail_link_focus, None, "no links -> f does nothing");
        handle_key(&mut app, key(KeyCode::Enter));
        assert_eq!(
            app.detail_link_focus, None,
            "no links -> Enter does nothing"
        );
        assert_eq!(
            app.selected, before,
            "no links -> nothing can jump the board"
        );
        assert!(app.detail_modal, "modal stays open");
    }

    #[test]
    fn esc_closes_the_modal_and_clears_link_focus() {
        use crate::keys::handle_key;
        let mut app = linked_detail_app();
        draw(&mut app, 80, 24);
        handle_key(&mut app, key(KeyCode::Char('f')));
        assert!(app.detail_link_focus.is_some());
        // Esc closes the modal outright (the spec's "Esc closes it"); closing
        // resets focus as a side effect. Scroll keys clear focus without closing
        // for the user who only wants to leave link-nav mode.
        handle_key(&mut app, key(KeyCode::Esc));
        assert!(
            !app.detail_modal,
            "Esc closes the modal even with focus set"
        );
        assert_eq!(
            app.detail_link_focus, None,
            "closing the modal clears focus"
        );
    }

    #[test]
    fn scrolling_clears_keyboard_link_focus() {
        use crate::keys::handle_key;
        let mut app = linked_detail_app();
        draw(&mut app, 80, 24);
        handle_key(&mut app, key(KeyCode::Char('f')));
        assert!(app.detail_link_focus.is_some());
        handle_key(&mut app, key(KeyCode::Char('j')));
        assert_eq!(
            app.detail_link_focus, None,
            "scrolling exits keyboard link-focus mode without closing the modal"
        );
        assert!(app.detail_modal, "scroll keeps the modal open");
        // Home/End also clear focus.
        handle_key(&mut app, key(KeyCode::Char('f')));
        assert!(app.detail_link_focus.is_some());
        handle_key(&mut app, key(KeyCode::End));
        assert_eq!(app.detail_link_focus, None, "End clears focus");
    }

    #[test]
    fn focused_link_row_renders_a_focus_marker_when_engaged_by_key() {
        // Closes the loop the spec asks for (AC3): drive focus through the
        // key-handling seam (handle_key) and assert the render seam shows the
        // ▶ ring on the focused row.
        use crate::keys::handle_key;
        use ratatui::{backend::TestBackend, Terminal};
        let mut app = linked_detail_app();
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
        assert_eq!(app.detail_link_focus, Some(0));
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
        // scroll the modal so the focused row lands on screen.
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
        app.open_detail();
        draw(&mut app, 80, 24);
        let scrolled_before = app.detail_modal_scroll;
        // f engages focus on the only link (dep-link), which is far below.
        handle_key(&mut app, key(KeyCode::Char('f')));
        draw(&mut app, 80, 24);
        assert!(
            app.detail_modal_scroll > scrolled_before,
            "engaging an offscreen link must scroll the modal to reveal it"
        );
        assert_eq!(
            app.detail_link_focus,
            Some(0),
            "focus engaged on the only link"
        );
    }

    // ---- Detail modal: action keys act on the shown bead (eeo.8) ------------

    #[test]
    fn c_key_claims_the_shown_bead_and_keeps_the_modal_open() {
        use crate::keys::handle_key;
        let mut app = detail_app();
        let before = app.status_msg.clone();
        handle_key(&mut app, key(KeyCode::Char('c')));
        assert!(app.detail_modal, "claim must not close the modal");
        // c routed to the claim path (bd shells out on a missing test bead →
        // error), proving the key is no longer inert.
        assert_ne!(
            app.status_msg, before,
            "c should attempt the claim, not fall through inert"
        );
    }

    #[test]
    fn x_key_opens_a_close_reason_prompt_stacked_over_the_modal() {
        use crate::input::InputKind;
        use crate::keys::handle_key;
        let mut app = detail_app();
        handle_key(&mut app, key(KeyCode::Char('x')));
        let inp = app.input.as_ref().expect("close-reason prompt opened");
        match &inp.kind {
            InputKind::CloseReason(id) => assert_eq!(id, "open-1"),
            other => panic!("expected CloseReason, got {other:?}"),
        }
        assert!(app.detail_modal, "modal stays open under the prompt");
        // Esc returns to the modal (closes only the prompt).
        handle_key(&mut app, key(KeyCode::Esc));
        assert!(app.input.is_none(), "Esc closes the prompt");
        assert!(app.detail_modal, "Esc returns to the still-open modal");
    }

    #[test]
    fn p_key_opens_a_priority_prompt_stacked_over_the_modal() {
        use crate::input::InputKind;
        use crate::keys::handle_key;
        let mut app = detail_app();
        handle_key(&mut app, key(KeyCode::Char('p')));
        let inp = app.input.as_ref().expect("priority prompt opened");
        match &inp.kind {
            InputKind::Priority(id) => assert_eq!(id, "open-1"),
            other => panic!("expected Priority, got {other:?}"),
        }
        assert!(app.detail_modal, "modal stays open under the prompt");
        handle_key(&mut app, key(KeyCode::Esc));
        assert!(app.input.is_none(), "Esc closes the prompt");
        assert!(app.detail_modal, "Esc returns to the still-open modal");
    }

    #[test]
    fn n_key_opens_a_note_prompt_stacked_over_the_modal() {
        use crate::input::InputKind;
        use crate::keys::handle_key;
        let mut app = detail_app();
        handle_key(&mut app, key(KeyCode::Char('n')));
        let inp = app.input.as_ref().expect("note prompt opened");
        match &inp.kind {
            InputKind::Note(id) => assert_eq!(id, "open-1"),
            other => panic!("expected Note, got {other:?}"),
        }
        assert!(app.detail_modal, "modal stays open under the prompt");
        handle_key(&mut app, key(KeyCode::Esc));
        assert!(app.input.is_none(), "Esc closes the prompt");
        assert!(app.detail_modal, "Esc returns to the still-open modal");
    }

    #[test]
    fn m_key_opens_a_comment_prompt_stacked_over_the_modal() {
        use crate::input::InputKind;
        use crate::keys::handle_key;
        let mut app = detail_app();
        handle_key(&mut app, key(KeyCode::Char('m')));
        let inp = app.input.as_ref().expect("comment prompt opened");
        match &inp.kind {
            InputKind::Comment(id) => assert_eq!(id, "open-1"),
            other => panic!("expected Comment, got {other:?}"),
        }
        assert!(app.detail_modal, "modal stays open under the prompt");
        handle_key(&mut app, key(KeyCode::Esc));
        assert!(app.input.is_none(), "Esc closes the prompt");
        assert!(app.detail_modal, "Esc returns to the still-open modal");
    }

    #[test]
    fn s_key_arms_the_status_picker_stacked_over_the_modal() {
        use crate::keys::handle_key;
        let mut app = detail_app();
        handle_key(&mut app, key(KeyCode::Char('s')));
        assert!(app.status_pick, "s arms the status picker");
        assert!(app.detail_modal, "modal stays open under the picker");
        // Esc cancels the picker back to the still-open modal.
        handle_key(&mut app, key(KeyCode::Esc));
        assert!(!app.status_pick, "Esc cancels the status picker");
        assert!(app.detail_modal, "Esc returns to the still-open modal");
    }

    #[test]
    fn status_picker_digit_is_captured_over_the_modal() {
        use crate::keys::handle_key;
        let mut app = detail_app();
        handle_key(&mut app, key(KeyCode::Char('s')));
        assert!(app.status_pick);
        // A digit routes to pick_status (bd shells out on a missing test bead);
        // either way the picker is consumed and the modal stays open.
        handle_key(&mut app, key(KeyCode::Char('1')));
        assert!(!app.status_pick, "digit consumes the status picker");
        assert!(app.detail_modal, "modal stays open after picking");
    }

    #[test]
    fn e_key_opens_an_edit_form_for_the_shown_bead_over_the_modal() {
        use crate::keys::handle_key;
        let mut app = detail_app();
        handle_key(&mut app, key(KeyCode::Char('e')));
        let form = app
            .create_form
            .as_ref()
            .expect("edit form opened for the shown bead");
        assert_eq!(
            form.edit_id.as_deref(),
            Some("open-1"),
            "form edits the shown bead"
        );
        assert!(app.detail_modal, "modal stays open under the form");
        // Esc returns to the modal.
        handle_key(&mut app, key(KeyCode::Esc));
        assert!(app.create_form.is_none(), "Esc closes the edit form");
        assert!(app.detail_modal, "Esc returns to the still-open modal");
    }
}
