//! Pure value/operator helpers for the bytecode VM.
//!
//! These mirror the semantics in `src/interp.rs` and `src/builtins.rs`; keeping
//! them separate keeps `machine.rs` focused on the dispatch loop.

use std::rc::Rc;

use crate::ast::BinOp;
use crate::errors::{ChronError, ChronResult};
use crate::value::{as_whole, type_name, Value};

/// Numeric-only operator fast path. Returns `None` when either operand is not
/// a number so the caller can fall back to the shared `apply_operator`.
pub(crate) fn numeric_binop(
    op: BinOp,
    left: &Value,
    right: &Value,
) -> Option<ChronResult<Value>> {
    let (a, b) = match (left, right) {
        (Value::Num(a), Value::Num(b)) => (*a, *b),
        _ => return None,
    };
    let value = match op {
        BinOp::Add => Value::Num(a + b),
        BinOp::Sub => Value::Num(a - b),
        BinOp::Mul => Value::Num(a * b),
        BinOp::Div => {
            if b == 0.0 {
                return Some(Err(ChronError::new("Division by zero")));
            }
            Value::Num(a / b)
        }
        BinOp::Mod => {
            if b == 0.0 {
                return Some(Err(ChronError::new("Modulo by zero")));
            }
            Value::Num(a % b)
        }
        BinOp::Eq => Value::Bool(a == b),
        BinOp::Ne => Value::Bool(a != b),
        BinOp::Lt => Value::Bool(a < b),
        BinOp::Gt => Value::Bool(a > b),
        BinOp::Le => Value::Bool(a <= b),
        BinOp::Ge => Value::Bool(a >= b),
        // And/Or are compiled with jumps; In is never numeric-numeric.
        BinOp::And | BinOp::Or | BinOp::In => return None,
    };
    Some(Ok(value))
}

pub(crate) fn offset_index(v: &Value) -> ChronResult<i64> {
    match v {
        Value::Num(n) => as_whole(*n)
            .ok_or_else(|| ChronError::new("History offset must be a whole number")),
        _ => Err(ChronError::new("History offset must be a whole number")),
    }
}

pub(crate) fn rewind_amount(v: &Value) -> ChronResult<i64> {
    let n = match v {
        Value::Num(n) => as_whole(*n).ok_or_else(|| {
            ChronError::new("'rewind ... by' needs a positive whole number")
        })?,
        _ => {
            return Err(ChronError::new(
                "'rewind ... by' needs a positive whole number",
            ))
        }
    };
    if n < 1 {
        return Err(ChronError::new("rewind amount must be at least 1"));
    }
    Ok(n)
}

/// Index read, identical semantics to `Interpreter::eval_index`.
pub(crate) fn index_get(container: Value, key: Value) -> ChronResult<Value> {
    match container {
        Value::List(xs) => {
            let i = whole(&key, "List")?;
            let idx = normalize(i, xs.len());
            if idx >= xs.len() {
                return Err(ChronError::new(format!(
                    "List index {} out of range (length {})",
                    i,
                    xs.len()
                )));
            }
            Ok(xs[idx].clone())
        }
        Value::Builder(b) => {
            let items = b.borrow();
            let i = whole(&key, "Builder")?;
            let idx = normalize(i, items.len());
            if idx >= items.len() {
                return Err(ChronError::new(format!(
                    "Builder index {} out of range (length {})",
                    i,
                    items.len()
                )));
            }
            Ok(items[idx].clone())
        }
        Value::Str(s) => {
            let chars: Vec<char> = s.chars().collect();
            let i = whole(&key, "String")?;
            let idx = normalize(i, chars.len());
            if idx >= chars.len() {
                return Err(ChronError::new(format!(
                    "String index {} out of range",
                    i
                )));
            }
            Ok(Value::Str(Rc::from(chars[idx].to_string())))
        }
        Value::Map(m) => {
            let key = match key {
                Value::Str(s) => s,
                _ => return Err(ChronError::new("Map key must be a string")),
            };
            m.iter()
                .find(|(k, _)| k == &*key)
                .map(|(_, v)| v.clone())
                .ok_or_else(|| ChronError::new(format!("No key {:?} in map", &*key)))
        }
        other => Err(ChronError::new(format!(
            "Cannot index {}",
            type_name(&other)
        ))),
    }
}

fn whole(key: &Value, kind: &str) -> ChronResult<i64> {
    match key {
        Value::Num(n) => as_whole(*n).ok_or_else(|| {
            ChronError::new(format!("{} index must be a whole number", kind))
        }),
        _ => Err(ChronError::new(format!(
            "{} index must be a whole number",
            kind
        ))),
    }
}

/// Python-style negative index normalisation; result may equal `len`
/// (callers perform the bounds check).
fn normalize(index: i64, len: usize) -> usize {
    if index < 0 {
        (index + len as i64).max(0) as usize
    } else {
        index as usize
    }
}

/// Materialize a `for-in` iterable into a concrete item list.
pub(crate) fn iter_items(v: Value) -> ChronResult<Vec<Value>> {
    match v {
        Value::List(xs) => Ok(xs.to_vec()),
        Value::Str(s) => Ok(s
            .chars()
            .map(|c| Value::Str(Rc::from(c.to_string())))
            .collect()),
        Value::Map(m) => Ok(m
            .iter()
            .map(|(k, _)| Value::Str(Rc::from(k.clone())))
            .collect()),
        Value::Builder(b) => Ok(b.borrow().clone()),
        other => Err(ChronError::new(format!(
            "for-in needs a list, string, map or builder; got {}",
            type_name(&other)
        ))),
    }
}

/// `len(...)` semantics shared with the builtin.
pub(crate) fn len_value(v: Value) -> ChronResult<Value> {
    let n = match &v {
        Value::List(xs) => xs.len(),
        Value::Str(s) => s.chars().count(),
        Value::Map(m) => m.len(),
        Value::Builder(b) => b.borrow().len(),
        other => {
            return Err(ChronError::new(format!(
                "len() expects list, string, map or builder; got {}",
                type_name(other)
            )))
        }
    };
    Ok(Value::Num(n as f64))
}
