//! Additive bytecode VM backend for Chronicle (`--fast`).
//!
//! The VM reuses the existing parser/AST, value model, builtins and the
//! `Interpreter::call_value` call path. It only replaces tree-walking
//! evaluation with compiled opcodes and indexed chronicled slots.
//!
//! Storage model:
//! * function/block/loop locals live in scope banks ([`Scope`]) — each slot is
//!   the variable's append-only chronicle;
//! * globals live in an indexed [`VmGlobals`] bank seeded from the existing
//!   `Interpreter.global` Env, and `freeze()`/`restore()` bridge the two
//!   representations so their semantics are unchanged;
//! * captured variables are reached through [`Upvalue`]s that keep the
//!   defining scope bank alive.

pub mod compiler;
pub mod expr;
pub mod helpers;
pub mod machine;
pub mod op;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::ast::Program;
use crate::errors::ChronResult;
use crate::interp::Interpreter;
use crate::value::{Env, Value};

use op::Proto;

/// A runtime lexical scope: indexed chronicled slots plus its parent chain.
pub struct Scope {
    pub bank: RefCell<Vec<Vec<Value>>>,
    /// Mutable so a scope can be recycled by the scope pool across loop
    /// iterations and function calls.
    pub parent: RefCell<Option<Rc<Scope>>>,
}

impl Scope {
    pub fn new(parent: Option<Rc<Scope>>) -> Rc<Self> {
        Rc::new(Scope {
            bank: RefCell::new(Vec::new()),
            parent: RefCell::new(parent),
        })
    }

    /// Reset a pooled scope for reuse: clear every chronicle while keeping
    /// the allocated Vec capacities, and attach a new parent.
    pub fn reuse(&self, parent: Rc<Scope>) {
        let mut bank = self.bank.borrow_mut();
        for chron in bank.iter_mut() {
            chron.clear();
        }
        *self.parent.borrow_mut() = Some(parent);
    }

    /// Detach from the parent chain before returning to the pool.
    pub fn detach(&self) {
        *self.parent.borrow_mut() = None;
    }
}

/// A captured variable: the owning scope bank and the slot inside it.
#[derive(Clone)]
pub struct Upvalue {
    pub scope: Rc<Scope>,
    pub slot: u16,
}

/// A compiled user function (bytecode + definition scope + captures).
pub struct VmFunction {
    pub proto: Rc<Proto>,
    pub closure: Rc<Scope>,
    pub upvalues: Vec<Upvalue>,
}

impl VmFunction {
    pub fn name(&self) -> Option<&str> {
        self.proto.name.as_deref()
    }
    pub fn params(&self) -> &[String] {
        &self.proto.params
    }
}

/// Indexed global storage. Slot `i` is the chronicle of global `order[i]`.
pub struct VmGlobals {
    pub names: HashMap<String, u16>,
    pub order: Vec<String>,
    pub slots: Vec<Vec<Value>>,
}

impl VmGlobals {
    pub fn new(names: Vec<String>) -> Self {
        let mut map = HashMap::with_capacity(names.len());
        for (i, n) in names.iter().enumerate() {
            map.insert(n.clone(), i as u16);
        }
        let slots = vec![Vec::new(); names.len()];
        VmGlobals {
            names: map,
            order: names,
            slots,
        }
    }

    pub fn ensure(&mut self, name: &str) -> u16 {
        if let Some(id) = self.names.get(name) {
            return *id;
        }
        let id = self.order.len() as u16;
        self.names.insert(name.to_string(), id);
        self.order.push(name.to_string());
        self.slots.push(Vec::new());
        id
    }

    /// Produce the same HashMap snapshot shape as `Env::snapshot`.
    pub fn snapshot(&self) -> HashMap<String, Vec<Value>> {
        let mut out = HashMap::new();
        for (id, name) in self.order.iter().enumerate() {
            if let Some(chron) = self.slots.get(id) {
                if !chron.is_empty() {
                    out.insert(name.clone(), chron.clone());
                }
            }
        }
        out
    }

    /// Replace every global chronicle from a `freeze()` moment.
    pub fn restore(&mut self, snapshot: &HashMap<String, Vec<Value>>) {
        for chron in self.slots.iter_mut() {
            chron.clear();
        }
        for (name, chron) in snapshot {
            let id = self.ensure(name) as usize;
            self.slots[id] = chron.clone();
        }
    }
}

/// Compile and run a whole program in fast mode.
pub(crate) fn run_program(
    interp: &mut Interpreter,
    program: &Program,
) -> ChronResult<()> {
    // Seed the compiler's global table from the live Env (builtins + args).
    let initial: Vec<String> = Env::snapshot(&interp.global)
        .keys()
        .cloned()
        .collect();

    let compiled = compiler::compile_program(program, initial);

    let mut globals = VmGlobals::new(compiled.global_names.clone());
    let env_snapshot = Env::snapshot(&interp.global);
    for (name, chron) in &env_snapshot {
        let id = globals.ensure(name) as usize;
        globals.slots[id] = chron.clone();
    }
    let globals = Rc::new(RefCell::new(globals));
    interp.vm_globals = Some(globals);

    let root = Scope::new(None);
    let proto = compiled.main;
    machine::execute(interp, &proto, root, &[])?;
    Ok(())
}

/// Invoke a VM closure from the shared `Interpreter::call_value` path.
pub(crate) fn call_vm_function(
    interp: &mut Interpreter,
    func: Rc<VmFunction>,
    args: &[Value],
) -> ChronResult<Value> {
    let closure = func.closure.clone();
    let root = match interp.vm_scope_pool.borrow_mut().pop() {
        Some(s) => {
            s.reuse(closure);
            s
        }
        None => Scope::new(Some(closure)),
    };
    {
        let mut bank = root.bank.borrow_mut();
        for (i, arg) in args.iter().enumerate() {
            if bank.len() <= i {
                bank.resize_with(i + 1, Vec::new);
            }
            // Parameters are defined (single-entry chronicle), not appended.
            // Clear first so a pooled chronicle keeps its allocation.
            bank[i].clear();
            bank[i].push(arg.clone());
        }
    }
    let proto = func.proto.clone();
    let result = machine::execute(interp, &proto, root.clone(), &func.upvalues);
    // Recycle the root scope when no returned closure captured it.
    if Rc::strong_count(&root) == 1 {
        root.detach();
        interp.vm_scope_pool.borrow_mut().push(root);
    }
    result
}
