//! Built-in functions for Chronicle (the Rust bootstrap runtime).

use std::io::{self, BufRead, Write};
use std::rc::Rc;

use crate::errors::{ChronError, ChronResult};
use crate::interp::Interpreter;
use crate::value::{
    as_whole, format_value, is_truthy, type_name, values_equal, Env, Value,
};

// ---------------------------------------------------------------------------
// Argument helpers
// ---------------------------------------------------------------------------

fn exact(name: &str, args: &[Value], n: usize) -> ChronResult<()> {
    if args.len() != n {
        Err(ChronError::new(format!(
            "{}() expects {} argument(s), got {}",
            name,
            n,
            args.len()
        )))
    } else {
        Ok(())
    }
}

fn between(name: &str, args: &[Value], lo: usize, hi: usize) -> ChronResult<()> {
    if args.len() < lo || args.len() > hi {
        Err(ChronError::new(format!(
            "{}() expects {} to {} arguments, got {}",
            name,
            lo,
            hi,
            args.len()
        )))
    } else {
        Ok(())
    }
}

fn int_arg(name: &str, value: &Value, position: usize) -> ChronResult<i64> {
    let bad = || {
        ChronError::new(format!(
            "{}() argument {} must be a whole number, got {}",
            name,
            position,
            type_name(value)
        ))
    };
    match value {
        Value::Num(n) => as_whole(*n).ok_or_else(bad),
        _ => Err(bad()),
    }
}

fn list_arg<'a>(name: &str, value: &'a Value, position: usize) -> ChronResult<&'a Rc<Vec<Value>>> {
    match value {
        Value::List(xs) => Ok(xs),
        _ => Err(ChronError::new(format!(
            "{}() argument {} must be a list, got {}",
            name,
            position,
            type_name(value)
        ))),
    }
}

fn str_arg(name: &str, value: &Value, position: usize) -> ChronResult<Rc<str>> {
    match value {
        Value::Str(s) => Ok(s.clone()),
        _ => Err(ChronError::new(format!(
            "{}() argument {} must be a string, got {}",
            name,
            position,
            type_name(value)
        ))),
    }
}

fn s(value: impl Into<String>) -> Value {
    Value::Str(Rc::from(value.into()))
}

/// Python-style slice normalisation (negative indices + clamping) for a length.
fn py_slice(len: usize, start: Option<i64>, end: Option<i64>) -> (usize, usize) {
    let norm = |idx: i64| -> i64 {
        let mut i = idx;
        if i < 0 {
            i += len as i64;
        }
        i.clamp(0, len as i64)
    };
    let a = norm(start.unwrap_or(0)) as usize;
    let b = norm(end.unwrap_or(len as i64)) as usize;
    // Python does not swap reversed bounds: a slice with start >= end is empty.
    (a, b)
}

// ---------------------------------------------------------------------------
// Collections
// ---------------------------------------------------------------------------

