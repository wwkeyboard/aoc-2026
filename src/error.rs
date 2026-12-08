//! Errors, with the source location where they happened.

use crate::printer::{display_str, pr_str};
use crate::value::{Span, Value, span_source};

pub enum ErrorKind {
    /// An error raised by the interpreter or a built-in function.
    Msg(String),
    /// A value passed to `throw`.
    Thrown(Value),
}

pub struct Error {
    pub kind: ErrorKind,
    /// Where the error happened (the innermost list being evaluated).
    pub span: Option<Span>,
    /// The call sites the error passed through on its way out.
    pub trace: Vec<Span>,
}

pub type Result<T> = std::result::Result<T, Box<Error>>;

const MAX_TRACE: usize = 8;

impl Error {
    pub fn msg(message: impl Into<String>) -> Box<Error> {
        Box::new(Error {
            kind: ErrorKind::Msg(message.into()),
            span: None,
            trace: Vec::new(),
        })
    }

    pub fn thrown(v: Value) -> Box<Error> {
        Box::new(Error {
            kind: ErrorKind::Thrown(v),
            span: None,
            trace: Vec::new(),
        })
    }

    /// The error as a value, for `(catch e ...)`.
    pub fn value(&self) -> Value {
        match &self.kind {
            ErrorKind::Msg(m) => Value::str(m),
            ErrorKind::Thrown(v) => v.clone(),
        }
    }

    pub fn message(&self) -> String {
        match &self.kind {
            ErrorKind::Msg(m) => m.clone(),
            ErrorKind::Thrown(Value::Str(s)) => s.to_string(),
            ErrorKind::Thrown(v) => format!("thrown: {}", pr_str(v)),
        }
    }

    /// True when the reader ran out of input mid-form (the REPL then asks for
    /// another line instead of reporting an error).
    pub fn is_incomplete(&self) -> bool {
        matches!(&self.kind, ErrorKind::Msg(m) if m.starts_with("unexpected end of input"))
    }

    /// The full report: the message, where it happened, and the source line.
    pub fn report(&self) -> String {
        let mut out = format!("error: {}", self.message());
        if let Some(span) = self.span {
            out.push_str(&format_location(span, "at"));
        }
        for span in &self.trace {
            out.push_str(&format_location(*span, "from"));
        }
        out
    }
}

fn format_location(span: Span, word: &str) -> String {
    match span_source(span) {
        Some((file, line)) => {
            let caret = " ".repeat(span.col.saturating_sub(1) as usize);
            format!(
                "\n  {word} {file}:{}:{}\n    | {line}\n    | {caret}^",
                span.line, span.col
            )
        }
        None => String::new(),
    }
}

/// Attach a location to an error on its way out of a list form. The first
/// location becomes the error's position; later ones form the call trace.
pub fn at(mut e: Box<Error>, span: Option<Span>) -> Box<Error> {
    if let Some(span) = span {
        match e.span {
            None => e.span = Some(span),
            Some(first) => {
                let last = e.trace.last().copied().unwrap_or(first);
                if last.line != span.line && e.trace.len() < MAX_TRACE {
                    e.trace.push(span);
                }
            }
        }
    }
    e
}

impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.report())
    }
}

pub fn err<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::msg(message))
}

/// "expected a number, got :a (keyword)"
pub fn type_err<T>(fname: &str, expected: &str, got: &Value) -> Result<T> {
    err(format!(
        "{fname}: expected {expected}, got {} ({})",
        short(got),
        got.type_name()
    ))
}

/// A printed value, cut short if it is long.
pub fn short(v: &Value) -> String {
    let s = pr_str(v);
    if s.chars().count() > 60 {
        let cut: String = s.chars().take(57).collect();
        format!("{cut}...")
    } else {
        s
    }
}

#[allow(dead_code)]
pub fn display(v: &Value) -> String {
    display_str(v)
}
