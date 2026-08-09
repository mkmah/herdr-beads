//! The herdr launch bridge: builds and runs the `herdr ...` argv for a
//! Frontier launch — a new tab with the chosen agent, the exact command sent
//! to it. Everything uses an argv VECTOR (never a shell) so the command text
//! and its bead id can never be injected, mirroring the bd bridge.
//!
//! This ticket lands the `tab` surface. The `pane` surface (split right at
//! 0.5), prompt delivery retry, and keep-focus variants are the launch-polish
//! ticket; launching a pane here reports a clear error rather than silently
//! doing the wrong thing.

use crate::config::Surface;
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::path::Path;
use std::process::{Command, Stdio};

/// Resolve the herdr binary the same way bd's bridge resolves bd: an explicit
/// HERDR_BIN_PATH wins, then the common Homebrew/usr locations, then PATH.
fn herdr_bin() -> String {
    if let Ok(p) = std::env::var("HERDR_BIN_PATH") {
        if !p.is_empty() {
            return p;
        }
    }
    for c in [
        "/opt/homebrew/bin/herdr",
        "/usr/local/bin/herdr",
        "/usr/bin/herdr",
        "/home/linuxbrew/.linuxbrew/bin/herdr",
    ] {
        if Path::new(c).exists() {
            return c.to_string();
        }
    }
    "herdr".to_string()
}

/// Run a herdr subcommand and return its parsed `.result` (or the raw JSON when
/// there is no `result` key). Errors carry herdr's stderr/message.
pub fn run(args: &[&str]) -> Result<Value> {
    let mut cmd = Command::new(herdr_bin());
    // Ensure Homebrew is on PATH even under herdr's minimal launch environment.
    if let Ok(path) = std::env::var("PATH") {
        cmd.env("PATH", format!("/opt/homebrew/bin:/usr/local/bin:{path}"));
    }
    cmd.args(args);
    let out = cmd
        .output()
        .with_context(|| format!("failed to spawn herdr {}", args.join(" ")))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("herdr {}: {}", args.join(" "), err.trim());
    }
    let v: Value = serde_json::from_slice(&out.stdout)
        .with_context(|| format!("herdr {} returned non-JSON", args.join(" ")))?;
    Ok(v.get("result").cloned().unwrap_or(v))
}

/// What a launch needs to go out: where, at whom, and with what text.
#[derive(Debug, Clone)]
pub struct LaunchPlan {
    /// Repo root the new tab's pane should start in.
    pub cwd: String,
    /// Tab label (the launched row's bead id reads best).
    pub label: String,
    /// The agent name (`opencode` / `claude`).
    pub agent: String,
    /// The exact command text (already id-substituted).
    pub command: String,
    pub surface: Surface,
}

/// Where a launched agent session lands: the board's repo root. The working
/// dir is resolved to it at startup (`apply_working_dir` in main), so the
/// launcher just reads it back — a free fn because it touches no App state.
pub fn default_cwd() -> String {
    std::env::current_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| ".".into())
}

/// The single unique agent name derived from a launch row id. herdr agent names
/// must match `[a-z][a-z0-9_-]{0,31}`, so the bead id dot is dropped and the
/// rest is clipped.
pub fn agent_name(id: &str) -> String {
    let mut s: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    s.truncate(31);
    if s.is_empty() {
        s.push('b');
    }
    s
}

/// Launch the plan. Tab surface (this ticket) runs the full tab create → agent
/// start → prompt sequence; pane is the launch-polish ticket and errors
/// loudly rather than silently splitting wrong.
pub fn launch(plan: &LaunchPlan) -> Result<()> {
    match plan.surface {
        Surface::Tab => launch_tab(plan),
        Surface::Pane => bail!(
            "surface 'pane' isn't wired up yet (the launch-polish ticket adds it); choosing 'tab' in the picker"
        ),
    }
}

/// `tab create` argv; public for the argv-level tests.
pub fn tab_create_args(cwd: &str, label: &str) -> Vec<String> {
    vec![
        "tab".into(),
        "create".into(),
        "--cwd".into(),
        cwd.into(),
        "--label".into(),
        label.into(),
        "--focus".into(),
    ]
}

/// `agent start` argv: name, kind, pane, and a generous interactive timeout.
pub fn agent_start_args(name: &str, kind: &str, pane: &str) -> Vec<String> {
    vec![
        "agent".into(),
        "start".into(),
        name.into(),
        "--kind".into(),
        kind.into(),
        "--pane".into(),
        pane.into(),
        "--timeout".into(),
        "120000".into(),
    ]
}

