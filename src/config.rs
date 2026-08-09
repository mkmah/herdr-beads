//! Optional per-repo launch config read from the repo root's
//! `.beads/herdr-beads.toml` (NOT the plugin config dir). Absent file applies
//! the documented defaults below.
//!
//! Validation is loud: an unknown `[launch].surface`, an `[agent].default` not
//! listed in `[agent].options`, or any out-of-schema key aborts startup with a
//! clear message rather than silently falling back. The one exception is the
//! legacy `[launch].ask` toggle — launch is always via the picker now, but the
//! key is still accepted so pre-existing config files keep loading. The
//! effective config is what the launch picker uses.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::path::Path;

pub const FILE_NAME: &str = "herdr-beads.toml";

pub const DEFAULT_AGENT: &str = "opencode";
pub const DEFAULT_OPTIONS: &[&str] = &["opencode", "claude"];
pub const DEFAULT_WAYFINDER_TEXT: &str = "/wayfinder {id}";
pub const DEFAULT_IMPLEMENT_TEXT: &str =
    "/implement {id}. When you finish, update the issue with a summary of what changed.";

/// Where a launched agent session lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Tab,
    Pane,
}

impl Surface {
    pub fn as_str(self) -> &'static str {
        match self {
            Surface::Tab => "tab",
            Surface::Pane => "pane",
        }
    }

    /// All surfaces, in picker display order.
    pub fn all() -> [Surface; 2] {
        [Surface::Tab, Surface::Pane]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    /// The agent the launch picker starts with.
    pub default: String,
    /// The agents offered in the launch picker.
    pub options: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub surface: Surface,
    /// Command template for a map row; {id} becomes the map's bead id.
    pub wayfinder_text: String,
    /// Command template for a ticket row; {id} becomes the ticket's bead id.
    pub implement_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub agent: Agent,
    pub launch: Launch,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            agent: Agent {
                default: DEFAULT_AGENT.into(),
                options: default_options(),
            },
            launch: Launch {
                surface: Surface::Tab,
                wayfinder_text: DEFAULT_WAYFINDER_TEXT.into(),
                implement_text: DEFAULT_IMPLEMENT_TEXT.into(),
            },
        }
    }
}

impl Config {
    /// The repo-root config path for a root directory.
    pub fn repo_path(root: &Path) -> std::path::PathBuf {
        root.join(".beads").join(FILE_NAME)
    }