fn b_len(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("len", args, 1)?;
    let n = match &args[0] {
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

fn b_range(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    between("range", args, 1, 3)?;
    let ints: Vec<i64> = args
        .iter()
        .enumerate()
        .map(|(i, v)| int_arg("range", v, i + 1))
        .collect::<ChronResult<_>>()?;
    let (start, stop, step) = match ints.len() {
        1 => (0, ints[0], 1),
        2 => (ints[0], ints[1], 1),
        _ => (ints[0], ints[1], ints[2]),
    };
    if step == 0 {
        return Err(ChronError::new("range() step cannot be zero"));
    }
    let mut out = Vec::new();
    let mut i = start;
    if step > 0 {
        while i < stop {
            out.push(Value::Num(i as f64));
            i += step;
        }
    } else {
        while i > stop {
            out.push(Value::Num(i as f64));
            i += step;
        }
    }
    Ok(Value::List(Rc::new(out)))
}

fn b_append(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("append", args, 2)?;
    let xs = list_arg("append", &args[0], 1)?;
    let mut out = (**xs).clone();
    out.push(args[1].clone());
    Ok(Value::List(Rc::new(out)))
}

fn b_prepend(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("prepend", args, 2)?;
    let xs = list_arg("prepend", &args[0], 1)?;
    let mut out = Vec::with_capacity(xs.len() + 1);
    out.push(args[1].clone());
    out.extend(xs.iter().cloned());
    Ok(Value::List(Rc::new(out)))
}

fn b_concat(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("concat", args, 2)?;
    let a = list_arg("concat", &args[0], 1)?;
    let b = list_arg("concat", &args[1], 2)?;
    let mut out = (**a).clone();
    out.extend(b.iter().cloned());
    Ok(Value::List(Rc::new(out)))
}

fn b_slice(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    between("slice", args, 2, 3)?;
    let start = int_arg("slice", &args[1], 2)?;
    let end = match args.get(2) {
        Some(Value::Null) | None => None,
        Some(v) => Some(int_arg("slice", v, 3)?),
    };
    match &args[0] {
        Value::List(xs) => {
            let (a, b) = py_slice(xs.len(), Some(start), end);
            if a >= b {
                return Ok(Value::List(Rc::new(Vec::new())));
            }
            Ok(Value::List(Rc::new(xs[a..b].to_vec())))
        }
        Value::Str(text) => {
            let chars: Vec<char> = text.chars().collect();
            let (a, b) = py_slice(chars.len(), Some(start), end);
            if a >= b {
                return Ok(s(String::new()));
            }
            Ok(s(chars[a..b].iter().collect::<String>()))
        }
        other => Err(ChronError::new(format!(
            "slice() expects list or string, got {}",
            type_name(other)
        ))),
    }
}

fn b_reverse(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("reverse", args, 1)?;
    match &args[0] {
        Value::List(xs) => {
            let mut out = (**xs).clone();
            out.reverse();
            Ok(Value::List(Rc::new(out)))
        }
        Value::Str(text) => Ok(s(text.chars().rev().collect::<String>())),
        other => Err(ChronError::new(format!(
            "reverse() expects list or string, got {}",
            type_name(other)
        ))),
    }
}

fn b_sort(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("sort", args, 1)?;
    let xs = list_arg("sort", &args[0], 1)?;
    let mut out = (**xs).clone();
    let all_num = out.iter().all(|v| matches!(v, Value::Num(_)));
    let all_str = out.iter().all(|v| matches!(v, Value::Str(_)));
    if all_num {
        out.sort_by(|a, b| {
            let x = if let Value::Num(n) = a { *n } else { 0.0 };
            let y = if let Value::Num(n) = b { *n } else { 0.0 };
            x.total_cmp(&y)
        });
    } else if all_str {
        out.sort_by(|a, b| {
            let x = if let Value::Str(s) = a { s } else { unreachable!() };
            let y = if let Value::Str(s) = b { s } else { unreachable!() };
            x.cmp(y)
        });
    } else {
        return Err(ChronError::new(
            "sort() needs a list of comparable numbers or strings of one type",
        ));
    }
    Ok(Value::List(Rc::new(out)))
}

fn b_contains(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("contains", args, 2)?;
    let target = &args[1];
    let result = match &args[0] {
        Value::List(xs) => xs.iter().any(|x| values_equal(x, target)),
        Value::Builder(b) => b.borrow().iter().any(|x| values_equal(x, target)),
        Value::Str(s) => {
            let needle = str_arg("contains", target, 2)?;
            s.contains(&*needle)
        }
        Value::Map(m) => {
            let key = str_arg("contains", target, 2)?;
            m.iter().any(|(k, _)| k == &*key)
        }
        other => {
            return Err(ChronError::new(format!(
                "contains() expects list, string or map; got {}",
                type_name(other)
            )))
        }
    };
    Ok(Value::Bool(result))
}

// ---------------------------------------------------------------------------
// Maps
// ---------------------------------------------------------------------------

fn b_put(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("put", args, 3)?;
    let entries = match &args[0] {
        Value::Map(m) => m,
        other => {
            return Err(ChronError::new(format!(
                "put() expects a map, got {}",
                type_name(other)
            )))
        }
    };
    let key = str_arg("put", &args[1], 2)?.to_string();
    let mut out = (**entries).clone();
    if let Some(slot) = out.iter_mut().find(|(k, _)| *k == key) {
        slot.1 = args[2].clone();
    } else {
        out.push((key, args[2].clone()));
    }
    Ok(Value::Map(Rc::new(out)))
}

fn b_keys(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("keys", args, 1)?;
    let m = match &args[0] {
        Value::Map(m) => m,
        other => {
            return Err(ChronError::new(format!(
                "keys() expects a map, got {}",
                type_name(other)
            )))
        }
    };
    Ok(Value::List(Rc::new(
        m.iter().map(|(k, _)| s(k.clone())).collect(),
    )))
}

fn b_values(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("values", args, 1)?;
    let m = match &args[0] {
        Value::Map(m) => m,
        other => {
            return Err(ChronError::new(format!(
                "values() expects a map, got {}",
                type_name(other)
            )))
        }
    };
    Ok(Value::List(Rc::new(
        m.iter().map(|(_, v)| v.clone()).collect(),
    )))
}

fn b_get(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    between("get", args, 2, 3)?;
    let m = match &args[0] {
        Value::Map(m) => m,
        other => {
            return Err(ChronError::new(format!(
                "get() expects a map, got {}",
                type_name(other)
            )))
        }
    };
    let key = str_arg("get", &args[1], 2)?;
    if let Some((_, v)) = m.iter().find(|(k, _)| k == &*key) {
        Ok(v.clone())
    } else {
        Ok(args.get(2).cloned().unwrap_or(Value::Null))
    }
}

// ---------------------------------------------------------------------------
// Strings
// ---------------------------------------------------------------------------

fn b_join(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    between("join", args, 1, 2)?;
    let sep = match args.get(1) {
        Some(v) => str_arg("join", v, 2)?.to_string(),
        None => ", ".to_string(),
    };
    let items: Vec<Value> = match &args[0] {
        Value::List(xs) => (**xs).clone(),
        Value::Builder(b) => b.borrow().clone(),
        other => {
            return Err(ChronError::new(format!(
                "join() expects a list, got {}",
                type_name(other)
            )))
        }
    };
    let text = items
        .iter()
        .map(format_value)
        .collect::<Vec<_>>()
        .join(&sep);
    Ok(s(text))
}

fn b_split(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    between("split", args, 1, 2)?;
    let text = str_arg("split", &args[0], 1)?.to_string();
    let sep = match args.get(1) {
        Some(v) => str_arg("split", v, 2)?.to_string(),
        None => " ".to_string(),
    };
    let parts: Vec<Value> = if sep.is_empty() {
        text.chars().map(|c| s(c.to_string())).collect()
    } else {
        text.split(&sep).map(|p| s(p.to_string())).collect()
    };
    Ok(Value::List(Rc::new(parts)))
}

fn b_replace(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("replace", args, 3)?;
    let text = str_arg("replace", &args[0], 1)?;
    let old = str_arg("replace", &args[1], 2)?;
    let new = str_arg("replace", &args[2], 3)?;
    Ok(s(text.replace(&*old, &*new)))
}

fn b_upper(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("upper", args, 1)?;
    Ok(s(str_arg("upper", &args[0], 1)?.to_uppercase()))
}

fn b_lower(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("lower", args, 1)?;
    Ok(s(str_arg("lower", &args[0], 1)?.to_lowercase()))
}

fn b_trim(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("trim", args, 1)?;
    Ok(s(str_arg("trim", &args[0], 1)?.trim().to_string()))
}

fn b_starts_with(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("starts_with", args, 2)?;
    let text = str_arg("starts_with", &args[0], 1)?;
    let prefix = str_arg("starts_with", &args[1], 2)?;
    Ok(Value::Bool(text.starts_with(&*prefix)))
}

fn b_ends_with(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("ends_with", args, 2)?;
    let text = str_arg("ends_with", &args[0], 1)?;
    let suffix = str_arg("ends_with", &args[1], 2)?;
    Ok(Value::Bool(text.ends_with(&*suffix)))
}

fn b_ord(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("ord", args, 1)?;
    let text = str_arg("ord", &args[0], 1)?;
    let mut chars = text.chars();
    let c = chars.next().ok_or_else(|| ChronError::new("ord() expects a single-character string"))?;
    if chars.next().is_some() {
        return Err(ChronError::new("ord() expects a single-character string"));
    }
    Ok(Value::Num(c as u32 as f64))
}

fn b_chr(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("chr", args, 1)?;
    let code = int_arg("chr", &args[0], 1)?;
    let c = char::from_u32(code as u32)
        .ok_or_else(|| ChronError::new(format!("chr() invalid code point {}", code)))?;
    Ok(s(c.to_string()))
}

// ---------------------------------------------------------------------------
// Conversion / reflection
// ---------------------------------------------------------------------------

fn b_str(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("str", args, 1)?;
    Ok(s(format_value(&args[0])))
}

fn b_num(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("num", args, 1)?;
    match &args[0] {
        Value::Bool(b) => Ok(Value::Num(if *b { 1.0 } else { 0.0 })),
        Value::Num(n) => Ok(Value::Num(*n)),
        Value::Str(text) => {
            let trimmed = text.trim();
            if let Ok(i) = trimmed.parse::<i64>() {
                return Ok(Value::Num(i as f64));
            }
            trimmed
                .parse::<f64>()
                .map(Value::Num)
                .map_err(|_| ChronError::new(format!("num() cannot convert {:?} to a number", trimmed)))
        }
        other => Err(ChronError::new(format!(
            "num() cannot convert {} to a number",
            type_name(other)
        ))),
    }
}

fn b_type(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("type", args, 1)?;
    Ok(s(type_name(&args[0]).to_string()))
}

// ---------------------------------------------------------------------------
// Math
// ---------------------------------------------------------------------------

fn b_abs(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("abs", args, 1)?;
    let n = num_arg("abs", &args[0], 1)?;
    Ok(Value::Num(n.abs()))
}

fn b_floor(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("floor", args, 1)?;
    Ok(Value::Num(num_arg("floor", &args[0], 1)?.floor()))
}

fn b_ceil(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("ceil", args, 1)?;
    Ok(Value::Num(num_arg("ceil", &args[0], 1)?.ceil()))
}

fn b_round(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("round", args, 1)?;
    Ok(Value::Num(num_arg("round", &args[0], 1)?.round()))
}

fn b_sqrt(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("sqrt", args, 1)?;
    let n = num_arg("sqrt", &args[0], 1)?;
    if n < 0.0 {
        return Err(ChronError::new("sqrt() of a negative number"));
    }
    Ok(Value::Num(n.sqrt()))
}

fn b_pow(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("pow", args, 2)?;
    let a = num_arg("pow", &args[0], 1)?;
    let b = num_arg("pow", &args[1], 2)?;
    let result = a.powf(b);
    if !result.is_finite() {
        return Err(ChronError::new("pow() result is not representable"));
    }
    Ok(Value::Num(result))
}

fn num_arg(name: &str, value: &Value, position: usize) -> ChronResult<f64> {
    match value {
        Value::Num(n) => Ok(*n),
        _ => Err(ChronError::new(format!(
            "{}() argument {} must be a number, got {}",
            name,
            position,
            type_name(value)
        ))),
    }
}

fn numeric_items(args: &[Value]) -> ChronResult<Vec<f64>> {
    let items: &[Value] = if args.len() == 1 {
        if let Value::List(xs) = &args[0] {
            xs.as_slice()
        } else {
            args
        }
    } else {
        args
    };
    if items.is_empty() {
        return Err(ChronError::new("min()/max() of an empty sequence"));
    }
    items
        .iter()
        .map(|v| match v {
            Value::Num(n) => Ok(*n),
            _ => Err(ChronError::new(format!(
                "min()/max() expect numbers, got {}",
                type_name(v)
            ))),
        })
        .collect()
}

fn b_min(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    if args.is_empty() {
        return Err(ChronError::new("min() expects at least one argument"));
    }
    Ok(Value::Num(
        numeric_items(args)?
            .into_iter()
            .fold(f64::INFINITY, f64::min),
    ))
}

fn b_max(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    if args.is_empty() {
        return Err(ChronError::new("max() expects at least one argument"));
    }
    Ok(Value::Num(
        numeric_items(args)?
            .into_iter()
            .fold(f64::NEG_INFINITY, f64::max),
    ))
}

// ---------------------------------------------------------------------------
// Higher order
// ---------------------------------------------------------------------------

fn callable<'a>(name: &str, value: &'a Value) -> ChronResult<&'a Value> {
    match value {
        Value::Func(_) | Value::VmFunc(_) | Value::Native(_, _) => Ok(value),
        _ => Err(ChronError::new(format!(
            "{}() expects a function, got {}",
            name,
            type_name(value)
        ))),
    }
}

