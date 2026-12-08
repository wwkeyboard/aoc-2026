//! Collections and sequence functions.
//!
//! Roux's sequence functions are eager: `map`, `filter` and friends return
//! vectors straight away, rather than Clojure's lazy sequences.

use std::cmp::Ordering;

use super::{bool_val, index_arg, int_arg};
use crate::error::{Error, Result, err, short, type_err};
use crate::interp::Interp;
use crate::seq::{self, char_value, to_rvec, to_vec};
use crate::value::Args;
use crate::value::{RMap, RSet, RSorted, RVec, Value};
use smallvec::smallvec;

fn vec_value(items: Vec<Value>) -> Value {
    Value::vector_from(items)
}

fn call1(interp: &Interp, f: &Value, x: Value) -> Result<Value> {
    interp.apply(f, smallvec![x])
}

/// Add one item to a collection, the way `conj` does for its type.
pub fn conj_one(coll: &Value, x: Value) -> Result<Value> {
    Ok(match coll {
        Value::Nil => Value::list(RVec::unit(x)),
        Value::List(l) => {
            let mut items = l.items.clone();
            items.push_front(x);
            Value::list(items)
        }
        Value::Vector(v) => {
            let mut v = (**v).clone();
            v.push_back(x);
            Value::vector(v)
        }
        Value::Set(s) => Value::set(s.update(x)),
        Value::SortedSet(s) => Value::SortedSet(std::rc::Rc::new(s.update(x))),
        Value::Map(m) => match &x {
            Value::Map(other) => Value::map((**other).clone().union((**m).clone())),
            _ => {
                let pair = x.seq_items().filter(|p| p.len() == 2).ok_or_else(|| {
                    Error::msg(format!(
                        "conj onto a map needs [key value] pairs, got {}",
                        short(&x)
                    ))
                })?;
                Value::map(m.update(pair[0].clone(), pair[1].clone()))
            }
        },
        other => return type_err("conj", "a collection", other),
    })
}

fn assoc_one(coll: &Value, k: Value, v: Value) -> Result<Value> {
    match coll {
        Value::Nil => {
            let mut m = RMap::default();
            m.insert(k, v);
            Ok(Value::map(m))
        }
        Value::Map(m) => Ok(Value::map(m.update(k, v))),
        Value::Vector(items) => {
            let i = index_arg(&k, "assoc")?;
            let mut items = (**items).clone();
            if i < items.len() {
                items.set(i, v);
            } else if i == items.len() {
                items.push_back(v);
            } else {
                return err(format!(
                    "assoc: index {i} is past the end of a vector of length {}",
                    items.len()
                ));
            }
            Ok(Value::vector(items))
        }
        other => type_err("assoc", "a map or vector", other),
    }
}

/// Turn a comparator's result into an ordering. Comparators may return a
/// number (negative, zero, positive) or a boolean meaning "a comes first".
fn compare_with(interp: &Interp, cmp: &Value, a: &Value, b: &Value) -> Result<Ordering> {
    match interp.apply(cmp, smallvec![a.clone(), b.clone()])? {
        Value::Int(n) => Ok(n.cmp(&0)),
        Value::Float(f) => Ok(f.partial_cmp(&0.0).unwrap_or(Ordering::Equal)),
        Value::Bool(true) => Ok(Ordering::Less),
        Value::Bool(false) | Value::Nil => {
            if interp.apply(cmp, smallvec![b.clone(), a.clone()])?.truthy() {
                Ok(Ordering::Greater)
            } else {
                Ok(Ordering::Equal)
            }
        }
        other => type_err("sort comparator", "a number or boolean result", &other),
    }
}

