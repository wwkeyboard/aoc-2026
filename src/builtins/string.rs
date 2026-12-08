//! Strings and regular expressions.
//!
//! Clojure keeps these in `clojure.string`; Roux has no namespaces, so they
//! are all top-level: `split`, not `str/split`.

use std::rc::Rc;

use super::{bool_val, index_arg, int_arg, str_arg};
use crate::error::{Error, Result, err, short, type_err};
use crate::interp::Interp;
use crate::printer::{display_str, pr_str};
use crate::reader;
use crate::seq::to_vec;
use crate::value::Args;
use crate::value::{Value, register_file};
use smallvec::smallvec;

fn strings(items: impl IntoIterator<Item = String>) -> Value {
    Value::vector_from(items.into_iter().map(Value::string).collect())
}

fn regex_arg(v: &Value, fname: &str) -> Result<Rc<regex::Regex>> {
    match v {
        Value::Regex(r) => Ok(r.clone()),
        other => type_err(fname, "a regex like #\"\\d+\"", other),
    }
}

/// A regex match as Clojure returns it: the matched string, or, when the
/// regex has groups, a vector of [whole-match group1 group2 ...].
fn match_value(re: &regex::Regex, caps: &regex::Captures) -> Value {
    if re.captures_len() == 1 {
        return Value::str(&caps[0]);
    }
    Value::vector_from(
        caps.iter()
            .map(|m| m.map(|m| Value::str(m.as_str())).unwrap_or(Value::Nil))
            .collect(),
    )
}

/// Drop trailing empty strings, as Clojure's `split` does.
fn trim_trailing_empty(mut parts: Vec<String>) -> Vec<String> {
    while parts.last().is_some_and(|p| p.is_empty()) {
        parts.pop();
    }
    parts
}

fn char_slice(s: &str, start: usize, end: usize) -> Option<String> {
    if s.is_ascii() {
        return s.get(start..end).map(|x| x.to_string());
    }
    let chars: Vec<char> = s.chars().collect();
    if start > end || end > chars.len() {
        return None;
    }
    Some(chars[start..end].iter().collect())
}

/// Every integer in a string. A `-` counts as a minus sign unless it sits
/// between two digits, so "2-4" gives 2 and 4 but "x=-3" gives -3.
fn extract_ints(s: &str) -> Result<Vec<Value>> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let negative =
                i > 0 && chars[i - 1] == '-' && !(i >= 2 && chars[i - 2].is_ascii_digit());
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            let digits: String = chars[start..i].iter().collect();
            let text = if negative {
                format!("-{digits}")
            } else {
                digits
            };
            match text.parse::<i64>() {
                Ok(n) => out.push(Value::Int(n)),
                Err(_) => return err(format!("ints: {text} is too large for a 64-bit integer")),
            }
        } else {
            i += 1;
        }
    }
    Ok(out)
}

