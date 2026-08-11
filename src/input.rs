//! A single-line text prompt shown on the bottom-bar line, used for the
//! `/` filter, the `:` command bar, and the door-fed prompts (close-reason /
//! priority / status / note / comment). The App owns dispatch on submit (see
//! `submit_input`).

#[derive(Debug, Clone)]
pub enum InputKind {
    Filter,
    /// The `:` command bar: a verb line parsed into a bead action.
    Command,
    /// close the given bead id with the typed reason (required)
    CloseReason(String),
    /// append a note to the given bead id
    Note(String),
    /// set priority on the given bead id
    Priority(String),
    /// add a comment to the given bead id
    Comment(String),
    /// set the status of the given bead id (validated against board statuses)
    Status(String),
}

#[derive(Debug, Clone)]
pub struct Input {
    pub kind: InputKind,
    pub title: String,
    pub buffer: String,
}

impl Input {
    pub fn push(&mut self, c: char) {
        self.buffer.push(c);
    }

    pub fn backspace(&mut self) {
        self.buffer.pop();
    }
}
