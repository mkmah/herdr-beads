//! Headless board dump. `herdr-beads --selftest` prints the grouped board as
//! plain text - no TUI - so CI (and you, before launching herdr) can confirm
//! the bd bridge parses and groups correctly.

use crate::bd;
use crate::bd::types::Bead;
use crate::frontier::{self, Kind};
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
        let mut members: Vec<&_> = beads.iter().filter(|b| group(b) == status).collect();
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

    println!("Frontier");
    print_frontier(&beads);
    println!();
    println!("Maps");
    print_maps(&beads);
    Ok(())
}

/// The derived frontier index as plain text: maps → frontier children → other
/// ready → done/blocked, each row with its classification tag. A headless view
/// of the same rows the Frontier context renders.
fn print_frontier(beads: &[Bead]) {
    for row in &frontier::frontier_rows(beads) {
        print_frontier_row(beads, row);
    }
}

/// The wayfinder map rows the Maps context renders (the `Kind::Map` rows of
/// the frontier derivation), as plain text.
fn print_maps(beads: &[Bead]) {
    for row in frontier::frontier_rows(beads)
        .iter()
        .filter(|r| r.kind == Kind::Map)
    {
        print_frontier_row(beads, row);
    }
}

/// One frontier row as a single plain-text line, shared by the Frontier and
/// Maps dumps so the two contexts never drift in format.
fn print_frontier_row(beads: &[Bead], row: &frontier::Row) {
    let b = beads
        .iter()
        .find(|b| b.id == row.id)
        .expect("frontier row id exists in beads");
    let prefix = match row.kind {
        Kind::Map => "M ",
        Kind::Child => "    - ",
        Kind::Other => "  o ",
        Kind::Folded => "    · ",
    };
    let tag = row.tag.label();
    // Stored status of a blocked bead is `open`; the folded badge shows the
    // derived state instead.
    let status = match row.kind {
        Kind::Folded if frontier::is_blocked(beads, b) => "blocked",
        Kind::Folded => "closed",
        _ => "",
    };
    let suffix = if status.is_empty() {
        String::new()
    } else {
        format!(" [{}]", status)
    };
    println!(
        "{}{:<10} P{} {:<9} {}{}",
        prefix,
        row.id,
        b.priority,
        format!("[{}]", tag),
        b.title.chars().take(60).collect::<String>(),
        suffix
    );
}
