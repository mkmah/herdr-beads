//! The herdr launch bridge: builds and runs the `herdr ...` argv for a
//! Frontier launch — a new tab OR a right-split pane with the chosen agent,
//! the exact command delivered to it with prompt-with-retry. Everything uses
//! an argv VECTOR (never a shell) so the command text and its bead id can
//! never be injected, mirroring the bd bridge.
//!
//! This ticket lands the full launch surface:
//!   • `tab`  → `tab create` in the board's cwd, focused unless the keep-focus
//!     launch variant (Shift+Enter in the picker) asked for `--no-focus`;
//!   • `pane` → `pane split --current --direction right --ratio 0.5 --cwd`,
//!     a sibling pane exactly half the width;
//!   • delivery is prompt-with-retry: `agent prompt`, read the visible output
//!     for the command marker, `agent wait --until idle` (30s), retry once.
//! Launch runs on a background thread (see `App::submit_launch_picker`) so the
//! board never blocks on herdr.

use crate::config::Surface;
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::path::Path;
use std::process::{Command, Stdio};

/// Number of prompt sends before surfacing failure (one send + one retry).
pub const PROMPT_ATTEMPTS: usize = 2;
/// How long `agent wait --until idle` gives the freshly-launched agent to
/// settle after picking up the command.
pub const IDLE_TIMEOUT_MS: u64 = 30_000;
/// How many times we re-read the visible marker before calling a send "not
/// picked up", giving the agent a beat to render the text into its pane.
pub const MARKER_POLLS: usize = 5;
/// The pause between marker re-reads, in milliseconds.
pub const MARKER_POLL_MS: u64 = 200;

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

/// Spawn a herdr subcommand and return its output. PATH is prefixed with
/// Homebrew/usr so herdr resolves even under its minimal launch environment.
fn spawn_herdr(args: &[&str]) -> Result<std::process::Output> {
    let mut cmd = Command::new(herdr_bin());
    if let Ok(path) = std::env::var("PATH") {
        cmd.env("PATH", format!("/opt/homebrew/bin:/usr/local/bin:{path}"));
    }
    cmd.args(args);
    cmd.output()
        .with_context(|| format!("failed to spawn herdr {}", args.join(" ")))
}

/// Run a herdr subcommand and return its parsed `.result` (or the raw JSON when
/// there is no `result` key). Errors carry herdr's stderr/message.
pub fn run(args: &[&str]) -> Result<Value> {
    let out = spawn_herdr(args)?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("herdr {}: {}", args.join(" "), err.trim());
    }
    let v: Value = serde_json::from_slice(&out.stdout)
        .with_context(|| format!("herdr {} returned non-JSON", args.join(" ")))?;
    Ok(v.get("result").cloned().unwrap_or(v))
}

