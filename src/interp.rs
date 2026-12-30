//! Tree-walking interpreter for Chronicle.
//!
//! See value.rs for the chronicle/environment model. Control flow
//! (return / break / continue) is represented by the [`Flow`] enum rather
//! than exceptions.

use std::cell::RefCell;
use std::rc::Rc;

use crate::ast::{AssignOp, BinOp, Expr, Program, Stmt, StmtKind, UnOp};
use crate::errors::{ChronError, ChronResult};
use crate::value::{
    as_whole, is_truthy, type_name, values_equal, Env, FuncDef, Value,
};
use crate::vm::VmGlobals;

const MAX_STEPS: u64 = 5_000_000;
const MAX_DEPTH: usize = 2_000;

/// Re-exported operator helper for the bytecode VM (keeps semantics identical).
pub(crate) fn vm_apply(op: BinOp, left: Value, right: Value) -> ChronResult<Value> {
    apply_operator(op, left, right)
}

/// Re-exported copy-on-write helper for the bytecode VM.
pub(crate) fn vm_copy(
    container: Value,
    key: Value,
    value: Value,
) -> ChronResult<Value> {
    copy_with(container, key, value)
}

/// How execution of a statement list ended.
pub enum Flow {
    Normal,
    Return(Value),
    Break,
    Continue,
}

pub struct Interpreter {
    pub global: Rc<Env>,
    steps: u64,
    depth: usize,
    /// When running the additive `--fast` VM, the indexed global bank.
    /// `None` in the default tree-walking mode (freeze/restore use `global`).
    pub vm_globals: Option<Rc<RefCell<VmGlobals>>>,
    /// Recyclable runtime scope banks for the VM (loop/block/function scopes
    /// that no closure captured). Shared across VM activations.
    pub vm_scope_pool: Rc<RefCell<Vec<Rc<crate::vm::Scope>>>>,
    /// Recyclable value stacks for VM activations.
    pub vm_stack_pool: Rc<RefCell<Vec<Vec<Value>>>>,
}

impl Interpreter {
    pub fn new(arguments: Vec<String>) -> Self {
        let global = Env::new(None);
        crate::builtins::install(&global);
        let args = Value::List(Rc::new(
            arguments
                .into_iter()
                .map(|a| Value::Str(Rc::from(a)))
                .collect(),
        ));
        global.define("arguments", args);
        Interpreter {
            global,
            steps: 0,
            depth: 0,
            vm_globals: None,
            vm_scope_pool: Rc::new(RefCell::new(Vec::new())),
            vm_stack_pool: Rc::new(RefCell::new(Vec::new())),
        }
    }

    pub fn run(&mut self, program: &Program) -> ChronResult<()> {
        let global = self.global.clone();
        let flow = self.exec_stmts(&program.statements, &global)?;
        match flow {
            Flow::Normal => Ok(()),
            Flow::Return(_) => Err(ChronError::new("'return' outside of a function")),
            Flow::Break => Err(ChronError::new("'break' outside of a loop")),
            Flow::Continue => Err(ChronError::new("'continue' outside of a loop")),
        }
    }

    /// Run the same program with the additive bytecode backend (`--fast`).
    pub fn run_vm(&mut self, program: &Program) -> ChronResult<()> {
        crate::vm::run_program(self, program)
    }

