//! Turning values back into text.
//!
//! `pr_str` prints values the way you would type them (strings get quotes);
//! `display_str` is for output meant for people (strings print bare).
//! Maps and sets print in sorted order so output is predictable.

use crate::value::Value;

pub fn pr_str(v: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, v);
    out
}

/// Only a string itself prints bare; strings inside collections keep their
/// quotes, as in Clojure: (str [1 "a"]) is "[1 \"a\"]".
pub fn display_str(v: &Value) -> String {
    match v {
        Value::Str(s) => s.to_string(),
        _ => pr_str(v),
    }
}

pub fn format_float(f: f64) -> String {
    if f.is_nan() {
        "NaN".into()
    } else if f.is_infinite() {
        if f > 0.0 {
            "Infinity".into()
        } else {
            "-Infinity".into()
        }
    } else if f.fract() == 0.0 && f.abs() < 1e16 {
        format!("{f:.1}")
    } else {
        format!("{f}")
    }
}

fn write_seq<'a>(out: &mut String, items: impl Iterator<Item = &'a Value>) {
    for (i, item) in items.enumerate() {
        if i > 0 {
            out.push(' ');
        }
        write_value(out, item);
    }
}

fn write_value(out: &mut String, v: &Value) {
    match v {
        Value::Nil => out.push_str("nil"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(i) => out.push_str(&i.to_string()),
        Value::Float(f) => out.push_str(&format_float(*f)),
        Value::Str(s) => {
            out.push('"');
            for c in s.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\t' => out.push_str("\\t"),
                    '\r' => out.push_str("\\r"),
                    c => out.push(c),
                }
            }
            out.push('"');
        }
        Value::Keyword(k) => {
            out.push(':');
            out.push_str(&k.name());
        }
        Value::Symbol(s) => out.push_str(&s.name()),
        Value::List(l) => {
            out.push('(');
            write_seq(out, l.items.iter());
            out.push(')');
        }
        Value::Vector(items) => {
            out.push('[');
            write_seq(out, items.iter());
            out.push(']');
        }
        Value::Map(m) => {
            let mut entries: Vec<_> = m.iter().collect();
            entries.sort();
            out.push('{');
            for (i, (k, v)) in entries.into_iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_value(out, k);
                out.push(' ');
                write_value(out, v);
            }
            out.push('}');
        }
        Value::Set(s) => {
            let mut items: Vec<_> = s.iter().collect();
            items.sort();
            out.push_str("#{");
            write_seq(out, items.into_iter());
            out.push('}');
        }
        Value::SortedSet(s) => {
            out.push_str("#{");
            write_seq(out, s.iter());
            out.push('}');
        }
        Value::Fn(f) => match f.name {
            Some(n) => out.push_str(&format!("#<fn {}>", n.name())),
            None => out.push_str("#<fn>"),
        },
        Value::Macro(f) => match f.name {
            Some(n) => out.push_str(&format!("#<macro {}>", n.name())),
            None => out.push_str("#<macro>"),
        },
        Value::Native(n) => out.push_str(&format!("#<fn {}>", n.name)),
        Value::Atom(a) => {
            out.push_str("#<atom ");
            write_value(out, &a.borrow());
            out.push('>');
        }
        Value::Regex(r) => {
            out.push_str("#\"");
            out.push_str(r.as_str());
            out.push('"');
        }
    }
}
