//! AST → bytecode compiler with lexical scope analysis.
//!
//! Scope model
//! -----------
//! Every lexical scope (global, function root, block, if-branch, loop body)
//! gets a [`ScopeInfo`] with its own slot numbering. At runtime each scope is
//! a chronicled slot bank (`Rc<RefCell<Vec<Vec<Value>>>>`). A variable
//! reference resolves to a [`Loc`]:
//! * names declared in the same function are `Local(depth, slot)` where depth
//!   counts scope links from the use site to the declaring scope;
//! * names from an enclosing function are captured `Up` values;
//! * everything else is a `Global` id (the global bank also holds builtins).
//!
//! Function declaration names are hoisted within their containing scope so
//! recursion and sibling calls resolve; ordinary assignments are declared
//! sequentially in the innermost scope, which mirrors the tree-walker's
//! runtime scope-chain assignment closely.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::ast::{AssignOp, Expr, Program, Stmt, StmtKind};

use super::analysis::{collect_assigned_names, collect_temporal_names};
use super::op::{Kind, Loc, Op, Proto, UpDesc};

/// Compile-time scope record.
pub(crate) struct ScopeInfo {
    parent: Option<usize>,
    names: HashMap<String, u16>,
    next_slot: u16,
    /// True for a function's root scope (as opposed to blocks/loops).
    func_root: bool,
    /// Whether this scope has a real runtime bank. Scopes that declare no
    /// names are elided at runtime (no PushScope/PopScope), so depth
    /// calculations count only runtime scopes.
    runtime: bool,
}

/// A loop's jump-patching state.
pub(crate) struct LoopCtx {
    /// Scope id of the loop body (the scope pushed once per iteration).
    pub(crate) body_scope: usize,
    pub(crate) breaks: Vec<usize>,
    pub(crate) continues: Vec<usize>,
    /// For `while`, the condition label; `None` for `for` (patched later).
    pub(crate) cont_label: Option<usize>,
}

pub(crate) struct Compiler {
    pub scopes: Vec<ScopeInfo>,
    pub current: usize,
    pub globals: HashMap<String, u16>,
    pub global_names: Vec<String>,
    /// Names that genuinely live in the global Env (builtins, arguments and
    /// names assigned directly at top level). Speculative globals created by
    /// unresolved reads are NOT in this set, so they cannot hijack a later
    /// function-local assignment.
    pub global_decl: HashSet<String>,
    /// Proto currently being emitted (the top-level script initially).
    pub proto: Proto,
    pub loops: Vec<LoopCtx>,
    /// Captured variables of the function currently being built:
    /// `(target scope id, target slot, kind)`.
    pub up_targets: Vec<(usize, u16, Kind)>,
    /// Names whose history is observed anywhere in the program. Any binding
    /// with one of these names keeps a full chronicle; all others are plain.
    pub temporal: HashSet<String>,
    /// True when the `range` name is the pristine builtin (never assigned).
    pub range_safe: bool,
}

/// Result of compiling a whole program.
pub(crate) struct Compiled {
    pub main: Proto,
    pub global_names: Vec<String>,
    pub temporal: HashSet<String>,
}

pub(crate) fn compile_program(
    program: &Program,
    initial_globals: Vec<String>,
) -> Compiled {
    let temporal = collect_temporal_names(program);
    let assigned = collect_assigned_names(program);
    let mut c = Compiler::new(initial_globals, temporal.clone());
    // The counted-range specialization is only valid when `range` is the
    // pristine builtin (installed global, never assigned anywhere).
    c.range_safe = !assigned.contains("range") && c.globals.contains_key("range");
    // Pre-declare every name assigned directly at top level so function bodies
    // compiled before a later top-level assignment still resolve it globally.
    for stmt in &program.statements {
        if let StmtKind::Expr(e) = &stmt.kind {
            let mut names = Vec::new();
            collect_assign_names(e, &mut names);
            for n in names {
                c.declare_global(&n);
            }
        }
        if let StmtKind::FuncDecl { name, .. } = &stmt.kind {
            c.declare_global(name);
        }
    }
    c.compile_scoped_stmts(&program.statements);
    c.proto.ops.push(Op::Null);
    c.proto.ops.push(Op::Return);
    Compiled {
        main: c.proto,
        global_names: c.global_names,
        temporal,
    }
}

