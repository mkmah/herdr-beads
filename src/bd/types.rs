//! Serde types mirroring `bd ... --json` output (bd 1.1.0).
//!
//! `bd list --json` and `bd ready --json` return a flat array of issues.
//! `bd show <id> --json --include-comments --include-dependents --long`
//! returns a one-element array whose `dependencies` and `dependents` entries
//! are FULL issue objects (with `id`/`title`), whereas in `list` the
//! `dependencies` entries are edge records (`issue_id`/`depends_on_id`/`type`).
//! The edge kind comes under both spellings: `type` (list form) and
//! `dependency_type` (show form). Every field is optional-tolerant so both
//! shapes parse. Some fields exist only to be deserialized (schema
//! completeness).
#![allow(dead_code)]

use serde::{Deserialize, Deserializer};

/// Tolerant labels deserializer: accepts a JSON array of strings, a single
/// string (`"a,b"` or `"a b"`), or null/missing → an empty vec. Older `bd`
/// versions emitted labels as one string; newer emit an array.
fn de_labels<'de, D>(d: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Labels {
        Many(Vec<String>),
        One(String),
        None,
    }
    match Labels::deserialize(d)? {
        Labels::Many(v) => Ok(v),
        Labels::One(s) => Ok(s
            .split([',', ' '])
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(String::from)
            .collect()),
        Labels::None => Ok(Vec::new()),
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Dependency {
    // edge form (list)
    #[serde(default)]
    pub issue_id: Option<String>,
    #[serde(default)]
    pub depends_on_id: Option<String>,
    #[serde(rename = "type", default)]
    pub dep_type: Option<String>,
    #[serde(rename = "dependency_type", default)]
    pub edge_kind: Option<String>,
    // expanded form (show): a full issue
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
}

impl Dependency {
    /// The id of the other bead this edge points at, whichever shape we got.
    pub fn other_id(&self) -> Option<&str> {
        self.depends_on_id.as_deref().or(self.id.as_deref())
    }

    /// The edge kind (`blocks`, `depends-on`, `hard`, `parent-child`, …),
    /// under whichever spelling the shape used: `type` (list form) or
    /// `dependency_type` (show form).
    pub fn kind(&self) -> Option<&str> {
        self.dep_type.as_deref().or(self.edge_kind.as_deref())
    }

    pub fn label(&self) -> String {
        match (self.other_id(), self.title.as_deref(), self.kind()) {
            (Some(id), Some(t), Some(k)) => format!("{k}: {id} - {t}"),
            (Some(id), Some(t), None) => format!("{id} - {t}"),
            (Some(id), None, Some(k)) => format!("{k}: {id}"),
            (Some(id), None, None) => id.to_string(),
            _ => "(dependency)".to_string(),
        }
    }
}

/// A single comment from `bd show --include-comments`: `{id, issue_id,
/// author, text, created_at}`. Fields are optional-tolerant like the rest.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct Comment {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub issue_id: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Bead {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    /// The `Notes` body, when `bd show --long` carries one. Optional so the
    /// list shape (which never emits notes) still parses.
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default = "default_status")]
    pub status: String,
    #[serde(default)]
    pub priority: u8,
    #[serde(rename = "issue_type", default)]
    pub issue_type: String,
    #[serde(default)]
    pub owner: Option<String>,
    /// Short assignee name as bd reports it in `show` (local-part, no email
    /// domain). `assignee()` still favours the owner-derived computation when
    /// this is absent.
    #[serde(rename = "assignee", default)]
    pub assignee_alias: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    /// Who created the bead (`bd show --long`).
    #[serde(default)]
    pub created_by: Option<String>,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub closed_at: Option<String>,
    /// Why a closed bead was closed / why a reopened bead reopened.
    #[serde(default)]
    pub close_reason: Option<String>,
    #[serde(default)]
    pub dependencies: Vec<Dependency>,
    /// The beads that depend on this one (`bd show --include-dependents`),
    /// full issue objects carrying the edge `dependency_type`.
    #[serde(default)]
    pub dependents: Vec<Dependency>,
    /// The comment thread (`bd show --include-comments`).
    #[serde(default)]
    pub comments: Vec<Comment>,
    #[serde(default)]
    pub dependency_count: u32,
    #[serde(default)]
    pub dependent_count: u32,
    #[serde(default)]
    pub comment_count: u32,
    /// Labels from `bd list --json`. The `wayfinder:*` labels drive frontier
    /// classification; `wayfinder:map` marks a wayfinder effort's cluster.
    #[serde(default = "default_labels", deserialize_with = "de_labels")]
    pub labels: Vec<String>,
}

fn default_status() -> String {
    "open".to_string()
}

fn default_labels() -> Vec<String> {
    Vec::new()
}

impl Bead {
    /// Local-part of an email (`user@example.com` → `user`), or the string
    /// as-is when it is not an email. Shared by `assignee()` and the Detail
    /// header's `created_by` rendering.
    pub fn local_part(s: &str) -> &str {
        s.split('@').next().unwrap_or(s)
    }

    /// Short assignee (local-part of the owner email, or the `assignee` field
    /// from `show`, or "-").
    pub fn assignee(&self) -> &str {
        if let Some(a) = self.assignee_alias.as_deref() {
            if !a.is_empty() {
                return a;
            }
        }
        match &self.owner {
            Some(o) if !o.is_empty() => Self::local_part(o),
            _ => "-",
        }
    }

    /// The `wayfinder:*` label values on this bead (e.g. `["map", "research"]`).
    /// `wayfinder:map` marks cluster membership; the others describe the work.
    pub fn wayfinder_tags(&self) -> impl Iterator<Item = &str> {
        self.labels
            .iter()
            .filter_map(|l| l.strip_prefix("wayfinder:"))
    }

    /// The parent bead id, from the parent-child dependency edge. `bd list`
    /// carries parenthood only as an edge (`depends_on`/`depends_on_id` with
    /// type `parent-child`), never as a field.
    pub fn parent_id(&self) -> Option<&str> {
        self.dependencies.iter().find_map(|d| {
            if d.kind() == Some("parent-child") {
                d.other_id()
            } else {
                None
            }
        })
    }

    pub fn is_closed(&self) -> bool {
        matches!(self.status.as_str(), "closed")
    }

    /// The blocking edges only (dependencies of kind blocks / depends-on).
    pub fn blocking_deps(&self) -> impl Iterator<Item = &Dependency> {
        self.dependencies.iter().filter(|d| {
            d.kind()
                .map(|t| t == "blocks" || t == "depends-on" || t == "hard")
                .unwrap_or(true)
        })
    }

    /// A single-line search haystack.
    pub fn haystack(&self) -> String {
        format!(
            "{} {} {} {} {}",
            self.id, self.title, self.description, self.issue_type, self.status
        )
        .to_lowercase()
    }
}
