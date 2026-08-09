//! The client-side frontier index: the pure derivation behind the Frontier
//! tab. Built entirely from ONE `bd list --all --json` load (the board's
//! `app.beads`) — no extra bd round trips.
//!
//! Layout, top to bottom:
//!   1. map beads — epics carrying the `wayfinder:map` label,
//!   2. each map's frontier children — ready (open + unblocked) beads whose
//!      parent-child edge points at that map,
//!   3. other ready beads — ready work with no map parent (the to-spec →
//!      to-tickets output, which has no map), and
//!   4. the folded section — every done (closed) or blocked bead.
//!
//! Every row is classified `map` / `research` / `grilling` / `prototype` /
//! `task` / `spec` from its `wayfinder:*` label, falling back to `issue_type`.
//!
//! Blocked-ness is derived from the list's own dependency edges (type
//! `blocks`/`depends-on`/`hard`) so the index performs zero extra calls: a
//! bead is blocked when it has a blocking edge to a bead that is still
//! relevant (its target status is not `closed`, or the target is absent from
//! the load). This mirrors `bd blocked` / `bd ready` semantics.

use crate::bd::types::Bead;

/// The kind of work a frontier row represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    Map,
    Research,
    Grilling,
    Prototype,
    Task,
    Spec,
}

impl Tag {
    pub fn label(self) -> &'static str {
        match self {
            Tag::Map => "map",
            Tag::Research => "research",
            Tag::Grilling => "grilling",
            Tag::Prototype => "prototype",
            Tag::Task => "task",
            Tag::Spec => "spec",
        }
    }
}

/// Where a row sits in the frontier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A map bead (epic + `wayfinder:map`), listed at the top level.
    Map,
    /// A ready child of a map, listed under its `map`.
    Child,
    /// Ready work with no map parent, listed after the map sections.
    Other,
    /// A done (closed) or blocked bead, member of the folded section.
    Folded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub kind: Kind,
    pub tag: Tag,
    /// For `Kind::Child`: the map id this row sits under.
    pub map: Option<String>,
}

/// A map bead: an epic carrying the `wayfinder:map` label.
pub fn is_map(b: &Bead) -> bool {
    b.issue_type == "epic" && b.labels.iter().any(|l| l == "wayfinder:map")
}

/// Classify a bead from its `wayfinder:*` label, falling back to `issue_type`.
/// Only beads that are actually map rows (epic + `wayfinder:map` label) get the
/// `map` tag; the label alone proves nothing — every bead of a wayfinder
/// effort carries it — and a plain epic is NOT a map row.
pub fn classify(b: &Bead) -> Tag {
    if is_map(b) {
        return Tag::Map;
    }
    for t in b.wayfinder_tags() {
        match t {
            "research" => return Tag::Research,
            "grilling" => return Tag::Grilling,
            "prototype" => return Tag::Prototype,
            "spec" => return Tag::Spec,
            "task" => return Tag::Task,
            _ => {}
        }
    }
    match b.issue_type.as_str() {
        "research" => Tag::Research,
        "grilling" | "decision" => Tag::Grilling,
        "prototype" => Tag::Prototype,
        "spec" | "feature" => Tag::Spec,
        _ => Tag::Task,
    }
}

/// A member of the folded section: closed, stored blocked, or derived-blocked
/// (an active blocking edge exists).
pub fn is_folded(beads: &[Bead], b: &Bead) -> bool {
    b.is_closed() || is_blocked(beads, b)
}

/// Is an open bead blocked? A blocking edge counts while its target is still
/// relevant: a stored status other than `closed`, or a target missing from the
/// load entirely.
pub fn is_blocked(beads: &[Bead], b: &Bead) -> bool {
    if b.status == "blocked" {
        return true;
    }
    b.blocking_deps().any(|d| match d.other_id() {
        Some(other) => beads.iter().all(|x| x.id != other || !x.is_closed()),
        None => true,
    })
}

fn cmp_by_priority_then_id(a: &&Bead, b: &&Bead) -> std::cmp::Ordering {
    a.priority.cmp(&b.priority).then_with(|| a.id.cmp(&b.id))
}

