// ===========================================================================
// chronicle_rt.rs -- self-contained native runtime for compiled Chronicle.
//
// This file is concatenated (verbatim) in front of the generated Rust code.
// It is std-only and deliberately has no `fn main` and no module declarations,
// so the whole concatenation compiles as one ordinary binary crate.
//
// Semantics are ported from the bootstrap interpreter in src/value.rs,
// src/interp.rs and src/builtins.rs.
// ===========================================================================

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::rc::Rc;

// ---------------------------------------------------------------------------
// Values
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub enum Val {
    Null,
    Bool(bool),
    Num(f64),
    Str(Rc<str>),
    List(Rc<Vec<Val>>),
    /// Ordered key/value pairs (insertion order preserved).
    Map(Rc<Vec<(String, Val)>>),
    Builder(Rc<RefCell<Vec<Val>>>),
    Func(Rc<Func>),
    Native(&'static str),
    Moment(Rc<HashMap<String, Vec<Val>>>),
}

/// A user-defined function.  `code` is the generated Rust entry point; the
/// closure environment is captured when the function value is created.
pub struct Func {
    pub name: String,
    pub params: Vec<String>,
    pub closure: Rc<Env>,
    pub code: fn(Rc<Env>, Vec<Val>) -> Val,
}

/// A lexical scope.  Every name maps to a *chronicle* of assigned values.
pub struct Env {
    pub parent: Option<Rc<Env>>,
    pub records: RefCell<HashMap<String, Vec<Val>>>,
}

thread_local! {
    /// The global (root) environment, used by freeze()/restore() which are
    /// otherwise plain native functions and do not receive the current env.
    static RT_ROOT: RefCell<Option<Rc<Env>>> = const { RefCell::new(None) };
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

pub fn rt_die(msg: &str) -> ! {
    eprintln!("chronicle: {}", msg);
    std::process::exit(1);
}

// ---------------------------------------------------------------------------
// Environment / chronicles
// ---------------------------------------------------------------------------

impl Env {
    pub fn new(parent: Option<Rc<Env>>) -> Rc<Env> {
        Rc::new(Env {
            parent,
            records: RefCell::new(HashMap::new()),
        })
    }

    /// Create or replace a binding in THIS scope (single-entry chronicle).
    pub fn define(&self, name: &str, value: Val) {
        self.records
            .borrow_mut()
            .insert(name.to_string(), vec![value]);
    }

    pub fn get(&self, name: &str) -> Option<Val> {
        if let Some(chron) = self.records.borrow().get(name) {
            return Some(chron.last().cloned().unwrap_or(Val::Null));
        }
        if let Some(parent) = &self.parent {
            return parent.get(name);
        }
        None
    }

    pub fn chronicle(&self, name: &str) -> Option<Vec<Val>> {
        if let Some(chron) = self.records.borrow().get(name) {
            return Some(chron.clone());
        }
        if let Some(parent) = &self.parent {
            return parent.chronicle(name);
        }
        None
    }

    /// Append a revision in the owning scope; if the name is new, define it in
    /// `root` (the scope where the assignment was written).
    pub fn assign(root: &Rc<Env>, name: &str, value: Val) {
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

    pub fn rewind(root: &Rc<Env>, name: &str, amount: usize) -> Result<(), String> {
        let mut current: Rc<Env> = root.clone();
        loop {
            if current.records.borrow().contains_key(name) {
                let mut records = current.records.borrow_mut();
                let chron = records.get_mut(name).unwrap();
                let length = chron.len();
                if amount > length {
                    return Err(format!(
                        "Cannot rewind '{}' by {}: only {} recorded value(s)",
                        name, amount, length
                    ));
                }
                chron.truncate(length - amount);
                if chron.is_empty() {
                    records.remove(name);
                }
                return Ok(());
            }
            if let Some(parent) = current.parent.clone() {
                current = parent;
            } else {
                return Err(format!("Cannot rewind undefined variable '{}'", name));
            }
        }
    }

    pub fn snapshot(root: &Rc<Env>) -> HashMap<String, Vec<Val>> {
        root.records.borrow().clone()
    }

    pub fn restore(root: &Rc<Env>, snapshot: HashMap<String, Vec<Val>>) {
        *root.records.borrow_mut() = snapshot;
    }
}

// ----- Public env API used by generated code --------------------------------

pub fn rt_boot() -> Rc<Env> {
    let env = Env::new(None);
    RT_ROOT.with(|r| {
        *r.borrow_mut() = Some(env.clone());
    });
    env
}

pub fn rt_root() -> Rc<Env> {
    RT_ROOT.with(|r| {
        r.borrow()
            .as_ref()
            .expect("runtime booted")
            .clone()
    })
}

pub fn rt_child(parent: &Rc<Env>) -> Rc<Env> {
    Env::new(Some(parent.clone()))
}

pub fn rt_define(env: &Rc<Env>, name: &str, value: Val) {
    env.define(name, value);
}

pub fn rt_get(env: &Rc<Env>, name: &str) -> Val {
    match env.get(name) {
        Some(v) => v,
        None => rt_die(&format!("Undefined variable '{}'", name)),
    }
}

pub fn rt_set(env: &Rc<Env>, name: &str, value: Val) {
    Env::assign(env, name, value);
}

pub fn rt_history(env: &Rc<Env>, name: &str) -> Val {
    match env.chronicle(name) {
        Some(chron) => Val::List(Rc::new(chron)),
        None => rt_die(&format!("Undefined variable '{}'", name)),
    }
}

pub fn rt_at(env: &Rc<Env>, name: &str, offset: Val) -> Val {
    let chron = match env.chronicle(name) {
        Some(c) => c,
        None => rt_die(&format!("Undefined variable '{}'", name)),
    };
    let off = match offset {
        Val::Num(n) => match as_whole(n) {
            Some(i) => i,
            None => rt_die("History offset must be a whole number"),
        },
        _ => rt_die("History offset must be a whole number"),
    };
    if off < 0 {
        rt_die("History offset cannot be negative");
    }
    let length = chron.len();
    let off = off as usize;
    if off > length - 1 {
        rt_die(&format!(
            "Cannot read {}@{}: '{}' has {} recorded value(s); valid offsets are 0..{}",
            name,
            off,
            name,
            length,
            length - 1
        ));
    }
    chron[length - 1 - off].clone()
}

pub fn rt_rewind(env: &Rc<Env>, name: &str, amount: Val) {
    let amount = match amount {
        Val::Num(n) => match as_whole(n) {
            Some(i) => i,
            None => rt_die("'rewind ... by' needs a positive whole number"),
        },
        _ => rt_die("'rewind ... by' needs a positive whole number"),
    };
    if amount < 1 {
        rt_die("rewind amount must be at least 1");
    }
    if let Err(msg) = Env::rewind(env, name, amount as usize) {
        rt_die(&msg);
    }
}

// ---------------------------------------------------------------------------
// Type / truth / equality
// ---------------------------------------------------------------------------

pub fn type_name(value: &Val) -> &'static str {
    match value {
        Val::Null => "null",
        Val::Bool(_) => "boolean",
        Val::Num(_) => "number",
        Val::Str(_) => "string",
        Val::List(_) => "list",
        Val::Map(_) => "map",
        Val::Builder(_) => "builder",
        Val::Func(_) | Val::Native(_) => "function",
        Val::Moment(_) => "moment",
    }
}

pub fn rt_truthy(value: Val) -> bool {
    match value {
        Val::Null | Val::Bool(false) => false,
        Val::Bool(true) => true,
        Val::Num(n) => n != 0.0,
        Val::Str(s) => !s.is_empty(),
        Val::List(xs) => !xs.is_empty(),
        Val::Map(m) => !m.is_empty(),
        Val::Builder(b) => !b.borrow().is_empty(),
        _ => true,
    }
}

pub fn values_equal(a: &Val, b: &Val) -> bool {
    match (a, b) {
        (Val::Bool(x), Val::Bool(y)) => x == y,
        (Val::Num(x), Val::Num(y)) => x == y,
        (Val::Str(x), Val::Str(y)) => x == y,
        (Val::Null, Val::Null) => true,
        (Val::List(xs), Val::List(ys)) => {
            xs.len() == ys.len()
                && xs
                    .iter()
                    .zip(ys.iter())
                    .all(|(x, y)| values_equal(x, y))
        }
        (Val::Map(xs), Val::Map(ys)) => {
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
            match (a, b) {
                (Val::Func(x), Val::Func(y)) => Rc::ptr_eq(x, y),
                (Val::Moment(x), Val::Moment(y)) => Rc::ptr_eq(x, y),
                _ => false,
            }
        },
    }
}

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

fn format_list(items: &[Val]) -> String {
    let parts: Vec<String> = items.iter().map(|x| format_inner(x, true)).collect();
    format!("[{}]", parts.join(", "))
}

fn format_inner(value: &Val, inside: bool) -> String {
    match value {
        Val::Null => "null".to_string(),
        Val::Bool(true) => "true".to_string(),
        Val::Bool(false) => "false".to_string(),
        Val::Num(n) => format_number(*n),
        Val::Str(s) => {
            if inside {
                quote_string(s)
            } else {
                s.to_string()
            }
        }
        Val::List(xs) => format_list(xs),
        Val::Builder(b) => format_list(&b.borrow()),
        Val::Map(entries) => {
            let parts: Vec<String> = entries
                .iter()
                .map(|(k, v)| format!("{}: {}", quote_string(k), format_inner(v, true)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        Val::Func(f) => format!(
            "<func {}>",
            if f.name.is_empty() {
                "anonymous"
            } else {
                f.name.as_str()
            }
        ),
        Val::Native(name) => format!("<builtin {}>", name),
        Val::Moment(_) => "<moment>".to_string(),
    }
}

pub fn rt_fmt(value: &Val) -> String {
    format_inner(value, false)
}

pub fn rt_echo(args: Vec<Val>) {
    let parts: Vec<String> = args.iter().map(rt_fmt).collect();
    println!("{}", parts.join(" "));
}

/// Construct a string value (used by generated literals).
pub fn rt_s(s: &str) -> Val {
    Val::Str(Rc::from(s))
}

/// Construct a user-function value.
pub fn rt_fn(
    name: &str,
    params: Vec<&str>,
    closure: Rc<Env>,
    code: fn(Rc<Env>, Vec<Val>) -> Val,
) -> Val {
    Val::Func(Rc::new(Func {
        name: name.to_string(),
        params: params.iter().map(|s| s.to_string()).collect(),
        closure,
        code,
    }))
}

// ---------------------------------------------------------------------------
// Indexing and copy-on-write update
// ---------------------------------------------------------------------------

fn whole_index(key: &Val, kind: &str) -> i64 {
    match key {
        Val::Num(n) => match as_whole(*n) {
            Some(i) => i,
            None => rt_die(&format!("{} index must be a whole number", kind)),
        },
        _ => rt_die(&format!("{} index must be a whole number", kind)),
    }
}

fn normalize(index: i64, len: usize) -> usize {
    if index < 0 {
        (index + len as i64).max(0) as usize
    } else {
        index as usize
    }
}

pub fn rt_index_get(container: Val, key: Val) -> Val {
    match container {
        Val::List(xs) => {
            let i = whole_index(&key, "List");
            let idx = normalize(i, xs.len());
            if idx >= xs.len() {
                rt_die(&format!(
                    "List index {} out of range (length {})",
                    i,
                    xs.len()
                ));
            }
            xs[idx].clone()
        }
        Val::Builder(b) => {
            let items = b.borrow();
            let i = whole_index(&key, "Builder");
            let idx = normalize(i, items.len());
            if idx >= items.len() {
                rt_die(&format!(
                    "Builder index {} out of range (length {})",
                    i,
                    items.len()
                ));
            }
            items[idx].clone()
        }
        Val::Str(s) => {
            let chars: Vec<char> = s.chars().collect();
            let i = whole_index(&key, "String");
            let idx = normalize(i, chars.len());
            if idx >= chars.len() {
                rt_die(&format!("String index {} out of range", i));
            }
            Val::Str(Rc::from(chars[idx].to_string()))
        }
        Val::Map(m) => {
            let key = match key {
                Val::Str(s) => s,
                _ => rt_die("Map key must be a string"),
            };
            match m.iter().find(|(k, _)| k == &*key) {
                Some((_, v)) => v.clone(),
                None => rt_die(&format!("No key {:?} in map", &*key)),
            }
        }
        other => rt_die(&format!("Cannot index {}", type_name(&other))),
    }
}

pub fn rt_copy_with(container: Val, key: Val, value: Val) -> Val {
    match container {
        Val::List(xs) => {
            let i = whole_index(&key, "List");
            let mut out = (*xs).clone();
            let idx = normalize(i, out.len());
            if idx < out.len() {
                out[idx] = value;
                return Val::List(Rc::new(out));
            }
            if idx == out.len() {
                out.push(value);
                return Val::List(Rc::new(out));
            }
            rt_die(&format!(
                "List index {} out of range (length {})",
                i,
                xs.len()
            ));
        }
        Val::Map(entries) => {
            let key = match key {
                Val::Str(s) => s.to_string(),
                _ => rt_die("Map key must be a string"),
            };
            let mut out = (*entries).clone();
            if let Some(slot) = out.iter_mut().find(|(k, _)| *k == key) {
                slot.1 = value;
            } else {
                out.push((key, value));
            }
            Val::Map(Rc::new(out))
        }
        Val::Str(_) => rt_die("Strings are immutable; build a new string instead"),
        other => rt_die(&format!(
            "Cannot assign an index into {}",
            type_name(&other)
        )),
    }
}

/// Evaluate a map key expression value into a String.
pub fn rt_map_key(v: Val) -> String {
    match v {
        Val::Str(s) => s.to_string(),
        _ => rt_die("Map keys must be strings"),
    }
}

/// Convert a for-in iterable into the concrete sequence of values.
pub fn rt_to_iter(value: Val) -> Vec<Val> {
    match value {
        Val::List(xs) => (*xs).clone(),
        Val::Str(s) => s
            .chars()
            .map(|c| Val::Str(Rc::from(c.to_string())))
            .collect(),
        Val::Map(m) => m
            .iter()
            .map(|(k, _)| Val::Str(Rc::from(k.as_str())))
            .collect(),
        Val::Builder(b) => b.borrow().clone(),
        other => rt_die(&format!(
            "for-in needs a list, string, map or builder; got {}",
            type_name(&other)
        )),
    }
}

// ---------------------------------------------------------------------------
// Operators
// ---------------------------------------------------------------------------

fn numbers(op: &str, left: &Val, right: &Val) -> (f64, f64) {
    match (left, right) {
        (Val::Num(a), Val::Num(b)) => (*a, *b),
        _ => rt_die(&format!(
            "Cannot use '{}' on {} and {}",
            op,
            type_name(left),
            type_name(right)
        )),
    }
}

fn membership(value: Val, container: Val) -> bool {
    match container {
        Val::List(xs) => xs.iter().any(|x| values_equal(x, &value)),
        Val::Builder(b) => b.borrow().iter().any(|x| values_equal(x, &value)),
        Val::Str(s) => {
            let needle = match value {
                Val::Str(n) => n,
                _ => rt_die("'in' for strings needs a string needle"),
            };
            s.contains(&*needle)
        }
        Val::Map(m) => {
            let key = match value {
                Val::Str(k) => k,
                _ => rt_die("Map membership needs a string key"),
            };
            m.iter().any(|(k, _)| k == &*key)
        }
        other => rt_die(&format!(
            "'in' needs a list, string or map; got {}",
            type_name(&other)
        )),
    }
}

pub fn rt_neg(v: Val) -> Val {
    match v {
        Val::Num(n) => Val::Num(-n),
        _ => rt_die(&format!("Unary '-' needs a number, got {}", type_name(&v))),
    }
}

pub fn rt_binop(op: &str, left: Val, right: Val) -> Val {
    match op {
        "+" => {
            if let (Val::Num(a), Val::Num(b)) = (&left, &right) {
                return Val::Num(a + b);
            }
            if let (Val::Str(a), Val::Str(b)) = (&left, &right) {
                return Val::Str(Rc::from(format!("{}{}", a, b)));
            }
            if let (Val::List(a), Val::List(b)) = (&left, &right) {
                let mut out = (**a).clone();
                out.extend(b.iter().cloned());
                return Val::List(Rc::new(out));
            }
            rt_die(&format!(
                "Cannot add {} and {}",
                type_name(&left),
                type_name(&right)
            ));
        }
        "-" => {
            let (a, b) = numbers("-", &left, &right);
            Val::Num(a - b)
        }
        "*" => {
            if let (Val::Num(a), Val::Num(b)) = (&left, &right) {
                return Val::Num(a * b);
            }
            if let (Val::Str(s), Val::Num(n)) = (&left, &right) {
                if let Some(count) = as_whole(*n) {
                    if count >= 0 {
                        return Val::Str(Rc::from(s.repeat(count as usize)));
                    }
                }
            }
            if let (Val::Num(n), Val::Str(s)) = (&left, &right) {
                if let Some(count) = as_whole(*n) {
                    if count >= 0 {
                        return Val::Str(Rc::from(s.repeat(count as usize)));
                    }
                }
            }
            rt_die(&format!(
                "Cannot multiply {} by {}",
                type_name(&left),
                type_name(&right)
            ));
        }
        "/" => {
            let (a, b) = numbers("/", &left, &right);
            if b == 0.0 {
                rt_die("Division by zero");
            }
            Val::Num(a / b)
        }
        "%" => {
            let (a, b) = numbers("%", &left, &right);
            if b == 0.0 {
                rt_die("Modulo by zero");
            }
            Val::Num(a % b)
        }
        "==" => Val::Bool(values_equal(&left, &right)),
        "!=" => Val::Bool(!values_equal(&left, &right)),
        "<" | ">" | "<=" | ">=" => {
            let ordering = if let (Val::Num(a), Val::Num(b)) = (&left, &right) {
                a.partial_cmp(b)
            } else if let (Val::Str(a), Val::Str(b)) = (&left, &right) {
                Some(a.cmp(b))
            } else {
                rt_die(&format!(
                    "Cannot compare {} and {}",
                    type_name(&left),
                    type_name(&right)
                ));
            };
            let ord = ordering.unwrap_or(std::cmp::Ordering::Equal);
            let result = match op {
                "<" => ord == std::cmp::Ordering::Less,
                ">" => ord == std::cmp::Ordering::Greater,
                "<=" => ord != std::cmp::Ordering::Greater,
                ">=" => ord != std::cmp::Ordering::Less,
                _ => unreachable!(),
            };
            Val::Bool(result)
        }
        "in" => Val::Bool(membership(left, right)),
        other => rt_die(&format!("Unknown operator '{}'", other)),
    }
}

// ---------------------------------------------------------------------------
// Calls
// ---------------------------------------------------------------------------

pub fn rt_call(callee: Val, args: Vec<Val>) -> Val {
    match callee {
        Val::Func(f) => {
            if args.len() != f.params.len() {
                rt_die(&format!(
                    "{}() expects {} argument(s), got {}",
                    if f.name.is_empty() { "function" } else { f.name.as_str() },
                    f.params.len(),
                    args.len()
                ));
            }
            let call_env = Env::new(Some(f.closure.clone()));
            for (param, arg) in f.params.iter().zip(args.into_iter()) {
                call_env.define(param.as_str(), arg);
            }
            (f.code)(call_env, Vec::new())
        }
        Val::Native(name) => rt_native(name, args),
        other => rt_die(&format!("Cannot call {} as a function", type_name(&other))),
    }
}

// ---------------------------------------------------------------------------
// Argument helpers for builtins
// ---------------------------------------------------------------------------

fn exact(name: &str, args: &[Val], n: usize) {
    if args.len() != n {
        rt_die(&format!(
            "{}() expects {} argument(s), got {}",
            name,
            n,
            args.len()
        ));
    }
}

fn between(name: &str, args: &[Val], lo: usize, hi: usize) {
    if args.len() < lo || args.len() > hi {
        rt_die(&format!(
            "{}() expects {} to {} arguments, got {}",
            name,
            lo,
            hi,
            args.len()
        ));
    }
}

fn need_num(v: &Val, name: &str, pos: usize) -> f64 {
    match v {
        Val::Num(n) => *n,
        _ => rt_die(&format!(
            "{}() argument {} must be a number, got {}",
            name,
            pos,
            type_name(v)
        )),
    }
}

fn need_int(v: &Val, name: &str, pos: usize) -> i64 {
    match v {
        Val::Num(n) => match as_whole(*n) {
            Some(i) => i,
            None => rt_die(&format!(
                "{}() argument {} must be a whole number, got {}",
                name,
                pos,
                type_name(v)
            )),
        },
        _ => rt_die(&format!(
            "{}() argument {} must be a whole number, got {}",
            name,
            pos,
            type_name(v)
        )),
    }
}

fn need_str(v: &Val, name: &str, pos: usize) -> String {
    match v {
        Val::Str(s) => s.to_string(),
        _ => rt_die(&format!(
            "{}() argument {} must be a string, got {}",
            name,
            pos,
            type_name(v)
        )),
    }
}

fn need_list<'a>(v: &'a Val, name: &str, pos: usize) -> &'a Rc<Vec<Val>> {
    match v {
        Val::List(xs) => xs,
        _ => rt_die(&format!(
            "{}() argument {} must be a list, got {}",
            name,
            pos,
            type_name(v)
        )),
    }
}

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
    (a, b)
}

// ---------------------------------------------------------------------------
// Builtins
// ---------------------------------------------------------------------------

fn bi_join(args: &[Val]) -> Val {
    between("join", args, 1, 2);
    let sep = match args.get(1) {
        Some(v) => need_str(v, "join", 2),
        None => ", ".to_string(),
    };
    let items: Vec<Val> = match &args[0] {
        Val::List(xs) => (**xs).clone(),
        Val::Builder(b) => b.borrow().clone(),
        other => rt_die(&format!("join() expects a list, got {}", type_name(other))),
    };
    let text = items
        .iter()
        .map(|v| format_inner(v, false))
        .collect::<Vec<_>>()
        .join(&sep);
    Val::Str(Rc::from(text))
}

fn bi_minmax(args: &[Val], want_min: bool) -> Val {
    if args.is_empty() {
        rt_die(if want_min {
            "min() expects at least one argument"
        } else {
            "max() expects at least one argument"
        });
    }
    let vals: &[Val] = if args.len() == 1 {
        if let Val::List(xs) = &args[0] {
            xs.as_slice()
        } else {
            args
        }
    } else {
        args
    };
    if vals.is_empty() {
        rt_die("min()/max() of an empty sequence");
    }
    let mut best = need_num(&vals[0], if want_min { "min" } else { "max" }, 1);
    for v in &vals[1..] {
        let x = need_num(v, if want_min { "min" } else { "max" }, 1);
        if want_min {
            if x < best {
                best = x;
            }
        } else if x > best {
            best = x;
        }
    }
    Val::Num(best)
}

fn bi_map(args: &[Val]) -> Val {
    exact("map", args, 2);
    let xs = need_list(&args[0], "map", 1).clone();
    let f = args[1].clone();
    let mut out = Vec::with_capacity(xs.len());
    for item in xs.iter() {
        out.push(rt_call(f.clone(), vec![item.clone()]));
    }
    Val::List(Rc::new(out))
}

fn bi_filter(args: &[Val]) -> Val {
    exact("filter", args, 2);
    let xs = need_list(&args[0], "filter", 1).clone();
    let f = args[1].clone();
    let mut out = Vec::new();
    for item in xs.iter() {
        let keep = rt_call(f.clone(), vec![item.clone()]);
        if rt_truthy(keep) {
            out.push(item.clone());
        }
    }
    Val::List(Rc::new(out))
}

fn bi_reduce(args: &[Val]) -> Val {
    between("reduce", args, 2, 3);
    let xs = need_list(&args[0], "reduce", 1).clone();
    let f = args[1].clone();
    let (mut acc, start) = if args.len() == 3 {
        (args[2].clone(), 0)
    } else {
        if xs.is_empty() {
            rt_die("reduce() of an empty list needs an initial value");
        }
        (xs[0].clone(), 1)
    };
    for item in xs[start..].iter() {
        acc = rt_call(f.clone(), vec![acc, item.clone()]);
    }
    acc
}

pub fn rt_native(name: &str, args: Vec<Val>) -> Val {
    let a = &args;
    match name {
        // ----- Time -----
        "freeze" => {
            exact("freeze", a, 0);
            let root = rt_root();
            Val::Moment(Rc::new(Env::snapshot(&root)))
        }
        "restore" => {
            exact("restore", a, 1);
            match &a[0] {
                Val::Moment(snap) => {
                    let root = rt_root();
                    Env::restore(&root, (**snap).clone());
                    Val::Null
                }
                other => rt_die(&format!(
                    "restore() expects a moment from freeze(), got {}",
                    type_name(other)
                )),
            }
        }

        // ----- Builders -----
        "builder" => {
            exact("builder", a, 0);
            Val::Builder(Rc::new(RefCell::new(Vec::new())))
        }
        "push" => {
            exact("push", a, 2);
            match &a[0] {
                Val::Builder(b) => {
                    b.borrow_mut().push(a[1].clone());
                    a[0].clone()
                }
                other => rt_die(&format!("push() expects a builder, got {}", type_name(other))),
            }
        }
        "items" => {
            exact("items", a, 1);
            match &a[0] {
                Val::Builder(b) => Val::List(Rc::new(b.borrow().clone())),
                other => rt_die(&format!("items() expects a builder, got {}", type_name(other))),
            }
        }

        // ----- IO / testing -----
        "input" => {
            between("input", a, 0, 1);
            if let Some(prompt) = a.first() {
                print!("{}", format_inner(prompt, false));
                let _ = std::io::stdout().flush();
            }
            let mut line = String::new();
            let stdin = std::io::stdin();
            let mut handle = stdin.lock();
            match handle.read_line(&mut line) {
                Ok(0) => Val::Str(Rc::from("")),
                Ok(_) => {
                    if line.ends_with('\n') {
                        line.pop();
                    }
                    if line.ends_with('\r') {
                        line.pop();
                    }
                    Val::Str(Rc::from(line))
                }
                Err(_) => Val::Str(Rc::from("")),
            }
        }
        "read_file" => {
            exact("read_file", a, 1);
            let path = need_str(&a[0], "read_file", 1);
            match std::fs::read_to_string(&path) {
                Ok(text) => Val::Str(Rc::from(text)),
                Err(e) => rt_die(&format!("read_file({:?}) failed: {}", path, e)),
            }
        }
        "write_file" => {
            exact("write_file", a, 2);
            let path = need_str(&a[0], "write_file", 1);
            let content = need_str(&a[1], "write_file", 2);
            match std::fs::write(&path, content.as_bytes()) {
                Ok(()) => Val::Null,
                Err(e) => rt_die(&format!("write_file({:?}) failed: {}", path, e)),
            }
        }
        "assert" => {
            between("assert", a, 1, 2);
            if !rt_truthy(a[0].clone()) {
                let message = if a.len() == 2 {
                    format_inner(&a[1], false)
                } else {
                    "condition was false".to_string()
                };
                rt_die(&format!("Assertion failed: {}", message));
            }
            Val::Null
        }

        // ----- Collections -----
        "len" => {
            exact("len", a, 1);
            let n = match &a[0] {
                Val::List(xs) => xs.len(),
                Val::Str(s) => s.chars().count(),
                Val::Map(m) => m.len(),
                Val::Builder(b) => b.borrow().len(),
                other => rt_die(&format!(
                    "len() expects list, string, map or builder; got {}",
                    type_name(other)
                )),
            };
            Val::Num(n as f64)
        }
        "range" => {
            between("range", a, 1, 3);
            let ints: Vec<i64> = a
                .iter()
                .enumerate()
                .map(|(i, v)| need_int(v, "range", i + 1))
                .collect();
            let (start, stop, step) = match ints.len() {
                1 => (0, ints[0], 1),
                2 => (ints[0], ints[1], 1),
                _ => (ints[0], ints[1], ints[2]),
            };
            if step == 0 {
                rt_die("range() step cannot be zero");
            }
            let mut out = Vec::new();
            let mut i = start;
            if step > 0 {
                while i < stop {
                    out.push(Val::Num(i as f64));
                    i += step;
                }
            } else {
                while i > stop {
                    out.push(Val::Num(i as f64));
                    i += step;
                }
            }
            Val::List(Rc::new(out))
        }
        "append" => {
            exact("append", a, 2);
            let xs = need_list(&a[0], "append", 1);
            let mut out = (**xs).clone();
            out.push(a[1].clone());
            Val::List(Rc::new(out))
        }
        "prepend" => {
            exact("prepend", a, 2);
            let xs = need_list(&a[0], "prepend", 1);
            let mut out = Vec::with_capacity(xs.len() + 1);
            out.push(a[1].clone());
            out.extend(xs.iter().cloned());
            Val::List(Rc::new(out))
        }
        "concat" => {
            exact("concat", a, 2);
            let x = need_list(&a[0], "concat", 1);
            let y = need_list(&a[1], "concat", 2);
            let mut out = (**x).clone();
            out.extend(y.iter().cloned());
            Val::List(Rc::new(out))
        }
        "slice" => {
            between("slice", a, 2, 3);
            let start = need_int(&a[1], "slice", 2);
            let end = match a.get(2) {
                Some(Val::Null) | None => None,
                Some(v) => Some(need_int(v, "slice", 3)),
            };
            match &a[0] {
                Val::List(xs) => {
                    let (lo, hi) = py_slice(xs.len(), Some(start), end);
                    if lo >= hi {
                        return Val::List(Rc::new(Vec::new()));
                    }
                    Val::List(Rc::new(xs[lo..hi].to_vec()))
                }
                Val::Str(text) => {
                    let chars: Vec<char> = text.chars().collect();
                    let (lo, hi) = py_slice(chars.len(), Some(start), end);
                    if lo >= hi {
                        return rt_s("");
                    }
                    rt_s(&chars[lo..hi].iter().collect::<String>())
                }
                other => rt_die(&format!(
                    "slice() expects list or string, got {}",
                    type_name(other)
                )),
            }
        }
        "reverse" => {
            exact("reverse", a, 1);
            match &a[0] {
                Val::List(xs) => {
                    let mut out = (**xs).clone();
                    out.reverse();
                    Val::List(Rc::new(out))
                }
                Val::Str(text) => rt_s(&text.chars().rev().collect::<String>()),
                other => rt_die(&format!(
                    "reverse() expects list or string, got {}",
                    type_name(other)
                )),
            }
        }
        "sort" => {
            exact("sort", a, 1);
            let xs = need_list(&a[0], "sort", 1);
            let mut out = (**xs).clone();
            let all_num = out.iter().all(|v| matches!(v, Val::Num(_)));
            let all_str = out.iter().all(|v| matches!(v, Val::Str(_)));
            if all_num {
                out.sort_by(|x, y| {
                    let a = if let Val::Num(n) = x { *n } else { 0.0 };
                    let b = if let Val::Num(n) = y { *n } else { 0.0 };
                    a.total_cmp(&b)
                });
            } else if all_str {
                out.sort_by(|x, y| {
                    let a = if let Val::Str(s) = x { s } else { unreachable!() };
                    let b = if let Val::Str(s) = y { s } else { unreachable!() };
                    a.cmp(b)
                });
            } else {
                rt_die("sort() needs a list of comparable numbers or strings of one type");
            }
            Val::List(Rc::new(out))
        }
        "contains" => {
            exact("contains", a, 2);
            let target = &a[1];
            let result = match &a[0] {
                Val::List(xs) => xs.iter().any(|x| values_equal(x, target)),
                Val::Builder(b) => b.borrow().iter().any(|x| values_equal(x, target)),
                Val::Str(s) => {
                    let needle = need_str(target, "contains", 2);
                    s.contains(&needle)
                }
                Val::Map(m) => {
                    let key = need_str(target, "contains", 2);
                    m.iter().any(|(k, _)| k == &key)
                }
                other => rt_die(&format!(
                    "contains() expects list, string or map; got {}",
                    type_name(other)
                )),
            };
            Val::Bool(result)
        }

        // ----- Maps -----
        "put" => {
            exact("put", a, 3);
            let entries = match &a[0] {
                Val::Map(m) => m,
                other => rt_die(&format!("put() expects a map, got {}", type_name(other))),
            };
            let key = need_str(&a[1], "put", 2);
            let mut out = (**entries).clone();
            if let Some(slot) = out.iter_mut().find(|(k, _)| *k == key) {
                slot.1 = a[2].clone();
            } else {
                out.push((key, a[2].clone()));
            }
            Val::Map(Rc::new(out))
        }
        "keys" => {
            exact("keys", a, 1);
            let m = match &a[0] {
                Val::Map(m) => m,
                other => rt_die(&format!("keys() expects a map, got {}", type_name(other))),
            };
            Val::List(Rc::new(
                m.iter().map(|(k, _)| rt_s(k)).collect(),
            ))
        }
        "values" => {
            exact("values", a, 1);
            let m = match &a[0] {
                Val::Map(m) => m,
                other => rt_die(&format!("values() expects a map, got {}", type_name(other))),
            };
            Val::List(Rc::new(m.iter().map(|(_, v)| v.clone()).collect()))
        }
        "get" => {
            between("get", a, 2, 3);
            let m = match &a[0] {
                Val::Map(m) => m,
                other => rt_die(&format!("get() expects a map, got {}", type_name(other))),
            };
            let key = need_str(&a[1], "get", 2);
            if let Some((_, v)) = m.iter().find(|(k, _)| k == &key) {
                v.clone()
            } else {
                a.get(2).cloned().unwrap_or(Val::Null)
            }
        }

        // ----- Strings -----
        "join" => bi_join(a),
        "split" => {
            between("split", a, 1, 2);
            let text = need_str(&a[0], "split", 1);
            let sep = match a.get(1) {
                Some(v) => need_str(v, "split", 2),
                None => " ".to_string(),
            };
            let parts: Vec<Val> = if sep.is_empty() {
                text.chars().map(|c| rt_s(&c.to_string())).collect()
            } else {
                text.split(&sep).map(|p| rt_s(p)).collect()
            };
            Val::List(Rc::new(parts))
        }
        "replace" => {
            exact("replace", a, 3);
            let text = need_str(&a[0], "replace", 1);
            let old = need_str(&a[1], "replace", 2);
            let new = need_str(&a[2], "replace", 3);
            rt_s(&text.replace(&old, &new))
        }
        "upper" => {
            exact("upper", a, 1);
            rt_s(&need_str(&a[0], "upper", 1).to_uppercase())
        }
        "lower" => {
            exact("lower", a, 1);
            rt_s(&need_str(&a[0], "lower", 1).to_lowercase())
        }
        "trim" => {
            exact("trim", a, 1);
            rt_s(need_str(&a[0], "trim", 1).trim())
        }
        "starts_with" => {
            exact("starts_with", a, 2);
            let text = need_str(&a[0], "starts_with", 1);
            let prefix = need_str(&a[1], "starts_with", 2);
            Val::Bool(text.starts_with(&prefix))
        }
        "ends_with" => {
            exact("ends_with", a, 2);
            let text = need_str(&a[0], "ends_with", 1);
            let suffix = need_str(&a[1], "ends_with", 2);
            Val::Bool(text.ends_with(&suffix))
        }
        "ord" => {
            exact("ord", a, 1);
            let text = need_str(&a[0], "ord", 1);
            let mut chars = text.chars();
            let c = match chars.next() {
                Some(c) => c,
                None => rt_die("ord() expects a single-character string"),
            };
            if chars.next().is_some() {
                rt_die("ord() expects a single-character string");
            }
            Val::Num(c as u32 as f64)
        }
        "chr" => {
            exact("chr", a, 1);
            let code = need_int(&a[0], "chr", 1);
            match char::from_u32(code as u32) {
                Some(c) => rt_s(&c.to_string()),
                None => rt_die(&format!("chr() invalid code point {}", code)),
            }
        }

        // ----- Conversion / reflection -----
        "str" => {
            exact("str", a, 1);
            rt_s(&format_inner(&a[0], false))
        }
        "num" => {
            exact("num", a, 1);
            match &a[0] {
                Val::Bool(b) => Val::Num(if *b { 1.0 } else { 0.0 }),
                Val::Num(n) => Val::Num(*n),
                Val::Str(text) => {
                    let trimmed = text.trim();
                    if let Ok(i) = trimmed.parse::<i64>() {
                        Val::Num(i as f64)
                    } else {
                        match trimmed.parse::<f64>() {
                            Ok(n) => Val::Num(n),
                            Err(_) => rt_die(&format!(
                                "num() cannot convert {:?} to a number",
                                trimmed
                            )),
                        }
                    }
                }
                other => rt_die(&format!("num() cannot convert {} to a number", type_name(other))),
            }
        }
        "type" => {
            exact("type", a, 1);
            rt_s(type_name(&a[0]))
        }

        // ----- Math -----
        "abs" => {
            exact("abs", a, 1);
            Val::Num(need_num(&a[0], "abs", 1).abs())
        }
        "floor" => {
            exact("floor", a, 1);
            Val::Num(need_num(&a[0], "floor", 1).floor())
        }
        "ceil" => {
            exact("ceil", a, 1);
            Val::Num(need_num(&a[0], "ceil", 1).ceil())
        }
        "round" => {
            exact("round", a, 1);
            Val::Num(need_num(&a[0], "round", 1).round())
        }
        "sqrt" => {
            exact("sqrt", a, 1);
            let n = need_num(&a[0], "sqrt", 1);
            if n < 0.0 {
                rt_die("sqrt() of a negative number");
            }
            Val::Num(n.sqrt())
        }
        "pow" => {
            exact("pow", a, 2);
            let x = need_num(&a[0], "pow", 1);
            let y = need_num(&a[1], "pow", 2);
            let result = x.powf(y);
            if !result.is_finite() {
                rt_die("pow() result is not representable");
            }
            Val::Num(result)
        }
        "min" => bi_minmax(a, true),
        "max" => bi_minmax(a, false),

        // ----- Higher order -----
        "map" => bi_map(a),
        "filter" => bi_filter(a),
        "reduce" => bi_reduce(a),

        other => rt_die(&format!("Unknown builtin: {}", other)),
    }
}

/// Define every builtin name in the global environment.
pub fn rt_install(env: &Rc<Env>) {
    let names = [
        "len", "range", "append", "prepend", "concat", "slice", "reverse", "sort", "contains",
        "put", "keys", "values", "get", "join", "split", "replace", "upper", "lower", "trim",
        "starts_with", "ends_with", "ord", "chr", "str", "num", "type", "abs", "floor", "ceil",
        "round", "sqrt", "pow", "min", "max", "map", "filter", "reduce", "freeze", "restore",
        "builder", "push", "items", "assert", "input", "read_file", "write_file",
    ];
    for name in names.iter() {
        env.define(name, Val::Native(name));
    }
}