/// Run a herdr subcommand that returns terminal text (agent read) and return
/// the raw stdout as a String, for marker matching.
pub fn run_text(args: &[&str]) -> Result<String> {
    let out = spawn_herdr(args)?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("herdr {}: {}", args.join(" "), err.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// What a launch needs to go out: where, at whom, and with what text.
#[derive(Debug, Clone)]
pub struct LaunchPlan {
    /// Repo root the new tab/pane should start in.
    pub cwd: String,
    /// Tab label (the launched row's bead id reads best).
    pub label: String,
    /// The agent name (`opencode` / `claude`).
    pub agent: String,
    /// The exact command text (already id-substituted).
    pub command: String,
    pub surface: Surface,
    /// true (Enter) focuses the new tab/pane and closes the board; false
    /// (Shift+Enter) keeps the board's focus so it stays open.
    pub focus: bool,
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
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    s.truncate(31);
    if s.is_empty() {
        s.push('b');
    }
    s
}

/// Launch the plan: surface create (tab or pane) → agent start → prompt-with-
/// retry. Every step carries a user-readable context so a failure at create /
/// start / prompt names the failing step.
pub fn launch(plan: &LaunchPlan) -> Result<()> {
    let name = agent_name(&plan.label);
    let pane_id = match plan.surface {
        Surface::Tab => {
            let res = run(&strs(&tab_create_args(&plan.cwd, &plan.label, plan.focus)))
                .with_context(|| format!("creating tab '{}' failed", plan.label))?;
            tab_pane_id(&res)
                .with_context(|| format!("tab create for '{}' returned no pane", plan.label))?
                .to_string()
        }
        Surface::Pane => {
            let res = run(&strs(&pane_split_args(&plan.cwd, plan.focus)))
                .with_context(|| format!("splitting the pane for '{}' failed", plan.label))?;
            split_pane_id(&res)
                .with_context(|| format!("pane split for '{}' returned no pane", plan.label))?
                .to_string()
        }
    };
    run(&strs(&agent_start_args(&name, &plan.agent, &pane_id))).with_context(|| {
        format!(
            "starting agent '{}' ({}) in a new {} failed",
            name,
            plan.agent,
            plan.surface.as_str()
        )
    })?;
    deliver_prompt(&name, &plan.command)
}

/// The new tab/pane's pane id from `tab create`'s JSON result.
pub fn tab_pane_id(res: &Value) -> Option<&str> {
    res["root_pane"]["pane_id"].as_str()
}

/// The new pane's id from `pane split`'s JSON result.
pub fn split_pane_id(res: &Value) -> Option<&str> {
    res["pane"]["pane_id"]
        .as_str()
        .or_else(|| res["pane_id"].as_str())
}

/// `tab create` argv: cwd, label, and the focus flag the launch variant wants.
/// Keep-focus (Shift+Enter in the picker) adds `--no-focus` so the board keeps
/// the attention.
pub fn tab_create_args(cwd: &str, label: &str, focus: bool) -> Vec<String> {
    let mut v = vec![
        "tab".into(),
        "create".into(),
        "--cwd".into(),
        cwd.into(),
        "--label".into(),
        label.into(),
    ];
    v.push(if focus {
        "--focus".into()
    } else {
        "--no-focus".into()
    });
    v
}

/// `pane split` argv: split the CURRENT pane right at the fixed 0.5 ratio, with
/// the launch cwd. `--no-focus` when the launch should not steal attention.
pub fn pane_split_args(cwd: &str, focus: bool) -> Vec<String> {
    let mut v = vec![
        "pane".into(),
        "split".into(),
        "--current".into(),
        "--direction".into(),
        "right".into(),
        "--ratio".into(),
        "0.5".into(),
        "--cwd".into(),
        cwd.into(),
    ];
    v.push(if focus {
        "--focus".into()
    } else {
        "--no-focus".into()
    });
    v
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

/// `agent read` argv: the agent's current VISIBLE output, the delivery marker.
pub fn agent_read_args(name: &str) -> Vec<String> {
    vec![
        "agent".into(),
        "read".into(),
        name.into(),
        "--source".into(),
        "visible".into(),
    ]
}

/// `agent wait` argv: block until the agent reaches `idle`, at most
/// `timeout_ms` — the delivery confirmation after a prompt.
pub fn agent_idle_args(name: &str, timeout_ms: u64) -> Vec<String> {
    vec![
        "agent".into(),
        "wait".into(),
        name.into(),
        "--until".into(),
        "idle".into(),
        "--timeout".into(),
        timeout_ms.to_string(),
    ]
}

/// Does the agent's visible output show the command marker (the text we sent)?
/// This is how prompt-with-retry confirms the agent picked the prompt up. Pure
/// so the delivery policy is unit-testable.
pub fn marker_seen(output: &str, command: &str) -> bool {
    let output: String = output.chars().filter(|c| *c != '\x1b').collect();
    let command = command.trim();
    !command.is_empty() && output.contains(command)
}

/// The prompt-with-retry driver, generic over the three herdr shell steps so
/// the retry policy is testable without a live herdr. `send` runs `agent
/// prompt`, `read_marker` returns the agent's visible output, `wait_idle` runs
/// `agent wait`. After each send, poll the marker up to `polls` times; once the
/// agent visibly picked the text up, wait for it to go idle and succeed. If the
/// first send is never picked up, send the prompt once more (retry). A send or
/// marker-check failure surfaces immediately with the source named.
fn deliver_marker(
    name: &str,
    command: &str,
    send: &dyn Fn(&str, &str) -> Result<()>,
    read: &dyn Fn(&str) -> Result<String>,
    wait: &dyn Fn(&str) -> Result<()>,
) -> Result<()> {
    let mut attempts = 0;
    loop {
        attempts += 1;
        send(name, command).with_context(|| format!("sending the command to agent {name}"))?;
        // Poll the visible marker a little: the agent needs a beat to render.
        for _ in 0..MARKER_POLLS {
            let visible = read(name)
                .with_context(|| format!("reading agent {name}'s output for the marker"))?;
            if marker_seen(&visible, command) {
                wait(name).with_context(|| format!("waiting for agent {name} to go idle"))?;
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(MARKER_POLL_MS));
        }
        if attempts >= PROMPT_ATTEMPTS {
            bail!(
                "agent {name} did not pick up the prompt \"{command}\" after {PROMPT_ATTEMPTS} attempts — \
                 check the new pane/tab"
            );
        }
    }
}

/// Deliver the exact command to the agent: `agent prompt`, then confirm it with
/// the visible marker and wait-for-idle (30s) protocol, retrying once.
pub fn deliver_prompt(name: &str, command: &str) -> Result<()> {
    deliver_marker(
        name,
        command,
        &|n, c: &str| {
            let a = agent_prompt_args(n, c);
            run(&strs(&a)).map(|_| ())
        },
        &|n: &str| run_text(&strs(&agent_read_args(n))),
        &|n: &str| {
            let a = agent_idle_args(n, IDLE_TIMEOUT_MS);
            run(&strs(&a)).map(|_| ())
        },
    )
}

/// String helper: a '&[String]' as 'Vec<&str>' for cmd.args.
fn strs(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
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

    fn plan(surface: Surface, focus: bool) -> LaunchPlan {
        LaunchPlan {
            cwd: "/repo".into(),
            label: "herdr-beads-uso.7".into(),
            agent: "opencode".into(),
            command: "/wayfinder herdr-beads-uso.7".into(),
            surface,
            focus,
        }
    }

    #[test]
    fn agent_name_drops_disallowed_chars_and_clips_to_31() {
        assert_eq!(agent_name("herdr-beads-uso.7.2"), "herdr-beads-uso_7_2");
        let long: String = "a".repeat(60);
        assert!(agent_name(&long).len() <= 31);
        assert_eq!(agent_name(""), "b");
    }

    #[test]
    fn tab_create_argv_is_cwd_label_and_focus_flag() {
        let a = tab_create_args("/repo", "herdr-beads-uso.7", true);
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
        let b = tab_create_args("/repo", "herdr-beads-uso.7", false);
        assert!(b.contains(&"--no-focus".to_string()));
        assert!(!b.contains(&"--focus".to_string()));
    }

    #[test]
    fn pane_split_argv_splits_current_direction_right_half_height() {
        let a = pane_split_args("/repo", true);
        assert_eq!(
            a,
            vec![
                "pane".to_string(),
                "split".to_string(),
                "--current".to_string(),
                "--direction".to_string(),
                "right".to_string(),
                "--ratio".to_string(),
                "0.5".to_string(),
                "--cwd".to_string(),
                "/repo".to_string(),
                "--focus".to_string(),
            ]
        );
        let b = pane_split_args("/repo", false);
        assert!(b.contains(&"--no-focus".to_string()));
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
    fn agent_read_and_idle_argv_name_the_steps() {
        let r = agent_read_args("herdr_beads_uso_7");
        assert_eq!(
            r,
            vec![
                "agent".to_string(),
                "read".to_string(),
                "herdr_beads_uso_7".to_string(),
                "--source".to_string(),
                "visible".to_string(),
            ]
        );
        let w = agent_idle_args("herdr_beads_uso_7", 30_000);
        assert_eq!(
            w,
            vec![
                "agent".to_string(),
                "wait".to_string(),
                "herdr_beads_uso_7".to_string(),
                "--until".to_string(),
                "idle".to_string(),
                "--timeout".to_string(),
                "30000".to_string(),
            ]
        );
    }

    #[test]
    fn marker_seen_matches_the_command_in_messy_output() {
        // The visible read is terminal text; junk around is fine, exact substring
        // and empty commands are rejected.
        let out = "      \u{1b}e \u{1b}[31m/wayfinder herdr-beads-uso.7\u{1b}[m next line";
        assert!(marker_seen(out, "/wayfinder herdr-beads-uso.7"));
        assert!(marker_seen(
            "anything /implement abc done",
            "/implement abc"
        ));
        assert!(!marker_seen("no command here", "/wayfinder abc"));
        assert!(!marker_seen("anything", ""));
    }

    #[test]
    fn tab_and_split_pane_id_extract_from_results() {
        let tab: Value =
            serde_json::from_str(r#"{"root_pane":{"tab":{"id":"t"},"pane_id":"wS:p1"}}"#).unwrap();
        assert_eq!(tab_pane_id(&tab), Some("wS:p1"));
        let split: Value =
            serde_json::from_str(r#"{"pane":{"id":"t","pane_id":"wS:p2"}}"#).unwrap();
        assert_eq!(split_pane_id(&split), Some("wS:p2"));
        let flat: Value = serde_json::from_str(r#"{"pane_id":"wS:p3"}"#).unwrap();
        assert_eq!(split_pane_id(&flat), Some("wS:p3"));
    }

    /// Retry delivery: the first send's marker is never seen, the retry's is
    /// seen immediately, and idle-wait runs once. Two prompt sends total.
    #[test]
    fn prompt_delivery_retries_once_then_confirms_idle() {
        let sends = std::cell::Cell::new(0);
        let waits = std::cell::Cell::new(0);
        // No marker on the first send; the retried send's read shows it.
        let r = deliver_marker(
            "ag",
            "/wayfinder abc",
            &|_, _| {
                sends.set(sends.get() + 1);
                Ok(())
            },
            &|_| {
                if sends.get() == 1 {
                    Ok("boot".into())
                } else {
                    Ok("n /wayfinder abc".into())
                }
            },
            &|_| {
                waits.set(waits.get() + 1);
                Ok(())
            },
        );
        assert!(r.is_ok(), "delivery should succeed after the retry: {r:?}");
        assert_eq!(sends.get(), 2, "prompt must be sent once + retry once");
        assert!(
            waits.get() >= 1,
            "idle wait must run on the successful send"
        );
    }

    #[test]
    fn prompt_delivery_surfaces_failure_after_both_attempts() {
        let sends = std::cell::Cell::new(0);
        let r = deliver_marker(
            "hermes",
            "/wayfinder abc",
            &|_, _| {
                sends.set(sends.get() + 1);
                Ok(())
            },
            &|_| Ok("no marker ever".into()),
            &|_| unreachable!("wait must not run when the marker never appears"),
        );
        let err = r.unwrap_err().to_string();
        assert!(
            err.contains("did not pick up") && err.contains("/wayfinder abc"),
            "got: {err}"
        );
        assert_eq!(
            sends.get(),
            PROMPT_ATTEMPTS,
            "retries stop at PROMPT_ATTEMPTS"
        );
    }

    #[test]
    fn pane_surface_now_launches_a_pane_split() {
        // The pane surface no longer errors: it maps to the split argv path.
        let p = plan(Surface::Pane, true);
        assert!(pane_split_args(&p.cwd, p.focus).contains(&"--ratio".to_string()));
        assert!(pane_split_args(&p.cwd, p.focus).contains(&"0.5".to_string()));
    }

    #[test]
    fn keep_focus_selects_no_focus_in_argv() {
        let focused = tab_create_args("/repo", "hb-x", true);
        let kept = tab_create_args("/repo", "hb-x", false);
        assert!(focused.contains(&"--focus".to_string()));
        assert!(kept.contains(&"--no-focus".to_string()));
    }

    #[test]
    fn base64_roundtrips_the_canonical_vector() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
    }
}
