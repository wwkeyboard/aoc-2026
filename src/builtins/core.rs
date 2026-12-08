//! Numbers, comparison, predicates, atoms, and functions about code itself.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashMap as StdHashMap;
use std::rc::Rc;

use super::{bool_val, int_arg, str_arg};
use crate::error::{Error, Result, err, type_err};
use crate::interp::Interp;
use crate::printer::display_str;
use crate::value::Args;
use crate::value::{Native, RVec, Sym, Value};
use smallvec::smallvec;

#[derive(Clone, Copy)]
enum Num {
    I(i64),
    F(f64),
}

fn num(v: &Value, fname: &str) -> Result<Num> {
    match v {
        Value::Int(i) => Ok(Num::I(*i)),
        Value::Float(f) => Ok(Num::F(*f)),
        other => type_err(fname, "a number", other),
    }
}

fn as_f64(n: Num) -> f64 {
    match n {
        Num::I(i) => i as f64,
        Num::F(f) => f,
    }
}

fn to_value(n: Num) -> Value {
    match n {
        Num::I(i) => Value::Int(i),
        Num::F(f) => Value::Float(f),
    }
}

fn overflow(fname: &str) -> Box<Error> {
    Error::msg(format!(
        "integer overflow in `{fname}`: the result doesn't fit in 64 bits"
    ))
}

/// Combine two numbers with checked integer arithmetic, falling back to
/// floats when either side is a float.
fn arith(
    a: Num,
    b: Num,
    fname: &str,
    int_op: fn(i64, i64) -> Option<i64>,
    float_op: fn(f64, f64) -> f64,
) -> Result<Num> {
    match (a, b) {
        (Num::I(x), Num::I(y)) => int_op(x, y).map(Num::I).ok_or_else(|| overflow(fname)),
        _ => Ok(Num::F(float_op(as_f64(a), as_f64(b)))),
    }
}

fn fold_arith(
    args: &[Value],
    fname: &str,
    identity: i64,
    int_op: fn(i64, i64) -> Option<i64>,
    float_op: fn(f64, f64) -> f64,
) -> Result<Value> {
    let mut acc = Num::I(identity);
    for a in args {
        acc = arith(acc, num(a, fname)?, fname, int_op, float_op)?;
    }
    Ok(to_value(acc))
}

fn int_pair(args: &[Value], fname: &str) -> Result<(i64, i64)> {
    let a = int_arg(&args[0], fname)?;
    let b = int_arg(&args[1], fname)?;
    if b == 0 {
        return err(format!("`{fname}`: division by zero"));
    }
    Ok((a, b))
}

fn compare_chain(args: &[Value], fname: &str, ok: fn(Ordering) -> bool) -> Result<Value> {
    for pair in args.windows(2) {
        let a = num(&pair[0], fname).map_err(|_| {
            Error::msg(format!(
                "`{fname}` compares numbers; use `compare` for other values"
            ))
        })?;
        let b = num(&pair[1], fname).map_err(|_| {
            Error::msg(format!(
                "`{fname}` compares numbers; use `compare` for other values"
            ))
        })?;
        let ord = match (a, b) {
            (Num::I(x), Num::I(y)) => x.cmp(&y),
            _ => as_f64(a).partial_cmp(&as_f64(b)).unwrap_or(Ordering::Equal),
        };
        if !ok(ord) {
            return Ok(Value::Bool(false));
        }
    }
    Ok(Value::Bool(true))
}

fn float_to_int(f: f64, fname: &str) -> Result<Value> {
    if f.is_finite() && f.abs() < 9.2e18 {
        Ok(Value::Int(f as i64))
    } else {
        err(format!("`{fname}`: {f} doesn't fit in an integer"))
    }
}

