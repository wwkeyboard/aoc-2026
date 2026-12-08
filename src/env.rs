//! Local variable environments.
//!
//! Each function call or `let` creates a frame holding its bindings and a
//! pointer to the frame it was created inside. Looking a name up walks
//! outward; globals live in the interpreter, not here.

use std::cell::RefCell;
use std::rc::Rc;

use smallvec::SmallVec;

use crate::value::{Sym, Value};

/// A frame's bindings; small frames don't need a heap allocation.
pub type Vars = SmallVec<[(Sym, Value); 4]>;

pub struct Frame {
    pub vars: RefCell<Vars>,
    pub parent: Option<Env>,
}

pub type Env = Rc<Frame>;

pub fn root() -> Env {
    Rc::new(Frame {
        vars: RefCell::new(Vars::new()),
        parent: None,
    })
}

pub fn child(parent: &Env, vars: Vars) -> Env {
    Rc::new(Frame {
        vars: RefCell::new(vars),
        parent: Some(parent.clone()),
    })
}

/// Find a local binding, innermost first. Later bindings in a frame shadow
/// earlier ones, which is how `(let [x 1 x (+ x 1)] x)` works.
pub fn lookup(env: &Env, s: Sym) -> Option<Value> {
    let mut frame = env;
    loop {
        {
            let vars = frame.vars.borrow();
            if let Some((_, v)) = vars.iter().rev().find(|(name, _)| *name == s) {
                return Some(v.clone());
            }
        }
        frame = frame.parent.as_ref()?;
    }
}
