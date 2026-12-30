//! The bytecode stack machine.
//!
//! One [`execute`] call runs a single [`Proto`] activation to completion.
//! Function calls (including calls into builtins or back into VM closures)
//! route through [`Interpreter::call_value`], which re-enters this module for
//! `Value::VmFunc`. Control flow inside a function is purely jump-based:
//! break/continue never cross the `execute` boundary.

use std::cell::RefCell;
use std::rc::Rc;

use crate::errors::{ChronError, ChronResult};
use crate::interp::{vm_apply, vm_copy, Interpreter};
use crate::value::{is_truthy, type_name, Value};

use super::helpers::{index_get, iter_items, len_value, numeric_binop, offset_index, rewind_amount};

use super::op::{Loc, Op, Proto};
use super::{Scope, Upvalue, VmFunction, VmGlobals};

/// Upper bound on backward jumps (loop iterations), mirroring the tree
/// walker's execution guard but sized for bytecode loops.
const MAX_LOOP_ITERS: u64 = 100_000_000;

/// Returns a value stack to the interpreter pool when an activation ends,
/// including early `?`/`return` exits.
struct StackGuard {
    stack: Vec<Value>,
    pool: Rc<RefCell<Vec<Vec<Value>>>>,
}

impl StackGuard {
    fn checkout(pool: Rc<RefCell<Vec<Vec<Value>>>>) -> Self {
        let stack = pool
            .borrow_mut()
            .pop()
            .unwrap_or_else(|| Vec::with_capacity(16));
        StackGuard { stack, pool }
    }
}

impl Drop for StackGuard {
    fn drop(&mut self) {
        self.stack.clear();
        let stack = std::mem::take(&mut self.stack);
        self.pool.borrow_mut().push(stack);
    }
}