pub fn install(i: &Interp) {
    i.def_native(
        "str",
        0,
        None,
        "(str & xs)\nJoin the values into one string. nil becomes \"\"; strings aren't quoted.",
        |_, a| {
            let mut out = String::new();
            for x in &a {
                if !x.is_nil() {
                    out.push_str(&display_str(x));
                }
            }
            Ok(Value::string(out))
        },
    );
    i.def_native(
        "pr-str",
        0,
        None,
        "(pr-str & xs)\nValues printed the way you'd type them (strings keep their quotes).",
        |_, a| {
            Ok(Value::string(
                a.iter().map(pr_str).collect::<Vec<_>>().join(" "),
            ))
        },
    );
    i.def_native(
        "subs",
        2,
        Some(3),
        "(subs s start) (subs s start end)\nThe characters of s from start up to (not including) end.",
        |_, a| {
            let s = str_arg(&a[0], "subs")?;
            let len = s.chars().count();
            let start = index_arg(&a[1], "subs")?;
            let end = match a.get(2) {
                Some(e) => index_arg(e, "subs")?,
                None => len,
            };
            match char_slice(&s, start, end) {
                Some(out) if start <= end => Ok(Value::string(out)),
                _ => err(format!("subs: {start}..{end} is out of range for a string of length {len}")),
            }
        },
    );
    i.def_native(
        "split",
        2,
        Some(2),
        "(split s separator)\nSplit s on a string or regex: (split \"a,b\" \",\"), (split s #\"\\s+\").\nAn empty separator splits into characters.",
        |_, a| {
            let s = str_arg(&a[0], "split")?;
            match &a[1] {
                Value::Str(sep) if sep.is_empty() => Ok(strings(s.chars().map(String::from))),
                Value::Str(sep) => Ok(strings(trim_trailing_empty(s.split(&**sep).map(String::from).collect()))),
                Value::Regex(re) => Ok(strings(trim_trailing_empty(re.split(&s).map(String::from).collect()))),
                other => type_err("split", "a string or regex separator", other),
            }
        },
    );
    i.def_native(
        "split-lines",
        1,
        Some(1),
        "(split-lines s)\nThe lines of s.",
        |_, a| {
            let s = str_arg(&a[0], "split-lines")?;
            Ok(strings(s.lines().map(String::from)))
        },
    );
    i.def_native(
        "split-blocks",
        1,
        Some(1),
        "(split-blocks s)\nSplit s into the chunks separated by blank lines.",
        |_, a| {
            let s = str_arg(&a[0], "split-blocks")?.replace("\r\n", "\n");
            let mut blocks = Vec::new();
            let mut current: Vec<&str> = Vec::new();
            for line in s.lines() {
                if line.trim().is_empty() {
                    if !current.is_empty() {
                        blocks.push(current.join("\n"));
                        current.clear();
                    }
                } else {
                    current.push(line);
                }
            }
            if !current.is_empty() {
                blocks.push(current.join("\n"));
            }
            Ok(strings(blocks))
        },
    );
    i.def_native(
        "trim",
        1,
        Some(1),
        "(trim s)\ns without whitespace at either end.",
        |_, a| Ok(Value::str(str_arg(&a[0], "trim")?.trim())),
    );
    i.def_native(
        "triml",
        1,
        Some(1),
        "(triml s)\ns without leading whitespace.",
        |_, a| Ok(Value::str(str_arg(&a[0], "triml")?.trim_start())),
    );
    i.def_native(
        "trimr",
        1,
        Some(1),
        "(trimr s)\ns without trailing whitespace.",
        |_, a| Ok(Value::str(str_arg(&a[0], "trimr")?.trim_end())),
    );
    i.def_native("upper-case", 1, Some(1), "(upper-case s)", |_, a| {
        Ok(Value::string(str_arg(&a[0], "upper-case")?.to_uppercase()))
    });
    i.def_native("lower-case", 1, Some(1), "(lower-case s)", |_, a| {
        Ok(Value::string(str_arg(&a[0], "lower-case")?.to_lowercase()))
    });
    i.def_native(
        "starts-with?",
        2,
        Some(2),
        "(starts-with? s prefix)",
        |_, a| {
            Ok(bool_val(
                str_arg(&a[0], "starts-with?")?.starts_with(&*str_arg(&a[1], "starts-with?")?),
            ))
        },
    );
    i.def_native("ends-with?", 2, Some(2), "(ends-with? s suffix)", |_, a| {
        Ok(bool_val(
            str_arg(&a[0], "ends-with?")?.ends_with(&*str_arg(&a[1], "ends-with?")?),
        ))
    });
    i.def_native(
        "includes?",
        2,
        Some(2),
        "(includes? s substring)",
        |_, a| {
            Ok(bool_val(
                str_arg(&a[0], "includes?")?.contains(&*str_arg(&a[1], "includes?")?),
            ))
        },
    );
    i.def_native(
        "blank?",
        1,
        Some(1),
        "(blank? s)\nIs s nil, empty, or only whitespace?",
        |_, a| match &a[0] {
            Value::Nil => Ok(Value::Bool(true)),
            other => Ok(bool_val(str_arg(other, "blank?")?.trim().is_empty())),
        },
    );
    i.def_native(
        "index-of",
        2,
        Some(2),
        "(index-of s substring)\nWhere substring first appears in s, or nil.",
        |_, a| {
            let s = str_arg(&a[0], "index-of")?;
            let sub = str_arg(&a[1], "index-of")?;
            Ok(match s.find(&*sub) {
                Some(byte) => Value::Int(s[..byte].chars().count() as i64),
                None => Value::Nil,
            })
        },
    );
    i.def_native(
        "replace",
        3,
        Some(3),
        "(replace s match replacement)\nReplace every match (a string or regex). With a regex, the replacement can use $1 for groups, or be a function of the match.",
        |interp, a| {
            let s = str_arg(&a[0], "replace")?;
            match (&a[1], &a[2]) {
                (Value::Str(m), Value::Str(r)) => Ok(Value::string(s.replace(&**m, r))),
                (Value::Regex(re), Value::Str(r)) => Ok(Value::string(re.replace_all(&s, &**r).into_owned())),
                (Value::Regex(re), f) => {
                    let mut out = String::new();
                    let mut last = 0;
                    for caps in re.captures_iter(&s) {
                        let m = caps.get(0).unwrap();
                        out.push_str(&s[last..m.start()]);
                        let replacement = interp.apply(f, smallvec![match_value(re, &caps)])?;
                        out.push_str(&display_str(&replacement));
                        last = m.end();
                    }
                    out.push_str(&s[last..]);
                    Ok(Value::string(out))
                }
                (other, _) => type_err("replace", "a string or regex to match", other),
            }
        },
    );
    i.def_native(
        "join",
        1,
        Some(2),
        "(join coll) (join separator coll)\nJoin the items into a string: (join \", \" [1 2]) is \"1, 2\".",
        |_, a| {
            let (sep, coll) = if a.len() == 2 { (display_str(&a[0]), &a[1]) } else { (String::new(), &a[0]) };
            let parts: Vec<String> = to_vec(coll, "join")?.iter().map(display_str).collect();
            Ok(Value::string(parts.join(&sep)))
        },
    );
    i.def_native(
        "char-code",
        1,
        Some(1),
        "(char-code c)\nThe Unicode number of a one-character string: (char-code \"a\") is 97.",
        |_, a| {
            let s = str_arg(&a[0], "char-code")?;
            match s.chars().next() {
                Some(c) => Ok(Value::Int(c as i64)),
                None => err("char-code: empty string"),
            }
        },
    );
    i.def_native(
        "char",
        1,
        Some(1),
        "(char n)\nThe one-character string for a Unicode number: (char 97) is \"a\".",
        |_, a| {
            let n = int_arg(&a[0], "char")?;
            match u32::try_from(n).ok().and_then(char::from_u32) {
                Some(c) => Ok(Value::string(c.to_string())),
                None => err(format!("char: {n} isn't a valid character code")),
            }
        },
    );
    let parse_int = |_: &Interp, a: Args| -> Result<Value> {
        let s = str_arg(&a[0], "parse-int")?;
        let radix = match a.get(1) {
            Some(r) => int_arg(r, "parse-int")? as u32,
            None => 10,
        };
        let t = s.trim();
        let t = t.strip_prefix('+').unwrap_or(t);
        i64::from_str_radix(t, radix)
            .map(Value::Int)
            .map_err(|_| Error::msg(format!("parse-int: {} isn't an integer", short(&a[0]))))
    };
    i.def_native(
        "parse-int",
        1,
        Some(2),
        "(parse-int s) (parse-int s radix)\nThe integer written in s (surrounding spaces are fine). An error if s isn't one.",
        parse_int,
    );
    i.def_native(
        "parse-long",
        1,
        Some(2),
        "(parse-long s)\nThe same as parse-int (Clojure's name for it).",
        parse_int,
    );
    i.def_native(
        "parse-float",
        1,
        Some(1),
        "(parse-float s)\nThe number written in s, as a float.",
        |_, a| {
            let s = str_arg(&a[0], "parse-float")?;
            s.trim()
                .parse::<f64>()
                .map(Value::Float)
                .map_err(|_| Error::msg(format!("parse-float: {} isn't a number", short(&a[0]))))
        },
    );
    i.def_native(
        "ints",
        1,
        Some(1),
        "(ints s)\nEvery integer in s, as a vector: (ints \"move 3 from 1 to -2\") is [3 1 -2].\nA - between two digits is a separator, so (ints \"2-4\") is [2 4].",
        |_, a| Ok(Value::vector_from(extract_ints(&str_arg(&a[0], "ints")?)?)),
    );

    // -- regexes -------------------------------------------------------------
    i.def_native(
        "re-pattern",
        1,
        Some(1),
        "(re-pattern s)\nA regex made from a string.",
        |_, a| {
            let s = str_arg(&a[0], "re-pattern")?;
            regex::Regex::new(&s)
                .map(|r| Value::Regex(Rc::new(r)))
                .map_err(|e| Error::msg(format!("re-pattern: bad regex: {e}")))
        },
    );
    i.def_native(
        "re-find",
        2,
        Some(2),
        "(re-find re s)\nThe first match of re in s, or nil. With groups, [match group1 group2 ...].",
        |_, a| {
            let re = regex_arg(&a[0], "re-find")?;
            let s = str_arg(&a[1], "re-find")?;
            Ok(re.captures(&s).map(|c| match_value(&re, &c)).unwrap_or(Value::Nil))
        },
    );
    i.def_native(
        "re-seq",
        2,
        Some(2),
        "(re-seq re s)\nEvery match of re in s, as a vector.",
        |_, a| {
            let re = regex_arg(&a[0], "re-seq")?;
            let s = str_arg(&a[1], "re-seq")?;
            Ok(Value::vector_from(
                re.captures_iter(&s).map(|c| match_value(&re, &c)).collect(),
            ))
        },
    );
    i.def_native(
        "re-matches",
        2,
        Some(2),
        "(re-matches re s)\nLike re-find, but re must match the whole string.",
        |_, a| {
            let re = regex_arg(&a[0], "re-matches")?;
            let s = str_arg(&a[1], "re-matches")?;
            Ok(match re.captures(&s) {
                Some(c)
                    if c.get(0)
                        .is_some_and(|m| m.start() == 0 && m.end() == s.len()) =>
                {
                    match_value(&re, &c)
                }
                _ => Value::Nil,
            })
        },
    );
    i.def_native(
        "read-string",
        1,
        Some(1),
        "(read-string s)\nRead the first form in s as data, without evaluating it.",
        |_, a| {
            let s = str_arg(&a[0], "read-string")?;
            let id = register_file("<read-string>", &s);
            Ok(reader::read_all(&s, id)?
                .into_iter()
                .next()
                .unwrap_or(Value::Nil))
        },
    );
}
