//! Treating any collection as a sequence of items.
//!
//! Sequence functions accept lists, vectors, sets, maps (as `[key value]`
//! pairs), strings (as one-character strings) and `nil` (as empty).

use crate::error::{Result, type_err};
use crate::value::{RVec, Value};

pub fn char_value(c: char) -> Value {
    let mut buf = [0u8; 4];
    Value::str(c.encode_utf8(&mut buf))
}

/// The items of any collection, in order.
pub fn to_vec(v: &Value, fname: &str) -> Result<Vec<Value>> {
    Ok(match v {
        Value::Nil => Vec::new(),
        Value::List(l) => l.items.iter().cloned().collect(),
        Value::Vector(items) => items.iter().cloned().collect(),
        Value::Set(s) => s.iter().cloned().collect(),
        Value::SortedSet(s) => s.iter().cloned().collect(),
        Value::Map(m) => m
            .iter()
            .map(|(k, v)| Value::vector_from(vec![k.clone(), v.clone()]))
            .collect(),
        Value::Str(s) => s.chars().map(char_value).collect(),
        other => return type_err(fname, "a collection", other),
    })
}

/// Like `to_vec`, but keeps an existing persistent vector without copying.
pub fn to_rvec(v: &Value, fname: &str) -> Result<RVec> {
    match v {
        Value::Vector(items) => Ok((**items).clone()),
        Value::List(l) => Ok(l.items.clone()),
        other => Ok(to_vec(other, fname)?.into_iter().collect()),
    }
}

pub fn count(v: &Value, fname: &str) -> Result<usize> {
    Ok(match v {
        Value::Nil => 0,
        Value::List(l) => l.items.len(),
        Value::Vector(items) => items.len(),
        Value::Set(s) => s.len(),
        Value::SortedSet(s) => s.len(),
        Value::Map(m) => m.len(),
        Value::Str(s) => s.chars().count(),
        other => return type_err(fname, "a collection", other),
    })
}

pub fn nth_or_nil(v: &Value, i: usize) -> Result<Value> {
    Ok(match v {
        Value::Nil => Value::Nil,
        Value::Vector(items) => items.get(i).cloned().unwrap_or(Value::Nil),
        Value::List(l) => l.items.get(i).cloned().unwrap_or(Value::Nil),
        Value::Str(s) => s.chars().nth(i).map(char_value).unwrap_or(Value::Nil),
        other => to_vec(other, "destructuring")?
            .get(i)
            .cloned()
            .unwrap_or(Value::Nil),
    })
}

/// Everything from index `i` on, or nil if nothing is left.
pub fn rest_from(v: &Value, i: usize) -> Result<Value> {
    let rest = match v {
        Value::Nil => return Ok(Value::Nil),
        Value::Vector(items) => {
            if i >= items.len() {
                return Ok(Value::Nil);
            }
            Value::vector(items.skip(i))
        }
        Value::List(l) => {
            if i >= l.items.len() {
                return Ok(Value::Nil);
            }
            Value::list(l.items.skip(i))
        }
        other => {
            let items = to_vec(other, "destructuring")?;
            if i >= items.len() {
                return Ok(Value::Nil);
            }
            Value::vector_from(items[i..].to_vec())
        }
    };
    Ok(rest)
}

/// Look up `key` in a map, a vector or string (by index), or a set.
/// Returns nil when there is nothing there.
pub fn get(coll: &Value, key: &Value) -> Value {
    match (coll, key) {
        (Value::Map(m), _) => m.get(key).cloned().unwrap_or(Value::Nil),
        (Value::Vector(v), Value::Int(i)) if *i >= 0 => {
            v.get(*i as usize).cloned().unwrap_or(Value::Nil)
        }
        (Value::Str(s), Value::Int(i)) if *i >= 0 => s
            .chars()
            .nth(*i as usize)
            .map(char_value)
            .unwrap_or(Value::Nil),
        (Value::Set(s), _) => {
            if s.contains(key) {
                key.clone()
            } else {
                Value::Nil
            }
        }
        (Value::SortedSet(s), _) => {
            if s.contains(key) {
                key.clone()
            } else {
                Value::Nil
            }
        }
        _ => Value::Nil,
    }
}
