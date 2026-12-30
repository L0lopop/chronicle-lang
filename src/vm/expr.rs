//! Expression compiler: turns [`Expr`] trees into [`Op`] sequences.
//!
//! Assignment compilation is here too, including recursive copy-on-write
//! index targets (`a[i][j] = v`).

use std::rc::Rc;

use crate::ast::{AssignOp, BinOp, Expr};

use super::compiler::{compound_binop, Compiler};
use super::op::{Loc, Op};

pub(crate) fn compile_expr(c: &mut Compiler, e: &Expr) {
    match e {
        Expr::Num(n) => {
            c.emit(Op::Num(*n));
        }
        Expr::Str(s) => {
            c.emit(Op::Str(Rc::from(s.as_str())));
        }
        Expr::Bool(b) => {
            c.emit(if *b { Op::True } else { Op::False });
        }
        Expr::Null => {
            c.emit(Op::Null);
        }

        Expr::Var(name) => {
            let loc = c.resolve_read(name);
            c.emit(Op::Get(loc));
        }

        Expr::List(items) => {
            for it in items {
                compile_expr(c, it);
            }
            c.emit(Op::List(items.len() as u16));
        }

        Expr::Map(entries) => {
            for (k, v) in entries {
                compile_expr(c, k);
                compile_expr(c, v);
            }
            c.emit(Op::Map(entries.len() as u16));
        }

        Expr::Func {
            name,
            params,
            body,
        } => {
            let (proto, caps) =
                c.build_function(name.clone(), params.clone(), body);
            c.emit(Op::MakeFunc {
                proto: Rc::new(proto),
                caps,
            });
        }

        Expr::Assign { target, op, value } => {
            compile_assignment(c, target, *op, value);
        }

        Expr::Binary { op, left, right } => match op {
            BinOp::And => {
                compile_expr(c, left);
                c.emit(Op::Dup);
                let jf = c.emit(Op::JumpIfFalse(0));
                c.emit(Op::Pop);
                compile_expr(c, right);
                let end = c.here();
                c.patch(jf, end);
            }
            BinOp::Or => {
                compile_expr(c, left);
                c.emit(Op::Dup);
                let jt = c.emit(Op::JumpIfTrue(0));
                c.emit(Op::Pop);
                compile_expr(c, right);
                let end = c.here();
                c.patch(jt, end);
            }
            other => {
                compile_expr(c, left);
                compile_expr(c, right);
                c.emit(Op::Bin(*other));
            }
        },

        Expr::Unary { op, expr } => {
            compile_expr(c, expr);
            match op {
                crate::ast::UnOp::Neg => c.emit(Op::Neg),
                crate::ast::UnOp::Not => c.emit(Op::Not),
            };
        }

        Expr::Call { callee, args } => {
            // Special form: history(variable) returns the full chronicle.
            if let Expr::Var(hname) = &**callee {
                if hname == "history" {
                    if args.len() == 1 {
                        if let Expr::Var(vname) = &args[0] {
                            let loc = c.resolve_read(vname);
                            c.emit(Op::History {
                                loc,
                                name: Rc::from(vname.as_str()),
                            });
                            return;
                        }
                    }
                    c.emit(Op::Error(Rc::from(
                        "history() expects one variable name, e.g. history(score)",
                    )));
                    return;
                }
            }
            compile_expr(c, callee);
            for a in args {
                compile_expr(c, a);
            }
            c.emit(Op::Call(args.len() as u16));
        }

        Expr::Index { target, index } => {
            compile_expr(c, target);
            compile_expr(c, index);
            c.emit(Op::IndexGet);
        }

        Expr::Temporal { target, offset } => {
            if let Expr::Var(name) = &**target {
                let loc = c.resolve_read(name);
                compile_expr(c, offset);
                c.emit(Op::Temporal {
                    loc,
                    name: Rc::from(name.as_str()),
                });
            } else {
                // Matches the tree-walker's error, raised before offset eval.
                c.emit(Op::Error(Rc::from(
                    "The '@' / 'ago' operator can only read a variable's history (e.g. score@1)",
                )));
            }
        }
    }
}

/// Compile an assignment expression, leaving the assigned value on the stack.
fn compile_assignment(
    c: &mut Compiler,
    target: &Expr,
    op: AssignOp,
    value: &Expr,
) {
    // Fused read-modify-write for `x <op>= rhs` on a plain variable. The
    // initial Get is emitted before the RHS so evaluation order matches the
    // tree-walker (target is read before the RHS is evaluated).
    if op != AssignOp::Eq {
        if let Expr::Var(name) = target {
            let loc = c.resolve_assign(name);
            c.emit(Op::Get(loc));
            compile_expr(c, value);
            c.emit(Op::Rmw {
                loc,
                op: compound_binop(op),
            });
            return;
        }
        // Compound assignment through an index: general COW path.
        compile_expr(c, target);
        compile_expr(c, value);
        c.emit(Op::Bin(compound_binop(op)));
    } else {
        compile_expr(c, value);
    }

    // Store the result while leaving the assigned value on the stack.
    match target {
        Expr::Var(name) => {
            // Fused Dup+Set+keep in one opcode.
            let loc = c.resolve_assign(name);
            c.emit(Op::Store(loc));
        }
        _ => {
            // Index chains consume the value, so duplicate for the result.
            c.emit(Op::Dup);
            compile_store(c, target);
        }
    }
}

/// Emit the store path for an assignment target. Assumes the value to store is
/// on top of the stack; consumes it.
fn compile_store(c: &mut Compiler, target: &Expr) {
    match target {
        Expr::Var(name) => {
            let loc = c.resolve_assign(name);
            c.emit(Op::Set(loc));
        }
        Expr::Index { target: base, index } => {
            // Stack: [value]; push key then container, then COW-update.
            compile_expr(c, index);
            compile_expr(c, base);
            c.emit(Op::IndexSet);
            // The updated container is now the value to store into `base`.
            compile_store(c, base);
        }
        _ => {
            c.emit(Op::Error(Rc::from(
                "Invalid assignment target (expected a variable or an index)",
            )));
        }
    }
}

/// Resolve a location for direct use by the machine (kept for symmetry).
#[allow(dead_code)]
pub(crate) fn loc_of(c: &mut Compiler, name: &str) -> Loc {
    c.resolve_read(name)
}
