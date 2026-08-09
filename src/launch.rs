//! The launch picker: two fields (Agent, then Surface) pre-filled from the
//! launch config, mirroring the edit form's navigation (Tab/ArrowDown next
//! field, Shift+Tab/ArrowUp previous, Left/Right cycle choices). Enter
//! launches the pick — focused on the new tab/pane — and Shift+Enter launches
//! without stealing the board's focus. Esc cancels with no side effect.
//!
//! Purely a state model over the config and a row: it computes the exact
//! command text, tracks the chosen agent and surface, and is fully testable
//! headless. The herdr side effects live in `launcher`.

use crate::config::{Config, Surface};

pub const PICKER_FIELDS: u8 = 2;
pub const FIELD_AGENT: u8 = 0;
pub const FIELD_SURFACE: u8 = 1;

#[derive(Debug, Clone)]
pub struct LaunchPicker {
    pub id: String,
    /// True when launching a map row (wayfinder template); false for a ticket
    /// row (implement template).
    pub map_row: bool,
    /// The exact command text (already substituted, computed at construction).
    pub command: String,
    /// Chosen agent: index into `config.agent.options`.
    pub agent_idx: usize,
    /// Chosen surface.
    pub surface: Surface,
    /// Active field: FIELD_AGENT or FIELD_SURFACE.
    pub field: u8,
    /// True while the agent dropdown popover is open (the picker's only popup.
    /// Surfaced so the renderer can draw — and the mouse toggle — the list).
    pub agent_popover: bool,
}

impl LaunchPicker {
    /// Build the picker for a row, pre-filled from the config's defaults.
    pub fn new(config: &Config, row_id: &str, map_row: bool) -> Self {
        let agent_idx = index_of(&config.agent.options, &config.agent.default);
        LaunchPicker {
            id: row_id.to_string(),
            map_row,
            command: config.command_text(map_row, row_id),
            agent_idx,
            surface: config.launch.surface,
            field: FIELD_AGENT,
            agent_popover: false,
        }
    }

    /// The selected agent string (falls back to the config default).
    pub fn agent<'a>(&self, config: &'a Config) -> &'a str {
        config
            .agent
            .options
            .get(self.agent_idx)
            .map(String::as_str)
            .unwrap_or(&config.agent.default)
    }

    pub fn next_field(&mut self) {
        self.field = (self.field + 1) % PICKER_FIELDS;
    }

    pub fn prev_field(&mut self) {
        self.field = ((self.field as i8 - 1).rem_euclid(PICKER_FIELDS as i8)) as u8;
    }

    /// Cycle the active field's choice by `dir` (Left/Right). The agent field
    /// wraps over the config's options; the surface field toggles tab/pane.
    pub fn cycle(&mut self, config: &Config, dir: i32) {
        match self.field {
            FIELD_AGENT => {
                let n = config.agent.options.len() as i32;
                if n > 0 {
                    self.agent_idx = (self.agent_idx as i32 + dir).rem_euclid(n) as usize;
                }
            }
            FIELD_SURFACE => {
                self.surface = if self.surface == Surface::Tab {
                    Surface::Pane
                } else {
                    Surface::Tab
                };
            }
            _ => unreachable!("field is FIELD_AGENT or FIELD_SURFACE"),
        }
    }

    /// The surface choice as a label (single source: `Surface::as_str`).
    pub fn surface_label(&self) -> &'static str {
        self.surface.as_str()
    }

    /// Build the ready-to-send launch plan for this picker. The single place
    /// a picker becomes a `LaunchPlan`; the app and its tests share it. `focus`
    /// is chosen at submit time: Enter launches focused, Shift+Enter keeps the
    /// board in focus.
    pub fn plan(&self, config: &Config, cwd: &str, focus: bool) -> crate::launcher::LaunchPlan {
        crate::launcher::LaunchPlan {
            cwd: cwd.to_string(),
            label: self.id.clone(),
            agent: self.agent(config).to_string(),
            command: self.command.clone(),
            surface: self.surface,
            focus,
        }
    }

    /// Toggle the agent dropdown popover (mouse or key opens the list).
    pub fn toggle_agent_popover(&mut self) {
        self.agent_popover = !self.agent_popover;
    }

    /// Pick the n-th agent from the popover and close it. `options_len` bounds
    /// the pick (the popover was rendered from `config.agent.options`).
    pub fn pick_agent(&mut self, options_len: usize, n: usize) {
        if n < options_len {
            self.agent_idx = n;
        }
        self.agent_popover = false;
    }
}

