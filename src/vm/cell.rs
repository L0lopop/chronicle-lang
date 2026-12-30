//! Runtime cell representation for VM slots.
//!
//! Every local/global/upvalue slot is a [`Cell`]: either a plain single value
//! ([`Cell::Val`], used for bindings whose history is never observed) or an
//! append-only chronicle ([`Cell::Chron`], for `@`/`ago`/`history`/`rewind`
//! bindings). The opcode's [`crate::vm::op::Kind`] is authoritative for
//! writes so pooled/reused banks cannot confuse the two.

use crate::errors::{ChronError, ChronResult};
use crate::value::Value;

use super::op::Kind;

/// One variable slot: uninitialized, a plain value, or a chronicle.
#[derive(Clone)]
pub(crate) enum Cell {
    /// Slot exists but has never been assigned in this activation.
    Empty,
    /// Plain single-value binding; assignment replaces the value.
    Val(Value),
    /// Append-only revision log, oldest first.
    Chron(Vec<Value>),
}

impl Cell {
    /// Current value (the latest revision), or `None` when uninitialized.
    pub(crate) fn current(&self) -> Option<Value> {
        match self {
            Cell::Empty => None,
            Cell::Val(v) => Some(v.clone()),
            Cell::Chron(c) => c.last().cloned(),
        }
    }

    /// Assignment: plain cells replace, chronicle cells append.
    pub(crate) fn assign(&mut self, value: Value, kind: Kind) {
        match kind {
            Kind::Val => *self = Cell::Val(value),
            Kind::Chron => match self {
                Cell::Chron(c) => c.push(value),
                _ => *self = Cell::Chron(vec![value]),
            },
        }
    }

    /// Define semantics (parameters / function declarations): reset to one
    /// revision regardless of previous contents.
    pub(crate) fn define(&mut self, value: Value, kind: Kind) {
        match kind {
            Kind::Val => *self = Cell::Val(value),
            Kind::Chron => *self = Cell::Chron(vec![value]),
        }
    }

    /// Full chronicle for `history(x)` / temporal reads. A plain cell is
    /// defensively reported as a one-element history (the compiler guarantees
    /// temporal opcodes only target chronicle-marked bindings).
    pub(crate) fn chronicle(&self) -> ChronResult<Vec<Value>> {
        match self {
            Cell::Chron(c) if !c.is_empty() => Ok(c.clone()),
            Cell::Chron(_) => Err(ChronError::new("Variable has no recorded value")),
            Cell::Val(v) => Ok(vec![v.clone()]),
            Cell::Empty => Err(ChronError::new("Undefined variable")),
        }
    }

    /// Truncate a chronicle by `amount` revisions (`rewind x by n`).
    pub(crate) fn rewind(&mut self, amount: usize, name: &str) -> ChronResult<()> {
        match self {
            Cell::Chron(c) => {
                let length = c.len();
                if amount > length {
                    return Err(ChronError::new(format!(
                        "Cannot rewind '{}' by {}: only {} recorded value(s)",
                        name, amount, length
                    )));
                }
                c.truncate(length - amount);
                // An empty chronicle reads back as undefined; a later assign
                // appends a fresh revision, matching Env::rewind removal.
                Ok(())
            }
            // Defensive: the compiler never emits Rewind for a plain binding.
            Cell::Val(_) => Err(ChronError::new(format!(
                "Cannot rewind '{}': it does not keep history",
                name
            ))),
            Cell::Empty => Err(ChronError::new(format!(
                "Cannot rewind undefined variable '{}'",
                name
            ))),
        }
    }

    /// Reset for scope-bank reuse: keep chronicle Vec capacity but drop all
    /// values; clear plain values so stale data can never be read.
    pub(crate) fn reset_for_reuse(&mut self) {
        match self {
            Cell::Chron(c) => c.clear(),
            Cell::Val(_) => *self = Cell::Empty,
            Cell::Empty => {}
        }
    }
}
