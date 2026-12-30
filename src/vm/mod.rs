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

pub mod analysis;
pub mod cell;
pub mod compiler;
pub mod expr;
pub mod helpers;
pub mod loops;
pub mod machine;
pub mod op;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::ast::Program;
use crate::errors::ChronResult;
use crate::interp::Interpreter;
use crate::value::{Env, Value};

use cell::Cell;
use op::{Kind, Proto};

/// A runtime lexical scope: indexed cells plus its parent chain.
pub struct Scope {
    pub bank: RefCell<Vec<Cell>>,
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

    /// Reset a pooled scope for reuse: clear every cell (retaining chronicle
    /// Vec capacities where possible) and attach a new parent.
    pub fn reuse(&self, parent: Rc<Scope>) {
        let mut bank = self.bank.borrow_mut();
        for cell in bank.iter_mut() {
            cell.reset_for_reuse();
        }
        *self.parent.borrow_mut() = Some(parent);
    }

    /// Detach from the parent chain before returning to the pool.
    pub fn detach(&self) {
        *self.parent.borrow_mut() = None;
    }
}

/// A captured variable: the owning scope bank and slot. The cell kind travels
/// in each `Loc::Up`; this metadata is retained for frame/debug use.
#[derive(Clone)]
pub struct Upvalue {
    pub scope: Rc<Scope>,
    pub slot: u16,
    #[allow(dead_code)]
    pub kind: Kind,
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

/// Indexed global storage. Slot `i` is the [`Cell`] of global `order[i]`.
pub struct VmGlobals {
    pub names: HashMap<String, u16>,
    pub order: Vec<String>,
    pub slots: Vec<Cell>,
}

impl VmGlobals {
    pub fn new(names: Vec<String>) -> Self {
        let mut map = HashMap::with_capacity(names.len());
        for (i, n) in names.iter().enumerate() {
            map.insert(n.clone(), i as u16);
        }
        let slots = vec![Cell::Empty; names.len()];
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
        self.slots.push(Cell::Empty);
        id
    }

    /// Produce the same HashMap snapshot shape as `Env::snapshot`. Chronicle
    /// cells serialize their full log; plain cells serialize their current
    /// value as a one-element log (history is unobservable for them).
    pub fn snapshot(&self) -> HashMap<String, Vec<Value>> {
        let mut out = HashMap::new();
        for (id, name) in self.order.iter().enumerate() {
            if let Some(cell) = self.slots.get(id) {
                let entry = match cell {
                    Cell::Chron(c) if !c.is_empty() => Some(c.clone()),
                    Cell::Val(v) => Some(vec![v.clone()]),
                    _ => None,
                };
                if let Some(chron) = entry {
                    out.insert(name.clone(), chron);
                }
            }
        }
        out
    }

    /// Replace every global cell from a `freeze()` moment. Restored data is
    /// stored as a chronicle (full fidelity); subsequent plain writes replace.
    pub fn restore(&mut self, snapshot: &HashMap<String, Vec<Value>>) {
        for cell in self.slots.iter_mut() {
            *cell = Cell::Empty;
        }
        for (name, chron) in snapshot {
            let id = self.ensure(name) as usize;
            self.slots[id] = Cell::Chron(chron.clone());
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
        // Temporal globals keep their full log; everyone else gets a plain
        // cell holding just the current revision.
        if compiled.temporal.contains(name) {
            globals.slots[id] = Cell::Chron(chron.clone());
        } else {
            let current = chron.last().cloned().unwrap_or(Value::Null);
            globals.slots[id] = Cell::Val(current);
        }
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
                bank.resize_with(i + 1, || Cell::Empty);
            }
            // Parameters use define semantics (a single-entry chronicle).
            // Initializing as Chron is safe for plain params too: reads take
            // the latest value and the first plain write converts the cell.
            match &mut bank[i] {
                Cell::Chron(v) => {
                    v.clear();
                    v.push(arg.clone());
                }
                other => *other = Cell::Chron(vec![arg.clone()]),
            }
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
