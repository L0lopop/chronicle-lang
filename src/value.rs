//! Runtime values, environments (chronicles), and value helpers.
//!
//! Every name in an Environment maps to a *chronicle*: a vector holding every
//! value the variable has been assigned, oldest first. Reading a name yields
//! the last entry; `x@k` reads k revisions before the current one.
//!
//! Lists and maps are immutable by convention: index assignment copies the
//! affected collection (copy-on-write). Builders are the mutable exception.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::ast::Stmt;
use crate::errors::ChronError;
use crate::interp::Interpreter;

/// A built-in function implemented in Rust.
pub type BuiltinFn = fn(&mut Interpreter, &[Value]) -> Result<Value, ChronError>;

#[derive(Clone)]
pub enum Value {
    Null,
    Bool(bool),
    Num(f64),
    Str(Rc<str>),
    List(Rc<Vec<Value>>),
    /// Ordered key/value pairs (insertion order is preserved).
    Map(Rc<Vec<(String, Value)>>),
    Builder(Rc<RefCell<Vec<Value>>>),
    Func(Rc<FuncDef>),
    /// A function compiled to bytecode by the additive `--fast` VM.
    VmFunc(Rc<crate::vm::VmFunction>),
    Native(&'static str, BuiltinFn),
    Moment(Rc<HashMap<String, Vec<Value>>>),
}

/// A user-defined function (closure).
pub struct FuncDef {
    pub name: Option<String>,
    pub params: Vec<String>,
    pub body: Vec<Stmt>,
    pub closure: Rc<Env>,
}

/// A lexical scope. `records` maps a name to its chronicle.
pub struct Env {
    parent: Option<Rc<Env>>,
    records: RefCell<HashMap<String, Vec<Value>>>,
}

impl Env {
    pub fn new(parent: Option<Rc<Env>>) -> Rc<Env> {
        Rc::new(Env {
            parent,
            records: RefCell::new(HashMap::new()),
        })
    }

    /// Create or replace a binding in THIS scope (single-entry chronicle).
    pub fn define(&self, name: &str, value: Value) {
        self.records
            .borrow_mut()
            .insert(name.to_string(), vec![value]);
    }

    /// Current value of a name, walking the scope chain.
    pub fn get(&self, name: &str) -> Result<Value, ChronError> {
        if let Some(chronicle) = self.records.borrow().get(name) {
            return Ok(chronicle.last().cloned().unwrap_or(Value::Null));
        }
        if let Some(parent) = &self.parent {
            return parent.get(name);
        }
        Err(ChronError::new(format!("Undefined variable '{}'", name)))
    }

    /// Clone the full chronicle of a name (oldest first).
    pub fn chronicle(&self, name: &str) -> Option<Vec<Value>> {
        if let Some(chronicle) = self.records.borrow().get(name) {
            return Some(chronicle.clone());
        }
        if let Some(parent) = &self.parent {
            return parent.chronicle(name);
        }
        None
    }

    /// Append a revision in the owning scope; if the name is new, define it in
    /// `root` (the scope where the assignment was written).
    pub fn assign(root: &Rc<Env>, name: &str, value: Value) {
        let mut current: Rc<Env> = root.clone();
        loop {
            let exists = current.records.borrow().contains_key(name);
            if exists {
                let mut records = current.records.borrow_mut();
                records.get_mut(name).unwrap().push(value);
                return;
            }
            if let Some(parent) = current.parent.clone() {
                current = parent;
            } else {
                root.define(name, value);
                return;
            }
        }
    }

    /// Truncate a chronicle by `amount` revisions. Returns the previous length.
    pub fn rewind(root: &Rc<Env>, name: &str, amount: usize) -> Result<usize, ChronError> {
        let mut current: Rc<Env> = root.clone();
        loop {
            if current.records.borrow().contains_key(name) {
                let mut records = current.records.borrow_mut();
                let chronicle = records.get_mut(name).unwrap();
                let length = chronicle.len();
                if amount > length {
                    return Err(ChronError::new(format!(
                        "Cannot rewind '{}' by {}: only {} recorded value(s)",
                        name, amount, length
                    )));
                }
                chronicle.truncate(length - amount);
                if chronicle.is_empty() {
                    records.remove(name);
                }
                return Ok(length);
            }
            if let Some(parent) = current.parent.clone() {
                current = parent;
            } else {
                return Err(ChronError::new(format!(
                    "Cannot rewind undefined variable '{}'",
                    name
                )));
            }
        }
    }

