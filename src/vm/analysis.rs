//! Program-wide static analysis for the bytecode compiler.
//!
//! * [`collect_temporal_names`] — names whose revision history is observed
//!   (`x@k`/`ago`, `history(x)`, `rewind x`); these bindings keep chronicles.
//! * [`collect_assigned_names`] — every name used as an assignment target,
//!   used to prove that the `range` builtin has not been shadowed.

use std::collections::HashSet;

use crate::ast::{Expr, Program, Stmt, StmtKind};

/// Names whose history is observable anywhere in the program.
pub(crate) fn collect_temporal_names(program: &Program) -> HashSet<String> {
    let mut out = HashSet::new();
    for stmt in &program.statements {
        scan_stmt_temporal(stmt, &mut out);
    }
    out
}

fn scan_stmt_temporal(stmt: &Stmt, out: &mut HashSet<String>) {
    match &stmt.kind {
        StmtKind::Expr(e) => scan_expr_temporal(e, out),
        StmtKind::Block(ss) => ss.iter().for_each(|s| scan_stmt_temporal(s, out)),
        StmtKind::FuncDecl { body, .. } => {
            body.iter().for_each(|s| scan_stmt_temporal(s, out))
        }
        StmtKind::If { branches, else_body } => {
            for (c, b) in branches {
                scan_expr_temporal(c, out);
                b.iter().for_each(|s| scan_stmt_temporal(s, out));
            }
            if let Some(b) = else_body {
                b.iter().for_each(|s| scan_stmt_temporal(s, out));
            }
        }
        StmtKind::While { condition, body } => {
            scan_expr_temporal(condition, out);
            body.iter().for_each(|s| scan_stmt_temporal(s, out));
        }
        StmtKind::For { iterable, body, .. } => {
            scan_expr_temporal(iterable, out);
            body.iter().for_each(|s| scan_stmt_temporal(s, out));
        }
        StmtKind::Return(Some(e)) => scan_expr_temporal(e, out),
        StmtKind::Echo(es) => es.iter().for_each(|e| scan_expr_temporal(e, out)),
        StmtKind::Rewind { name, amount } => {
            out.insert(name.clone());
            scan_expr_temporal(amount, out);
        }
        StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
    }
}

fn scan_expr_temporal(e: &Expr, out: &mut HashSet<String>) {
    match e {
        Expr::Temporal { target, offset } => {
            if let Expr::Var(n) = &**target {
                out.insert(n.clone());
            }
            scan_expr_temporal(offset, out);
        }
        Expr::Call { callee, args } => {
            if let Expr::Var(h) = &**callee {
                if h == "history" {
                    if let Some(Expr::Var(n)) = args.first() {
                        out.insert(n.clone());
                    }
                }
            }
            scan_expr_temporal(callee, out);
            args.iter().for_each(|a| scan_expr_temporal(a, out));
        }
        Expr::Binary { left, right, .. } => {
            scan_expr_temporal(left, out);
            scan_expr_temporal(right, out);
        }
        Expr::Unary { expr, .. } => scan_expr_temporal(expr, out),
        Expr::Assign { target, value, .. } => {
            scan_expr_temporal(target, out);
            scan_expr_temporal(value, out);
        }
        Expr::Index { target, index } => {
            scan_expr_temporal(target, out);
            scan_expr_temporal(index, out);
        }
        Expr::List(xs) => xs.iter().for_each(|x| scan_expr_temporal(x, out)),
        Expr::Map(es) => es.iter().for_each(|(k, v)| {
            scan_expr_temporal(k, out);
            scan_expr_temporal(v, out);
        }),
        Expr::Func { body, .. } => body.iter().for_each(|s| scan_stmt_temporal(s, out)),
        Expr::Num(_) | Expr::Str(_) | Expr::Bool(_) | Expr::Null | Expr::Var(_) => {}
    }
}

/// Every variable name that appears as the target of an assignment anywhere
/// (including inside nested functions).
pub(crate) fn collect_assigned_names(program: &Program) -> HashSet<String> {
    let mut out = HashSet::new();
    for stmt in &program.statements {
        scan_stmt_assigned(stmt, &mut out);
    }
    out
}

fn scan_stmt_assigned(stmt: &Stmt, out: &mut HashSet<String>) {
    match &stmt.kind {
        StmtKind::Expr(e) => scan_expr_assigned(e, out),
        StmtKind::Block(ss) => ss.iter().for_each(|s| scan_stmt_assigned(s, out)),
        StmtKind::FuncDecl { body, .. } => {
            body.iter().for_each(|s| scan_stmt_assigned(s, out))
        }
        StmtKind::If { branches, else_body } => {
            for (c, b) in branches {
                scan_expr_assigned(c, out);
                b.iter().for_each(|s| scan_stmt_assigned(s, out));
            }
            if let Some(b) = else_body {
                b.iter().for_each(|s| scan_stmt_assigned(s, out));
            }
        }
        StmtKind::While { condition, body } => {
            scan_expr_assigned(condition, out);
            body.iter().for_each(|s| scan_stmt_assigned(s, out));
        }
        StmtKind::For { iterable, body, .. } => {
            scan_expr_assigned(iterable, out);
            body.iter().for_each(|s| scan_stmt_assigned(s, out));
        }
        StmtKind::Return(Some(e)) => scan_expr_assigned(e, out),
        StmtKind::Echo(es) => es.iter().for_each(|e| scan_expr_assigned(e, out)),
        StmtKind::Rewind { amount, .. } => scan_expr_assigned(amount, out),
        StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
    }
}

fn scan_expr_assigned(e: &Expr, out: &mut HashSet<String>) {
    if let Expr::Assign { target, value, .. } = e {
        if let Expr::Var(n) = &**target {
            out.insert(n.clone());
        }
        scan_expr_assigned(value, out);
    }
    match e {
        Expr::Binary { left, right, .. } => {
            scan_expr_assigned(left, out);
            scan_expr_assigned(right, out);
        }
        Expr::Unary { expr, .. } => scan_expr_assigned(expr, out),
        Expr::Call { callee, args } => {
            scan_expr_assigned(callee, out);
            args.iter().for_each(|a| scan_expr_assigned(a, out));
        }
        Expr::Index { target, index } => {
            scan_expr_assigned(target, out);
            scan_expr_assigned(index, out);
        }
        Expr::List(xs) => xs.iter().for_each(|x| scan_expr_assigned(x, out)),
        Expr::Map(es) => es.iter().for_each(|(k, v)| {
            scan_expr_assigned(k, out);
            scan_expr_assigned(v, out);
        }),
        Expr::Func { body, .. } => body.iter().for_each(|s| scan_stmt_assigned(s, out)),
        _ => {}
    }
}