/// Run one function/script activation.
pub(crate) fn execute(
    interp: &mut Interpreter,
    proto: &Proto,
    root: Rc<Scope>,
    upvalues: &[Upvalue],
) -> ChronResult<Value> {
    let globals = interp
        .vm_globals
        .clone()
        .expect("VM globals must be installed for fast execution");

    let mut stack_guard = StackGuard::checkout(interp.vm_stack_pool.clone());
    let stack: &mut Vec<Value> = &mut stack_guard.stack;
    let mut temps: Vec<Value> = vec![Value::Null; proto.temps as usize];
    let mut current = root;
    let mut ip = 0usize;
    let mut loop_iters: u64 = 0;

    /// Pop one value, turning a compiler stack bug into a runtime error.
    fn pop(stack: &mut Vec<Value>) -> ChronResult<Value> {
        stack
            .pop()
            .ok_or_else(|| ChronError::new("VM stack underflow (compiler bug)"))
    }

    while ip < proto.ops.len() {
        let op = &proto.ops[ip];
        ip += 1;

        match op {
            // -------- literals --------
            Op::Null => stack.push(Value::Null),
            Op::True => stack.push(Value::Bool(true)),
            Op::False => stack.push(Value::Bool(false)),
            Op::Num(n) => stack.push(Value::Num(*n)),
            Op::Str(s) => stack.push(Value::Str(s.clone())),

            Op::List(n) => {
                let n = *n as usize;
                let mut items = Vec::with_capacity(n);
                for _ in 0..n {
                    items.push(pop(stack)?);
                }
                items.reverse();
                stack.push(Value::List(Rc::new(items)));
            }

            Op::Map(n) => {
                let n = *n as usize;
                let mut pairs: Vec<(Value, Value)> = Vec::with_capacity(n);
                for _ in 0..n {
                    let v = pop(stack)?;
                    let k = pop(stack)?;
                    pairs.push((k, v));
                }
                pairs.reverse();
                let mut out = Vec::with_capacity(n);
                for (k, v) in pairs {
                    let key = match k {
                        Value::Str(s) => s.to_string(),
                        _ => {
                            return Err(ChronError::new("Map keys must be strings"))
                        }
                    };
                    out.push((key, v));
                }
                stack.push(Value::Map(Rc::new(out)));
            }

            // -------- variables --------
            Op::Get(loc) => {
                let v = loc_get(*loc, &current, upvalues, &globals)?;
                stack.push(v);
            }
            Op::Set(loc) => {
                let v = pop(stack)?;
                loc_set(*loc, &current, upvalues, &globals, v, false)?;
            }
            Op::Define(loc) => {
                let v = pop(stack)?;
                loc_set(*loc, &current, upvalues, &globals, v, true)?;
            }

            // -------- functions / calls --------
            Op::MakeFunc { proto: p, caps } => {
                let mut caps_up = Vec::with_capacity(caps.len());
                for cap in caps {
                    let target = scope_rc(&current, cap.depth);
                    caps_up.push(Upvalue {
                        scope: target,
                        slot: cap.slot,
                    });
                }
                let func = VmFunction {
                    proto: p.clone(),
                    closure: current.clone(),
                    upvalues: caps_up,
                };
                stack.push(Value::VmFunc(Rc::new(func)));
            }

            Op::Call(argc) => {
                let argc = *argc as usize;
                // Stack layout: [..., callee, arg0, ..., argN-1].
                let callee_idx = stack
                    .len()
                    .checked_sub(1 + argc)
                    .ok_or_else(|| ChronError::new("VM stack underflow (call)"))?;
                let callee = stack[callee_idx].clone();
                let args_start = callee_idx + 1;
                // The slice borrows only this activation's operand stack;
                // re-entrant VM calls use separate pooled stacks.
                let result = interp.call_value_ref(callee, &stack[args_start..])?;
                stack.truncate(callee_idx);
                stack.push(result);
            }

            Op::Return => {
                let v = pop(stack).unwrap_or(Value::Null);
                return Ok(v);
            }

            // -------- jumps --------
            Op::Jump(target) => {
                // A backward jump is a loop back-edge.
                if *target < ip {
                    loop_iters += 1;
                    if loop_iters > MAX_LOOP_ITERS {
                        return Err(ChronError::new(
                            "Execution limit reached (possible infinite loop)",
                        ));
                    }
                }
                ip = *target;
            }
            Op::JumpIfFalse(target) => {
                let v = pop(stack)?;
                if !is_truthy(&v) {
                    ip = *target;
                }
            }
            Op::JumpIfTrue(target) => {
                let v = pop(stack)?;
                if is_truthy(&v) {
                    ip = *target;
                }
            }

            // -------- operators --------
            Op::Bin(binop) => {
                let r = pop(stack)?;
                let l = pop(stack)?;
                // Fast path for the numeric hot loop (avoids the generic
                // operator function in unoptimized builds); everything else
                // (strings, lists, equality of mixed types, `in`, ...) goes
                // through the shared semantics.
                let v = match numeric_binop(*binop, &l, &r) {
                    Some(result) => result?,
                    None => vm_apply(*binop, l, r)?,
                };
                stack.push(v);
            }
            Op::Neg => {
                let v = pop(stack)?;
                match v {
                    Value::Num(n) => stack.push(Value::Num(-n)),
                    other => {
                        return Err(ChronError::new(format!(
                            "Unary '-' needs a number, got {}",
                            type_name(&other)
                        )))
                    }
                }
            }
            Op::Not => {
                let v = pop(stack)?;
                stack.push(Value::Bool(!is_truthy(&v)));
            }

            // -------- collections --------
            Op::IndexGet => {
                let key = pop(stack)?;
                let container = pop(stack)?;
                let v = index_get(container, key)?;
                stack.push(v);
            }
            Op::IndexSet => {
                let container = pop(stack)?;
                let key = pop(stack)?;
                let value = pop(stack)?;
                let updated = vm_copy(container, key, value)?;
                stack.push(updated);
            }
            Op::IterList => {
                let v = pop(stack)?;
                let items = iter_items(v)?;
                stack.push(Value::List(Rc::new(items)));
            }
            Op::Len => {
                let v = pop(stack)?;
                stack.push(len_value(v)?);
            }

            // -------- time --------
            Op::Temporal { loc, name } => {
                let offset_v = pop(stack)?;
                let offset = offset_index(&offset_v)?;
                let chron = loc_chronicle(*loc, &current, upvalues, &globals)?;
                let len = chron.len();
                if offset as usize > len - 1 {
                    return Err(ChronError::new(format!(
                        "Cannot read {}@{}: '{}' has {} recorded value(s); valid offsets are 0..{}",
                        name,
                        offset,
                        name,
                        len,
                        len - 1
                    )));
                }
                stack.push(chron[len - 1 - offset as usize].clone());
            }

            Op::History { loc, .. } => {
                let chron = loc_chronicle(*loc, &current, upvalues, &globals)?;
                stack.push(Value::List(Rc::new(chron)));
            }

            Op::Rewind { loc, name } => {
                let amount_v = pop(stack)?;
                let amount = rewind_amount(&amount_v)?;
                loc_rewind(*loc, &current, upvalues, &globals, amount, name)?;
            }

            // -------- output / stack --------
            Op::Echo(argc) => {
                let argc = *argc as usize;
                let mut parts = Vec::with_capacity(argc);
                for _ in 0..argc {
                    let v = pop(stack)?;
                    parts.push(crate::value::format_value(&v));
                }
                parts.reverse();
                println!("{}", parts.join(" "));
            }
            Op::Pop => {
                pop(stack)?;
            }
            Op::Dup => {
                let v = stack
                    .last()
                    .cloned()
                    .ok_or_else(|| ChronError::new("VM stack underflow (dup)"))?;
                stack.push(v);
            }

            // -------- scopes --------
            Op::PushScope => {
                let reused = interp.vm_scope_pool.borrow_mut().pop();
                let child = match reused {
                    Some(s) => {
                        s.reuse(current.clone());
                        s
                    }
                    None => Scope::new(Some(current.clone())),
                };
                current = child;
            }
            Op::PopScope => {
                let child = current.clone();
                let parent = child
                    .parent
                    .borrow()
                    .clone()
                    .ok_or_else(|| ChronError::new("VM scope underflow (compiler bug)"))?;
                current = parent;
                // Recycle only when no closure still captures this scope.
                if Rc::strong_count(&child) == 1 {
                    child.detach();
                    interp.vm_scope_pool.borrow_mut().push(child);
                }
            }

            // -------- temps --------
            Op::TempGet(i) => stack.push(temps[*i as usize].clone()),
            Op::TempSet(i) => {
                let v = pop(stack)?;
                temps[*i as usize] = v;
            }

            Op::Error(msg) => return Err(ChronError::new(msg.to_string())),
        }
    }

    // Falling off the end of a proto yields null.
    Ok(Value::Null)
}

