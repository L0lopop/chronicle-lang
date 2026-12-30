//! Lexer for Chronicle source code.
//!
//! Newlines are ordinary whitespace (the grammar determines statement
//! boundaries), but every token records its source line for error messages.

use crate::errors::{ChronError, ChronResult};

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Num(f64),
    Str(String),
    Ident(String),

    // keywords
    Func,
    If,
    Else,
    While,
    For,
    In,
    Return,
    Break,
    Continue,
    Echo,
    Rewind,
    By,
    True,
    False,
    Null,
    And,
    Or,
    Not,
    Ago,

    // punctuation / operators
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Semi,
    Colon,
    Dot,
    At,
    Eq,
    EqEq,
    Neq,
    Lt,
    Gt,
    Le,
    Ge,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Bang,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,

    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: Tok,
    pub line: usize,
}

const KEYWORDS: &[(&str, Tok)] = &[
    ("func", Tok::Func),
    ("if", Tok::If),
    ("else", Tok::Else),
    ("while", Tok::While),
    ("for", Tok::For),
    ("in", Tok::In),
    ("return", Tok::Return),
    ("break", Tok::Break),
    ("continue", Tok::Continue),
    ("echo", Tok::Echo),
    ("rewind", Tok::Rewind),
    ("by", Tok::By),
    ("true", Tok::True),
    ("false", Tok::False),
    ("null", Tok::Null),
    ("and", Tok::And),
    ("or", Tok::Or),
    ("not", Tok::Not),
    ("ago", Tok::Ago),
];

pub struct Lexer {
    chars: Vec<char>,
    pos: usize,
    line: usize,
    tokens: Vec<Token>,
}

impl Lexer {
    pub fn new(source: &str) -> Self {
        Lexer {
            chars: source.chars().collect(),
            pos: 0,
            line: 1,
            tokens: Vec::new(),
        }
    }

    pub fn tokenize(mut self) -> ChronResult<Vec<Token>> {
        while self.pos < self.chars.len() {
            let ch = self.peek(0);

            if ch == ' ' || ch == '\t' || ch == '\r' || ch == '\n' {
                self.advance();
                continue;
            }

            // line comments: # ... or // ...
            if ch == '#' || (ch == '/' && self.peek(1) == '/') {
                while self.pos < self.chars.len() && self.peek(0) != '\n' {
                    self.advance();
                }
                continue;
            }

            // block comments: /* ... */
            if ch == '/' && self.peek(1) == '*' {
                let start_line = self.line;
                self.advance();
                self.advance();
                let mut closed = false;
                while self.pos < self.chars.len() {
                    if self.peek(0) == '*' && self.peek(1) == '/' {
                        self.advance();
                        self.advance();
                        closed = true;
                        break;
                    }
                    self.advance();
                }
                if !closed {
                    return Err(ChronError::at("Unterminated block comment", start_line));
                }
                continue;
            }

            // triple-quoted raw multi-line strings
            if (ch == '"' || ch == '\'')
                && self.peek(1) == ch
                && self.peek(2) == ch
            {
                self.raw_string(ch)?;
                continue;
            }

            if ch.is_ascii_digit() {
                self.number();
                continue;
            }

            if ch.is_alphabetic() || ch == '_' {
                self.identifier();
                continue;
            }

            if ch == '"' || ch == '\'' {
                self.string(ch)?;
                continue;
            }

            // two-character operators
            let two: String = [self.peek(0), self.peek(1)].iter().collect();
            let two_kind = match two.as_str() {
                "==" => Some(Tok::EqEq),
                "!=" => Some(Tok::Neq),
                "<=" => Some(Tok::Le),
                ">=" => Some(Tok::Ge),
                "+=" => Some(Tok::PlusEq),
                "-=" => Some(Tok::MinusEq),
                "*=" => Some(Tok::StarEq),
                "/=" => Some(Tok::SlashEq),
                "&&" => Some(Tok::And),
                "||" => Some(Tok::Or),
                _ => None,
            };
            if let Some(kind) = two_kind {
                let line = self.line;
                self.tokens.push(Token { kind, line });
                self.advance();
                self.advance();
                continue;
            }

            // single-character tokens
            let single = match ch {
                '(' => Some(Tok::LParen),
                ')' => Some(Tok::RParen),
                '{' => Some(Tok::LBrace),
                '}' => Some(Tok::RBrace),
                '[' => Some(Tok::LBracket),
                ']' => Some(Tok::RBracket),
                ',' => Some(Tok::Comma),
                ';' => Some(Tok::Semi),
                ':' => Some(Tok::Colon),
                '.' => Some(Tok::Dot),
                '@' => Some(Tok::At),
                '+' => Some(Tok::Plus),
                '-' => Some(Tok::Minus),
                '*' => Some(Tok::Star),
                '/' => Some(Tok::Slash),
                '%' => Some(Tok::Percent),
                '<' => Some(Tok::Lt),
                '>' => Some(Tok::Gt),
                '=' => Some(Tok::Eq),
                '!' => Some(Tok::Bang),
                _ => None,
            };
            if let Some(kind) = single {
                let line = self.line;
                self.tokens.push(Token { kind, line });
                self.advance();
                continue;
            }

            return Err(ChronError::at(
                format!("Unexpected character {:?}", ch),
                self.line,
            ));
        }

        self.tokens.push(Token {
            kind: Tok::Eof,
            line: self.line,
        });
        Ok(self.tokens)
    }