/// Sort with a Roux comparator, turning any error it raises into a Roux error.
fn sort_with(interp: &Interp, items: &mut [Value], cmp: &Value) -> Result<()> {
    let mut failure: Option<Box<Error>> = None;
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        items.sort_by(|a, b| {
            if failure.is_some() {
                return Ordering::Equal;
            }
            compare_with(interp, cmp, a, b).unwrap_or_else(|e| {
                failure = Some(e);
                Ordering::Equal
            })
        })
    }));
    if outcome.is_err() {
        return err("sort: the comparator isn't consistent (it must give a total order)");
    }
    match failure {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

fn combinations(
    items: &[Value],
    k: usize,
    start: usize,
    current: &mut Vec<Value>,
    out: &mut Vec<Value>,
) {
    if current.len() == k {
        out.push(vec_value(current.clone()));
        return;
    }
    for i in start..items.len() {
        current.push(items[i].clone());
        combinations(items, k, i + 1, current, out);
        current.pop();
    }
}

fn permutations(items: &mut Vec<Value>, k: usize, out: &mut Vec<Value>) {
    // Lexicographic order by position: pick each remaining item in turn.
    if k == items.len() {
        out.push(vec_value(items.clone()));
        return;
    }
    for i in k..items.len() {
        let item = items.remove(i);
        items.insert(k, item);
        permutations(items, k + 1, out);
        let item = items.remove(k);
        items.insert(i, item);
    }
}

fn flatten_into(v: &Value, out: &mut Vec<Value>) {
    match v.seq_items() {
        Some(items) => items.iter().for_each(|x| flatten_into(x, out)),
        None => out.push(v.clone()),
    }
}

fn set_of(v: &Value, fname: &str) -> Result<RSet> {
    match v {
        Value::Set(s) => Ok((**s).clone()),
        other => Ok(to_vec(other, fname)?.into_iter().collect()),
    }
}

pub fn install(i: &Interp) {
    // -- making collections ------------------------------------------------
    i.def_native(
        "list",
        0,
        None,
        "(list & items)\nA list of the items.",
        |_, a| Ok(Value::list_from(a.into_vec())),
    );
    i.def_native(
        "vector",
        0,
        None,
        "(vector & items)\nA vector of the items.",
        |_, a| Ok(vec_value(a.into_vec())),
    );
    i.def_native(
        "hash-map",
        0,
        None,
        "(hash-map & keys-and-values)\nA map: (hash-map :a 1 :b 2).",
        |_, a| {
            if a.len() % 2 != 0 {
                return err("hash-map needs an even number of arguments: key value key value...");
            }
            let mut m = RMap::default();
            for pair in a.chunks(2) {
                m.insert(pair[0].clone(), pair[1].clone());
            }
            Ok(Value::map(m))
        },
    );
    i.def_native(
        "hash-set",
        0,
        None,
        "(hash-set & items)\nA set of the items.",
        |_, a| Ok(Value::set(a.into_iter().collect())),
    );
    i.def_native(
        "sorted-set",
        0,
        None,
        "(sorted-set & items)\nA set that keeps its items in order: `first` is the smallest.\nUse [priority item] vectors to make a priority queue.",
        |_, a| Ok(Value::SortedSet(std::rc::Rc::new(a.into_iter().collect::<RSorted>()))),
    );
    i.def_native(
        "vec",
        1,
        Some(1),
        "(vec coll)\nThe items of coll as a vector.",
        |_, a| Ok(Value::vector(to_rvec(&a[0], "vec")?)),
    );
    i.def_native(
        "set",
        1,
        Some(1),
        "(set coll)\nThe items of coll as a set.",
        |_, a| Ok(Value::set(set_of(&a[0], "set")?)),
    );
    i.def_native(
        "seq",
        1,
        Some(1),
        "(seq coll)\nnil if coll is empty, otherwise its items. (if (seq xs) ...) tests for \"not empty\".",
        |_, a| {
            if seq::count(&a[0], "seq")? == 0 {
                return Ok(Value::Nil);
            }
            match &a[0] {
                Value::List(_) | Value::Vector(_) => Ok(a[0].clone()),
                other => Ok(vec_value(to_vec(other, "seq")?)),
            }
        },
    );

    // -- reading from collections ------------------------------------------
    i.def_native(
        "count",
        1,
        Some(1),
        "(count coll)\nHow many items coll has. (count nil) is 0.",
        |_, a| Ok(Value::Int(seq::count(&a[0], "count")? as i64)),
    );
    i.def_native(
        "empty?",
        1,
        Some(1),
        "(empty? coll)\nDoes coll have no items?",
        |_, a| Ok(bool_val(seq::count(&a[0], "empty?")? == 0)),
    );
    i.def_native(
        "get",
        2,
        Some(3),
        "(get coll key) (get coll key default)\nLook up key in a map, an index in a vector or string, or membership in a set.",
        |_, a| {
            let found = seq::get(&a[0], &a[1]);
            Ok(if found.is_nil() { a.get(2).cloned().unwrap_or(Value::Nil) } else { found })
        },
    );
    i.def_native(
        "contains?",
        2,
        Some(2),
        "(contains? coll key)\nDoes a map have this key, a set this item, or a vector this index?\n(Use `some` to search a vector's values.)",
        |_, a| {
            Ok(bool_val(match &a[0] {
                Value::Map(m) => m.contains_key(&a[1]),
                Value::Set(s) => s.contains(&a[1]),
                Value::SortedSet(s) => s.contains(&a[1]),
                Value::Vector(v) => matches!(a[1], Value::Int(i) if i >= 0 && (i as usize) < v.len()),
                Value::Str(s) => matches!(a[1], Value::Int(i) if i >= 0 && (i as usize) < s.chars().count()),
                Value::Nil => false,
                other => return type_err("contains?", "a map, set or vector", other),
            }))
        },
    );
    i.def_native(
        "first",
        1,
        Some(1),
        "(first coll)\nThe first item, or nil.",
        |_, a| {
            Ok(match &a[0] {
                Value::Vector(v) => v.front().cloned().unwrap_or(Value::Nil),
                Value::List(l) => l.items.front().cloned().unwrap_or(Value::Nil),
                Value::SortedSet(s) => s.get_min().cloned().unwrap_or(Value::Nil),
                Value::Str(s) => s.chars().next().map(char_value).unwrap_or(Value::Nil),
                other => to_vec(other, "first")?
                    .into_iter()
                    .next()
                    .unwrap_or(Value::Nil),
            })
        },
    );
    i.def_native(
        "second",
        1,
        Some(1),
        "(second coll)\nThe second item, or nil.",
        |_, a| seq::nth_or_nil(&a[0], 1),
    );
    i.def_native(
        "last",
        1,
        Some(1),
        "(last coll)\nThe last item, or nil.",
        |_, a| {
            Ok(match &a[0] {
                Value::Vector(v) => v.back().cloned().unwrap_or(Value::Nil),
                Value::List(l) => l.items.back().cloned().unwrap_or(Value::Nil),
                Value::SortedSet(s) => s.get_max().cloned().unwrap_or(Value::Nil),
                other => to_vec(other, "last")?.pop().unwrap_or(Value::Nil),
            })
        },
    );
    i.def_native(
        "rest",
        1,
        Some(1),
        "(rest coll)\nEverything after the first item (empty if nothing is left).",
        |_, a| {
            Ok(match &a[0] {
                Value::Vector(v) => {
                    Value::vector(if v.is_empty() { RVec::new() } else { v.skip(1) })
                }
                Value::List(l) => Value::list(if l.items.is_empty() {
                    RVec::new()
                } else {
                    l.items.skip(1)
                }),
                Value::Nil => Value::list(RVec::new()),
                Value::SortedSet(s) => {
                    let mut s = (**s).clone();
                    s.remove_min();
                    Value::vector(s.into_iter().collect())
                }
                other => vec_value(to_vec(other, "rest")?.into_iter().skip(1).collect()),
            })
        },
    );
    i.def_native(
        "next",
        1,
        Some(1),
        "(next coll)\nLike rest, but nil when nothing is left.",
        |_, a| {
            if seq::count(&a[0], "next")? <= 1 {
                return Ok(Value::Nil);
            }
            seq::rest_from(&a[0], 1)
        },
    );
    i.def_native(
        "nth",
        2,
        Some(3),
        "(nth coll i) (nth coll i default)\nThe item at index i. Without a default, a missing index is an error.",
        |_, a| {
            let idx = int_arg(&a[1], "nth")?;
            let len = seq::count(&a[0], "nth")?;
            if idx < 0 || idx as usize >= len {
                return match a.get(2) {
                    Some(d) => Ok(d.clone()),
                    None => err(format!("nth: index {idx} is out of bounds (length {len})")),
                };
            }
            seq::nth_or_nil(&a[0], idx as usize)
        },
    );
    i.def_native(
        "peek",
        1,
        Some(1),
        "(peek coll)\nThe last item of a vector, or the first of a list.",
        |_, a| {
            Ok(match &a[0] {
                Value::Vector(v) => v.back().cloned().unwrap_or(Value::Nil),
                Value::List(l) => l.items.front().cloned().unwrap_or(Value::Nil),
                Value::Nil => Value::Nil,
                other => return type_err("peek", "a vector or list", other),
            })
        },
    );
    i.def_native(
        "pop",
        1,
        Some(1),
        "(pop coll)\nA vector without its last item, or a list without its first.",
        |_, a| match &a[0] {
            Value::Vector(v) if !v.is_empty() => Ok(Value::vector(v.take(v.len() - 1))),
            Value::List(l) if !l.items.is_empty() => Ok(Value::list(l.items.skip(1))),
            Value::Vector(_) | Value::List(_) => err("pop: can't pop an empty collection"),
            other => type_err("pop", "a vector or list", other),
        },
    );
    i.def_native(
        "keys",
        1,
        Some(1),
        "(keys m)\nThe keys of a map, as a vector.",
        |_, a| match &a[0] {
            Value::Map(m) => Ok(vec_value(m.keys().cloned().collect())),
            Value::Nil => Ok(vec_value(vec![])),
            other => type_err("keys", "a map", other),
        },
    );
    i.def_native(
        "vals",
        1,
        Some(1),
        "(vals m)\nThe values of a map, as a vector.",
        |_, a| match &a[0] {
            Value::Map(m) => Ok(vec_value(m.values().cloned().collect())),
            Value::Nil => Ok(vec_value(vec![])),
            other => type_err("vals", "a map", other),
        },
    );

    // -- "changing" collections (returning new ones) -----------------------
    i.def_native(
        "assoc",
        3,
        None,
        "(assoc coll key value & more)\nA new map (or vector) with key set to value.",
        |_, a| {
            if (a.len() - 1) % 2 != 0 {
                return err("assoc needs key value pairs: (assoc m :k 1 :j 2)");
            }
            let mut coll = a[0].clone();
            for pair in a[1..].chunks(2) {
                coll = assoc_one(&coll, pair[0].clone(), pair[1].clone())?;
            }
            Ok(coll)
        },
    );
    i.def_native(
        "dissoc",
        1,
        None,
        "(dissoc m & keys)\nA new map without these keys.",
        |_, a| match &a[0] {
            Value::Map(m) => {
                let mut m = (**m).clone();
                for k in &a[1..] {
                    m.remove(k);
                }
                Ok(Value::map(m))
            }
            Value::Nil => Ok(Value::Nil),
            other => type_err("dissoc", "a map", other),
        },
    );
    i.def_native(
        "update",
        3,
        None,
        "(update coll key f & args)\nA new map (or vector) with the value at key replaced by (f old-value args...).",
        |interp, a| {
            let old = seq::get(&a[0], &a[1]);
            let mut args: Args = smallvec![old];
            args.extend(a[3..].iter().cloned());
            let new = interp.apply(&a[2], args)?;
            assoc_one(&a[0], a[1].clone(), new)
        },
    );
    i.def_native(
        "conj",
        1,
        None,
        "(conj coll & items)\nAdd items where they fit best: the end of a vector, the front of a list, into a set or map.",
        |_, a| {
            let mut coll = a[0].clone();
            for x in a.into_iter().skip(1) {
                coll = conj_one(&coll, x)?;
            }
            Ok(coll)
        },
    );
    i.def_native(
        "disj",
        1,
        None,
        "(disj set & items)\nA new set without these items.",
        |_, a| match &a[0] {
            Value::Set(s) => {
                let mut s = (**s).clone();
                for x in &a[1..] {
                    s.remove(x);
                }
                Ok(Value::set(s))
            }
            Value::SortedSet(s) => {
                let mut s = (**s).clone();
                for x in &a[1..] {
                    s.remove(x);
                }
                Ok(Value::SortedSet(std::rc::Rc::new(s)))
            }
            Value::Nil => Ok(Value::Nil),
            other => type_err("disj", "a set", other),
        },
    );
    i.def_native(
        "cons",
        2,
        Some(2),
        "(cons x coll)\nA list with x in front of coll's items.",
        |_, a| {
            let mut items = to_rvec(&a[1], "cons")?;
            items.push_front(a[0].clone());
            Ok(Value::list(items))
        },
    );
    i.def_native(
        "into",
        2,
        Some(2),
        "(into to from)\nconj every item of `from` onto `to`: (into #{} [1 1 2]) is #{1 2}.",
        |_, a| {
            let mut coll = a[0].clone();
            for x in to_vec(&a[1], "into")? {
                coll = conj_one(&coll, x)?;
            }
            Ok(coll)
        },
    );
    i.def_native(
        "merge",
        0,
        None,
        "(merge & maps)\nCombine maps; later keys win.",
        |_, a| {
            let mut out: Option<RMap> = None;
            for m in &a {
                match m {
                    Value::Nil => {}
                    Value::Map(m) => {
                        out = Some(match out {
                            None => (**m).clone(),
                            Some(acc) => (**m).clone().union(acc),
                        })
                    }
                    other => return type_err("merge", "maps", other),
                }
            }
            Ok(out.map(Value::map).unwrap_or(Value::Nil))
        },
    );
    i.def_native(
        "merge-with",
        1,
        None,
        "(merge-with f & maps)\nCombine maps; when a key is in both, combine the values with f.",
        |interp, a| {
            let mut out = RMap::default();
            for m in &a[1..] {
                match m {
                    Value::Nil => {}
                    Value::Map(m) => {
                        for (k, v) in m.iter() {
                            let new = match out.get(k) {
                                Some(old) => {
                                    interp.apply(&a[0], smallvec![old.clone(), v.clone()])?
                                }
                                None => v.clone(),
                            };
                            out.insert(k.clone(), new);
                        }
                    }
                    other => return type_err("merge-with", "maps", other),
                }
            }
            Ok(Value::map(out))
        },
    );
    i.def_native(
        "select-keys",
        2,
        Some(2),
        "(select-keys m keys)\nA map with only these keys.",
        |_, a| {
            let mut out = RMap::default();
            for k in to_vec(&a[1], "select-keys")? {
                let v = seq::get(&a[0], &k);
                if !v.is_nil() {
                    out.insert(k, v);
                }
            }
            Ok(Value::map(out))
        },
    );
    i.def_native(
        "zipmap",
        2,
        Some(2),
        "(zipmap keys vals)\nA map pairing up keys and vals.",
        |_, a| {
            let ks = to_vec(&a[0], "zipmap")?;
            let vs = to_vec(&a[1], "zipmap")?;
            Ok(Value::map(ks.into_iter().zip(vs).collect()))
        },
    );

    // -- sequence functions ------------------------------------------------
    i.def_native(
        "map",
        2,
        None,
        "(map f coll & colls)\nApply f to every item. With several collections, f gets one item from each.",
        |interp, a| {
            if a.len() == 2 {
                let mut out = RVec::new();
                for x in to_vec(&a[1], "map")? {
                    out.push_back(call1(interp, &a[0], x)?);
                }
                return Ok(Value::vector(out));
            }
            let colls: Vec<Vec<Value>> = a[1..].iter().map(|c| to_vec(c, "map")).collect::<Result<_>>()?;
            let n = colls.iter().map(|c| c.len()).min().unwrap_or(0);
            let mut out = RVec::new();
            for idx in 0..n {
                let args = colls.iter().map(|c| c[idx].clone()).collect();
                out.push_back(interp.apply(&a[0], args)?);
            }
            Ok(Value::vector(out))
        },
    );
    i.def_native(
        "map-indexed",
        2,
        Some(2),
        "(map-indexed f coll)\nLike map, but f gets (index item).",
        |interp, a| {
            let mut out = RVec::new();
            for (idx, x) in to_vec(&a[1], "map-indexed")?.into_iter().enumerate() {
                out.push_back(interp.apply(&a[0], smallvec![Value::Int(idx as i64), x])?);
            }
            Ok(Value::vector(out))
        },
    );
    i.def_native(
        "filter",
        2,
        Some(2),
        "(filter pred coll)\nThe items for which pred is truthy.",
        |interp, a| {
            let mut out = RVec::new();
            for x in to_vec(&a[1], "filter")? {
                if call1(interp, &a[0], x.clone())?.truthy() {
                    out.push_back(x);
                }
            }
            Ok(Value::vector(out))
        },
    );
    i.def_native(
        "remove",
        2,
        Some(2),
        "(remove pred coll)\nThe items for which pred is falsy.",
        |interp, a| {
            let mut out = RVec::new();
            for x in to_vec(&a[1], "remove")? {
                if !call1(interp, &a[0], x.clone())?.truthy() {
                    out.push_back(x);
                }
            }
            Ok(Value::vector(out))
        },
    );
    i.def_native(
        "keep",
        2,
        Some(2),
        "(keep f coll)\nThe non-nil results of (f item).",
        |interp, a| {
            let mut out = RVec::new();
            for x in to_vec(&a[1], "keep")? {
                let v = call1(interp, &a[0], x)?;
                if !v.is_nil() {
                    out.push_back(v);
                }
            }
            Ok(Value::vector(out))
        },
    );
    i.def_native(
        "reduce",
        2,
        Some(3),
        "(reduce f coll) (reduce f init coll)\nCombine items left to right: (reduce + 0 [1 2 3]) is (+ (+ (+ 0 1) 2) 3).",
        |interp, a| {
            let (mut acc, items) = if a.len() == 3 {
                (a[1].clone(), to_vec(&a[2], "reduce")?)
            } else {
                let mut items = to_vec(&a[1], "reduce")?.into_iter();
                match items.next() {
                    None => return interp.apply(&a[0], smallvec![]),
                    Some(first) => (first, items.collect()),
                }
            };
            for x in items {
                acc = interp.apply(&a[0], smallvec![acc, x])?;
            }
            Ok(acc)
        },
    );
    i.def_native(
        "reductions",
        2,
        Some(3),
        "(reductions f coll) (reductions f init coll)\nEvery intermediate result of reduce.",
        |interp, a| {
            let (mut acc, items) = if a.len() == 3 {
                (a[1].clone(), to_vec(&a[2], "reductions")?)
            } else {
                let mut items = to_vec(&a[1], "reductions")?.into_iter();
                match items.next() {
                    None => return Ok(vec_value(vec![interp.apply(&a[0], smallvec![])?])),
                    Some(first) => (first, items.collect()),
                }
            };
            let mut out = RVec::unit(acc.clone());
            for x in items {
                acc = interp.apply(&a[0], smallvec![acc, x])?;
                out.push_back(acc.clone());
            }
            Ok(Value::vector(out))
        },
    );
    i.def_native(
        "mapcat",
        2,
        None,
        "(mapcat f coll & colls)\nmap, then concatenate the results.",
        |interp, a| {
            let map_fn = interp.get_global(crate::value::Sym::new("map")).unwrap();
            let mapped = interp.apply(&map_fn, a)?;
            let mut out = RVec::new();
            for part in to_vec(&mapped, "mapcat")? {
                out.extend(to_vec(&part, "mapcat")?);
            }
            Ok(Value::vector(out))
        },
    );
    i.def_native(
        "some",
        2,
        Some(2),
        "(some pred coll)\nThe first truthy (pred item), or nil.",
        |interp, a| {
            for x in to_vec(&a[1], "some")? {
                let v = call1(interp, &a[0], x)?;
                if v.truthy() {
                    return Ok(v);
                }
            }
            Ok(Value::Nil)
        },
    );
    i.def_native(
        "every?",
        2,
        Some(2),
        "(every? pred coll)\nIs pred truthy for every item?",
        |interp, a| {
            for x in to_vec(&a[1], "every?")? {
                if !call1(interp, &a[0], x)?.truthy() {
                    return Ok(Value::Bool(false));
                }
            }
            Ok(Value::Bool(true))
        },
    );
    i.def_native(
        "not-any?",
        2,
        Some(2),
        "(not-any? pred coll)\nIs pred falsy for every item?",
        |interp, a| {
            for x in to_vec(&a[1], "not-any?")? {
                if call1(interp, &a[0], x)?.truthy() {
                    return Ok(Value::Bool(false));
                }
            }
            Ok(Value::Bool(true))
        },
    );
    i.def_native(
        "take",
        2,
        Some(2),
        "(take n coll)\nThe first n items (or fewer).",
        |_, a| {
            let n = index_arg(&a[0], "take")?;
            let items = to_rvec(&a[1], "take")?;
            Ok(Value::vector(items.take(n.min(items.len()))))
        },
    );
    i.def_native(
        "drop",
        2,
        Some(2),
        "(drop n coll)\nEverything after the first n items.",
        |_, a| {
            let n = index_arg(&a[0], "drop")?;
            let items = to_rvec(&a[1], "drop")?;
            Ok(Value::vector(items.skip(n.min(items.len()))))
        },
    );
    i.def_native(
        "take-last",
        2,
        Some(2),
        "(take-last n coll)\nThe last n items.",
        |_, a| {
            let n = index_arg(&a[0], "take-last")?;
            let items = to_rvec(&a[1], "take-last")?;
            Ok(Value::vector(items.skip(items.len().saturating_sub(n))))
        },
    );
    i.def_native(
        "drop-last",
        1,
        Some(2),
        "(drop-last coll) (drop-last n coll)\nAll but the last item (or last n).",
        |_, a| {
            let (n, coll) = if a.len() == 2 {
                (index_arg(&a[0], "drop-last")?, &a[1])
            } else {
                (1, &a[0])
            };
            let items = to_rvec(coll, "drop-last")?;
            Ok(Value::vector(items.take(items.len().saturating_sub(n))))
        },
    );
    i.def_native(
        "take-while",
        2,
        Some(2),
        "(take-while pred coll)\nItems from the start while pred is truthy.",
        |interp, a| {
            let mut out = RVec::new();
            for x in to_vec(&a[1], "take-while")? {
                if !call1(interp, &a[0], x.clone())?.truthy() {
                    break;
                }
                out.push_back(x);
            }
            Ok(Value::vector(out))
        },
    );
    i.def_native(
        "drop-while",
        2,
        Some(2),
        "(drop-while pred coll)\nItems after the first one where pred is falsy.",
        |interp, a| {
            let items = to_vec(&a[1], "drop-while")?;
            let mut start = items.len();
            for (idx, x) in items.iter().enumerate() {
                if !call1(interp, &a[0], x.clone())?.truthy() {
                    start = idx;
                    break;
                }
            }
            Ok(vec_value(items[start..].to_vec()))
        },
    );
    i.def_native(
        "concat",
        0,
        None,
        "(concat & colls)\nAll the items of the collections, one after another.",
        |_, a| {
            let mut out = RVec::new();
            for c in &a {
                out.append(to_rvec(c, "concat")?);
            }
            Ok(Value::vector(out))
        },
    );
    i.def_native(
        "reverse",
        1,
        Some(1),
        "(reverse coll)\nThe items in reverse order.",
        |_, a| {
            let mut items = to_vec(&a[0], "reverse")?;
            items.reverse();
            Ok(vec_value(items))
        },
    );
    i.def_native(
        "sort",
        1,
        Some(2),
        "(sort coll) (sort comparator coll)\nThe items in order. A comparator can be a function like > or compare.",
        |interp, a| {
            if a.len() == 1 {
                let mut items = to_vec(&a[0], "sort")?;
                items.sort();
                return Ok(vec_value(items));
            }
            let mut items = to_vec(&a[1], "sort")?;
            sort_with(interp, &mut items, &a[0])?;
            Ok(vec_value(items))
        },
    );
    i.def_native(
        "sort-by",
        2,
        Some(3),
        "(sort-by keyfn coll) (sort-by keyfn comparator coll)\nThe items ordered by (keyfn item).",
        |interp, a| {
            let coll = if a.len() == 3 { &a[2] } else { &a[1] };
            let mut keyed = Vec::new();
            for x in to_vec(coll, "sort-by")? {
                keyed.push(vec_value(vec![call1(interp, &a[0], x.clone())?, x]));
            }
            if a.len() == 3 {
                let cmp = a[1].clone();
                let by_key = Value::Native(std::rc::Rc::new(crate::value::Native {
                    name: "sort-by-key".into(),
                    min: 2,
                    max: Some(2),
                    f: Box::new(move |interp, args| {
                        let ka = seq::nth_or_nil(&args[0], 0)?;
                        let kb = seq::nth_or_nil(&args[1], 0)?;
                        interp.apply(&cmp, smallvec![ka, kb])
                    }),
                }));
                sort_with(interp, &mut keyed, &by_key)?;
            } else {
                keyed.sort_by_key(|pair| seq::get(pair, &Value::Int(0)));
            }
            Ok(vec_value(
                keyed.iter().map(|p| seq::get(p, &Value::Int(1))).collect(),
            ))
        },
    );
    i.def_native(
        "distinct",
        1,
        Some(1),
        "(distinct coll)\nThe items with duplicates removed, keeping the first of each.",
        |_, a| {
            let mut seen = RSet::default();
            let mut out = RVec::new();
            for x in to_vec(&a[0], "distinct")? {
                if seen.insert(x.clone()).is_none() {
                    out.push_back(x);
                }
            }
            Ok(Value::vector(out))
        },
    );
    i.def_native(
        "flatten",
        1,
        Some(1),
        "(flatten coll)\nAll the non-collection items in nested lists and vectors.",
        |_, a| {
            let mut out = Vec::new();
            flatten_into(&a[0], &mut out);
            Ok(vec_value(out))
        },
    );
    i.def_native(
        "range",
        0,
        Some(3),
        "(range end) (range start end) (range start end step)\nIntegers from start (default 0) up to, but not including, end.",
        |_, a| {
            let (start, end, step) = match a.len() {
                0 => return err("range needs an end: Roux sequences aren't lazy, so (range) can't be infinite"),
                1 => (0, int_arg(&a[0], "range")?, 1),
                2 => (int_arg(&a[0], "range")?, int_arg(&a[1], "range")?, 1),
                _ => (int_arg(&a[0], "range")?, int_arg(&a[1], "range")?, int_arg(&a[2], "range")?),
            };
            if step == 0 {
                return err("range: step can't be 0");
            }
            let mut out = RVec::new();
            let mut x = start;
            while (step > 0 && x < end) || (step < 0 && x > end) {
                out.push_back(Value::Int(x));
                x += step;
            }
            Ok(Value::vector(out))
        },
    );
    i.def_native(
        "repeat",
        2,
        Some(2),
        "(repeat n x)\nA vector of n copies of x.",
        |_, a| {
            let n = index_arg(&a[0], "repeat")?;
            Ok(Value::vector(
                std::iter::repeat_n(a[1].clone(), n).collect(),
            ))
        },
    );
    i.def_native(
        "iterate",
        2,
        Some(3),
        "(iterate f x n)\n[x (f x) (f (f x)) ...], n items long.\nUnlike Clojure, Roux sequences aren't lazy, so you give the count.",
        |interp, a| {
            let Some(n) = a.get(2) else {
                return err("iterate needs a count: (iterate f x n). Roux sequences aren't lazy, so they can't be infinite");
            };
            let n = index_arg(n, "iterate")?;
            let mut out = RVec::new();
            let mut x = a[1].clone();
            for idx in 0..n {
                out.push_back(x.clone());
                if idx + 1 < n {
                    x = call1(interp, &a[0], x)?;
                }
            }
            Ok(Value::vector(out))
        },
    );
    i.def_native(
        "partition",
        2,
        Some(3),
        "(partition n coll) (partition n step coll)\nGroups of n items, starting every step items. Incomplete groups are dropped.",
        |_, a| {
            let (n, step, coll) = if a.len() == 3 {
                (index_arg(&a[0], "partition")?, index_arg(&a[1], "partition")?, &a[2])
            } else {
                let n = index_arg(&a[0], "partition")?;
                (n, n, &a[1])
            };
            if n == 0 || step == 0 {
                return err("partition: sizes must be positive");
            }
            let items = to_vec(coll, "partition")?;
            let mut out = RVec::new();
            let mut start = 0;
            while start + n <= items.len() {
                out.push_back(vec_value(items[start..start + n].to_vec()));
                start += step;
            }
            Ok(Value::vector(out))
        },
    );
    i.def_native(
        "partition-all",
        2,
        Some(3),
        "(partition-all n coll) (partition-all n step coll)\nLike partition, but keeps a short group at the end.",
        |_, a| {
            let (n, step, coll) = if a.len() == 3 {
                (index_arg(&a[0], "partition-all")?, index_arg(&a[1], "partition-all")?, &a[2])
            } else {
                let n = index_arg(&a[0], "partition-all")?;
                (n, n, &a[1])
            };
            if n == 0 || step == 0 {
                return err("partition-all: sizes must be positive");
            }
            let items = to_vec(coll, "partition-all")?;
            let mut out = RVec::new();
            let mut start = 0;
            while start < items.len() {
                out.push_back(vec_value(items[start..(start + n).min(items.len())].to_vec()));
                start += step;
            }
            Ok(Value::vector(out))
        },
    );
    i.def_native(
        "partition-by",
        2,
        Some(2),
        "(partition-by f coll)\nSplit into runs where (f item) stays the same.",
        |interp, a| {
            let mut out = RVec::new();
            let mut run: Vec<Value> = Vec::new();
            let mut last_key: Option<Value> = None;
            for x in to_vec(&a[1], "partition-by")? {
                let k = call1(interp, &a[0], x.clone())?;
                if last_key.as_ref().is_some_and(|lk| *lk != k) {
                    out.push_back(vec_value(std::mem::take(&mut run)));
                }
                last_key = Some(k);
                run.push(x);
            }
            if !run.is_empty() {
                out.push_back(vec_value(run));
            }
            Ok(Value::vector(out))
        },
    );
    i.def_native(
        "interleave",
        1,
        None,
        "(interleave & colls)\nThe first item of each, then the second of each...",
        |_, a| {
            let colls: Vec<Vec<Value>> = a
                .iter()
                .map(|c| to_vec(c, "interleave"))
                .collect::<Result<_>>()?;
            let n = colls.iter().map(|c| c.len()).min().unwrap_or(0);
            let mut out = RVec::new();
            for idx in 0..n {
                for c in &colls {
                    out.push_back(c[idx].clone());
                }
            }
            Ok(Value::vector(out))
        },
    );
    i.def_native(
        "interpose",
        2,
        Some(2),
        "(interpose sep coll)\nThe items with sep between each pair.",
        |_, a| {
            let mut out = RVec::new();
            for (idx, x) in to_vec(&a[1], "interpose")?.into_iter().enumerate() {
                if idx > 0 {
                    out.push_back(a[0].clone());
                }
                out.push_back(x);
            }
            Ok(Value::vector(out))
        },
    );
    i.def_native(
        "frequencies",
        1,
        Some(1),
        "(frequencies coll)\nA map from each distinct item to how many times it appears.",
        |_, a| {
            let mut out = RMap::default();
            for x in to_vec(&a[0], "frequencies")? {
                let n = match out.get(&x) {
                    Some(Value::Int(n)) => n + 1,
                    _ => 1,
                };
                out.insert(x, Value::Int(n));
            }
            Ok(Value::map(out))
        },
    );
    i.def_native(
        "group-by",
        2,
        Some(2),
        "(group-by f coll)\nA map from (f item) to a vector of the items that gave it.",
        |interp, a| {
            let mut out = RMap::default();
            for x in to_vec(&a[1], "group-by")? {
                let k = call1(interp, &a[0], x.clone())?;
                let mut group = match out.get(&k) {
                    Some(Value::Vector(v)) => (**v).clone(),
                    _ => RVec::new(),
                };
                group.push_back(x);
                out.insert(k, Value::vector(group));
            }
            Ok(Value::map(out))
        },
    );
    i.def_native(
        "max-key",
        2,
        None,
        "(max-key f x & more)\nThe item for which (f item) is largest.",
        |interp, a| {
            let mut best = a[1].clone();
            let mut best_key = call1(interp, &a[0], best.clone())?;
            for x in &a[2..] {
                let k = call1(interp, &a[0], x.clone())?;
                if k >= best_key {
                    best = x.clone();
                    best_key = k;
                }
            }
            Ok(best)
        },
    );
    i.def_native(
        "min-key",
        2,
        None,
        "(min-key f x & more)\nThe item for which (f item) is smallest.",
        |interp, a| {
            let mut best = a[1].clone();
            let mut best_key = call1(interp, &a[0], best.clone())?;
            for x in &a[2..] {
                let k = call1(interp, &a[0], x.clone())?;
                if k < best_key {
                    best = x.clone();
                    best_key = k;
                }
            }
            Ok(best)
        },
    );
    i.def_native(
        "subvec",
        2,
        Some(3),
        "(subvec v start) (subvec v start end)\nThe items of a vector from start up to end.",
        |_, a| {
            let Value::Vector(v) = &a[0] else {
                return type_err("subvec", "a vector", &a[0]);
            };
            let start = index_arg(&a[1], "subvec")?;
            let end = match a.get(2) {
                Some(e) => index_arg(e, "subvec")?,
                None => v.len(),
            };
            if start > end || end > v.len() {
                return err(format!(
                    "subvec: {start}..{end} is out of bounds for a vector of length {}",
                    v.len()
                ));
            }
            Ok(Value::vector(v.skip(start).take(end - start)))
        },
    );
    i.def_native(
        "split-at",
        2,
        Some(2),
        "(split-at n coll)\n[(take n coll) (drop n coll)]",
        |_, a| {
            let n = index_arg(&a[0], "split-at")?;
            let items = to_rvec(&a[1], "split-at")?;
            let n = n.min(items.len());
            Ok(vec_value(vec![
                Value::vector(items.take(n)),
                Value::vector(items.skip(n)),
            ]))
        },
    );

    // -- sets --------------------------------------------------------------
    i.def_native(
        "union",
        0,
        None,
        "(union & sets)\nEverything in any of the sets.",
        |_, a| {
            let mut out = RSet::default();
            for s in &a {
                out = out.union(set_of(s, "union")?);
            }
            Ok(Value::set(out))
        },
    );
    i.def_native(
        "intersection",
        1,
        None,
        "(intersection s & sets)\nThe items in every set.",
        |_, a| {
            let mut out = set_of(&a[0], "intersection")?;
            for s in &a[1..] {
                out = out.intersection(set_of(s, "intersection")?);
            }
            Ok(Value::set(out))
        },
    );
    i.def_native(
        "difference",
        1,
        None,
        "(difference s & sets)\nThe items of s that aren't in the other sets.",
        |_, a| {
            let mut out = set_of(&a[0], "difference")?;
            for s in &a[1..] {
                for x in set_of(s, "difference")? {
                    out.remove(&x);
                }
            }
            Ok(Value::set(out))
        },
    );
    i.def_native(
        "subset?",
        2,
        Some(2),
        "(subset? a b)\nIs every item of a also in b?",
        |_, a| {
            let (x, y) = (set_of(&a[0], "subset?")?, set_of(&a[1], "subset?")?);
            Ok(bool_val(x.iter().all(|v| y.contains(v))))
        },
    );
    i.def_native(
        "superset?",
        2,
        Some(2),
        "(superset? a b)\nIs every item of b also in a?",
        |_, a| {
            let (x, y) = (set_of(&a[0], "superset?")?, set_of(&a[1], "superset?")?);
            Ok(bool_val(y.iter().all(|v| x.contains(v))))
        },
    );

    // -- combinatorics -----------------------------------------------------
    i.def_native(
        "combinations",
        2,
        Some(2),
        "(combinations coll k)\nEvery way to choose k items, keeping their order.",
        |_, a| {
            let items = to_vec(&a[0], "combinations")?;
            let k = index_arg(&a[1], "combinations")?;
            let mut out = Vec::new();
            combinations(&items, k, 0, &mut Vec::new(), &mut out);
            Ok(vec_value(out))
        },
    );
    i.def_native(
        "permutations",
        1,
        Some(1),
        "(permutations coll)\nEvery ordering of the items.",
        |_, a| {
            let mut items = to_vec(&a[0], "permutations")?;
            if items.len() > 10 {
                return err("permutations: more than 10 items would make millions of orderings");
            }
            let mut out = Vec::new();
            permutations(&mut items, 0, &mut out);
            Ok(vec_value(out))
        },
    );
}