    /// Read the optional config for a repo root (the cwd after the working-dir
    /// resolution). An absent file applies the defaults; a present-but-invalid
    /// file is an error — never a silent fallback.
    pub fn from_root(root: &Path) -> Result<Config> {
        let path = Self::repo_path(root);
        match std::fs::read_to_string(&path) {
            Ok(s) => Self::parse(&s).with_context(|| format!("invalid {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// Parse and validate a config document. Rejects unknown keys, an unknown
    /// surface, and a default not present in options.
    pub fn parse(text: &str) -> Result<Config> {
        let raw: Raw = toml::from_str(text).context("invalid TOML")?;

        let options = raw.agent.options.unwrap_or_else(default_options);
        let default = raw
            .agent
            .default
            .unwrap_or_else(|| DEFAULT_AGENT.to_string());
        if !options.iter().any(|o| o == &default) {
            bail!(
                "[agent].default \"{default}\" is not listed in [agent].options {options:?}; \
                 change the default or add it to options"
            );
        }

        let surface = match raw.launch.surface.as_deref() {
            Some("tab") | None => Surface::Tab,
            Some("pane") => Surface::Pane,
            Some(other) => {
                bail!("unknown [launch].surface \"{other}\": expected \"tab\" or \"pane\"")
            }
        };

        let launch = Launch {
            surface,
            wayfinder_text: raw
                .launch
                .wayfinder_text
                .unwrap_or_else(|| DEFAULT_WAYFINDER_TEXT.into()),
            implement_text: raw
                .launch
                .implement_text
                .unwrap_or_else(|| DEFAULT_IMPLEMENT_TEXT.into()),
        };
        // A template without {id} would launch a command that silently carries no
        // bead id — against the loud-rejection rule. Reject at startup instead.
        if !launch.wayfinder_text.contains("{id}") {
            bail!(
                "[launch].wayfinder_text {text:?} contains no {{id}} token; the launch command must include the row's bead id",
                text = launch.wayfinder_text
            );
        }
        if !launch.implement_text.contains("{id}") {
            bail!(
                "[launch].implement_text {text:?} contains no {{id}} token; the launch command must include the row's bead id",
                text = launch.implement_text
            );
        }
        Ok(Config {
            agent: Agent { default, options },
            launch,
        })
    }

    /// The exact command text for a launch row: map rows use `wayfinder_text`,
    /// ticket rows use `implement_text`; the single universal `{id}` token is
    /// replaced with the row's bead id in both.
    // Consumed by the launch picker (Frontier launch flow).
    #[allow(dead_code)]
    pub fn command_text(&self, map_row: bool, id: &str) -> String {
        let template = if map_row {
            &self.launch.wayfinder_text
        } else {
            &self.launch.implement_text
        };
        render_template(template, id)
    }
}

/// Substitute the universal `{id}` token in a command template.
// Consumed by the launch picker (Frontier launch flow).
#[allow(dead_code)]
pub fn render_template(template: &str, id: &str) -> String {
    template.replace("{id}", id)
}

fn default_options() -> Vec<String> {
    DEFAULT_OPTIONS.iter().map(|s| s.to_string()).collect()
}

#[derive(Debug, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Raw {
    agent: RawAgent,
    launch: RawLaunch,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct RawAgent {
    default: Option<String>,
    options: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct RawLaunch {
    surface: Option<String>,
    wayfinder_text: Option<String>,
    implement_text: Option<String>,
    /// Legacy: the old "ask before launch" toggle. Launch is now always via the
    /// picker, so the key is accepted-but-ignored rather than a hard startup
    /// error — existing `.beads/herdr-beads.toml` files still carry it.
    #[allow(dead_code)]
    ask: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_defaults(c: &Config) {
        assert_eq!(c.agent.default, "opencode");
        assert_eq!(
            c.agent.options,
            vec!["opencode".to_string(), "claude".to_string()]
        );
        assert_eq!(c.launch.surface, Surface::Tab);
        assert_eq!(c.launch.wayfinder_text, "/wayfinder {id}");
        assert_eq!(
            c.launch.implement_text,
            "/implement {id}. When you finish, update the issue with a summary of what changed."
        );
    }

    #[test]
    fn absent_file_applies_defaults() {
        let root =
            std::env::temp_dir().join(format!("herdr-beads-config-absent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".beads")).unwrap();
        assert!(!Config::repo_path(&root).exists());
        assert_defaults(&Config::from_root(&root).unwrap());
    }

    #[test]
    fn empty_document_applies_defaults() {
        assert_defaults(&Config::parse("").unwrap());
        assert_defaults(&Config::parse("# only a comment\n").unwrap());
    }

    #[test]
    fn parses_full_config() {
        let text = r#"
[agent]
default = "claude"
options = ["claude", "opencode"]

[launch]
surface = "pane"
wayfinder_text = "go find {id}"
implement_text = "build {id} please"
"#;
        let c = Config::parse(text).unwrap();
        assert_eq!(c.agent.default, "claude");
        assert_eq!(
            c.agent.options,
            vec!["claude".to_string(), "opencode".to_string()]
        );
        assert_eq!(c.launch.surface, Surface::Pane);
        assert_eq!(c.launch.wayfinder_text, "go find {id}");
        assert_eq!(c.launch.implement_text, "build {id} please");
    }

    #[test]
    fn partial_config_keeps_unspecified_defaults() {
        let c = Config::parse("[agent]\ndefault = \"claude\"").unwrap();
        assert_eq!(c.agent.default, "claude");
        // options, launch all fall back to defaults
        assert_eq!(
            c.agent.options,
            vec!["opencode".to_string(), "claude".to_string()]
        );
        assert_eq!(c.launch.surface, Surface::Tab);
    }

    #[test]
    fn rejects_unknown_surface() {
        let err = Config::parse("[launch]\nsurface = \"split\"")
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("unknown [launch].surface") && err.contains("split"),
            "got: {err}"
        );
        assert!(err.contains("tab") && err.contains("pane"), "got: {err}");
    }

    #[test]
    fn rejects_default_not_in_options() {
        let text = "[agent]\ndefault = \"gemini\"\noptions = [\"opencode\", \"claude\"]";
        let err = Config::parse(text).unwrap_err().to_string();
        assert!(
            err.contains("default") && err.contains("gemini") && err.contains("options"),
            "got: {err}"
        );
    }

    #[test]
    fn rejects_unknown_keys_and_sections() {
        let err = Config::parse("[launch]\nfrobnicate = true")
            .unwrap_err()
            .to_string();
        assert!(!err.is_empty(), "unknown launch key must be rejected");
        let err = Config::parse("[frontier]\nx = 1").unwrap_err().to_string();
        assert!(!err.is_empty(), "unknown section must be rejected");
    }

    #[test]
    fn legacy_ask_key_is_accepted_but_ignored() {
        // ask was removed from the schema; a file still carrying it (from the
        // old picker-skip behavior) must parse so existing repos keep working.
        let c = Config::parse("[launch]\nask = true\n").unwrap();
        assert_eq!(c.launch.surface, Surface::Tab);
        let c = Config::parse("[launch]\nask = false\nsurface = \"pane\"\n").unwrap();
        assert_eq!(c.launch.surface, Surface::Pane);
        // And the launch is still via the picker regardless of ask's value.
        assert_eq!(c.launch.wayfinder_text, "/wayfinder {id}");
    }

    #[test]
    fn rejects_invalid_toml() {
        assert!(Config::parse("surface = [").is_err());
    }

    #[test]
    fn rejects_template_without_id_token() {
        let err = Config::parse("[launch]\nimplement_text = \"/implement\"")
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("implement_text") && err.contains("{id}"),
            "got: {err}"
        );
        assert!(Config::parse("[launch]\nwayfinder_text = \"/wayfinder\"").is_err());
        // Every template including a {id} still parses.
        assert!(
            Config::parse("[launch]\nwayfinder_text = \"/w {id}\"\nimplement_text = \"{id}\"")
                .is_ok()
        );
    }

    #[test]
    fn substitutes_id_in_both_templates() {
        let c = Config::default();
        assert_eq!(
            c.command_text(true, "herdr-beads-uso.7"),
            "/wayfinder herdr-beads-uso.7"
        );
        assert_eq!(
            c.command_text(false, "herdr-beads-uso.7"),
            "/implement herdr-beads-uso.7. When you finish, update the issue with a summary of what changed."
        );
    }

    #[test]
    fn renders_template_with_id_repeated_and_missing() {
        assert_eq!(render_template("a {id} b {id}", "z"), "a z b z");
        assert_eq!(render_template("no tokens", "z"), "no tokens");
    }

    #[test]
    fn custom_templates_substitute_id() {
        let c = Config::parse(
            "[launch]\nwayfinder_text = \"/map {id} please\"\nimplement_text = \"todo {id}\"",
        )
        .unwrap();
        assert_eq!(c.command_text(true, "m-1"), "/map m-1 please");
        assert_eq!(c.command_text(false, "m-1"), "todo m-1");
    }

    #[test]
    fn load_from_root_reads_existing_file() {
        let root =
            std::env::temp_dir().join(format!("herdr-beads-config-present-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".beads")).unwrap();
        std::fs::write(Config::repo_path(&root), "[launch]\nsurface = \"pane\"\n").unwrap();
        let c = Config::from_root(&root).unwrap();
        assert_eq!(c.launch.surface, Surface::Pane);
        assert_eq!(c.agent.default, "opencode");
    }
}
