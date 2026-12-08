//! The reader: text in, values out.
//!
//! This is where "code is data" starts. `(+ 1 2)` is read into a list holding
//! the symbol `+` and two integers, the same kind of list `(list '+ 1 2)` makes.

use std::rc::Rc;

use crate::error::{Error, Result, err};
use crate::value::{RMap, RSet, RVec, Span, Sym, Value, sym};

pub struct Reader {
    chars: Vec<char>,
    pos: usize,
    line: u32,
    col: u32,
    file: u32,
}

/// Read every form in `src`. `file` is the id from `register_file`.
pub fn read_all(src: &str, file: u32) -> Result<Vec<Value>> {
    let mut r = Reader {
        chars: src.chars().collect(),
        pos: 0,
        line: 1,
        col: 1,
        file,
    };
    let mut forms = Vec::new();
    loop {
        r.skip_ws();
        if r.peek().is_none() {
            return Ok(forms);
        }
        if let Some(form) = r.read_form()? {
            forms.push(form);
        }
    }
}

fn is_delimiter(c: char) -> bool {
    c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | '"' | ';' | ',')
}

impl Reader {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        if c == '\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(c)
    }

    fn span(&self) -> Span {
        Span {
            file: self.file,
            line: self.line,
            col: self.col,
        }
    }

    fn error<T>(&self, msg: &str) -> Result<T> {
        let mut e = Error::msg(msg);
        e.span = Some(self.span());
        Err(e)
    }

    fn eof<T>(&self, what: &str, start: Span) -> Result<T> {
        let mut e = Error::msg(format!(
            "unexpected end of input: {what} opened at line {} was never closed",
            start.line
        ));
        e.span = Some(start);
        Err(e)
    }

    fn skip_ws(&mut self) {
        while let Some(c) = self.peek() {
            if c.is_whitespace() || c == ',' {
                self.next();
            } else if c == ';' {
                while let Some(c) = self.next() {
                    if c == '\n' {
                        break;
                    }
                }
            } else {
                break;
            }
        }
    }

    /// Read one form. Returns `None` for `#_` (discard the next form).
    fn read_form(&mut self) -> Result<Option<Value>> {
        self.skip_ws();
        let start = self.span();
        let Some(c) = self.peek() else {
            return self.eof("a form", start);
        };
        let form = match c {
            '(' => {
                self.next();
                let items = self.read_seq(')', "a list", start)?;
                Value::list_at(items.into_iter().collect(), Some(start))
            }
            '[' => {
                self.next();
                Value::vector_from(self.read_seq(']', "a vector", start)?)
            }
            '{' => {
                self.next();
                self.read_map(start)?
            }
            ')' | ']' | '}' => {
                return self.error(&format!("unexpected {c}"));
            }
            '\'' => {
                self.next();
                self.wrap(sym::QUOTE, start)?
            }
            '`' => {
                self.next();
                self.wrap(sym::QUASIQUOTE, start)?
            }
            '~' => {
                self.next();
                if self.peek() == Some('@') {
                    self.next();
                    self.wrap(sym::UNQUOTE_SPLICING, start)?
                } else {
                    self.wrap(sym::UNQUOTE, start)?
                }
            }
            '@' => {
                self.next();
                self.wrap(sym::DEREF, start)?
            }
            '"' => {
                self.next();
                Value::string(self.read_string(start)?)
            }
            '\\' => {
                self.next();
                self.read_char()?
            }
            '#' => {
                self.next();
                match self.peek() {
                    Some('{') => {
                        self.next();
                        let items = self.read_seq('}', "a set", start)?;
                        let set: RSet = items.into_iter().collect();
                        Value::set(set)
                    }
                    Some('(') => {
                        self.next();
                        let items = self.read_seq(')', "an anonymous fn", start)?;
                        anon_fn(items, start)
                    }
                    Some('"') => {
                        self.next();
                        let pattern = self.read_raw_string(start)?;
                        match regex::Regex::new(&pattern) {
                            Ok(re) => Value::Regex(Rc::new(re)),
                            Err(e) => return self.error(&format!("bad regex: {e}")),
                        }
                    }
                    Some('_') => {
                        self.next();
                        self.read_required(start)?;
                        return Ok(None);
                    }
                    _ => return self.error("unknown # syntax"),
                }
            }
            _ => self.read_atom()?,
        };
        Ok(Some(form))
    }

    fn read_required(&mut self, start: Span) -> Result<Value> {
        loop {
            self.skip_ws();
            if self.peek().is_none() {
                return self.eof("a quoted form", start);
            }
            if let Some(f) = self.read_form()? {
                return Ok(f);
            }
        }
    }

    fn wrap(&mut self, head: Sym, start: Span) -> Result<Value> {
        let inner = self.read_required(start)?;
        Ok(Value::list_at(
            RVec::from_iter([Value::Symbol(head), inner]),
            Some(start),
        ))
    }

    fn read_seq(&mut self, close: char, what: &str, start: Span) -> Result<Vec<Value>> {
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            match self.peek() {
                None => return self.eof(what, start),
                Some(c) if c == close => {
                    self.next();
                    return Ok(items);
                }
                Some(_) => {
                    if let Some(f) = self.read_form()? {
                        items.push(f);
                    }
                }
            }
        }
    }

    fn read_map(&mut self, start: Span) -> Result<Value> {
        let items = self.read_seq('}', "a map", start)?;
        if items.len() % 2 != 0 {
            let mut e = Error::msg("a map literal needs an even number of forms (key value pairs)");
            e.span = Some(start);
            return Err(e);
        }
        let mut m = RMap::default();
        let mut it = items.into_iter();
        while let (Some(k), Some(v)) = (it.next(), it.next()) {
            m.insert(k, v);
        }
        Ok(Value::map(m))
    }

    fn read_string(&mut self, start: Span) -> Result<String> {
        let mut s = String::new();
        loop {
            match self.next() {
                None => return self.eof("a string", start),
                Some('"') => return Ok(s),
                Some('\\') => match self.next() {
                    Some('n') => s.push('\n'),
                    Some('t') => s.push('\t'),
                    Some('r') => s.push('\r'),
                    Some('0') => s.push('\0'),
                    Some('"') => s.push('"'),
                    Some('\\') => s.push('\\'),
                    Some(c) => return self.error(&format!("unknown escape \\{c} in string")),
                    None => return self.eof("a string", start),
                },
                Some(c) => s.push(c),
            }
        }
    }

    /// Regex literals keep backslashes as-is: `#"\d+"` is the regex `\d+`.
    fn read_raw_string(&mut self, start: Span) -> Result<String> {
        let mut s = String::new();
        loop {
            match self.next() {
                None => return self.eof("a regex", start),
                Some('"') => return Ok(s),
                Some('\\') => {
                    s.push('\\');
                    match self.next() {
                        Some(c) => s.push(c),
                        None => return self.eof("a regex", start),
                    }
                }
                Some(c) => s.push(c),
            }
        }
    }

    /// Clojure character literals. Roux has no separate char type, so `\a`
    /// reads as the one-character string "a".
    fn read_char(&mut self) -> Result<Value> {
        let Some(first) = self.next() else {
            return self.error("expected a character after \\");
        };
        let mut name = String::from(first);
        while let Some(c) = self.peek() {
            if is_delimiter(c) {
                break;
            }
            name.push(c);
            self.next();
        }
        let s = match name.as_str() {
            "newline" => "\n".to_string(),
            "space" => " ".to_string(),
            "tab" => "\t".to_string(),
            _ if name.chars().count() == 1 => name,
            _ => return self.error(&format!("unknown character literal \\{name}")),
        };
        Ok(Value::string(s))
    }

    fn read_atom(&mut self) -> Result<Value> {
        let mut text = String::new();
        while let Some(c) = self.peek() {
            if is_delimiter(c) {
                break;
            }
            text.push(c);
            self.next();
        }
        parse_atom(&text).map_err(|mut e| {
            e.span = Some(self.span());
            e
        })
    }
}