    /// Direct VM-to-VM call fast path: skips the generic callee match used by
    /// builtins/tree-walker functions, while keeping the shared depth guard.
    pub(crate) fn call_vm_direct(
        &mut self,
        func: Rc<crate::vm::VmFunction>,
        args: &[Value],
    ) -> ChronResult<Value> {
        if args.len() != func.params().len() {
            return Err(ChronError::new(format!(
                "{}() expects {} argument(s), got {}",
                func.name().unwrap_or("function"),
                func.params().len(),
                args.len()
            )));
        }
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.depth -= 1;
            return Err(ChronError::new(
                "Maximum recursion depth exceeded (infinite recursion?)",
            ));
        }
        let result = crate::vm::call_vm_function(self, func, args);
        self.depth -= 1;
        result
    }

    // ------------------------------------------------------------------
    // Statements
    // ------------------------------------------------------------------

    fn exec_stmts(&mut self, stmts: &[Stmt], env: &Rc<Env>) -> ChronResult<Flow> {
        for stmt in stmts {
            self.steps += 1;
            if self.steps > MAX_STEPS {
                return Err(ChronError::new(
                    "Execution limit reached (possible infinite loop)",
                ));
            }
            let flow = self.exec_stmt(stmt, env)?;
            if !matches!(flow, Flow::Normal) {
                return Ok(flow);
            }
        }
        Ok(Flow::Normal)
    }

    fn exec_stmt(&mut self, stmt: &Stmt, env: &Rc<Env>) -> ChronResult<Flow> {
        let result = self.exec_stmt_inner(stmt, env);
        result.map_err(|e| e.at_line(stmt.line))
    }

    fn exec_stmt_inner(&mut self, stmt: &Stmt, env: &Rc<Env>) -> ChronResult<Flow> {
        match &stmt.kind {
            StmtKind::Expr(expr) => {
                self.eval(expr, env)?;
                Ok(Flow::Normal)
            }

            StmtKind::Block(body) => {
                let child = Env::new(Some(env.clone()));
                self.exec_stmts(body, &child)
            }

            StmtKind::FuncDecl {
                name,
                params,
                body,
            } => {
                let func = FuncDef {
                    name: Some(name.clone()),
                    params: params.clone(),
                    body: body.clone(),
                    closure: env.clone(),
                };
                env.define(name, Value::Func(Rc::new(func)));
                Ok(Flow::Normal)
            }

            StmtKind::If {
                branches,
                else_body,
            } => {
                for (condition, body) in branches {
                    if is_truthy(&self.eval(condition, env)?) {
                        let child = Env::new(Some(env.clone()));
                        return self.exec_stmts(body, &child);
                    }
                }
                if let Some(body) = else_body {
                    let child = Env::new(Some(env.clone()));
                    return self.exec_stmts(body, &child);
                }
                Ok(Flow::Normal)
            }

            StmtKind::While { condition, body } => {
                while is_truthy(&self.eval(condition, env)?) {
                    self.steps += 1;
                    if self.steps > MAX_STEPS {
                        return Err(ChronError::new(
                            "Execution limit reached (possible infinite loop)",
                        ));
                    }
                    let child = Env::new(Some(env.clone()));
                    match self.exec_stmts(body, &child)? {
                        Flow::Break => break,
                        Flow::Continue => continue,
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                        Flow::Normal => {}
                    }
                }
                Ok(Flow::Normal)
            }

            StmtKind::For {
                variable,
                iterable,
                body,
            } => {
                let iter_value = self.eval(iterable, env)?;
                let items: Vec<Value> = match iter_value {
                    Value::List(xs) => xs.to_vec(),
                    Value::Str(s) => s
                        .chars()
                        .map(|c| Value::Str(Rc::from(c.to_string())))
                        .collect(),
                    Value::Map(m) => m
                        .iter()
                        .map(|(k, _)| Value::Str(Rc::from(k.clone())))
                        .collect(),
                    Value::Builder(b) => b.borrow().clone(),
                    other => {
                        return Err(ChronError::new(format!(
                            "for-in needs a list, string, map or builder; got {}",
                            type_name(&other)
                        )))
                    }
                };
                for item in items {
                    self.steps += 1;
                    if self.steps > MAX_STEPS {
                        return Err(ChronError::new(
                            "Execution limit reached (possible infinite loop)",
                        ));
                    }
                    let child = Env::new(Some(env.clone()));
                    child.define(variable, item);
                    match self.exec_stmts(body, &child)? {
                        Flow::Break => break,
                        Flow::Continue => continue,
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                        Flow::Normal => {}
                    }
                }
                Ok(Flow::Normal)
            }

            StmtKind::Echo(values) => {
                let mut parts = Vec::with_capacity(values.len());
                for value in values {
                    parts.push(crate::value::format_value(&self.eval(value, env)?));
                }
                println!("{}", parts.join(" "));
                Ok(Flow::Normal)
            }

            StmtKind::Rewind { name, amount } => {
                let amount_value = self.eval(amount, env)?;
                let amount = match amount_value {
                    Value::Num(n) => as_whole(n).ok_or_else(|| {
                        ChronError::new("'rewind ... by' needs a positive whole number")
                    })?,
                    _ => {
                        return Err(ChronError::new(
                            "'rewind ... by' needs a positive whole number",
                        ))
                    }
                };
                if amount < 1 {
                    return Err(ChronError::new("rewind amount must be at least 1"));
                }
                Env::rewind(env, name, amount as usize)?;
                Ok(Flow::Normal)
            }

            StmtKind::Return(value) => {
                let result = match value {
                    Some(expr) => self.eval(expr, env)?,
                    None => Value::Null,
                };
                Ok(Flow::Return(result))
            }

            StmtKind::Break => Ok(Flow::Break),
            StmtKind::Continue => Ok(Flow::Continue),
        }
    }

    // ------------------------------------------------------------------
    // Assignment
    // ------------------------------------------------------------------

    fn exec_assign(
        &mut self,
        target: &Expr,
        op: AssignOp,
        value_expr: &Expr,
        env: &Rc<Env>,
    ) -> ChronResult<Value> {
        let value = if op == AssignOp::Eq {
            self.eval(value_expr, env)?
        } else {
            let current = self.eval(target, env)?;
            let rhs = self.eval(value_expr, env)?;
            let binop = match op {
                AssignOp::AddEq => BinOp::Add,
                AssignOp::SubEq => BinOp::Sub,
                AssignOp::MulEq => BinOp::Mul,
                AssignOp::DivEq => BinOp::Div,
                AssignOp::Eq => unreachable!(),
            };
            apply_operator(binop, current, rhs)?
        };
        self.assign_target(target, value.clone(), env)?;
        Ok(value)
    }

    fn assign_target(
        &mut self,
        target: &Expr,
        value: Value,
        env: &Rc<Env>,
    ) -> ChronResult<()> {
        match target {
            Expr::Var(name) => {
                Env::assign(env, name, value);
                Ok(())
            }
            Expr::Index { target: base, index } => {
                let key = self.eval(index, env)?;
                let container = self.eval(base, env)?;
                let new_container = copy_with(container, key, value)?;
                self.assign_target(base, new_container, env)
            }
            _ => Err(ChronError::new(
                "Invalid assignment target (expected a variable or an index)",
            )),
        }
    }

    // ------------------------------------------------------------------
    // Expressions
    // ------------------------------------------------------------------

    fn eval(&mut self, expr: &Expr, env: &Rc<Env>) -> ChronResult<Value> {
        match expr {
            Expr::Num(n) => Ok(Value::Num(*n)),
            Expr::Str(s) => Ok(Value::Str(Rc::from(s.as_str()))),
            Expr::Bool(b) => Ok(Value::Bool(*b)),
            Expr::Null => Ok(Value::Null),

            Expr::Var(name) => env.get(name),

            Expr::List(items) => {
                let mut values = Vec::with_capacity(items.len());
                for item in items {
                    values.push(self.eval(item, env)?);
                }
                Ok(Value::List(Rc::new(values)))
            }

            Expr::Map(entries) => {
                let mut pairs = Vec::with_capacity(entries.len());
                for (key_expr, value_expr) in entries {
                    let key_value = self.eval(key_expr, env)?;
                    let key = match key_value {
                        Value::Str(s) => s.to_string(),
                        _ => return Err(ChronError::new("Map keys must be strings")),
                    };
                    let value = self.eval(value_expr, env)?;
                    pairs.push((key, value));
                }
                Ok(Value::Map(Rc::new(pairs)))
            }

            Expr::Func {
                name,
                params,
                body,
            } => Ok(Value::Func(Rc::new(FuncDef {
                name: name.clone(),
                params: params.clone(),
                body: body.clone(),
                closure: env.clone(),
            }))),

            Expr::Assign {
                target,
                op,
                value,
            } => self.exec_assign(target, *op, value, env),

            Expr::Binary { op, left, right } => {
                // Short-circuit logical operators, returning actual values.
                if *op == BinOp::And {
                    let l = self.eval(left, env)?;
                    if !is_truthy(&l) {
                        return Ok(l);
                    }
                    return self.eval(right, env);
                }
                if *op == BinOp::Or {
                    let l = self.eval(left, env)?;
                    if is_truthy(&l) {
                        return Ok(l);
                    }
                    return self.eval(right, env);
                }
                let l = self.eval(left, env)?;
                let r = self.eval(right, env)?;
                apply_operator(*op, l, r)
            }

            Expr::Unary { op, expr } => {
                let value = self.eval(expr, env)?;
                match op {
                    UnOp::Neg => match value {
                        Value::Num(n) => Ok(Value::Num(-n)),
                        _ => Err(ChronError::new(format!(
                            "Unary '-' needs a number, got {}",
                            type_name(&value)
                        ))),
                    },
                    UnOp::Not => Ok(Value::Bool(!is_truthy(&value))),
                }
            }

            Expr::Call { callee, args } => self.eval_call(callee, args, env),

            Expr::Index { target, index } => self.eval_index(target, index, env),

            Expr::Temporal { target, offset } => {
                let name = match &**target {
                    Expr::Var(name) => name,
                    _ => {
                        return Err(ChronError::new(
                            "The '@' / 'ago' operator can only read a variable's history (e.g. score@1)",
                        ))
                    }
                };
                let chronicle = env.chronicle(name).ok_or_else(|| {
                    ChronError::new(format!("Undefined variable '{}'", name))
                })?;
                let offset_value = self.eval(offset, env)?;
                let offset = match offset_value {
                    Value::Num(n) => as_whole(n).ok_or_else(|| {
                        ChronError::new("History offset must be a whole number")
                    })?,
                    _ => return Err(ChronError::new("History offset must be a whole number")),
                };
                if offset < 0 {
                    return Err(ChronError::new("History offset cannot be negative"));
                }
                let length = chronicle.len();
                let offset = offset as usize;
                if offset > length - 1 {
                    return Err(ChronError::new(format!(
                        "Cannot read {}@{}: '{}' has {} recorded value(s); valid offsets are 0..{}",
                        name,
                        offset,
                        name,
                        length,
                        length - 1
                    )));
                }
                Ok(chronicle[length - 1 - offset].clone())
            }
        }
    }

    fn eval_index(
        &mut self,
        target: &Expr,
        index: &Expr,
        env: &Rc<Env>,
    ) -> ChronResult<Value> {
        let container = self.eval(target, env)?;
        let key = self.eval(index, env)?;

        match container {
            Value::List(xs) => {
                let i = whole_index(&key, "List")?;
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
                let i = whole_index(&key, "Builder")?;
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
                let i = whole_index(&key, "String")?;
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

    fn eval_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        env: &Rc<Env>,
    ) -> ChronResult<Value> {
        // Special form: history(variable) returns the full chronicle.
        if let Expr::Var(name) = callee {
            if name == "history" {
                if args.len() != 1 || !matches!(args[0], Expr::Var(_)) {
                    return Err(ChronError::new(
                        "history() expects one variable name, e.g. history(score)",
                    ));
                }
                if let Expr::Var(var_name) = &args[0] {
                    let chronicle = env.chronicle(var_name).ok_or_else(|| {
                        ChronError::new(format!("Undefined variable '{}'", var_name))
                    })?;
                    return Ok(Value::List(Rc::new(chronicle)));
                }
            }
        }

        let callee_value = self.eval(callee, env)?;
        let mut arg_values = Vec::with_capacity(args.len());
        for arg in args {
            arg_values.push(self.eval(arg, env)?);
        }
        self.call_value(callee_value, arg_values)
    }

    /// Vec-argument entry point used by the tree-walker and builtins.
    pub fn call_value(&mut self, callee: Value, args: Vec<Value>) -> ChronResult<Value> {
        self.call_value_ref(callee, &args)
    }

    /// Slice-argument call path. The bytecode VM passes a direct slice of its
    /// operand stack so call-heavy code avoids building a per-call args `Vec`.
    pub fn call_value_ref(
        &mut self,
        callee: Value,
        args: &[Value],
    ) -> ChronResult<Value> {
        match callee {
            Value::Func(func) => {
                if args.len() != func.params.len() {
                    return Err(ChronError::new(format!(
                        "{}() expects {} argument(s), got {}",
                        func.name.as_deref().unwrap_or("function"),
                        func.params.len(),
                        args.len()
                    )));
                }
                self.depth += 1;
                if self.depth > MAX_DEPTH {
                    self.depth -= 1;
                    return Err(ChronError::new(
                        "Maximum recursion depth exceeded (infinite recursion?)",
                    ));
                }
                let call_env = Env::new(Some(func.closure.clone()));
                for (param, arg) in func.params.iter().zip(args.iter()) {
                    call_env.define(param, arg.clone());
                }
                let result = self.exec_stmts(&func.body, &call_env);
                self.depth -= 1;
                let flow = result?;
                match flow {
                    Flow::Return(v) => Ok(v),
                    Flow::Normal => Ok(Value::Null),
                    Flow::Break | Flow::Continue => Err(ChronError::new(
                        "'break' or 'continue' outside of a loop",
                    )),
                }
            }
            Value::VmFunc(vm_func) => {
                if args.len() != vm_func.params().len() {
                    return Err(ChronError::new(format!(
                        "{}() expects {} argument(s), got {}",
                        vm_func.name().unwrap_or("function"),
                        vm_func.params().len(),
                        args.len()
                    )));
                }
                self.depth += 1;
                if self.depth > MAX_DEPTH {
                    self.depth -= 1;
                    return Err(ChronError::new(
                        "Maximum recursion depth exceeded (infinite recursion?)",
                    ));
                }
                let result = crate::vm::call_vm_function(self, vm_func.clone(), args);
                self.depth -= 1;
                result
            }
            Value::Native(_, f) => f(self, args),
            other => Err(ChronError::new(format!(
                "Cannot call {} as a function",
                type_name(&other)
            ))),
        }
    }
}

// ---------------------------------------------------------------------------
// Free helpers
// ---------------------------------------------------------------------------

fn whole_index(key: &Value, kind: &str) -> ChronResult<i64> {
    match key {
        Value::Num(n) => as_whole(*n)
            .ok_or_else(|| ChronError::new(format!("{} index must be a whole number", kind))),
        _ => Err(ChronError::new(format!(
            "{} index must be a whole number",
            kind
        ))),
    }
}

/// Python-style negative index normalisation; returns an index that may equal
/// `len` (callers perform the bounds check).
fn normalize(index: i64, len: usize) -> usize {
    if index < 0 {
        (index + len as i64).max(0) as usize
    } else {
        index as usize
    }
}

/// Copy-on-write update of one key/index in a collection.
fn copy_with(container: Value, key: Value, value: Value) -> ChronResult<Value> {
    match container {
        Value::List(xs) => {
            let i = whole_index(&key, "List")?;
            let mut out = xs.to_vec();
            let idx = normalize(i, out.len());
            if idx < out.len() {
                out[idx] = value;
                return Ok(Value::List(Rc::new(out)));
            }
            if idx == out.len() {
                out.push(value);
                return Ok(Value::List(Rc::new(out)));
            }
            Err(ChronError::new(format!(
                "List index {} out of range (length {})",
                i,
                xs.len()
            )))
        }
        Value::Map(entries) => {
            let key = match key {
                Value::Str(s) => s.to_string(),
                _ => return Err(ChronError::new("Map key must be a string")),
            };
            let mut out = entries.to_vec();
            if let Some(slot) = out.iter_mut().find(|(k, _)| *k == key) {
                slot.1 = value;
            } else {
                out.push((key, value));
            }
            Ok(Value::Map(Rc::new(out)))
        }
        Value::Str(_) => Err(ChronError::new(
            "Strings are immutable; build a new string instead",
        )),
        other => Err(ChronError::new(format!(
            "Cannot assign an index into {}",
            type_name(&other)
        ))),
    }
}

fn apply_operator(op: BinOp, left: Value, right: Value) -> ChronResult<Value> {
    match op {
        BinOp::Add => {
            if let (Value::Num(a), Value::Num(b)) = (&left, &right) {
                return Ok(Value::Num(a + b));
            }
            if let (Value::Str(a), Value::Str(b)) = (&left, &right) {
                return Ok(Value::Str(Rc::from(format!("{}{}", a, b))));
            }
            if let (Value::List(a), Value::List(b)) = (&left, &right) {
                let mut out = (**a).clone();
                out.extend(b.iter().cloned());
                return Ok(Value::List(Rc::new(out)));
            }
            Err(ChronError::new(format!(
                "Cannot add {} and {}",
                type_name(&left),
                type_name(&right)
            )))
        }
        BinOp::Sub => numeric_binop("-", left, right, |a, b| a - b),
        BinOp::Mul => {
            if let (Value::Num(a), Value::Num(b)) = (&left, &right) {
                return Ok(Value::Num(a * b));
            }
            if let (Value::Str(s), Value::Num(n)) = (&left, &right) {
                if let Some(count) = as_whole(*n) {
                    if count >= 0 {
                        return Ok(Value::Str(Rc::from(s.repeat(count as usize))));
                    }
                }
            }
            if let (Value::Num(n), Value::Str(s)) = (&left, &right) {
                if let Some(count) = as_whole(*n) {
                    if count >= 0 {
                        return Ok(Value::Str(Rc::from(s.repeat(count as usize))));
                    }
                }
            }
            Err(ChronError::new(format!(
                "Cannot multiply {} by {}",
                type_name(&left),
                type_name(&right)
            )))
        }
        BinOp::Div => {
            let (a, b) = numbers("/", &left, &right)?;
            if b == 0.0 {
                return Err(ChronError::new("Division by zero"));
            }
            Ok(Value::Num(a / b))
        }
        BinOp::Mod => {
            let (a, b) = numbers("%", &left, &right)?;
            if b == 0.0 {
                return Err(ChronError::new("Modulo by zero"));
            }
            Ok(Value::Num(a % b))
        }
        BinOp::Eq => Ok(Value::Bool(values_equal(&left, &right))),
        BinOp::Ne => Ok(Value::Bool(!values_equal(&left, &right))),
        BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge => {
            let ordering = if let (Value::Num(a), Value::Num(b)) = (&left, &right) {
                a.partial_cmp(b)
            } else if let (Value::Str(a), Value::Str(b)) = (&left, &right) {
                Some(a.cmp(b))
            } else {
                return Err(ChronError::new(format!(
                    "Cannot compare {} and {}",
                    type_name(&left),
                    type_name(&right)
                )));
            };
            let ord = ordering.unwrap_or(std::cmp::Ordering::Equal);
            let result = match op {
                BinOp::Lt => ord == std::cmp::Ordering::Less,
                BinOp::Gt => ord == std::cmp::Ordering::Greater,
                BinOp::Le => ord != std::cmp::Ordering::Greater,
                BinOp::Ge => ord != std::cmp::Ordering::Less,
                _ => unreachable!(),
            };
            Ok(Value::Bool(result))
        }
        BinOp::In => membership(left, right),
        BinOp::And | BinOp::Or => unreachable!("short-circuited in eval"),
    }
}

fn numbers<'a>(op: &str, left: &'a Value, right: &'a Value) -> ChronResult<(f64, f64)> {
    match (left, right) {
        (Value::Num(a), Value::Num(b)) => Ok((*a, *b)),
        _ => Err(ChronError::new(format!(
            "Cannot use '{}' on {} and {}",
            op,
            type_name(left),
            type_name(right)
        ))),
    }
}

fn numeric_binop(
    op: &str,
    left: Value,
    right: Value,
    f: impl Fn(f64, f64) -> f64,
) -> ChronResult<Value> {
    let (a, b) = numbers(op, &left, &right)?;
    Ok(Value::Num(f(a, b)))
}

fn membership(value: Value, container: Value) -> ChronResult<Value> {
    let result = match container {
        Value::List(xs) => xs.iter().any(|x| values_equal(x, &value)),
        Value::Builder(b) => b.borrow().iter().any(|x| values_equal(x, &value)),
        Value::Str(s) => {
            let needle = match value {
                Value::Str(n) => n,
                _ => {
                    return Err(ChronError::new(
                        "'in' for strings needs a string needle",
                    ))
                }
            };
            s.contains(&*needle)
        }
        Value::Map(m) => {
            let key = match value {
                Value::Str(k) => k,
                _ => return Err(ChronError::new("Map membership needs a string key")),
            };
            m.iter().any(|(k, _)| k == &*key)
        }
        other => {
            return Err(ChronError::new(format!(
                "'in' needs a list, string or map; got {}",
                type_name(&other)
            )))
        }
    };
    Ok(Value::Bool(result))
}