/// Derive the ordered frontier rows from one load of beads. Pure: the whole
/// index is computed from the passed-in slice, with no bd interactions.
pub fn frontier_rows(beads: &[Bead]) -> Vec<Row> {
    let shown = |rows: &[Row], id: &str| rows.iter().any(|r| r.id == id);

    // 1. Maps — epics carrying wayfinder:map, unless folded.
    let mut maps: Vec<&Bead> = beads
        .iter()
        .filter(|b| is_map(b) && !is_folded(beads, b))
        .collect();
    maps.sort_by(cmp_by_priority_then_id);
    let map_ids: Vec<String> = maps.iter().map(|m| m.id.clone()).collect();

    let mut rows: Vec<Row> = Vec::new();
    for map in &maps {
        rows.push(Row {
            id: map.id.clone(),
            kind: Kind::Map,
            tag: Tag::Map,
            map: None,
        });

        // 2. Frontier children of the map: ready beads whose parent-child edge
        // points straight at this map (a bead can't double as a map).
        let mut children: Vec<&Bead> = beads
            .iter()
            .filter(|b| {
                !is_map(b) && b.parent_id() == Some(map.id.as_str()) && !is_folded(beads, b)
            })
            .collect();
        children.sort_by(cmp_by_priority_then_id);
        for c in children {
            rows.push(Row {
                id: c.id.clone(),
                kind: Kind::Child,
                tag: classify(c),
                map: Some(map.id.clone()),
            });
        }
    }

    // 3. Other ready: ready beads with no map parent (no parent, or a parent
    // that is not one of the current maps' ids). Not already shown above.
    let mut other: Vec<&Bead> = beads
        .iter()
        .filter(|b| {
            !is_map(b)
                && !is_folded(beads, b)
                && !shown(&rows, &b.id)
                && b.parent_id()
                    .is_none_or(|p| !map_ids.iter().any(|m| m == p))
        })
        .collect();
    other.sort_by(cmp_by_priority_then_id);
    for o in other {
        rows.push(Row {
            id: o.id.clone(),
            kind: Kind::Other,
            tag: classify(o),
            map: None,
        });
    }

    // 4. Folded section: done (closed) and blocked beads not shown above.
    let mut folded: Vec<&Bead> = beads.iter().filter(|b| is_folded(beads, b)).collect();
    folded.sort_by(cmp_by_priority_then_id);
    for f in folded {
        if !shown(&rows, &f.id) {
            rows.push(Row {
                id: f.id.clone(),
                kind: Kind::Folded,
                tag: classify(f),
                map: None,
            });
        }
    }

    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bd::parse_list;

    const FIXTURE: &str = include_str!("../tests/fixtures/frontier.json");

    fn fixture() -> Vec<Bead> {
        parse_list(FIXTURE).expect("frontier fixture parses")
    }

    fn tag_of(beads: &[Bead], id: &str) -> Tag {
        classify(beads.iter().find(|b| b.id == id).unwrap())
    }

    #[test]
    fn labels_and_parent_are_parsed_from_the_list() {
        let beads = fixture();
        let map = beads.iter().find(|b| b.id == "map-e").unwrap();
        assert_eq!(map.labels, vec!["wayfinder:map"]);
        assert_eq!(map.issue_type, "epic");
        let child = beads.iter().find(|b| b.id == "m1-a").unwrap();
        assert_eq!(child.labels, vec!["ready-for-agent", "wayfinder:map"]);
        assert_eq!(child.parent_id(), Some("map-e"));
    }

    #[test]
    fn frontier_layout_is_maps_then_children_then_other_then_folded() {
        let beads = fixture();
        let rows = frontier_rows(&beads);
        let pk = |i: usize| (rows[i].id.clone(), rows[i].kind);
        assert_eq!(pk(0), ("map-e".into(), Kind::Map));
        assert_eq!(pk(1), ("m1-a".into(), Kind::Child));
        assert_eq!(pk(2), ("m1-c".into(), Kind::Child));
        assert_eq!(pk(3), ("map-e2".into(), Kind::Map));
        assert_eq!(pk(4), ("m2-x".into(), Kind::Child));
        assert_eq!(pk(5), ("o1".into(), Kind::Other));
        assert_eq!(pk(6), ("o2".into(), Kind::Other));
        assert!(rows[7..].iter().all(|r| r.kind == Kind::Folded));
        // Children sit under their map.
        assert_eq!(rows[1].map.as_deref(), Some("map-e"));
        assert_eq!(rows[2].map.as_deref(), Some("map-e"));
        assert_eq!(rows[4].map.as_deref(), Some("map-e2"));
        assert_eq!(rows[0].map, None);
    }

    #[test]
    fn maps_and_children_order_by_priority_then_id() {
        let beads = fixture();
        let rows = frontier_rows(&beads);
        // map-e prio 1 before map-e2 prio 2 (higher priority = lower number).
        assert_eq!(rows[0].id, "map-e");
        assert_eq!(rows[3].id, "map-e2");
        // o1 (prio 1) sorts before o2 (prio 2).
        let others: Vec<&str> = rows
            .iter()
            .filter(|r| r.kind == Kind::Other)
            .map(|r| r.id.as_str())
            .collect();
        assert_eq!(others, vec!["o1", "o2"]);
    }

    #[test]
    fn blocked_and_closed_are_folded_in() {
        let rows = frontier_rows(&fixture());
        let folded: Vec<&Row> = rows.iter().filter(|r| r.kind == Kind::Folded).collect();
        let ids: Vec<&str> = folded.iter().map(|r| r.id.as_str()).collect();
        // m2-b blocks on an absent target → folded; d1 is closed → folded;
        // d2 is a closed map → folded.
        assert!(ids.contains(&"m1-b"), "blocked child folded, got {ids:?}");
        assert!(ids.contains(&"d1"), "closed child folded, got {ids:?}");
        assert!(ids.contains(&"d2"), "closed map folded, got {ids:?}");
    }

    #[test]
    fn blocking_edge_to_closed_target_does_not_block() {
        let beads = fixture();
        // m2-x blocks on d1, but d1 is closed → m2-x is a ready child, not folded.
        let rows = frontier_rows(&beads);
        assert!(rows.iter().any(|r| r.id == "m2-x" && r.kind == Kind::Child));
        // m1-b blocks on a bead absent from the load → still blocked and folded.
        assert!(rows
            .iter()
            .any(|r| r.id == "m1-b" && r.kind == Kind::Folded));
        // m1-b's blocker's chain: m1-a blocks on closed d1 → m1-a ready child.
        assert!(rows.iter().any(|r| r.id == "m1-a" && r.kind == Kind::Child));
    }

    #[test]
    fn classification_tags_map_all_six() {
        let beads = fixture();
        assert_eq!(tag_of(&beads, "map-e"), Tag::Map); // epic + label
        assert_eq!(tag_of(&beads, "m1-a"), Tag::Task);
        assert_eq!(tag_of(&beads, "m2-x"), Tag::Task);
        assert_eq!(tag_of(&beads, "res-1"), Tag::Research);
        assert_eq!(tag_of(&beads, "grill-1"), Tag::Grilling);
        assert_eq!(tag_of(&beads, "proto-1"), Tag::Prototype);
        assert_eq!(tag_of(&beads, "o1"), Tag::Spec); // feature → spec
        assert_eq!(tag_of(&beads, "o2"), Tag::Task);
        // A child that carries only the cluster label classifies by issue type.
        assert_eq!(tag_of(&beads, "m1-c"), Tag::Task);
    }

    #[test]
    fn that_label_on_a_non_map_epic_does_not_confuse() {
        // An epic without the wayfinder label is NOT a map row.
        let beads = parse_list(
            r#"[{"id":"plain","title":"t","status":"open","priority":1,"issue_type":"epic","labels":[]}]"#,
        )
        .unwrap();
        assert!(!is_map(&beads[0]));
        let rows = frontier_rows(&beads);
        assert!(rows
            .iter()
            .any(|r| r.id == "plain" && r.kind == Kind::Other));
    }
}