    pub fn snapshot(root: &Rc<Env>) -> HashMap<String, Vec<Value>> {
        root.records.borrow().clone()
    }

    pub fn restore(root: &Rc<Env>, snapshot: HashMap<String, Vec<Value>>) {
        *root.records.borrow_mut() = snapshot;
    }
}

// ---------------------------------------------------------------------------
// Type / truth / equality
// ---------------------------------------------------------------------------

pub fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Num(_) => "number",
        Value::Str(_) => "string",
        Value::List(_) => "list",
        Value::Map(_) => "map",
        Value::Builder(_) => "builder",
        Value::Func(_) | Value::VmFunc(_) | Value::Native(_, _) => "function",
        Value::Moment(_) => "moment",
    }
}

pub fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::Bool(true) => true,
        Value::Num(n) => *n != 0.0,
        Value::Str(s) => !s.is_empty(),
        Value::List(xs) => !xs.is_empty(),
        Value::Map(entries) => !entries.is_empty(),
        Value::Builder(b) => !b.borrow().is_empty(),
        _ => true,
    }
}

/// Strict structural equality (booleans are distinct from numbers).
pub fn values_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Num(x), Value::Num(y)) => x == y,
        (Value::Str(x), Value::Str(y)) => x == y,
        (Value::Null, Value::Null) => true,
        (Value::List(xs), Value::List(ys)) => {
            xs.len() == ys.len()
                && xs
                    .iter()
                    .zip(ys.iter())
                    .all(|(x, y)| values_equal(x, y))
        }
        (Value::Map(xs), Value::Map(ys)) => {
            if xs.len() != ys.len() {
                return false;
            }
            xs.iter().all(|(k, vx)| {
                ys.iter()
                    .find(|(ky, _)| ky == k)
                    .map(|(_, vy)| values_equal(vx, vy))
                    .unwrap_or(false)
            })
        }
        _ => std::mem::discriminant(a) == std::mem::discriminant(b) && {
            // Functions / moments compare by identity.
            match (a, b) {
                (Value::Func(x), Value::Func(y)) => Rc::ptr_eq(x, y),
                (Value::VmFunc(x), Value::VmFunc(y)) => Rc::ptr_eq(x, y),
                (Value::Moment(x), Value::Moment(y)) => Rc::ptr_eq(x, y),
                _ => false,
            }
        },
    }
}

/// Convert an f64 that must be a whole number to i64.
pub fn as_whole(n: f64) -> Option<i64> {
    if n.is_finite() && n.fract() == 0.0 && n >= i64::MIN as f64 && n <= i64::MAX as f64 {
        Some(n as i64)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Formatting
// ---------------------------------------------------------------------------

pub fn format_value(value: &Value) -> String {
    format_inner(value, false)
}

fn quote_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn format_number(n: f64) -> String {
    if n.is_nan() {
        return "nan".to_string();
    }
    if n.is_infinite() {
        return if n > 0.0 {
            "infinity".to_string()
        } else {
            "-infinity".to_string()
        };
    }
    if n.fract() == 0.0 && n.abs() < 1e15 {
        return (n as i64).to_string();
    }
    n.to_string()
}

fn format_list(items: &[Value]) -> String {
    let parts: Vec<String> = items.iter().map(|x| format_inner(x, true)).collect();
    format!("[{}]", parts.join(", "))
}

fn format_inner(value: &Value, inside: bool) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(true) => "true".to_string(),
        Value::Bool(false) => "false".to_string(),
        Value::Num(n) => format_number(*n),
        Value::Str(s) => {
            if inside {
                quote_string(s)
            } else {
                s.to_string()
            }
        }
        Value::List(xs) => format_list(xs),
        Value::Builder(b) => format_list(&b.borrow()),
        Value::Map(entries) => {
            let parts: Vec<String> = entries
                .iter()
                .map(|(k, v)| format!("{}: {}", quote_string(k), format_inner(v, true)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        Value::Func(f) => format!("<func {}>", f.name.as_deref().unwrap_or("anonymous")),
        Value::VmFunc(f) => format!("<func {}>", f.name().unwrap_or("anonymous")),
        Value::Native(name, _) => format!("<builtin {}>", name),
        Value::Moment(_) => "<moment>".to_string(),
    }
}