fn b_map(interp: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("map", args, 2)?;
    let xs = list_arg("map", &args[0], 1)?.clone();
    let f = callable("map", &args[1])?.clone();
    let mut out = Vec::with_capacity(xs.len());
    for item in xs.iter() {
        out.push(interp.call_value(f.clone(), vec![item.clone()])?);
    }
    Ok(Value::List(Rc::new(out)))
}

fn b_filter(interp: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("filter", args, 2)?;
    let xs = list_arg("filter", &args[0], 1)?.clone();
    let f = callable("filter", &args[1])?.clone();
    let mut out = Vec::new();
    for item in xs.iter() {
        let keep = interp.call_value(f.clone(), vec![item.clone()])?;
        if is_truthy(&keep) {
            out.push(item.clone());
        }
    }
    Ok(Value::List(Rc::new(out)))
}

fn b_reduce(interp: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    between("reduce", args, 2, 3)?;
    let xs = list_arg("reduce", &args[0], 1)?.clone();
    let f = callable("reduce", &args[1])?.clone();
    let (mut acc, start) = if args.len() == 3 {
        (args[2].clone(), 0)
    } else {
        if xs.is_empty() {
            return Err(ChronError::new(
                "reduce() of an empty list needs an initial value",
            ));
        }
        (xs[0].clone(), 1)
    };
    for item in xs[start..].iter() {
        acc = interp.call_value(f.clone(), vec![acc, item.clone()])?;
    }
    Ok(acc)
}

