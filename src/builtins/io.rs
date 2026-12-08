//! Printing, files, puzzle input, checks, docs, and grid helpers.

use std::sync::OnceLock;
use std::time::Instant;

use super::{int_arg, str_arg};
use crate::error::{Error, Result, err, type_err};
use crate::interp::Interp;
use crate::printer::{display_str, pr_str};
use crate::value::{RMap, Span, Value, span_source};

fn location(span: Option<Span>) -> String {
    span.and_then(|s| span_source(s).map(|(file, _)| format!("{file}:{}", s.line)))
        .unwrap_or_else(|| "?".to_string())
}

fn point(r: i64, c: i64) -> Value {
    Value::vector_from(vec![Value::Int(r), Value::Int(c)])
}

fn point_arg(v: &Value, fname: &str) -> Result<(i64, i64)> {
    if let Some(items) = v.seq_items()
        && items.len() == 2
        && let (Value::Int(r), Value::Int(c)) = (&items[0], &items[1])
    {
        return Ok((*r, *c));
    }
    type_err(fname, "a [row col] pair", v)
}

fn grid_bounds(g: &Value, fname: &str) -> Result<(i64, i64)> {
    let Value::Map(m) = g else {
        return type_err(fname, "a grid (a map from [row col] to values)", g);
    };
    let (mut rows, mut cols) = (0, 0);
    for k in m.keys() {
        let (r, c) = point_arg(k, fname)?;
        rows = rows.max(r + 1);
        cols = cols.max(c + 1);
    }
    Ok((rows, cols))
}

