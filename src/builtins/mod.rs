//! Built-in functions written in Rust. Everything that can reasonably be
//! written in Roux itself lives in `prelude.roux` instead.

use std::rc::Rc;

use crate::error::{Result, type_err};
use crate::interp::Interp;
use crate::value::Value;

mod coll;
mod core;
mod io;
mod string;

pub fn install(interp: &Interp) {
    core::install(interp);
    coll::install(interp);
    string::install(interp);
    io::install(interp);
}

pub(crate) fn int_arg(v: &Value, fname: &str) -> Result<i64> {
    match v {
        Value::Int(i) => Ok(*i),
        other => type_err(fname, "an integer", other),
    }
}

pub(crate) fn index_arg(v: &Value, fname: &str) -> Result<usize> {
    match v {
        Value::Int(i) if *i >= 0 => Ok(*i as usize),
        other => type_err(fname, "a non-negative integer", other),
    }
}

pub(crate) fn str_arg(v: &Value, fname: &str) -> Result<Rc<str>> {
    match v {
        Value::Str(s) => Ok(s.clone()),
        other => type_err(fname, "a string", other),
    }
}

pub(crate) fn bool_val(b: bool) -> Value {
    Value::Bool(b)
}