// ---------------------------------------------------------------------------
// Time
// ---------------------------------------------------------------------------

fn b_freeze(interp: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("freeze", args, 0)?;
    // In fast mode the indexed global bank is the live global timeline;
    // serialize it into the same Moment HashMap shape as the Env path.
    if let Some(globals) = &interp.vm_globals {
        let snapshot = globals.borrow().snapshot();
        return Ok(Value::Moment(Rc::new(snapshot)));
    }
    let snapshot = Env::snapshot(&interp.global);
    Ok(Value::Moment(Rc::new(snapshot)))
}

fn b_restore(interp: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("restore", args, 1)?;
    match &args[0] {
        Value::Moment(snapshot) => {
            if let Some(globals) = &interp.vm_globals {
                globals.borrow_mut().restore(snapshot);
            }
            // Keep the Env in sync as well (it remains the freeze/restore
            // source of truth in default mode and the global registry).
            Env::restore(&interp.global, (**snapshot).clone());
            Ok(Value::Null)
        }
        other => Err(ChronError::new(format!(
            "restore() expects a moment from freeze(), got {}",
            type_name(other)
        ))),
    }
}

// ---------------------------------------------------------------------------
// Builders
// ---------------------------------------------------------------------------

fn b_builder(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("builder", args, 0)?;
    Ok(Value::Builder(Rc::new(std::cell::RefCell::new(Vec::new()))))
}