/// `agent prompt` argv: the exact command text as a single arg (never a shell).
pub fn agent_prompt_args(name: &str, command: &str) -> Vec<String> {
    vec!["agent".into(), "prompt".into(), name.into(), command.into()]
}

fn launch_tab(plan: &LaunchPlan) -> Result<()> {
    let name = agent_name(&plan.label);
    let res = run(&tab_create_args(&plan.cwd, &plan.label).iter().map(String::as_str).collect::<Vec<_>>())?;
    let pane_id = res["root_pane"]["pane_id"]
        .as_str()
        .context("tab create returned no root_pane.pane_id")?;
    run(&agent_start_args(&name, &plan.agent, pane_id).iter().map(String::as_str).collect::<Vec<_>>())?;
    run(&agent_prompt_args(&name, &plan.command).iter().map(String::as_str).collect::<Vec<_>>())?;
    Ok(())
}

/// Copy the exact command text: `pbcopy` on macOS, OSC-52 otherwise. No
/// clipboard crate — the tiny base64 shim below keeps dependencies at zero for
/// the fallback path.
pub fn copy_command(text: &str) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        if spawn_pbcopy(text).is_ok() {
            return Ok(());
        }
    }
    emit_osc52(text);
    Ok(())
}

#[cfg(target_os = "macos")]
fn spawn_pbcopy(text: &str) -> Result<()> {
    use std::io::Write;
    let mut child = Command::new("pbcopy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("spawning pbcopy")?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(text.as_bytes())?;
    }
    let status = child.wait().context("waiting on pbcopy")?;
    if status.success() {
        Ok(())
    } else {
        bail!("pbcopy exited {}", status.code().unwrap_or(-1))
    }
}

fn emit_osc52(text: &str) {
    use std::io::Write;
    // Terminal clipboard: OSC 52;c;<base64 of utf-8>;BELL to stdout.
    let mut out = std::io::stdout();
    let _ = write!(out, "\x1b]52;c;{}\x07", base64(text.as_bytes()));
    let _ = out.flush();
}

fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_name_drops_disallowed_chars_and_clips_to_31() {
        assert_eq!(agent_name("herdr-beads-uso.7.2"), "herdr-beads-uso_7_2");
        let long: String = "a".repeat(60);
        assert!(agent_name(&long).len() <= 31);
        assert_eq!(agent_name(""), "b");
    }

    #[test]
    fn tab_create_argv_is_cwd_label_and_focus() {
        let a = tab_create_args("/repo", "herdr-beads-uso.7");
        assert_eq!(
            a,
            vec![
                "tab".to_string(),
                "create".to_string(),
                "--cwd".to_string(),
                "/repo".to_string(),
                "--label".to_string(),
                "herdr-beads-uso.7".to_string(),
                "--focus".to_string(),
            ]
        );
    }

    #[test]
    fn agent_start_argv_has_kind_pane_timeout() {
        let a = agent_start_args("herdr_beads_uso_7", "opencode", "wS:p1");
        assert_eq!(
            a,
            vec![
                "agent".to_string(),
                "start".to_string(),
                "herdr_beads_uso_7".to_string(),
                "--kind".to_string(),
                "opencode".to_string(),
                "--pane".to_string(),
                "wS:p1".to_string(),
                "--timeout".to_string(),
                "120000".to_string(),
            ]
        );
    }

    #[test]
    fn prompt_argv_carries_the_full_command_text_as_one_arg() {
        let a = agent_prompt_args("herdr_beads_uso_7", "/wayfinder herdr-beads-uso.7");
        assert_eq!(
            a,
            vec![
                "agent".to_string(),
                "prompt".to_string(),
                "herdr_beads_uso_7".to_string(),
                "/wayfinder herdr-beads-uso.7".to_string(),
            ]
        );
    }

    #[test]
    fn pane_surface_errors_loudly_until_the_polish_ticket() {
        let plan = LaunchPlan {
            cwd: "/repo".into(),
            label: "herdr-beads-uso.7".into(),
            agent: "opencode".into(),
            command: "/wayfinder herdr-beads-uso.7".into(),
            surface: Surface::Pane,
        };
        let err = launch(&plan).unwrap_err().to_string();
        assert!(err.contains("pane"), "got: {err}");
    }

    #[test]
    fn base64_roundtrips_the_canonical_vector() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
    }
}