/// Collect Var targets of assignment nodes (following chained RHS assigns).
fn collect_assign_names(e: &Expr, out: &mut Vec<String>) {
    if let Expr::Assign { target, value, .. } = e {
        if let Expr::Var(n) = &**target {
            out.push(n.clone());
        }
        collect_assign_names(value, out);
    }
}

/// Whether a statement list declares any name directly in its own scope
/// (function names or assignment targets of direct expression statements).
/// `extra_var` accounts for a `for` loop variable owned by the body scope.
/// Declarations nested inside blocks/if/loop bodies belong to those scopes.
fn scope_has_direct_decl(stmts: &[Stmt], extra_var: Option<&str>) -> bool {
    if extra_var.is_some() {
        return true;
    }
    for s in stmts {
        match &s.kind {
            StmtKind::FuncDecl { .. } => return true,
            StmtKind::Expr(e) => {
                let mut names = Vec::new();
                collect_assign_names(e, &mut names);
                if !names.is_empty() {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

impl Compiler {
    fn new(initial_globals: Vec<String>, temporal: HashSet<String>) -> Self {
        let mut globals = HashMap::new();
        let mut global_names = Vec::new();
        let mut global_decl = HashSet::new();
        for name in initial_globals {
            if !globals.contains_key(&name) {
                let id = global_names.len() as u16;
                globals.insert(name.clone(), id);
                global_names.push(name.clone());
                global_decl.insert(name);
            }
        }
        let global_scope = ScopeInfo {
            parent: None,
            names: HashMap::new(),
            next_slot: 0,
            func_root: false,
            runtime: false,
        };
        Compiler {
            scopes: vec![global_scope],
            current: 0,
            globals,
            global_names,
            global_decl,
            temporal,
            proto: Proto::new(None, Vec::new()),
            loops: Vec::new(),
            up_targets: Vec::new(),
            range_safe: true,
        }
    }

    /// Cell kind for a binding name: chronicle only when its history is
    /// observed somewhere in the program.
    pub(crate) fn kind_of(&self, name: &str) -> Kind {
        if self.temporal.contains(name) {
            Kind::Chron
        } else {
            Kind::Val
        }
    }

    /// Mark a name as a real top-level global and intern its id.
    pub(crate) fn declare_global(&mut self, name: &str) -> u16 {
        self.global_decl.insert(name.to_string());
        self.intern_global(name)
    }

    // ------------------------------------------------------------------
    // Emit helpers
    // ------------------------------------------------------------------

    pub(crate) fn emit(&mut self, op: Op) -> usize {
        let idx = self.proto.ops.len();
        self.proto.ops.push(op);
        idx
    }

    pub(crate) fn here(&self) -> usize {
        self.proto.ops.len()
    }

    pub(crate) fn patch(&mut self, idx: usize, target: usize) {
        match &mut self.proto.ops[idx] {
            Op::Jump(t) | Op::JumpIfFalse(t) | Op::JumpIfTrue(t) => *t = target,
            _ => panic!("patch target is not a jump"),
        }
    }

    pub(crate) fn alloc_temp(&mut self) -> u16 {
        let t = self.proto.temps;
        self.proto.temps += 1;
        t
    }

    // ------------------------------------------------------------------
    // Scope / slot management
    // ------------------------------------------------------------------

    fn enter_scope(&mut self, func_root: bool, runtime: bool) -> usize {
        let id = self.scopes.len();
        self.scopes.push(ScopeInfo {
            parent: Some(self.current),
            names: HashMap::new(),
            next_slot: 0,
            func_root,
            runtime,
        });
        self.current = id;
        id
    }

    /// Number of runtime scope links from the runtime scope active at
    /// `from_scope` up to `target` (which must itself be a runtime scope).
    pub(crate) fn runtime_depth(&self, from_scope: usize, target: usize) -> u16 {
        // Find the nearest runtime scope at or above `from_scope`.
        let mut rt = from_scope;
        while !self.scopes[rt].runtime {
            match self.scopes[rt].parent {
                Some(p) => rt = p,
                None => break,
            }
        }
        let mut depth = 0u16;
        let mut cur = rt;
        while cur != target {
            let p = self.scopes[cur]
                .parent
                .expect("target scope not on chain");
            cur = p;
            if self.scopes[cur].runtime {
                depth += 1;
            }
        }
        depth
    }

    fn leave_to(&mut self, scope: usize) {
        self.current = scope;
    }

    /// Declare a name in the current scope, returning its slot.
    pub(crate) fn declare(&mut self, name: &str) -> u16 {
        if self.current == 0 {
            return self.intern_global(name);
        }
        let scope = &mut self.scopes[self.current];
        if let Some(slot) = scope.names.get(name) {
            return *slot;
        }
        let slot = scope.next_slot;
        scope.next_slot += 1;
        scope.names.insert(name.to_string(), slot);
        slot
    }

    pub(crate) fn intern_global(&mut self, name: &str) -> u16 {
        if let Some(id) = self.globals.get(name) {
            return *id;
        }
        let id = self.global_names.len() as u16;
        self.globals.insert(name.to_string(), id);
        self.global_names.push(name.to_string());
        id
    }

    /// Enter a nested lexical scope, emitting `PushScope` only when it is a
    /// real runtime bank.
    pub(crate) fn open_scope(&mut self, runtime: bool) -> usize {
        if runtime {
            self.emit(Op::PushScope);
        }
        self.enter_scope(false, runtime)
    }

    /// Compile-time close of a scope opened with [`Self::open_scope`].
    pub(crate) fn close_scope(&mut self, scope: usize) {
        let parent = self.scopes[scope].parent.unwrap_or(0);
        self.leave_to(parent);
        if self.scopes[scope].runtime {
            self.emit(Op::PopScope);
        }
    }

    /// Walk from the current scope up to the current function root, returning
    /// `(func_root_id, depth_to_root)`; at top level returns `(0, 0)` with the
    /// global id acting as the boundary.
    fn func_boundary(&self) -> (usize, u16) {
        let mut cur = self.current;
        let mut depth = 0u16;
        loop {
            if self.scopes[cur].func_root {
                return (cur, depth);
            }
            match self.scopes[cur].parent {
                Some(p) => {
                    cur = p;
                    depth += 1;
                }
                None => return (0, depth),
            }
        }
    }

    /// Resolve a name for a READ. Unknown names become globals (the runtime
    /// raises the undefined-variable error if the global bank lacks them).
    pub(crate) fn resolve_read(&mut self, name: &str) -> Loc {
        let kind = self.kind_of(name);
        let (root, root_depth) = self.func_boundary();
        let mut cur = self.current;
        let mut depth = 0u16;
        while cur != 0 {
            if let Some(slot) = self.scopes[cur].names.get(name).copied() {
                if cur == root || depth <= root_depth {
                    let rt_depth = self.runtime_depth(self.current, cur);
                    return Loc::Local(rt_depth, slot, kind);
                }
                // Found beyond the current function root: captured upvalue.
                return Loc::Up(self.register_up(cur, slot, kind), kind);
            }
            cur = self.scopes[cur].parent.unwrap();
            depth += 1;
        }
        let _ = root;
        Loc::Global(self.intern_global(name), kind)
    }

    /// Resolve a name for an ASSIGNMENT. Mirrors `Env::assign`: mutate an
    /// existing binding anywhere on the chain (including globals); otherwise
    /// create the chronicle in the innermost scope.
    pub(crate) fn resolve_assign(&mut self, name: &str) -> Loc {
        let kind = self.kind_of(name);
        let (root, root_depth) = self.func_boundary();
        let mut cur = self.current;
        let mut depth = 0u16;
        while cur != 0 {
            if let Some(slot) = self.scopes[cur].names.get(name).copied() {
                if cur == root || depth <= root_depth {
                    let rt_depth = self.runtime_depth(self.current, cur);
                    return Loc::Local(rt_depth, slot, kind);
                }
                return Loc::Up(self.register_up(cur, slot, kind), kind);
            }
            cur = self.scopes[cur].parent.unwrap();
            depth += 1;
        }
        if self.global_decl.contains(name) {
            return Loc::Global(self.intern_global(name), kind);
        }
        // Brand new binding in the current (innermost) scope.
        let slot = self.declare(name);
        if self.current == 0 {
            // A top-level assignment always creates a real global.
            self.global_decl.insert(name.to_string());
            Loc::Global(slot, kind)
        } else {
            // The declaring scope must be runtime (the declaration scan marks
            // it); depth from the current scope to it is zero here.
            Loc::Local(0, slot, kind)
        }
    }

    fn register_up(&mut self, scope_id: usize, slot: u16, kind: Kind) -> u16 {
        if let Some((idx, _)) = self
            .up_targets
            .iter()
            .enumerate()
            .find(|(_, (s, sl, _))| *s == scope_id && *sl == slot)
        {
            return idx as u16;
        }
        let idx = self.up_targets.len() as u16;
        self.up_targets.push((scope_id, slot, kind));
        idx
    }

    // ------------------------------------------------------------------
    // Function compilation (save/restore the active proto)
    // ------------------------------------------------------------------

    /// Compile a function body into a Proto plus its captured-variable
    /// descriptors. The current scope is restored to the definition scope.
    pub(crate) fn build_function(
        &mut self,
        name: Option<String>,
        params: Vec<String>,
        body: &[Stmt],
    ) -> (Proto, Vec<UpDesc>) {
        let def_scope = self.current;
        let saved_proto = std::mem::replace(
            &mut self.proto,
            Proto::new(name, params.clone()),
        );
        let saved_loops = std::mem::take(&mut self.loops);
        let saved_ups = std::mem::take(&mut self.up_targets);

        let func_scope = self.enter_scope(true, true);
        for p in &params {
            self.declare(p);
        }
        self.compile_scoped_stmts(body);
        self.proto.ops.push(Op::Null);
        self.proto.ops.push(Op::Return);
        let proto = std::mem::replace(&mut self.proto, saved_proto);

        let targets = std::mem::replace(&mut self.up_targets, saved_ups);
        self.loops = saved_loops;
        self.leave_to(def_scope);
        let _ = func_scope;

        let caps = targets
            .into_iter()
            .map(|(sid, slot, kind)| UpDesc {
                depth: self.runtime_depth(def_scope, sid),
                slot,
                kind,
            })
            .collect();
        (proto, caps)
    }

    // ------------------------------------------------------------------
    // Statements
    // ------------------------------------------------------------------

    /// Pre-declare directly-nested function names (hoisting), then compile.
    pub(crate) fn compile_scoped_stmts(&mut self, stmts: &[Stmt]) {
        for s in stmts {
            if let StmtKind::FuncDecl { name, .. } = &s.kind {
                self.declare(name);
            }
        }
        for s in stmts {
            self.compile_stmt(s);
        }
    }

    fn compile_stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Expr(e) => {
                super::expr::compile_expr(self, e);
                self.emit(Op::Pop);
            }

            StmtKind::Block(body) => {
                let runtime = scope_has_direct_decl(body, None);
                let scope = self.open_scope(runtime);
                self.compile_scoped_stmts(body);
                self.close_scope(scope);
            }

            StmtKind::FuncDecl {
                name,
                params,
                body,
            } => {
                let (proto, caps) = self.build_function(
                    Some(name.clone()),
                    params.clone(),
                    body,
                );
                self.emit(Op::MakeFunc {
                    proto: Rc::new(proto),
                    caps,
                });
                let loc = self.resolve_read(name);
                self.emit(Op::Define(loc));
            }

            StmtKind::If {
                branches,
                else_body,
            } => {
                let mut end_jumps = Vec::new();
                let mut pending_false: Vec<usize> = Vec::new();
                for (cond, body) in branches {
                    super::expr::compile_expr(self, cond);
                    let jf = self.emit(Op::JumpIfFalse(0));
                    pending_false.push(jf);
                    let runtime = scope_has_direct_decl(body, None);
                    let scope = self.open_scope(runtime);
                    self.compile_scoped_stmts(body);
                    self.close_scope(scope);
                    let je = self.emit(Op::Jump(0));
                    end_jumps.push(je);
                    // False branch lands at the next condition / else / end.
                    let next = self.here();
                    for jf in pending_false.drain(..) {
                        self.patch(jf, next);
                    }
                }
                if let Some(body) = else_body {
                    let runtime = scope_has_direct_decl(body, None);
                    let scope = self.open_scope(runtime);
                    self.compile_scoped_stmts(body);
                    self.close_scope(scope);
                }
                let end = self.here();
                for je in end_jumps {
                    self.patch(je, end);
                }
            }

            StmtKind::While { condition, body } => {
                let start = self.here();
                super::expr::compile_expr(self, condition);
                let jfalse = self.emit(Op::JumpIfFalse(0));

                // Loop bodies always own a runtime scope (also the unwind
                // target for break/continue).
                let body_scope = self.open_scope(true);
                self.loops.push(LoopCtx {
                    body_scope,
                    breaks: Vec::new(),
                    continues: Vec::new(),
                    cont_label: Some(start),
                });
                self.compile_scoped_stmts(body);
                let ctx = self.loops.pop().unwrap();
                self.close_scope(body_scope);
                self.emit(Op::Jump(start));

                let end = self.here();
                self.patch(jfalse, end);
                for j in ctx.breaks {
                    self.patch(j, end);
                }
            }

            StmtKind::For {
                variable,
                iterable,
                body,
            } => {
              if super::loops::try_counted_range(self, variable, iterable, body) {
                  // Fused counted range loop emitted.
              } else {
                // Materialize the iterable once.
                super::expr::compile_expr(self, iterable);
                self.emit(Op::IterList);
                let t_iter = self.alloc_temp();
                let t_idx = self.alloc_temp();
                self.emit(Op::TempSet(t_iter));
                self.emit(Op::Num(0.0));
                self.emit(Op::TempSet(t_idx));

                let start = self.here();
                self.emit(Op::TempGet(t_idx));
                self.emit(Op::TempGet(t_iter));
                self.emit(Op::Len);
                self.emit(Op::Bin(crate::ast::BinOp::Lt));
                let jfalse = self.emit(Op::JumpIfFalse(0));

                // Fresh scope per iteration at runtime, holding the loop
                // variable and all names declared directly in the body.
                let body_scope = self.open_scope(true);
                let var_slot = self.declare(variable);
                let var_kind = self.kind_of(variable);
                self.emit(Op::TempGet(t_iter));
                self.emit(Op::TempGet(t_idx));
                self.emit(Op::IndexGet);
                self.emit(Op::Set(Loc::Local(0, var_slot, var_kind)));

                self.loops.push(LoopCtx {
                    body_scope,
                    breaks: Vec::new(),
                    continues: Vec::new(),
                    cont_label: None,
                });
                self.compile_scoped_stmts(body);
                let ctx = self.loops.pop().unwrap();
                self.close_scope(body_scope);

                let cont = self.here();
                self.emit(Op::TempGet(t_idx));
                self.emit(Op::Num(1.0));
                self.emit(Op::Bin(crate::ast::BinOp::Add));
                self.emit(Op::TempSet(t_idx));
                self.emit(Op::Jump(start));

                let end = self.here();
                self.patch(jfalse, end);
                for j in ctx.breaks {
                    self.patch(j, end);
                }
                for j in ctx.continues {
                    self.patch(j, cont);
                }
              }
            }

            StmtKind::Return(value) => {
                match value {
                    Some(e) => super::expr::compile_expr(self, e),
                    None => {
                        self.emit(Op::Null);
                    }
                };
                self.emit(Op::Return);
            }

            StmtKind::Break => {
                let pops = {
                    let ctx = self
                        .loops
                        .last()
                        .expect("break outside loop caught by parser?");
                    self.runtime_depth(self.current, ctx.body_scope) + 1
                };
                for _ in 0..pops {
                    self.emit(Op::PopScope);
                }
                let j = self.emit(Op::Jump(0));
                self.loops.last_mut().unwrap().breaks.push(j);
            }

            StmtKind::Continue => {
                let pops = {
                    let ctx = self.loops.last().unwrap();
                    self.runtime_depth(self.current, ctx.body_scope) + 1
                };
                for _ in 0..pops {
                    self.emit(Op::PopScope);
                }
                let cont_label = self.loops.last().unwrap().cont_label;
                match cont_label {
                    Some(label) => {
                        self.emit(Op::Jump(label));
                    }
                    None => {
                        let j = self.emit(Op::Jump(0));
                        self.loops.last_mut().unwrap().continues.push(j);
                    }
                }
            }

            StmtKind::Echo(args) => {
                for a in args {
                    super::expr::compile_expr(self, a);
                }
                self.emit(Op::Echo(args.len() as u16));
            }

            StmtKind::Rewind { name, amount } => {
                super::expr::compile_expr(self, amount);
                let loc = self.resolve_read(name);
                self.emit(Op::Rewind {
                    loc,
                    name: Rc::from(name.as_str()),
                });
            }
        }
    }
}

/// Map a compound assignment operator to the binary op that computes it.
pub(crate) fn compound_binop(op: AssignOp) -> crate::ast::BinOp {
    match op {
        AssignOp::AddEq => crate::ast::BinOp::Add,
        AssignOp::SubEq => crate::ast::BinOp::Sub,
        AssignOp::MulEq => crate::ast::BinOp::Mul,
        AssignOp::DivEq => crate::ast::BinOp::Div,
        AssignOp::Eq => unreachable!(),
    }
}