fn gcd(a: i64, b: i64) -> i64 {
    let (mut a, mut b) = (a.abs(), b.abs());
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

fn pred(interp: &Interp, name: &str, doc: &str, f: fn(&Value) -> bool) {
    interp.def_native(name, 1, Some(1), doc, move |_, args| {
        Ok(bool_val(f(&args[0])))
    });
}

pub fn install(i: &Interp) {
    // -- arithmetic --------------------------------------------------------
    i.def_native(
        "+",
        0,
        None,
        "(+ & nums)\nAdd numbers. Integer overflow is an error.",
        |_, a| fold_arith(&a, "+", 0, i64::checked_add, |x, y| x + y),
    );
    i.def_native(
        "*",
        0,
        None,
        "(* & nums)\nMultiply numbers. Integer overflow is an error.",
        |_, a| fold_arith(&a, "*", 1, i64::checked_mul, |x, y| x * y),
    );
    i.def_native(
        "-",
        1,
        None,
        "(- x & nums)\nSubtract; with one argument, negate.",
        |_, a| {
            if a.len() == 1 {
                return Ok(to_value(arith(
                    Num::I(0),
                    num(&a[0], "-")?,
                    "-",
                    i64::checked_sub,
                    |x, y| x - y,
                )?));
            }
            let mut acc = num(&a[0], "-")?;
            for x in &a[1..] {
                acc = arith(acc, num(x, "-")?, "-", i64::checked_sub, |x, y| x - y)?;
            }
            Ok(to_value(acc))
        },
    );
    i.def_native(
        "/",
        1,
        None,
        "(/ x & nums)\nDivide. Integers that divide evenly give an integer, otherwise a float.\nUse `quot` for integer division.",
        |_, a| {
            let mut acc = if a.len() == 1 { Num::I(1) } else { num(&a[0], "/")? };
            let rest = if a.len() == 1 { &a[..] } else { &a[1..] };
            for x in rest {
                let d = num(x, "/")?;
                acc = match (acc, d) {
                    (_, Num::I(0)) => return err("`/`: division by zero"),
                    (Num::I(p), Num::I(q)) if p % q == 0 => Num::I(p / q),
                    _ => Num::F(as_f64(acc) / as_f64(d)),
                };
            }
            Ok(to_value(acc))
        },
    );
    i.def_native(
        "quot",
        2,
        Some(2),
        "(quot a b)\nInteger division, rounding toward zero.",
        |_, a| {
            let (x, y) = int_pair(&a, "quot")?;
            Ok(Value::Int(x / y))
        },
    );
    i.def_native(
        "rem",
        2,
        Some(2),
        "(rem a b)\nRemainder of (quot a b); takes the sign of a.",
        |_, a| {
            let (x, y) = int_pair(&a, "rem")?;
            Ok(Value::Int(x % y))
        },
    );
    i.def_native(
        "mod",
        2,
        Some(2),
        "(mod a b)\nModulus; takes the sign of b, so (mod -18 100) is 82.",
        |_, a| {
            let (x, y) = int_pair(&a, "mod")?;
            let r = x % y;
            Ok(Value::Int(if r != 0 && ((r < 0) != (y < 0)) {
                r + y
            } else {
                r
            }))
        },
    );
    i.def_native("inc", 1, Some(1), "(inc x)\nx plus one.", |_, a| {
        Ok(to_value(arith(
            num(&a[0], "inc")?,
            Num::I(1),
            "inc",
            i64::checked_add,
            |x, y| x + y,
        )?))
    });
    i.def_native("dec", 1, Some(1), "(dec x)\nx minus one.", |_, a| {
        Ok(to_value(arith(
            num(&a[0], "dec")?,
            Num::I(1),
            "dec",
            i64::checked_sub,
            |x, y| x - y,
        )?))
    });
    i.def_native(
        "abs",
        1,
        Some(1),
        "(abs x)\nAbsolute value.",
        |_, a| match num(&a[0], "abs")? {
            Num::I(x) => x
                .checked_abs()
                .map(Value::Int)
                .ok_or_else(|| overflow("abs")),
            Num::F(f) => Ok(Value::Float(f.abs())),
        },
    );
    i.def_native(
        "max",
        1,
        None,
        "(max x & more)\nThe largest number.",
        |_, a| {
            let mut best = num(&a[0], "max")?;
            for x in &a[1..] {
                let n = num(x, "max")?;
                if as_f64(n) > as_f64(best) {
                    best = n;
                }
            }
            Ok(to_value(best))
        },
    );
    i.def_native(
        "min",
        1,
        None,
        "(min x & more)\nThe smallest number.",
        |_, a| {
            let mut best = num(&a[0], "min")?;
            for x in &a[1..] {
                let n = num(x, "min")?;
                if as_f64(n) < as_f64(best) {
                    best = n;
                }
            }
            Ok(to_value(best))
        },
    );
    i.def_native(
        "pow",
        2,
        Some(2),
        "(pow base exp)\nbase raised to exp. Integer overflow is an error.",
        |_, a| match (num(&a[0], "pow")?, num(&a[1], "pow")?) {
            (Num::I(b), Num::I(e)) if e >= 0 => {
                let e = u32::try_from(e).map_err(|_| overflow("pow"))?;
                b.checked_pow(e)
                    .map(Value::Int)
                    .ok_or_else(|| overflow("pow"))
            }
            (b, e) => Ok(Value::Float(as_f64(b).powf(as_f64(e)))),
        },
    );
    i.def_native(
        "sqrt",
        1,
        Some(1),
        "(sqrt x)\nSquare root, as a float.",
        |_, a| Ok(Value::Float(as_f64(num(&a[0], "sqrt")?).sqrt())),
    );
    i.def_native(
        "floor",
        1,
        Some(1),
        "(floor x)\nRound down to an integer.",
        |_, a| match num(&a[0], "floor")? {
            Num::I(x) => Ok(Value::Int(x)),
            Num::F(f) => float_to_int(f.floor(), "floor"),
        },
    );
    i.def_native(
        "ceil",
        1,
        Some(1),
        "(ceil x)\nRound up to an integer.",
        |_, a| match num(&a[0], "ceil")? {
            Num::I(x) => Ok(Value::Int(x)),
            Num::F(f) => float_to_int(f.ceil(), "ceil"),
        },
    );
    i.def_native(
        "round",
        1,
        Some(1),
        "(round x)\nRound to the nearest integer (halves round away from zero).",
        |_, a| match num(&a[0], "round")? {
            Num::I(x) => Ok(Value::Int(x)),
            Num::F(f) => float_to_int(f.round(), "round"),
        },
    );
    i.def_native(
        "int",
        1,
        Some(1),
        "(int x)\nConvert a number to an integer, dropping any fraction.",
        |_, a| match num(&a[0], "int")? {
            Num::I(x) => Ok(Value::Int(x)),
            Num::F(f) => float_to_int(f.trunc(), "int"),
        },
    );
    i.def_native(
        "float",
        1,
        Some(1),
        "(float x)\nConvert a number to a float.",
        |_, a| Ok(Value::Float(as_f64(num(&a[0], "float")?))),
    );
    i.def_native(
        "gcd",
        2,
        Some(2),
        "(gcd a b)\nGreatest common divisor.",
        |_, a| {
            Ok(Value::Int(gcd(
                int_arg(&a[0], "gcd")?,
                int_arg(&a[1], "gcd")?,
            )))
        },
    );
    i.def_native(
        "lcm",
        2,
        Some(2),
        "(lcm a b)\nLeast common multiple.",
        |_, a| {
            let (x, y) = (int_arg(&a[0], "lcm")?, int_arg(&a[1], "lcm")?);
            if x == 0 || y == 0 {
                return Ok(Value::Int(0));
            }
            (x / gcd(x, y))
                .checked_mul(y)
                .map(|v| Value::Int(v.abs()))
                .ok_or_else(|| overflow("lcm"))
        },
    );
    i.def_native(
        "bit-and",
        2,
        Some(2),
        "(bit-and a b)\nBitwise and.",
        |_, a| {
            Ok(Value::Int(
                int_arg(&a[0], "bit-and")? & int_arg(&a[1], "bit-and")?,
            ))
        },
    );
    i.def_native("bit-or", 2, Some(2), "(bit-or a b)\nBitwise or.", |_, a| {
        Ok(Value::Int(
            int_arg(&a[0], "bit-or")? | int_arg(&a[1], "bit-or")?,
        ))
    });
    i.def_native(
        "bit-xor",
        2,
        Some(2),
        "(bit-xor a b)\nBitwise exclusive or.",
        |_, a| {
            Ok(Value::Int(
                int_arg(&a[0], "bit-xor")? ^ int_arg(&a[1], "bit-xor")?,
            ))
        },
    );
    i.def_native(
        "bit-not",
        1,
        Some(1),
        "(bit-not a)\nBitwise complement.",
        |_, a| Ok(Value::Int(!int_arg(&a[0], "bit-not")?)),
    );
    i.def_native(
        "bit-shift-left",
        2,
        Some(2),
        "(bit-shift-left a n)\nShift a left by n bits.",
        |_, a| {
            let n = int_arg(&a[1], "bit-shift-left")?;
            Ok(Value::Int(
                int_arg(&a[0], "bit-shift-left")?.wrapping_shl(n as u32),
            ))
        },
    );
    i.def_native(
        "bit-shift-right",
        2,
        Some(2),
        "(bit-shift-right a n)\nShift a right by n bits.",
        |_, a| {
            let n = int_arg(&a[1], "bit-shift-right")?;
            Ok(Value::Int(
                int_arg(&a[0], "bit-shift-right")?.wrapping_shr(n as u32),
            ))
        },
    );

    // -- comparison --------------------------------------------------------
    i.def_native(
        "=",
        1,
        None,
        "(= x & more)\nTrue if all values are equal. Compares collections by contents.",
        |_, a| Ok(bool_val(a.windows(2).all(|p| p[0] == p[1]))),
    );
    i.def_native(
        "not=",
        1,
        None,
        "(not= x & more)\nThe opposite of =.",
        |_, a| Ok(bool_val(!a.windows(2).all(|p| p[0] == p[1]))),
    );
    i.def_native(
        "==",
        1,
        None,
        "(== x & more)\nNumeric equality: (== 1 1.0) is true.",
        |_, a| compare_chain(&a, "==", |o| o == Ordering::Equal),
    );
    i.def_native(
        "<",
        1,
        None,
        "(< x & more)\nTrue if the numbers are strictly increasing.",
        |_, a| compare_chain(&a, "<", |o| o == Ordering::Less),
    );
    i.def_native(
        ">",
        1,
        None,
        "(> x & more)\nTrue if the numbers are strictly decreasing.",
        |_, a| compare_chain(&a, ">", |o| o == Ordering::Greater),
    );
    i.def_native(
        "<=",
        1,
        None,
        "(<= x & more)\nTrue if the numbers never decrease.",
        |_, a| compare_chain(&a, "<=", |o| o != Ordering::Greater),
    );
    i.def_native(
        ">=",
        1,
        None,
        "(>= x & more)\nTrue if the numbers never increase.",
        |_, a| compare_chain(&a, ">=", |o| o != Ordering::Less),
    );
    i.def_native(
        "compare",
        2,
        Some(2),
        "(compare a b)\n-1, 0 or 1. Works on any values: numbers, strings, vectors...",
        |_, a| {
            Ok(Value::Int(match a[0].cmp(&a[1]) {
                Ordering::Less => -1,
                Ordering::Equal => 0,
                Ordering::Greater => 1,
            }))
        },
    );

    // -- predicates --------------------------------------------------------
    i.def_native(
        "not",
        1,
        Some(1),
        "(not x)\ntrue if x is nil or false.",
        |_, a| Ok(bool_val(!a[0].truthy())),
    );
    pred(i, "nil?", "(nil? x)\nIs x nil?", |v| v.is_nil());
    pred(i, "some?", "(some? x)\nIs x anything but nil?", |v| {
        !v.is_nil()
    });
    pred(i, "true?", "(true? x)\nIs x exactly true?", |v| {
        matches!(v, Value::Bool(true))
    });
    pred(i, "false?", "(false? x)\nIs x exactly false?", |v| {
        matches!(v, Value::Bool(false))
    });
    pred(i, "number?", "(number? x)", |v| {
        matches!(v, Value::Int(_) | Value::Float(_))
    });
    pred(i, "int?", "(int? x)", |v| matches!(v, Value::Int(_)));
    pred(i, "float?", "(float? x)", |v| matches!(v, Value::Float(_)));
    pred(i, "string?", "(string? x)", |v| matches!(v, Value::Str(_)));
    pred(i, "keyword?", "(keyword? x)", |v| {
        matches!(v, Value::Keyword(_))
    });
    pred(i, "symbol?", "(symbol? x)", |v| {
        matches!(v, Value::Symbol(_))
    });
    pred(i, "list?", "(list? x)", |v| matches!(v, Value::List(_)));
    pred(i, "vector?", "(vector? x)", |v| {
        matches!(v, Value::Vector(_))
    });
    pred(i, "map?", "(map? x)", |v| matches!(v, Value::Map(_)));
    pred(i, "set?", "(set? x)", |v| {
        matches!(v, Value::Set(_) | Value::SortedSet(_))
    });
    pred(i, "fn?", "(fn? x)", |v| {
        matches!(v, Value::Fn(_) | Value::Native(_))
    });
    pred(
        i,
        "coll?",
        "(coll? x)\nIs x a list, vector, map or set?",
        |v| {
            matches!(
                v,
                Value::List(_)
                    | Value::Vector(_)
                    | Value::Map(_)
                    | Value::Set(_)
                    | Value::SortedSet(_)
            )
        },
    );
    pred(
        i,
        "sequential?",
        "(sequential? x)\nIs x a list or vector?",
        |v| matches!(v, Value::List(_) | Value::Vector(_)),
    );
    pred(i, "zero?", "(zero? x)", |v| {
        matches!(v, Value::Int(0)) || matches!(v, Value::Float(f) if *f == 0.0)
    });
    i.def_native("pos?", 1, Some(1), "(pos? x)", |_, a| {
        Ok(bool_val(as_f64(num(&a[0], "pos?")?) > 0.0))
    });
    i.def_native("neg?", 1, Some(1), "(neg? x)", |_, a| {
        Ok(bool_val(as_f64(num(&a[0], "neg?")?) < 0.0))
    });
    i.def_native("even?", 1, Some(1), "(even? n)", |_, a| {
        Ok(bool_val(int_arg(&a[0], "even?")? % 2 == 0))
    });
    i.def_native("odd?", 1, Some(1), "(odd? n)", |_, a| {
        Ok(bool_val(int_arg(&a[0], "odd?")? % 2 != 0))
    });
    i.def_native(
        "type",
        1,
        Some(1),
        "(type x)\nThe kind of value x is, as a keyword: :int, :string, :vector...",
        |_, a| Ok(Value::kw(a[0].type_name())),
    );

    // -- atoms: the one mutable thing --------------------------------------
    i.def_native(
        "atom",
        1,
        Some(1),
        "(atom x)\nA box holding x that can be changed with swap! and reset!.",
        |_, a| Ok(Value::Atom(Rc::new(RefCell::new(a[0].clone())))),
    );
    i.def_native(
        "deref",
        1,
        Some(1),
        "(deref a)\nThe value inside an atom. @a is shorthand.",
        |_, a| match &a[0] {
            Value::Atom(cell) => Ok(cell.borrow().clone()),
            other => type_err("deref", "an atom", other),
        },
    );
    i.def_native(
        "reset!",
        2,
        Some(2),
        "(reset! a x)\nPut x in the atom a. Returns x.",
        |_, a| match &a[0] {
            Value::Atom(cell) => {
                *cell.borrow_mut() = a[1].clone();
                Ok(a[1].clone())
            }
            other => type_err("reset!", "an atom", other),
        },
    );
    i.def_native(
        "swap!",
        2,
        None,
        "(swap! a f & args)\nReplace the atom's value with (f value args...). Returns the new value.",
        |interp, a| match &a[0] {
            Value::Atom(cell) => {
                let old = cell.borrow().clone();
                let mut call_args: Args = smallvec![old];
                call_args.extend(a[2..].iter().cloned());
                let new = interp.apply(&a[1], call_args)?;
                *cell.borrow_mut() = new.clone();
                Ok(new)
            }
            other => type_err("swap!", "an atom", other),
        },
    );

    // -- functions ---------------------------------------------------------
    i.def_native(
        "apply",
        2,
        None,
        "(apply f & args coll)\nCall f with args followed by the items of coll: (apply + 1 [2 3]) is (+ 1 2 3).",
        |interp, a| {
            let (last, init) = a.split_last().unwrap();
            let mut args: Args = init[1..].iter().cloned().collect();
            args.extend(crate::seq::to_vec(last, "apply")?);
            interp.apply(&a[0], args)
        },
    );
    i.def_native(
        "memoize",
        1,
        Some(1),
        "(memoize f)\nA version of f that remembers the answer for each argument list it has seen.",
        |_, a| {
            let f = a[0].clone();
            let cache: RefCell<StdHashMap<RVec, Value>> = RefCell::new(StdHashMap::new());
            Ok(Value::Native(Rc::new(Native {
                name: Rc::from("memoized"),
                min: 0,
                max: None,
                f: Box::new(move |interp, args| {
                    let key: RVec = args.iter().cloned().collect();
                    if let Some(v) = cache.borrow().get(&key) {
                        return Ok(v.clone());
                    }
                    let v = interp.apply(&f, args)?;
                    cache.borrow_mut().insert(key, v.clone());
                    Ok(v)
                }),
            })))
        },
    );
    i.def_native(
        "throw",
        1,
        Some(1),
        "(throw x)\nRaise an error carrying x (often a string or a map). Catch it with try/catch.",
        |_, a| Err(Error::thrown(a[0].clone())),
    );

    // -- code as data ------------------------------------------------------
    i.def_native(
        "gensym",
        0,
        Some(1),
        "(gensym) (gensym prefix)\nA fresh symbol that can't clash with any name in your code.",
        |interp, a| {
            let prefix = match a.first() {
                Some(v) => display_str(v),
                None => "G".to_string(),
            };
            Ok(interp.gensym(&prefix))
        },
    );
    i.def_native(
        "eval",
        1,
        Some(1),
        "(eval form)\nEvaluate a value as code: (eval '(+ 1 2)) is 3.",
        |interp, a| interp.eval_top(&a[0]),
    );
    i.def_native(
        "macroexpand-1",
        1,
        Some(1),
        "(macroexpand-1 form)\nExpand form once if it's a macro call. Try (macroexpand-1 '(when x y)).",
        |interp, a| Ok(interp.macroexpand_1(&a[0])?.0),
    );
    i.def_native(
        "macroexpand",
        1,
        Some(1),
        "(macroexpand form)\nExpand form repeatedly until it isn't a macro call.",
        |interp, a| {
            let mut form = a[0].clone();
            loop {
                let (next, expanded) = interp.macroexpand_1(&form)?;
                if !expanded {
                    return Ok(next);
                }
                form = next;
            }
        },
    );
    i.def_native(
        "macroexpand-all",
        1,
        Some(1),
        "(macroexpand-all form)\nExpand every macro call anywhere inside form.",
        |interp, a| interp.expand_all(&a[0], &mut Vec::new()),
    );
    i.def_native(
        "symbol",
        1,
        Some(1),
        "(symbol s)\nThe symbol named s.",
        |_, a| Ok(Value::Symbol(Sym::new(&str_arg(&a[0], "symbol")?))),
    );
    i.def_native(
        "keyword",
        1,
        Some(1),
        "(keyword s)\nThe keyword named s: (keyword \"a\") is :a.",
        |_, a| match &a[0] {
            Value::Keyword(_) => Ok(a[0].clone()),
            Value::Str(s) => Ok(Value::kw(s)),
            Value::Symbol(s) => Ok(Value::Keyword(*s)),
            other => type_err("keyword", "a string", other),
        },
    );
    i.def_native(
        "name",
        1,
        Some(1),
        "(name x)\nThe name of a keyword or symbol as a string: (name :a) is \"a\".",
        |_, a| match &a[0] {
            Value::Keyword(s) | Value::Symbol(s) => Ok(Value::Str(s.name())),
            Value::Str(_) => Ok(a[0].clone()),
            other => type_err("name", "a keyword, symbol or string", other),
        },
    );
}
