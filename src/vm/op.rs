//! Bytecode definitions for the Chronicle fast backend.
//!
//! The VM is a stack machine over [`crate::value::Value`]. Every function
//! compiles to a [`Proto`] (its opcode stream plus metadata). Nested function
//! expressions carry their own `Proto` inside [`Op::MakeFunc`].

use std::rc::Rc;

use crate::ast::BinOp;

/// Static location of a variable's chronicle.
///
/// * `Global(id)` — the shared global bank (also hosts builtins).
/// * `Local(depth, slot)` — a scope in the current call's scope chain:
///   `depth` parent links up from the scope active at the use site, then
///   chronicle `slot` in that scope's bank.
/// * `Up(index)` — a captured scope cell of the running closure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loc {
    Global(u16),
    Local(u16, u16),
    Up(u16),
}

/// Compile-time description of one captured variable. At closure creation the
/// runtime walks `depth` parent links from the definition scope and captures
/// the resulting scope bank together with `slot`.
#[derive(Clone, Debug)]
pub struct UpDesc {
    pub depth: u16,
    pub slot: u16,
}

/// A compiled function / top-level script.
#[derive(Clone, Debug)]
pub struct Proto {
    pub name: Option<String>,
    pub params: Vec<String>,
    /// Number of plain (non-chronicled) temporary slots the invocation needs.
    pub temps: u16,
    pub ops: Vec<Op>,
}

impl Proto {
    pub fn new(name: Option<String>, params: Vec<String>) -> Self {
        Proto {
            name,
            params,
            temps: 0,
            ops: Vec::new(),
        }
    }
}

/// One bytecode instruction.
///
/// Stack notation: the top of the value stack is the rightmost item.
#[derive(Clone, Debug)]
pub enum Op {
    // ---- literals -------------------------------------------------------
    Null,
    True,
    False,
    Num(f64),
    Str(Rc<str>),
    /// Pop `n` values and build a list (values were pushed in source order).
    List(u16),
    /// Pop `2n` values (key/value pairs in source order) and build a map.
    Map(u16),

    // ---- variables (chronicled slots) -----------------------------------
    /// Push the current value (last revision) of a variable.
    Get(Loc),
    /// Pop a value and APPEND a revision to the variable's chronicle.
    Set(Loc),
    /// Pop a value and RESET the chronicle to `[value]` (function declarations
    /// use define semantics, matching `Env::define`).
    Define(Loc),

    // ---- functions / calls ----------------------------------------------
    /// Build a closure from a nested proto, capturing the described scopes.
    MakeFunc {
        proto: Rc<Proto>,
        caps: Vec<UpDesc>,
    },
    /// Pop `argc` args then the callee; invoke through `Interpreter::call_value`
    /// so builtins and tree-walker functions keep working.
    Call(u16),
    /// Return the top-of-stack value (compiler always leaves one).
    Return,

    // ---- jumps ----------------------------------------------------------
    Jump(usize),
    JumpIfFalse(usize),
    JumpIfTrue(usize),

    // ---- operators ------------------------------------------------------
    /// Binary operator (And/Or are compiled with jumps for short-circuiting).
    Bin(BinOp),
    Neg,
    Not,

    // ---- collections ----------------------------------------------------
    /// Pop key then container; push `container[key]`.
    IndexGet,
    /// Stack `[value, key, container]` (container on top): copy-on-write update
    /// via the shared `copy_with` logic; push the new container.
    IndexSet,
    /// Pop an iterable; push a materialized `List` of its items.
    IterList,
    /// Pop a collection; push its length as a number.
    Len,

    // ---- time -----------------------------------------------------------
    /// Pop offset; push the revision `len-1-offset` of the variable.
    Temporal { loc: Loc, name: Rc<str> },
    /// Push a list clone of the variable's whole chronicle.
    History {
        loc: Loc,
        /// Kept for diagnostics/parity with the tree-walker's error messages.
        #[allow(dead_code)]
        name: Rc<str>,
    },
    /// Pop amount; truncate the variable's chronicle (remove if empty).
    Rewind { loc: Loc, name: Rc<str> },

    // ---- output / expression statements ---------------------------------
    /// Pop `argc` values, format and print them space-joined.
    Echo(u16),
    /// Discard the top value.
    Pop,
    /// Duplicate the top value.
    Dup,

    // ---- lexical scope banks -------------------------------------------
    /// Create a fresh child scope bank and make it current.
    PushScope,
    /// Return to the parent scope bank.
    PopScope,

    // ---- plain invocation-local temporaries (loop state, ...) -----------
    TempGet(u16),
    TempSet(u16),

    // ---- compile-time-detected runtime errors --------------------------
    Error(Rc<str>),
}