// ---------------------------------------------------------------------------
// Scope / location helpers
// ---------------------------------------------------------------------------

/// Walk `depth` parent links, returning the owning scope Rc.
fn scope_rc(start: &Rc<Scope>, depth: u16) -> Rc<Scope> {
    let mut s = start.clone();
    for _ in 0..depth {
        let p = s
            .parent
            .borrow()
            .clone()
            .expect("scope depth does not match scope chain");
        s = p;
    }
    s
}

fn undefined_local(loc: Loc) -> ChronError {
    ChronError::new(format!("Undefined variable (vm location {:?})", loc))
}

fn loc_get(
    loc: Loc,
    current: &Rc<Scope>,
    ups: &[Upvalue],
    globals: &Rc<RefCell<VmGlobals>>,
) -> ChronResult<Value> {
    match loc {
        Loc::Global(id) => {
            let g = globals.borrow();
            let chron = g
                .slots
                .get(id as usize)
                .ok_or_else(|| ChronError::new("Undefined global slot"))?;
            match chron.last() {
                Some(v) => Ok(v.clone()),
                None => {
                    let name = g.order.get(id as usize).cloned().unwrap_or_default();
                    Err(ChronError::new(format!("Undefined variable '{}'", name)))
                }
            }
        }
        Loc::Local(depth, slot) => {
            let s = scope_rc(current, depth);
            let bank = s.bank.borrow();
            let chron = bank
                .get(slot as usize)
                .ok_or_else(|| undefined_local(loc))?;
            chron
                .last()
                .cloned()
                .ok_or_else(|| undefined_local(loc))
        }
        Loc::Up(idx) => {
            let up = ups
                .get(idx as usize)
                .ok_or_else(|| ChronError::new("VM upvalue index out of range"))?;
            let bank = up.scope.bank.borrow();
            let chron = bank
                .get(up.slot as usize)
                .ok_or_else(|| undefined_local(loc))?;
            chron
                .last()
                .cloned()
                .ok_or_else(|| undefined_local(loc))
        }
    }
}

