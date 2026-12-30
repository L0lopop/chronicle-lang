//! Fused loop lowerings.
//!
//! Currently: a counted, sign-aware `for i in range(...)` loop that keeps the
//! running value in a bytecode temp instead of materializing the range list
//! and indexing it every iteration. The per-iteration lexical scope is still
//! created, so closures capture the correct binding and break/continue unwind
//! exactly as in the generic lowering.

use std::rc::Rc;

use crate::ast::{Expr, Stmt};

use super::compiler::{Compiler, LoopCtx};
use super::expr::compile_expr;
use super::op::{Loc, Op};

/// Try to compile `for <var> in range(<args>) { body }` as a fused numeric
/// loop. Returns `true` when it emitted the loop; `false` means the caller
/// should use the generic iterable lowering.
pub(crate) fn try_counted_range(
    c: &mut Compiler,
    variable: &str,
    iterable: &Expr,
    body: &[Stmt],
) -> bool {
    let (callee, args) = match iterable {
        Expr::Call { callee, args } => (&**callee, args),
        _ => return false,
    };
    let is_range = matches!(callee, Expr::Var(n) if n == "range");
    if !is_range || !c.range_safe || !(1..=3).contains(&args.len()) {
        return false;
    }

    let zero = Expr::Num(0.0);
    let one = Expr::Num(1.0);
    let (start_e, stop_e, step_e): (&Expr, &Expr, &Expr) = match args.len() {
        1 => (&zero, &args[0], &one),
        2 => (&args[0], &args[1], &one),
        _ => (&args[0], &args[1], &args[2]),
    };

    let t_val = c.alloc_temp();
    let t_stop = c.alloc_temp();
    let t_step = c.alloc_temp();

    // Bounds are evaluated once, in range-argument order.
    compile_expr(c, start_e);
    c.emit(Op::TempSet(t_val));
    compile_expr(c, stop_e);
    c.emit(Op::TempSet(t_stop));
    compile_expr(c, step_e);
    // Keep a copy of step for the zero check, then store it.
    c.emit(Op::Dup);
    c.emit(Op::TempSet(t_step));
    c.emit(Op::Num(0.0));
    c.emit(Op::Bin(crate::ast::BinOp::Eq));
    let skip_zero_err = c.emit(Op::JumpIfFalse(0));
    c.emit(Op::Error(Rc::from("range() step cannot be zero")));
    c.patch(skip_zero_err, c.here());

    let cond = c.here();
    let cond_op = c.emit(Op::ForNumCond {
        val: t_val,
        stop: t_stop,
        step: t_step,
        end: 0,
    });

    // Fresh scope per iteration (pooled when not captured by a closure).
    let body_scope = c.open_scope(true);
    let var_slot = c.declare(variable);
    let var_kind = c.kind_of(variable);
    c.emit(Op::TempGet(t_val));
    c.emit(Op::Set(Loc::Local(0, var_slot, var_kind)));

    c.loops.push(LoopCtx {
        body_scope,
        breaks: Vec::new(),
        continues: Vec::new(),
        cont_label: None,
    });
    c.compile_scoped_stmts(body);
    let ctx = c.loops.pop().unwrap();
    c.close_scope(body_scope);

    // `continue` lands here: advance the counter, then re-check.
    let cont = c.here();
    c.emit(Op::ForNumStep {
        val: t_val,
        step: t_step,
    });
    c.emit(Op::Jump(cond));

    let end = c.here();
    if let Op::ForNumCond { end: target, .. } = &mut c.proto.ops[cond_op] {
        *target = end;
    }
    for j in ctx.breaks {
        c.patch(j, end);
    }
    for j in ctx.continues {
        c.patch(j, cont);
    }
    true
}
