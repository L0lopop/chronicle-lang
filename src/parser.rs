//! Recursive-descent parser for Chronicle (see ast.rs for the tree).
//!
//! Newlines are not tokens; the grammar determines where statements end.
//! The one line-sensitive rule: a bare `return` / `echo` only consumes
//! arguments that begin on the same source line as the keyword.

use crate::ast::{AssignOp, BinOp, Expr, Program, Stmt, StmtKind, UnOp};
use crate::errors::{ChronError, ChronResult};
use crate::lexer::{Tok, Token};

pub struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    pub fn new(tokens: Vec<Token>) -> Self {
        Parser { tokens, pos: 0 }
    }

    pub fn parse(mut self) -> ChronResult<Program> {
        let mut statements = Vec::new();
        while !self.at(Tok::Eof) {
            if self.accept(Tok::Semi) {
                continue;
            }
            statements.push(self.statement()?);
            self.accept(Tok::Semi);
        }
        Ok(Program { statements })
    }

    // ---------- token helpers ----------
    fn peek(&self) -> &Token {
        &self.tokens[self.pos]
    }

    fn advance(&mut self) -> Token {
        let tok = self.tokens[self.pos].clone();
        if self.pos < self.tokens.len() - 1 {
            self.pos += 1;
        }
        tok
    }

    fn at(&self, kind: Tok) -> bool {
        std::mem::discriminant(&self.peek().kind) == std::mem::discriminant(&kind)
    }

    fn accept(&mut self, kind: Tok) -> bool {
        if self.at(kind) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: Tok, message: &str) -> ChronResult<Token> {
        if self.at(kind.clone()) {
            Ok(self.advance())
        } else {
            Err(ChronError::at(
                format!("{}; found {:?}", message, self.peek().kind),
                self.peek().line,
            ))
        }
    }

    fn expect_ident(&mut self, message: &str) -> ChronResult<(String, usize)> {
        if let Tok::Ident(name) = &self.peek().kind {
            let name = name.clone();
            let line = self.peek().line;
            self.advance();
            Ok((name, line))
        } else {
            Err(ChronError::at(
                format!("{}; found {:?}", message, self.peek().kind),
                self.peek().line,
            ))
        }
    }

    // ---------- statements ----------
    fn statement(&mut self) -> ChronResult<Stmt> {
        let line = self.peek().line;
        let kind = match self.peek().kind {
            Tok::Func => self.func_decl()?,
            Tok::If => self.if_stmt()?,
            Tok::While => self.while_stmt()?,
            Tok::For => self.for_stmt()?,
            Tok::Return => StmtKind::Return(self.return_stmt()?),
            Tok::Break => {
                self.advance();
                StmtKind::Break
            }
            Tok::Continue => {
                self.advance();
                StmtKind::Continue
            }
            Tok::Echo => StmtKind::Echo(self.echo_stmt()?),
            Tok::Rewind => self.rewind_stmt()?,
            Tok::LBrace => StmtKind::Block(self.block()?),
            _ => StmtKind::Expr(self.assignment()?),
        };
        Ok(Stmt { kind, line })
    }

    fn block(&mut self) -> ChronResult<Vec<Stmt>> {
        self.expect(Tok::LBrace, "Expected '{' to start a block")?;
        let mut statements = Vec::new();
        while !self.at(Tok::RBrace) && !self.at(Tok::Eof) {
            if self.accept(Tok::Semi) {
                continue;
            }
            statements.push(self.statement()?);
            self.accept(Tok::Semi);
        }
        self.expect(Tok::RBrace, "Expected '}' to close a block")?;
        Ok(statements)
    }

    fn func_decl(&mut self) -> ChronResult<StmtKind> {
        self.advance(); // FUNC
        let (name, _) = self.expect_ident("Expected function name after 'func'")?;
        let params = self.param_list()?;
        let body = self.block()?;
        Ok(StmtKind::FuncDecl {
            name,
            params,
            body,
        })
    }

    fn param_list(&mut self) -> ChronResult<Vec<String>> {
        self.expect(Tok::LParen, "Expected '(' after function name")?;
        let mut params = Vec::new();
        if !self.at(Tok::RParen) {
            let (name, _) = self.expect_ident("Expected parameter name")?;
            params.push(name);
            while self.accept(Tok::Comma) {
                let (name, _) = self.expect_ident("Expected parameter name after ','")?;
                params.push(name);
            }
        }
        self.expect(Tok::RParen, "Expected ')' after parameters")?;
        Ok(params)
    }

    fn if_stmt(&mut self) -> ChronResult<StmtKind> {
        self.advance(); // IF
        let mut branches = Vec::new();
        let condition = self.expr()?;
        let then_body = self.block()?;
        branches.push((condition, then_body));
        let mut else_body = None;
        while self.accept(Tok::Else) {
            if self.accept(Tok::If) {
                let condition = self.expr()?;
                let body = self.block()?;
                branches.push((condition, body));
            } else {
                else_body = Some(self.block()?);
                break;
            }
        }
        Ok(StmtKind::If {
            branches,
            else_body,
        })
    }

    fn while_stmt(&mut self) -> ChronResult<StmtKind> {
        self.advance();
        let condition = self.expr()?;
        let body = self.block()?;
        Ok(StmtKind::While { condition, body })
    }

    fn for_stmt(&mut self) -> ChronResult<StmtKind> {
        self.advance();
        let (variable, _) = self.expect_ident("Expected loop variable after 'for'")?;
        self.expect(Tok::In, "Expected 'in' after loop variable")?;
        let iterable = self.expr()?;
        let body = self.block()?;
        Ok(StmtKind::For {
            variable,
            iterable,
            body,
        })
    }

    fn return_stmt(&mut self) -> ChronResult<Option<Expr>> {
        let kw_line = self.peek().line;
        self.advance(); // RETURN
        if self.peek().line == kw_line
            && !self.at(Tok::RBrace)
            && !self.at(Tok::Eof)
            && !self.at(Tok::Semi)
        {
            Ok(Some(self.expr()?))
        } else {
            Ok(None)
        }
    }

    fn echo_stmt(&mut self) -> ChronResult<Vec<Expr>> {
        let kw_line = self.peek().line;
        self.advance(); // ECHO
        let mut values = Vec::new();
        if self.peek().line == kw_line
            && !self.at(Tok::RBrace)
            && !self.at(Tok::Eof)
            && !self.at(Tok::Semi)
        {
            values.push(self.expr()?);
            while self.accept(Tok::Comma) {
                if self.at(Tok::RBrace) || self.at(Tok::Eof) || self.at(Tok::Semi) {
                    break; // trailing comma
                }
                values.push(self.expr()?);
            }
        }
        Ok(values)
    }

    fn rewind_stmt(&mut self) -> ChronResult<StmtKind> {
        self.advance(); // REWIND
        let (name, _) = self.expect_ident("Expected a variable name after 'rewind'")?;
        self.expect(Tok::By, "Expected 'by' after the variable name")?;
        let amount = self.expr()?;
        Ok(StmtKind::Rewind { name, amount })
    }

    // ---------- expressions ----------
    fn assignment(&mut self) -> ChronResult<Expr> {
        let target = self.logic_or()?;
        let op = match self.peek().kind {
            Tok::Eq => Some(AssignOp::Eq),
            Tok::PlusEq => Some(AssignOp::AddEq),
            Tok::MinusEq => Some(AssignOp::SubEq),
            Tok::StarEq => Some(AssignOp::MulEq),
            Tok::SlashEq => Some(AssignOp::DivEq),
            _ => None,
        };
        if let Some(op) = op {
            self.advance();
            let value = self.assignment()?;
            Ok(Expr::Assign {
                target: Box::new(target),
                op,
                value: Box::new(value),
            })
        } else {
            Ok(target)
        }
    }

    fn expr(&mut self) -> ChronResult<Expr> {
        self.logic_or()
    }

    fn logic_or(&mut self) -> ChronResult<Expr> {
        let mut left = self.logic_and()?;
        while self.at(Tok::Or) {
            self.advance();
            let right = self.logic_and()?;
            left = Expr::Binary {
                op: BinOp::Or,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn logic_and(&mut self) -> ChronResult<Expr> {
        let mut left = self.logic_not()?;
        while self.at(Tok::And) {
            self.advance();
            let right = self.logic_not()?;
            left = Expr::Binary {
                op: BinOp::And,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn logic_not(&mut self) -> ChronResult<Expr> {
        if self.at(Tok::Not) || self.at(Tok::Bang) {
            self.advance();
            let operand = self.logic_not()?;
            return Ok(Expr::Unary {
                op: UnOp::Not,
                expr: Box::new(operand),
            });
        }
        self.comparison()
    }

    fn comparison(&mut self) -> ChronResult<Expr> {
        let mut left = self.additive()?;
        loop {
            let op = match self.peek().kind {
                Tok::EqEq => Some(BinOp::Eq),
                Tok::Neq => Some(BinOp::Ne),
                Tok::Lt => Some(BinOp::Lt),
                Tok::Gt => Some(BinOp::Gt),
                Tok::Le => Some(BinOp::Le),
                Tok::Ge => Some(BinOp::Ge),
                Tok::In => Some(BinOp::In),
                _ => None,
            };
            let Some(op) = op else { break };
            self.advance();
            let right = self.additive()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn additive(&mut self) -> ChronResult<Expr> {
        let mut left = self.multiplicative()?;
        loop {
            let op = if self.at(Tok::Plus) {
                Some(BinOp::Add)
            } else if self.at(Tok::Minus) {
                Some(BinOp::Sub)
            } else {
                None
            };
            let Some(op) = op else { break };
            self.advance();
            let right = self.multiplicative()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn multiplicative(&mut self) -> ChronResult<Expr> {
        let mut left = self.unary()?;
        loop {
            let op = if self.at(Tok::Star) {
                Some(BinOp::Mul)
            } else if self.at(Tok::Slash) {
                Some(BinOp::Div)
            } else if self.at(Tok::Percent) {
                Some(BinOp::Mod)
            } else {
                None
            };
            let Some(op) = op else { break };
            self.advance();
            let right = self.unary()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn unary(&mut self) -> ChronResult<Expr> {
        if self.at(Tok::Minus) {
            self.advance();
            let operand = self.unary()?;
            return Ok(Expr::Unary {
                op: UnOp::Neg,
                expr: Box::new(operand),
            });
        }
        if self.at(Tok::Not) || self.at(Tok::Bang) {
            self.advance();
            let operand = self.unary()?;
            return Ok(Expr::Unary {
                op: UnOp::Not,
                expr: Box::new(operand),
            });
        }
        self.postfix()
    }

    fn postfix(&mut self) -> ChronResult<Expr> {
        let mut node = self.primary()?;
        loop {
            if self.at(Tok::LParen) {
                self.advance();
                let args = self.arguments()?;
                node = Expr::Call {
                    callee: Box::new(node),
                    args,
                };
            } else if self.at(Tok::LBracket) {
                self.advance();
                let index = self.expr()?;
                self.expect(Tok::RBracket, "Expected ']' after index expression")?;
                node = Expr::Index {
                    target: Box::new(node),
                    index: Box::new(index),
                };
            } else if self.at(Tok::Dot) {
                self.advance();
                let (field, _) = self.expect_ident("Expected field name after '.'")?;
                let key = Expr::Str(field);
                node = Expr::Index {
                    target: Box::new(node),
                    index: Box::new(key),
                };
            } else if self.at(Tok::At) || self.at(Tok::Ago) {
                self.advance();
                let offset = self.unary()?;
                node = Expr::Temporal {
                    target: Box::new(node),
                    offset: Box::new(offset),
                };
            } else {
                break;
            }
        }
        Ok(node)
    }

    fn arguments(&mut self) -> ChronResult<Vec<Expr>> {
        let mut args = Vec::new();
        if !self.at(Tok::RParen) {
            args.push(self.expr()?);
            while self.accept(Tok::Comma) {
                if self.at(Tok::RParen) {
                    break; // trailing comma
                }
                args.push(self.expr()?);
            }
        }
        self.expect(Tok::RParen, "Expected ')' to close the argument list")?;
        Ok(args)
    }

    fn primary(&mut self) -> ChronResult<Expr> {
        let token = self.peek().clone();
        let expr = match token.kind {
            Tok::Num(n) => {
                self.advance();
                Expr::Num(n)
            }
            Tok::Str(s) => {
                self.advance();
                Expr::Str(s)
            }
            Tok::True => {
                self.advance();
                Expr::Bool(true)
            }
            Tok::False => {
                self.advance();
                Expr::Bool(false)
            }
            Tok::Null => {
                self.advance();
                Expr::Null
            }
            Tok::Ident(name) => {
                self.advance();
                Expr::Var(name)
            }
            Tok::LParen => {
                self.advance();
                let inner = self.expr()?;
                self.expect(Tok::RParen, "Expected ')' after expression")?;
                inner
            }
            Tok::LBracket => self.list_lit()?,
            Tok::LBrace => self.map_lit()?,
            Tok::Func => self.func_expr()?,
            _ => {
                return Err(ChronError::at(
                    format!("Expected an expression, but found {:?}", token.kind),
                    token.line,
                ));
            }
        };
        Ok(expr)
    }

    fn list_lit(&mut self) -> ChronResult<Expr> {
        self.expect(Tok::LBracket, "Expected '['")?;
        let mut items = Vec::new();
        if !self.at(Tok::RBracket) {
            items.push(self.expr()?);
            while self.accept(Tok::Comma) {
                if self.at(Tok::RBracket) {
                    break;
                }
                items.push(self.expr()?);
            }
        }
        self.expect(Tok::RBracket, "Expected ']' to close list literal")?;
        Ok(Expr::List(items))
    }

    fn map_lit(&mut self) -> ChronResult<Expr> {
        self.expect(Tok::LBrace, "Expected '{'")?;
        let mut entries = Vec::new();
        if !self.at(Tok::RBrace) {
            loop {
                let key = if let Tok::Ident(name) = &self.peek().kind {
                    let next_is_colon = self
                        .tokens
                        .get(self.pos + 1)
                        .map(|t| matches!(&t.kind, Tok::Colon))
                        .unwrap_or(false);
                    if next_is_colon {
                        let name = name.clone();
                        self.advance();
                        Expr::Str(name)
                    } else {
                        self.expr()?
                    }
                } else {
                    self.expr()?
                };
                self.expect(Tok::Colon, "Expected ':' after map key")?;
                let value = self.expr()?;
                entries.push((key, value));
                if self.accept(Tok::Comma) {
                    if self.at(Tok::RBrace) {
                        break;
                    }
                    continue;
                }
                break;
            }
        }
        self.expect(Tok::RBrace, "Expected '}' to close map literal")?;
        Ok(Expr::Map(entries))
    }

    fn func_expr(&mut self) -> ChronResult<Expr> {
        self.advance(); // FUNC
        let name = if let Tok::Ident(n) = &self.peek().kind {
            let n = n.clone();
            self.advance();
            Some(n)
        } else {
            None
        };
        let params = self.param_list()?;
        let body = self.block()?;
        Ok(Expr::Func {
            name,
            params,
            body,
        })
    }
}