fn b_push(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("push", args, 2)?;
    match &args[0] {
        Value::Builder(b) => {
            b.borrow_mut().push(args[1].clone());
            Ok(args[0].clone())
        }
        other => Err(ChronError::new(format!(
            "push() expects a builder, got {}",
            type_name(other)
        ))),
    }
}

fn b_items(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("items", args, 1)?;
    match &args[0] {
        Value::Builder(b) => Ok(Value::List(Rc::new(b.borrow().clone()))),
        other => Err(ChronError::new(format!(
            "items() expects a builder, got {}",
            type_name(other)
        ))),
    }
}

// ---------------------------------------------------------------------------
// Testing / IO / files
// ---------------------------------------------------------------------------

fn b_assert(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    between("assert", args, 1, 2)?;
    if !is_truthy(&args[0]) {
        let message = if args.len() == 2 {
            format_value(&args[1])
        } else {
            "condition was false".to_string()
        };
        return Err(ChronError::new(format!("Assertion failed: {}", message)));
    }
    Ok(Value::Null)
}

fn b_input(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    between("input", args, 0, 1)?;
    if let Some(prompt) = args.first() {
        print!("{}", format_value(prompt));
        let _ = io::stdout().flush();
    }
    let mut line = String::new();
    let stdin = io::stdin();
    let mut handle = stdin.lock();
    match handle.read_line(&mut line) {
        Ok(0) => Ok(s("")),
        Ok(_) => {
            if line.ends_with('\n') {
                line.pop();
            }
            if line.ends_with('\r') {
                line.pop();
            }
            Ok(s(line))
        }
        Err(_) => Ok(s("")),
    }
}