    fn peek(&self, offset: usize) -> char {
        self.chars
            .get(self.pos + offset)
            .copied()
            .unwrap_or('\0')
    }

    fn advance(&mut self) -> char {
        let ch = self.chars[self.pos];
        self.pos += 1;
        if ch == '\n' {
            self.line += 1;
        }
        ch
    }

    fn emit(&mut self, kind: Tok, line: usize) {
        self.tokens.push(Token { kind, line });
    }

    fn number(&mut self) {
        let start_line = self.line;
        let start = self.pos;
        while self.peek(0).is_ascii_digit() {
            self.advance();
        }
        if self.peek(0) == '.' && self.peek(1).is_ascii_digit() {
            self.advance(); // '.'
            while self.peek(0).is_ascii_digit() {
                self.advance();
            }
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        let value: f64 = text.parse().unwrap_or(0.0);
        self.emit(Tok::Num(value), start_line);
    }

    fn identifier(&mut self) {
        let start_line = self.line;
        let start = self.pos;
        while self.peek(0).is_alphanumeric() || self.peek(0) == '_' {
            self.advance();
        }
        let word: String = self.chars[start..self.pos].iter().collect();
        let kind = KEYWORDS
            .iter()
            .find(|(kw, _)| *kw == word.as_str())
            .map(|(_, tok)| tok.clone())
            .unwrap_or(Tok::Ident(word));
        self.emit(kind, start_line);
    }

    fn string(&mut self, quote: char) -> ChronResult<()> {
        let start_line = self.line;
        self.advance(); // opening quote
        let mut out = String::new();
        loop {
            let ch = self.peek(0);
            if ch == '\0' {
                return Err(ChronError::at(
                    "Unterminated string literal",
                    start_line,
                ));
            }
            if ch == quote {
                self.advance();
                break;
            }
            if ch == '\n' {
                return Err(ChronError::at(
                    "String literal cannot span a line (use \\n or triple quotes)",
                    self.line,
                ));
            }
            if ch == '\\' {
                self.advance();
                let next = self.peek(0);
                if next == '\0' {
                    return Err(ChronError::at(
                        "Unterminated escape sequence in string",
                        self.line,
                    ));
                }
                self.advance();
                let mapped = match next {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    '\\' => '\\',
                    '"' => '"',
                    '\'' => '\'',
                    '0' => '\0',
                    other => other,
                };
                out.push(mapped);
            } else {
                out.push(self.advance());
            }
        }
        self.emit(Tok::Str(out), start_line);
        Ok(())
    }

    fn raw_string(&mut self, quote: char) -> ChronResult<()> {
        let start_line = self.line;
        self.advance();
        self.advance();
        self.advance(); // opening triple quotes
        let mut out = String::new();
        loop {
            if self.pos >= self.chars.len() {
                return Err(ChronError::at(
                    "Unterminated triple-quoted string",
                    start_line,
                ));
            }
            if self.peek(0) == quote && self.peek(1) == quote && self.peek(2) == quote {
                self.advance();
                self.advance();
                self.advance();
                break;
            }
            out.push(self.advance());
        }
        self.emit(Tok::Str(out), start_line);
        Ok(())
    }
}