fn parse_atom(text: &str) -> Result<Value> {
    let bytes = text.as_bytes();
    let starts_numeric = bytes[0].is_ascii_digit()
        || (bytes.len() > 1 && (bytes[0] == b'-' || bytes[0] == b'+') && bytes[1].is_ascii_digit());
    if starts_numeric {
        let clean = text.replace('_', "");
        if clean.contains('.') || clean.contains('e') || clean.contains('E') {
            return clean
                .parse::<f64>()
                .map(Value::Float)
                .or_else(|_| err(format!("invalid number: {text}")));
        }
        return match clean.parse::<i64>() {
            Ok(i) => Ok(Value::Int(i)),
            Err(e)
                if matches!(
                    e.kind(),
                    std::num::IntErrorKind::PosOverflow | std::num::IntErrorKind::NegOverflow
                ) =>
            {
                err(format!("number too large for a 64-bit integer: {text}"))
            }
            Err(_) => err(format!("invalid number: {text}")),
        };
    }
    Ok(match text {
        "nil" => Value::Nil,
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        _ if text.starts_with(':') && text.len() > 1 => Value::kw(&text[1..]),
        _ => Value::sym(text),
    })
}

/// `#(+ % 1)` becomes `(fn [%1] (+ %1 1))`.
fn anon_fn(body: Vec<Value>, start: Span) -> Value {
    let mut max_arg = 0;
    let mut rest = false;
    let body: Vec<Value> = body
        .into_iter()
        .map(|f| rename_pct(f, &mut max_arg, &mut rest))
        .collect();
    let mut params: Vec<Value> = (1..=max_arg)
        .map(|i| Value::sym(&format!("%{i}")))
        .collect();
    if rest {
        params.push(Value::Symbol(sym::AMP));
        params.push(Value::Symbol(sym::PCT_AMP));
    }
    Value::list_at(
        RVec::from_iter([
            Value::Symbol(sym::FN),
            Value::vector_from(params),
            Value::list_at(body.into_iter().collect(), Some(start)),
        ]),
        Some(start),
    )
}

fn rename_pct(form: Value, max_arg: &mut usize, rest: &mut bool) -> Value {
    match &form {
        Value::Symbol(s) => {
            let name = s.name();
            if &*name == "%" {
                *max_arg = (*max_arg).max(1);
                return Value::sym("%1");
            }
            if &*name == "%&" {
                *rest = true;
            } else if let Some(n) = name.strip_prefix('%').and_then(|d| d.parse::<usize>().ok()) {
                *max_arg = (*max_arg).max(n);
            }
            form
        }
        Value::List(l) => Value::list_at(
            l.items
                .iter()
                .map(|f| rename_pct(f.clone(), max_arg, rest))
                .collect(),
            l.span,
        ),
        Value::Vector(v) => Value::vector(
            v.iter()
                .map(|f| rename_pct(f.clone(), max_arg, rest))
                .collect(),
        ),
        _ => form,
    }
}