fn b_read_file(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("read_file", args, 1)?;
    let path = str_arg("read_file", &args[0], 1)?.to_string();
    std::fs::read_to_string(&path)
        .map(s)
        .map_err(|e| ChronError::new(format!("read_file({:?}) failed: {}", path, e)))
}

fn b_write_file(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("write_file", args, 2)?;
    let path = str_arg("write_file", &args[0], 1)?.to_string();
    let content = str_arg("write_file", &args[1], 2)?.to_string();
    std::fs::write(&path, content.as_bytes())
        .map(|_| Value::Null)
        .map_err(|e| ChronError::new(format!("write_file({:?}) failed: {}", path, e)))
}

/// Write raw bytes (a list of whole numbers 0..=255) to a file.
/// Used by the direct machine-code backend to emit PE/EXE files.
fn b_write_bytes(_: &mut Interpreter, args: &[Value]) -> ChronResult<Value> {
    exact("write_bytes", args, 2)?;
    let path = str_arg("write_bytes", &args[0], 1)?.to_string();
    let bytes = match &args[1] {
        Value::List(xs) => {
            let mut out = Vec::with_capacity(xs.len());
            for (i, v) in xs.iter().enumerate() {
                match v {
                    Value::Num(n)
                        if n.is_finite() && n.fract() == 0.0 && *n >= 0.0 && *n <= 255.0 =>
                    {
                        out.push(*n as u8)
                    }
                    _ => {
                        return Err(ChronError::new(format!(
                            "write_bytes() element {} must be a whole number 0..255",
                            i
                        )))
                    }
                }
            }
            out
        }
        _ => {
            return Err(ChronError::new(
                "write_bytes() argument 2 must be a list of bytes",
            ))
        }
    };
    std::fs::write(&path, bytes)
        .map(|_| Value::Null)
        .map_err(|e| ChronError::new(format!("write_bytes({:?}) failed: {}", path, e)))
}

// ---------------------------------------------------------------------------
// Registration
// ---------------------------------------------------------------------------

pub fn install(global: &Rc<Env>) {
    let reg = |name: &'static str, f: crate::value::BuiltinFn| {
        global.define(name, Value::Native(name, f));
    };

    reg("len", b_len);
    reg("range", b_range);
    reg("append", b_append);
    reg("prepend", b_prepend);
    reg("concat", b_concat);
    reg("slice", b_slice);
    reg("reverse", b_reverse);
    reg("sort", b_sort);
    reg("contains", b_contains);
    reg("put", b_put);
    reg("keys", b_keys);
    reg("values", b_values);
    reg("get", b_get);
    reg("join", b_join);
    reg("split", b_split);
    reg("replace", b_replace);
    reg("upper", b_upper);
    reg("lower", b_lower);
    reg("trim", b_trim);
    reg("starts_with", b_starts_with);
    reg("ends_with", b_ends_with);
    reg("ord", b_ord);
    reg("chr", b_chr);
    reg("str", b_str);
    reg("num", b_num);
    reg("type", b_type);
    reg("abs", b_abs);
    reg("floor", b_floor);
    reg("ceil", b_ceil);
    reg("round", b_round);
    reg("sqrt", b_sqrt);
    reg("pow", b_pow);
    reg("min", b_min);
    reg("max", b_max);
    reg("map", b_map);
    reg("filter", b_filter);
    reg("reduce", b_reduce);
    reg("freeze", b_freeze);
    reg("restore", b_restore);
    reg("builder", b_builder);
    reg("push", b_push);
    reg("items", b_items);
    reg("assert", b_assert);
    reg("input", b_input);
    reg("read_file", b_read_file);
    reg("write_file", b_write_file);
    reg("write_bytes", b_write_bytes);
}