fn index_of(options: &[String], needle: &str) -> usize {
    options.iter().position(|o| o == needle).unwrap_or(0)
}

/// Wrap a command preview into `max_lines` lines of at most `width` chars.
/// Lines always break at word boundaries (never mid-sentence); a single word
/// longer than `width` is ellipsized in place with a trailing `…`. When the
/// text runs past the line budget, the last visible line is ellipsized so the
/// reader knows the command was clipped — the full text is always the copied
/// form. Pure word-boundary logic so the preview never cuts a sentence in two.
pub fn preview_lines(text: &str, width: usize, max_lines: usize) -> Vec<String> {
    let width = width.max(2);
    let mut out: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        // A word wider than the widget alone gets ellipsized in place.
        let unit = if word.chars().count() > width {
            let cut: String = word.chars().take(width - 1).collect();
            format!("{cut}…")
        } else {
            word.to_string()
        };
        // Fit onto the current last line while it has room.
        let fit = out.last().is_some_and(|l| {
            !l.ends_with('…') && l.chars().count() + 1 + unit.chars().count() <= width
        });
        if fit {
            let l = out.last_mut().unwrap();
            l.push(' ');
            l.push_str(&unit);
            continue;
        }
        if out.len() < max_lines {
            out.push(unit);
        } else {
            // Budget exhausted and the unit can't fit the last line: mark the
            // visible line clipped and stop — the rest was never printed.
            let l = out.last_mut().unwrap();
            if !l.ends_with('…') {
                l.push('…');
            }
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn config() -> Config {
        Config::default()
    }

    #[test]
    fn picker_prefills_from_config_defaults_and_command() {
        let picker = LaunchPicker::new(&config(), "herdr-beads-uso.7", true);
        assert_eq!(picker.field, FIELD_AGENT);
        assert_eq!(picker.agent(&config()), "opencode");
        assert_eq!(picker.surface_label(), "tab");
        assert_eq!(picker.command, "/wayfinder herdr-beads-uso.7");
        assert!(picker.map_row);

        let picker = LaunchPicker::new(&config(), "herdr-beads-uso.7", false);
        assert_eq!(
            picker.command,
            "/implement herdr-beads-uso.7. When you finish, update the issue with a summary of what changed."
        );
    }

    #[test]
    fn custom_config_prefills_custom_defaults() {
        let c =
            Config::parse("[agent]\ndefault = \"claude\"\n[launch]\nsurface = \"pane\"").unwrap();
        let picker = LaunchPicker::new(&c, "abc", true);
        assert_eq!(picker.agent(&c), "claude");
        assert_eq!(picker.surface_label(), "pane");
    }

    #[test]
    fn tab_cycles_fields_forward_and_backward() {
        let mut picker = LaunchPicker::new(&config(), "abc", true);
        picker.next_field();
        assert_eq!(picker.field, FIELD_SURFACE);
        picker.next_field();
        assert_eq!(picker.field, FIELD_AGENT); // wraps
        picker.prev_field();
        assert_eq!(picker.field, FIELD_SURFACE); // back from agent
        picker.prev_field();
        assert_eq!(picker.field, FIELD_AGENT);
    }

    #[test]
    fn agent_field_cycles_wraps_the_options() {
        let c = config();
        let mut picker = LaunchPicker::new(&c, "abc", false);
        // default opencode (idx 0 middle options[opencode, claude]).
        picker.cycle(&c, 1);
        assert_eq!(picker.agent(&c), "claude");
        picker.cycle(&c, 1);
        assert_eq!(picker.agent(&c), "opencode"); // wraps
        picker.cycle(&c, -1);
        assert_eq!(picker.agent(&c), "claude"); // wraps backward
    }

    #[test]
    fn surface_field_cycles_tab_pane() {
        let c = config();
        let mut picker = LaunchPicker::new(&c, "abc", true);
        picker.field = FIELD_SURFACE;
        picker.cycle(&c, 1);
        assert_eq!(picker.surface_label(), "pane");
        picker.cycle(&c, 1);
        assert_eq!(picker.surface_label(), "tab");
        picker.cycle(&c, -1);
        assert_eq!(picker.surface_label(), "pane");
    }

    #[test]
    fn command_is_frozen_at_construction() {
        // The picker never rewrites the command once built (the row id and map
        // kind are fixed at open time).
        let mut picker = LaunchPicker::new(&config(), "map-1", true);
        picker.cycle(&config(), 1);
        assert_eq!(picker.command, "/wayfinder map-1");
    }

    #[test]
    fn preview_wraps_at_word_boundaries_never_mid_word() {
        let text = "/implement herdr-beads-uso.7 When you finish update the issue.";
        let lines = preview_lines(text, 25, 2);
        assert_eq!(lines.len(), 2);
        assert!(
            lines.iter().all(|l| l.chars().count() <= 26),
            "lines exceed width: {lines:?}"
        );
        // Words that fit the final line are kept; the clip mark only appears
        // once a word can no longer fit.
        assert_eq!(lines.join(" "), "/implement herdr-beads-uso.7 When…");
        for l in &lines {
            assert!(!l.ends_with(' ') && !l.starts_with(' '));
        }
    }

    #[test]
    fn preview_packs_words_that_fit_the_final_line() {
        // A short tail must join the last line instead of being dropped the
        // moment max_lines is reached.
        let lines = preview_lines("aaa bbbb cccc dd", 8, 2);
        assert_eq!(lines, vec!["aaa bbbb".to_string(), "cccc dd".to_string()]);
        assert!(lines.iter().all(|l| !l.ends_with('…')));
    }

    #[test]
    fn preview_never_cuts_a_sentence() {
        // Words are only ever split by an in-place ellipsis (a word wider than
        // the widget), never chopped across lines: a non-ellipsized line must
        // start with a whole word, and when the very next word would fit it did.
        let text = "implement /wayfinder herdr-beads-uso.1 and more words";
        let lines = preview_lines(text, 12, 3);
        for l in &lines {
            assert!(!l.starts_with(' '), "line starts mid-word: {l:?}");
            let head: String = l.chars().take(1).collect();
            assert!(
                text.split_whitespace().any(|w| w.starts_with(&head)),
                "line {l:?} begins mid-word"
            );
            if !l.ends_with('…') {
                assert!(l.chars().count() <= 12, "line over width: {l:?}");
            }
        }
    }

    #[test]
    fn preview_ellipsizes_the_final_line_when_clipped() {
        let long = (0..30)
            .map(|i| format!("word{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let lines = preview_lines(&long, 20, 3);
        assert_eq!(lines.len(), 3);
        assert!(
            lines.last().unwrap().ends_with('…'),
            "clipped preview must signal with …: {lines:?}"
        );
    }

    #[test]
    fn preview_ellipsizes_a_word_wider_than_the_widget() {
        let long_word = "a".repeat(60);
        let lines = preview_lines(&long_word, 20, 2);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].chars().count(), 20);
        assert!(lines[0].ends_with('…'));
    }

    #[test]
    fn preview_single_line_when_it_fits() {
        let lines = preview_lines("/wayfinder abc", 40, 3);
        assert_eq!(lines, vec!["/wayfinder abc".to_string()]);
    }
}