pub fn install(i: &Interp) {
    i.def_native(
        "println",
        0,
        None,
        "(println & xs)\nPrint the values separated by spaces, then a newline.",
        |_, a| {
            println!(
                "{}",
                a.iter().map(display_str).collect::<Vec<_>>().join(" ")
            );
            Ok(Value::Nil)
        },
    );
    i.def_native(
        "print",
        0,
        None,
        "(print & xs)\nPrint the values separated by spaces, without a newline.",
        |_, a| {
            print!(
                "{}",
                a.iter().map(display_str).collect::<Vec<_>>().join(" ")
            );
            Ok(Value::Nil)
        },
    );
    i.def_native(
        "prn",
        0,
        None,
        "(prn & xs)\nPrint the values the way you'd type them (strings keep quotes).",
        |_, a| {
            println!("{}", a.iter().map(pr_str).collect::<Vec<_>>().join(" "));
            Ok(Value::Nil)
        },
    );
    i.def_native(
        "slurp",
        1,
        Some(1),
        "(slurp path)\nThe contents of a file, as a string.",
        |_, a| {
            let path = str_arg(&a[0], "slurp")?;
            std::fs::read_to_string(&*path)
                .map(Value::string)
                .map_err(|e| Error::msg(format!("slurp: can't read {path}: {e}")))
        },
    );
    i.def_native(
        "input",
        1,
        Some(1),
        "(input day)\nYour puzzle input for that day, read from inputs/dayNN.txt (without the final newline).",
        |_, a| {
            let day = int_arg(&a[0], "input")?;
            let path = format!("inputs/day{day:02}.txt");
            match std::fs::read_to_string(&path) {
                Ok(s) => Ok(Value::str(s.trim_end_matches(['\n', '\r']))),
                Err(_) => err(format!(
                    "no input for day {day}: save your puzzle input as {path} (relative to where you run roux)"
                )),
            }
        },
    );
    i.def_native(
        "load",
        1,
        Some(1),
        "(load path)\nRun a .roux file, defining everything in it.",
        |interp, a| {
            let path = str_arg(&a[0], "load")?;
            interp.load_file(&path)
        },
    );
    i.def_native(
        "now-ms",
        0,
        Some(0),
        "(now-ms)\nMilliseconds since Roux started, as a float. Used by `time`.",
        |_, _| {
            static START: OnceLock<Instant> = OnceLock::new();
            let start = START.get_or_init(Instant::now);
            Ok(Value::Float(start.elapsed().as_secs_f64() * 1000.0))
        },
    );

    i.def_native(
        "check*",
        3,
        Some(3),
        "(check* form actual expected)\nThe function behind the `check` macro.",
        |interp, a| {
            let (form, actual, expected) = (&a[0], &a[1], &a[2]);
            if actual == expected {
                interp.checks_passed.set(interp.checks_passed.get() + 1);
                if !interp.quiet_checks.get() {
                    println!("  ✓ {} => {}", pr_str(form), pr_str(actual));
                }
                Ok(Value::Bool(true))
            } else {
                interp.checks_failed.set(interp.checks_failed.get() + 1);
                println!(
                    "  ✗ {}   ({})\n      expected: {}\n      got:      {}",
                    pr_str(form),
                    location(interp.call_span.get()),
                    pr_str(expected),
                    pr_str(actual)
                );
                Ok(Value::Bool(false))
            }
        },
    );
    i.def_native(
        "dbg*",
        2,
        Some(2),
        "(dbg* form value)\nThe function behind the `dbg` macro.",
        |interp, a| {
            eprintln!(
                "[{}] {} => {}",
                location(interp.call_span.get()),
                pr_str(&a[0]),
                pr_str(&a[1])
            );
            Ok(a[1].clone())
        },
    );
    i.def_native(
        "print-doc",
        1,
        Some(1),
        "(print-doc sym)\nThe function behind the `doc` macro.",
        |interp, a| {
            let Value::Symbol(s) = &a[0] else {
                return type_err("doc", "a name", &a[0]);
            };
            let value = interp.get_global(*s);
            let doc = interp.doc(*s);
            if value.is_none() && doc.is_none() {
                println!("no documentation for `{}`", s.name());
                return Ok(Value::Nil);
            }
            println!("-------------------------");
            if matches!(value, Some(Value::Macro(_))) {
                println!("{}  (macro)", s.name());
            } else {
                println!("{}", s.name());
            }
            if let Some(Value::Fn(lam) | Value::Macro(lam)) = &value {
                let doc_has_args = doc.as_deref().is_some_and(|d| d.starts_with('('));
                if !doc_has_args {
                    for arity in lam.arities.iter() {
                        let mut params: Vec<String> = arity.params.iter().map(pr_str).collect();
                        if let Some(rest) = &arity.rest {
                            params.push("&".into());
                            params.push(pr_str(rest));
                        }
                        println!("  [{}]", params.join(" "));
                    }
                }
            }
            if let Some(d) = doc {
                for line in d.lines() {
                    println!("  {}", line.trim());
                }
            }
            Ok(Value::Nil)
        },
    );

    // -- grids ---------------------------------------------------------------
    i.def_native(
        "grid",
        1,
        Some(1),
        "(grid text)\nA map from [row col] to each character of text. Row 0 is the first line.",
        |_, a| {
            let s = str_arg(&a[0], "grid")?;
            let mut m = RMap::default();
            for (r, line) in s.lines().enumerate() {
                for (c, ch) in line.chars().enumerate() {
                    m.insert(point(r as i64, c as i64), crate::seq::char_value(ch));
                }
            }
            Ok(Value::map(m))
        },
    );
    i.def_native(
        "grid-size",
        1,
        Some(1),
        "(grid-size g)\n[rows cols]: one more than the largest row and column in the grid.",
        |_, a| {
            let (rows, cols) = grid_bounds(&a[0], "grid-size")?;
            Ok(point(rows, cols))
        },
    );
    i.def_native(
        "grid->str",
        1,
        Some(2),
        "(grid->str g) (grid->str g blank)\nDraw a grid as text. Missing cells are drawn as blank (default \".\").",
        |_, a| {
            let (rows, cols) = grid_bounds(&a[0], "grid->str")?;
            let blank = a.get(1).map(display_str).unwrap_or_else(|| ".".to_string());
            let Value::Map(m) = &a[0] else { unreachable!() };
            let mut lines = Vec::new();
            for r in 0..rows {
                let mut line = String::new();
                for c in 0..cols {
                    match m.get(&point(r, c)) {
                        Some(v) => line.push_str(&display_str(v)),
                        None => line.push_str(&blank),
                    }
                }
                lines.push(line);
            }
            Ok(Value::string(lines.join("\n")))
        },
    );
    i.def_native(
        "neighbors4",
        1,
        Some(1),
        "(neighbors4 [row col])\nThe 4 cells next to this one: up, right, down, left.",
        |_, a| {
            let (r, c) = point_arg(&a[0], "neighbors4")?;
            Ok(Value::vector_from(vec![
                point(r - 1, c),
                point(r, c + 1),
                point(r + 1, c),
                point(r, c - 1),
            ]))
        },
    );
    i.def_native(
        "neighbors8",
        1,
        Some(1),
        "(neighbors8 [row col])\nThe 8 cells around this one, clockwise from up.",
        |_, a| {
            let (r, c) = point_arg(&a[0], "neighbors8")?;
            Ok(Value::vector_from(vec![
                point(r - 1, c),
                point(r - 1, c + 1),
                point(r, c + 1),
                point(r + 1, c + 1),
                point(r + 1, c),
                point(r + 1, c - 1),
                point(r, c - 1),
                point(r - 1, c - 1),
            ]))
        },
    );
}
