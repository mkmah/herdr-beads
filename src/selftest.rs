//! Headless board dump. `herdr-beads --selftest` prints the grouped board as
//! plain text - no TUI - so CI (and you, before launching herdr) can confirm
//! the bd bridge parses and groups correctly.

use crate::bd;
use crate::bd::types::Bead;
use crate::model::{status_glyph, status_label, status_rank, Scope};
use anyhow::Result;

pub fn run(scope: Scope) -> Result<()> {
    let beads = bd::load(scope, true)?;
    let blocked = bd::blocked_ids(scope).unwrap_or_default();
    println!(
        "herdr-beads selftest - {} beads · scope {}\n",
        beads.len(),
        scope.label()
    );

    let group = |b: &Bead| -> String {
        if b.status == "blocked" || (b.status == "open" && blocked.contains(&b.id)) {
            "blocked".into()
        } else {
            b.status.clone()
        }
    };

    let mut statuses: Vec<String> = beads.iter().map(&group).collect();
    statuses.sort();
    statuses.dedup();
    statuses.sort_by_key(|s| (status_rank(s), s.clone()));

    for status in statuses {
        let mut members: Vec<&_> = beads
            .iter()
            .filter(|b| group(b) == status)
            .collect();
        members.sort_by_key(|a| a.priority);
        println!(
            "{} {} ({})",
            status_glyph(&status),
            status_label(&status),
            members.len()
        );
        for b in members {
            println!(
                "  P{} {:<14} {}",
                b.priority,
                b.id,
                b.title.chars().take(70).collect::<String>()
            );
        }
        println!();
    }
    Ok(())
}