fn loc_chronicle(
    loc: Loc,
    current: &Rc<Scope>,
    ups: &[Upvalue],
    globals: &Rc<RefCell<VmGlobals>>,
) -> ChronResult<Vec<Value>> {
    match loc {
        Loc::Global(id) => {
            let g = globals.borrow();
            let chron = g
                .slots
                .get(id as usize)
                .ok_or_else(|| ChronError::new("Undefined global slot"))?;
            if chron.is_empty() {
                let name = g.order.get(id as usize).cloned().unwrap_or_default();
                return Err(ChronError::new(format!(
                    "Undefined variable '{}'",
                    name
                )));
            }
            Ok(chron.clone())
        }
        Loc::Local(depth, slot) => {
            let s = scope_rc(current, depth);
            let bank = s.bank.borrow();
            let chron = bank
                .get(slot as usize)
                .ok_or_else(|| undefined_local(loc))?;
            if chron.is_empty() {
                return Err(undefined_local(loc));
            }
            Ok(chron.clone())
        }
        Loc::Up(idx) => {
            let up = ups
                .get(idx as usize)
                .ok_or_else(|| ChronError::new("VM upvalue index out of range"))?;
            let bank = up.scope.bank.borrow();
            let chron = bank
                .get(up.slot as usize)
                .ok_or_else(|| undefined_local(loc))?;
            if chron.is_empty() {
                return Err(undefined_local(loc));
            }
            Ok(chron.clone())
        }
    }
}

fn loc_set(
    loc: Loc,
    current: &Rc<Scope>,
    ups: &[Upvalue],
    globals: &Rc<RefCell<VmGlobals>>,
    value: Value,
    define: bool,
) -> ChronResult<()> {
    match loc {
        Loc::Global(id) => {
            let mut g = globals.borrow_mut();
            let slot = id as usize;
            if g.slots.len() <= slot {
                g.slots.resize_with(slot + 1, Vec::new);
            }
            if define {
                g.slots[slot] = vec![value];
            } else {
                g.slots[slot].push(value);
            }
            Ok(())
        }
        Loc::Local(depth, slot) => {
            let s = scope_rc(current, depth);
            let mut bank = s.bank.borrow_mut();
            let i = slot as usize;
            if bank.len() <= i {
                bank.resize_with(i + 1, Vec::new);
            }
            if define {
                bank[i] = vec![value];
            } else {
                bank[i].push(value);
            }
            Ok(())
        }
        Loc::Up(idx) => {
            let up = ups
                .get(idx as usize)
                .ok_or_else(|| ChronError::new("VM upvalue index out of range"))?;
            let mut bank = up.scope.bank.borrow_mut();
            let i = up.slot as usize;
            if bank.len() <= i {
                bank.resize_with(i + 1, Vec::new);
            }
            if define {
                bank[i] = vec![value];
            } else {
                bank[i].push(value);
            }
            Ok(())
        }
    }
}

fn loc_rewind(
    loc: Loc,
    current: &Rc<Scope>,
    ups: &[Upvalue],
    globals: &Rc<RefCell<VmGlobals>>,
    amount: i64,
    name: &str,
) -> ChronResult<()> {
    let amount = amount as usize;
    match loc {
        Loc::Global(id) => {
            let mut g = globals.borrow_mut();
            let chron = g
                .slots
                .get_mut(id as usize)
                .ok_or_else(|| ChronError::new(format!("Undefined variable '{}'", name)))?;
            rewind_vec(chron, amount, name)
        }
        Loc::Local(depth, slot) => {
            let s = scope_rc(current, depth);
            let mut bank = s.bank.borrow_mut();
            let chron = bank
                .get_mut(slot as usize)
                .ok_or_else(|| ChronError::new(format!("Undefined variable '{}'", name)))?;
            rewind_vec(chron, amount, name)
        }
        Loc::Up(idx) => {
            let up = ups
                .get(idx as usize)
                .ok_or_else(|| ChronError::new("VM upvalue index out of range"))?;
            let mut bank = up.scope.bank.borrow_mut();
            let chron = bank
                .get_mut(up.slot as usize)
                .ok_or_else(|| ChronError::new(format!("Undefined variable '{}'", name)))?;
            rewind_vec(chron, amount, name)
        }
    }
}

fn rewind_vec(chron: &mut Vec<Value>, amount: usize, name: &str) -> ChronResult<()> {
    let length = chron.len();
    if amount > length {
        return Err(ChronError::new(format!(
            "Cannot rewind '{}' by {}: only {} recorded value(s)",
            name, amount, length
        )));
    }
    chron.truncate(length - amount);
    // An empty chronicle means the binding is gone; the empty slot is reused
    // by a later assignment as a fresh timeline.
    Ok(())
}
