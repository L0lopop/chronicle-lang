//! Error type shared by the lexer, parser and interpreter.

use std::fmt;

#[derive(Debug, Clone)]
pub struct ChronError {
    pub message: String,
    pub line: Option<usize>,
}

impl ChronError {
    pub fn new(message: impl Into<String>) -> Self {
        ChronError {
            message: message.into(),
            line: None,
        }
    }

    pub fn at_line(mut self, line: usize) -> Self {
        if self.line.is_none() {
            self.line = Some(line);
        }
        self
    }

    pub fn at(message: impl Into<String>, line: usize) -> Self {
        ChronError {
            message: message.into(),
            line: Some(line),
        }
    }

    pub fn format(&self) -> String {
        match self.line {
            Some(line) => format!("[line {}] {}", line, self.message),
            None => self.message.clone(),
        }
    }
}

impl fmt::Display for ChronError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.format())
    }
}

impl std::error::Error for ChronError {}

pub type ChronResult<T> = Result<T, ChronError>;
