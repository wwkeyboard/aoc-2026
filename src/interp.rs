//! The evaluator.
//!
//! Evaluating a Roux program is a loop over values:
//!
//! - a symbol evaluates to whatever it is bound to;
//! - a list is either a *special form* (`if`, `fn`, `let`, ...), a *macro*
//!   call (expand it, then evaluate the expansion), or a *function call*
//!   (evaluate the head and the arguments, then apply);
//! - vectors, maps and sets evaluate their elements;
//! - everything else (numbers, strings, keywords...) evaluates to itself.
//!
//! Tail calls: when the last thing a function does is call another function,
//! `eval` doesn't recurse. It swaps in the new form and environment and goes
//! round the loop again. That's why a self-recursive loop over a million
//! items doesn't overflow the stack.
//!
//! Macros are expanded once, when a top-level form is loaded (`expand_all`),
//! not every time the code runs.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap as StdHashMap, HashSet as StdHashSet};
use std::rc::Rc;

use crate::builtins;
use smallvec::smallvec;

use crate::env::{self, Env, Vars};
use crate::error::{Error, Result, at, err, short};
use crate::reader;
use crate::seq;
use crate::value::{
    Args, Arity, Lambda, List, Native, RMap, RSet, RVec, Span, Sym, Value, register_file, sym,
};

const PRELUDE: &str = include_str!("../prelude.roux");

thread_local! {
    /// The lowest stack address Roux code may use on this thread (0 = no check).
    static STACK_LIMIT: Cell<usize> = const { Cell::new(0) };
}

pub fn set_stack_limit(addr: usize) {
    STACK_LIMIT.with(|l| l.set(addr));
}

enum Step {
    Done(Value),
    Tail(Value, Env),
}

/// A parsed `fn` form, cached so closures created in a hot loop don't
/// re-parse their parameter lists every time.
struct FnTemplate {
    _form: Rc<List>,
    name: Option<Sym>,
    arities: Rc<[Arity]>,
    self_ref: bool,
}

pub struct Interp {
    globals: RefCell<Vec<Option<Value>>>,
    docs: RefCell<StdHashMap<Sym, Rc<str>>>,
    core_names: RefCell<StdHashSet<Sym>>,
    warned: RefCell<StdHashSet<Sym>>,
    fn_cache: RefCell<StdHashMap<usize, Rc<FnTemplate>>>,
    gensym_counter: Cell<u64>,
    stack_limit: usize,
    pub root: Env,
    /// Where the current built-in was called from (used by `check` and `dbg`).
    pub call_span: Cell<Option<Span>>,
    pub checks_passed: Cell<usize>,
    pub checks_failed: Cell<usize>,
    /// When true, `check` prints only failures.
    pub quiet_checks: Cell<bool>,
}

impl Default for Interp {
    fn default() -> Self {
        Self::new()
    }
}

impl Interp {
    /// A ready-to-use interpreter: built-ins installed and the prelude loaded.
    pub fn new() -> Interp {
        let interp = Interp {
            globals: RefCell::new(Vec::new()),
            docs: RefCell::new(StdHashMap::new()),
            core_names: RefCell::new(StdHashSet::new()),
            warned: RefCell::new(StdHashSet::new()),
            fn_cache: RefCell::new(StdHashMap::new()),
            gensym_counter: Cell::new(0),
            stack_limit: STACK_LIMIT.with(|l| l.get()),
            root: env::root(),
            call_span: Cell::new(None),
            checks_passed: Cell::new(0),
            checks_failed: Cell::new(0),
            quiet_checks: Cell::new(false),
        };
        builtins::install(&interp);
        if let Err(e) = interp.eval_str(PRELUDE, "prelude.roux") {
            panic!("the prelude failed to load:\n{}", e.report());
        }
        let names: StdHashSet<Sym> = interp.global_names().into_iter().collect();
        *interp.core_names.borrow_mut() = names;
        interp
    }

    // -- globals ------------------------------------------------------------

    pub fn get_global(&self, s: Sym) -> Option<Value> {
        self.globals.borrow().get(s.0 as usize).cloned().flatten()
    }

    pub fn set_global(&self, s: Sym, v: Value) {
        let mut g = self.globals.borrow_mut();
        let i = s.0 as usize;
        if g.len() <= i {
            g.resize(i + 1, None);
        }
        g[i] = Some(v);
    }

    pub fn global_names(&self) -> Vec<Sym> {
        self.globals
            .borrow()
            .iter()
            .enumerate()
            .filter(|(_, v)| v.is_some())
            .map(|(i, _)| Sym(i as u32))
            .collect()
    }

    pub fn set_doc(&self, s: Sym, doc: &str) {
        self.docs.borrow_mut().insert(s, Rc::from(doc));
    }

    pub fn doc(&self, s: Sym) -> Option<Rc<str>> {
        self.docs.borrow().get(&s).cloned()
    }

    /// Register a built-in function written in Rust. The first line of `doc`
    /// is its argument list, e.g. "(map f coll)".
    pub fn def_native(
        &self,
        name: &str,
        min: usize,
        max: Option<usize>,
        doc: &str,
        f: impl Fn(&Interp, Args) -> Result<Value> + 'static,
    ) {
        let s = Sym::new(name);
        self.set_global(
            s,
            Value::Native(Rc::new(Native {
                name: Rc::from(name),
                min,
                max,
                f: Box::new(f),
            })),
        );
        self.set_doc(s, doc);
    }

    pub fn gensym(&self, prefix: &str) -> Value {
        let n = self.gensym_counter.get() + 1;
        self.gensym_counter.set(n);
        Value::sym(&format!("{prefix}__{n}"))
    }

    // -- loading code -------------------------------------------------------

    /// Read and evaluate every form in `src`, returning the last value.
    pub fn eval_str(&self, src: &str, file: &str) -> Result<Value> {
        let id = register_file(file, src);
        let forms = reader::read_all(src, id)?;
        let mut last = Value::Nil;
        for form in forms {
            last = self.eval_top(&form)?;
        }
        Ok(last)
    }

    pub fn load_file(&self, path: &str) -> Result<Value> {
        let src = std::fs::read_to_string(path)
            .map_err(|e| Error::msg(format!("can't read {path}: {e}")))?;
        self.eval_str(&src, path)
    }

    /// Expand macros in a top-level form, then evaluate it.
    pub fn eval_top(&self, form: &Value) -> Result<Value> {
        let expanded = self.expand_all(form, &mut Vec::new())?;
        self.eval(&expanded, &self.root.clone())
    }

    // -- evaluation ---------------------------------------------------------

    /// Evaluate `form`. Symbols and constants are answered directly; lists
    /// and collection literals go round the evaluation loop.
    #[inline]
    pub fn eval(&self, form: &Value, env: &Env) -> Result<Value> {
        match form {
            Value::Symbol(s) => self.lookup(*s, env),
            Value::List(l) if l.items.is_empty() => Ok(form.clone()),
            Value::List(_) | Value::Vector(_) | Value::Map(_) | Value::Set(_) => {
                self.eval_loop(form, env)
            }
            _ => Ok(form.clone()),
        }
    }

    fn eval_loop(&self, form: &Value, env: &Env) -> Result<Value> {
        let marker = 0u8;
        if (&marker as *const u8 as usize) < self.stack_limit {
            return err(
                "recursion too deep: the stack is full. If a function calls itself many times, \
                 make the recursive call the last thing it does (a tail call), or use loop/recur",
            );
        }
        // The first step borrows the form; only tail calls hand back owned
        // forms and environments, and those replace the current ones.
        let mut step = self.eval_step(form, env)?;
        loop {
            match step {
                Step::Done(v) => return Ok(v),
                Step::Tail(f, e) => step = self.eval_step(&f, &e)?,
            }
        }
    }

    fn eval_step(&self, form: &Value, env: &Env) -> Result<Step> {
        match form {
            Value::Symbol(s) => Ok(Step::Done(self.lookup(*s, env)?)),
            Value::List(l) if !l.items.is_empty() => {
                self.eval_list(l, env).map_err(|e| at(e, l.span))
            }
            Value::Vector(v) => {
                let mut out = RVec::new();
                for item in v.iter() {
                    out.push_back(self.eval(item, env)?);
                }
                Ok(Step::Done(Value::vector(out)))
            }
            Value::Map(m) => {
                let mut out = RMap::default();
                for (k, v) in m.iter() {
                    out.insert(self.eval(k, env)?, self.eval(v, env)?);
                }
                Ok(Step::Done(Value::map(out)))
            }
            Value::Set(set) => {
                let mut out = RSet::default();
                for item in set.iter() {
                    out.insert(self.eval(item, env)?);
                }
                Ok(Step::Done(Value::set(out)))
            }
            _ => Ok(Step::Done(form.clone())),
        }
    }

    fn eval_list(&self, l: &Rc<List>, env: &Env) -> Result<Step> {
        let items = l.code();
        let head = &items[0];
        if let Value::Symbol(s) = head
            && sym::is_special(*s)
        {
            return self.special(*s, l, env);
        }
        let f = self.eval(head, env)?;
        if let Value::Macro(m) = &f {
            // Normally macros are expanded before evaluation; this handles
            // code built at runtime, or a macro defined in the same form.
            let args = items.iter().skip(1).cloned().collect();
            let expansion = self.call_lambda(m, args)?;
            return Ok(Step::Tail(fill_spans(&expansion, l.span), env.clone()));
        }
        let mut args = Args::new();
        for a in &items[1..] {
            args.push(self.eval(a, env)?);
        }
        match &f {
            Value::Fn(lam) => {
                let (frame, idx) = self.bind_call(lam, args)?;
                let body = &lam.arities[idx].body;
                let Some((last, init)) = body.split_last() else {
                    return Ok(Step::Done(Value::Nil));
                };
                for form in init {
                    self.eval(form, &frame)?;
                }
                Ok(Step::Tail(last.clone(), frame))
            }
            Value::Native(n) => {
                self.call_span.set(l.span);
                Ok(Step::Done(self.call_native(n, args)?))
            }
            _ => Ok(Step::Done(self.apply(&f, args)?)),
        }
    }

    fn lookup(&self, s: Sym, env: &Env) -> Result<Value> {
        if let Some(v) = env::lookup(env, s) {
            return Ok(v);
        }
        if let Some(v) = self.get_global(s) {
            return Ok(v);
        }
        Err(self.unbound(s, env))
    }

    /// A helpful message for a name that isn't defined.
    fn unbound(&self, s: Sym, env: &Env) -> Box<Error> {
        let name = s.name();
        if s == sym::RECUR {
            return Error::msg("`recur` can only be used inside `loop` or `fn`");
        }
        if let Some((ns, rest)) = name.split_once('/')
            && !ns.is_empty()
            && !rest.is_empty()
        {
            return Error::msg(format!(
                "`{name}` is not defined: Roux has no namespaces, so try `{rest}` instead"
            ));
        }
        let hints: &[(&[&str], &str)] = &[
            (&["len", "length", "size"], "use `count`"),
            (&["head"], "use `first`"),
            (&["tail"], "use `rest`"),
            (&["lines"], "use `split-lines`"),
            (&["fold", "foldl", "inject"], "use `reduce`"),
            (&["else"], "in `cond`, write `:else` as the last test"),
            (&["null?", "none?"], "use `nil?`"),
            (&["println!"], "use `println`"),
            (&["print-ln", "puts"], "use `println`"),
            (&["zip"], "use `(map vector xs ys)`"),
            (&["enumerate"], "use `(map-indexed vector xs)`"),
            (&["scan"], "use `reductions`"),
            (
                &["slice", "substring"],
                "use `subs` for strings or `subvec` for vectors",
            ),
        ];
        for (names, hint) in hints {
            if names.contains(&&*name) {
                return Error::msg(format!("`{name}` is not defined; {hint}"));
            }
        }
        let mut candidates: Vec<Sym> = self.global_names();
        let mut frame = Some(env);
        while let Some(f) = frame {
            candidates.extend(f.vars.borrow().iter().map(|(s, _)| *s));
            frame = f.parent.as_ref();
        }
        let best = candidates
            .into_iter()
            .map(|c| (edit_distance(&name, &c.name()), c))
            .filter(|(d, _)| *d <= 2 && *d * 3 <= name.chars().count().max(3))
            .min_by_key(|(d, c)| (*d, c.0));
        match best {
            Some((_, c)) => Error::msg(format!(
                "`{name}` is not defined; did you mean `{}`?",
                c.name()
            )),
            None => Error::msg(format!("`{name}` is not defined")),
        }
    }

    // -- special forms ------------------------------------------------------

    fn special(&self, s: Sym, l: &Rc<List>, env: &Env) -> Result<Step> {
        let items = l.code();
        let n = items.len();
        match s {
            sym::QUOTE => {
                if n != 2 {
                    return err("quote takes exactly one form");
                }
                Ok(Step::Done(items[1].clone()))
            }
            sym::QUASIQUOTE => {
                if n != 2 {
                    return err("quasiquote takes exactly one form");
                }
                Ok(Step::Done(self.quasi(&items[1], env)?))
            }
            sym::IF => {
                if !(3..=4).contains(&n) {
                    return err(
                        "if takes a test, a then-branch and an optional else-branch: (if test then else)",
                    );
                }
                if self.eval(&items[1], env)?.truthy() {
                    Ok(Step::Tail(items[2].clone(), env.clone()))
                } else if n == 4 {
                    Ok(Step::Tail(items[3].clone(), env.clone()))
                } else {
                    Ok(Step::Done(Value::Nil))
                }
            }
            sym::DO => {
                if n == 1 {
                    return Ok(Step::Done(Value::Nil));
                }
                for form in items.iter().skip(1).take(n - 2) {
                    self.eval(form, env)?;
                }
                Ok(Step::Tail(items[n - 1].clone(), env.clone()))
            }
            sym::DEF => self.special_def(items, env),
            sym::FN => Ok(Step::Done(Value::Fn(self.make_fn(l, env)?))),
            sym::LET => {
                let Some(Value::Vector(bindings)) = items.get(1) else {
                    return err("let needs a binding vector: (let [name value ...] body)");
                };
                if bindings.len() % 2 != 0 {
                    return err("let bindings must come in pairs: [name value ...]");
                }
                let frame = env::child(env, Vars::new());
                let mut it = bindings.iter();
                while let (Some(pat), Some(val)) = (it.next(), it.next()) {
                    let v = self.eval(val, &frame)?;
                    self.bind_pattern(pat, v, &frame)?;
                }
                self.body_step(items, 2, frame)
            }
            sym::LOOP => {
                let Some(Value::Vector(bindings)) = items.get(1) else {
                    return err("loop needs a binding vector: (loop [name init ...] body)");
                };
                if bindings.len() % 2 != 0 {
                    return err("loop bindings must come in pairs: [name init ...]");
                }
                // Evaluate the initial values like `let`, then run the body
                // as a function of the loop variables; `recur` calls it again.
                let temp = env::child(env, Vars::new());
                let mut params = Vec::new();
                let mut values = Args::new();
                let mut it = bindings.iter();
                while let (Some(pat), Some(val)) = (it.next(), it.next()) {
                    let v = self.eval(val, &temp)?;
                    self.bind_pattern(pat, v.clone(), &temp)?;
                    params.push(pat.clone());
                    values.push(v);
                }
                let body: Rc<[Value]> = items.iter().skip(2).cloned().collect();
                let lam = Rc::new(Lambda {
                    name: None,
                    arities: Rc::from(vec![make_arity(params, None, body)]),
                    env: env.clone(),
                    self_ref: false,
                });
                let (frame, _) = self.bind_call(&lam, values)?;
                self.body_step(items, 2, frame)
            }
            sym::DEFMACRO => {
                let Some(Value::Symbol(name)) = items.get(1) else {
                    return err("defmacro needs a name: (defmacro name [params] body)");
                };
                let mut start = 2;
                if let Some(Value::Str(doc)) = items.get(2)
                    && n > 3
                {
                    self.set_doc(*name, doc);
                    start = 3;
                }
                let forms: Vec<Value> = items.iter().skip(start).cloned().collect();
                let arities = self.parse_arities(&forms, "defmacro")?;
                let lam = Lambda {
                    name: Some(*name),
                    arities: Rc::from(arities),
                    env: env.clone(),
                    self_ref: false,
                };
                self.set_global(*name, Value::Macro(Rc::new(lam)));
                Ok(Step::Done(Value::Symbol(*name)))
            }
            sym::TRY => self.special_try(items, env),
            _ => err(format!("unknown special form {}", s.name())),
        }
    }

    /// Evaluate `items[start..]` as a body: all but the last for effect, the
    /// last in tail position.
    fn body_step(&self, items: &[Value], start: usize, frame: Env) -> Result<Step> {
        let n = items.len();
        if n <= start {
            return Ok(Step::Done(Value::Nil));
        }
        for form in items.iter().skip(start).take(n - start - 1) {
            self.eval(form, &frame)?;
        }
        Ok(Step::Tail(items[n - 1].clone(), frame))
    }

    fn special_def(&self, items: &[Value], env: &Env) -> Result<Step> {
        let Some(Value::Symbol(name)) = items.get(1) else {
            return err("def needs a name: (def name value)");
        };
        let name = *name;
        let (doc, value_form) = match items.len() {
            3 => (None, items[2].clone()),
            4 => match &items[2] {
                Value::Str(d) => (Some(d.clone()), items[3].clone()),
                _ => return err("(def name \"docstring\" value): the docstring must be a string"),
            },
            _ => return err("def takes a name and a value: (def name value)"),
        };
        if self.core_names.borrow().contains(&name) && self.warned.borrow_mut().insert(name) {
            eprintln!(
                "warning: redefining `{}`, which is part of Roux itself. Other built-ins may rely on it; consider a different name.",
                name.name()
            );
        }
        let mut v = self.eval(&value_form, env)?;
        if let Value::Fn(lam) = &v
            && lam.name.is_none()
        {
            v = Value::Fn(Rc::new(Lambda {
                name: Some(name),
                arities: lam.arities.clone(),
                env: lam.env.clone(),
                self_ref: false,
            }));
        }
        self.set_global(name, v);
        if let Some(d) = doc {
            self.set_doc(name, &d);
        }
        Ok(Step::Done(Value::Symbol(name)))
    }

    fn special_try(&self, items: &[Value], env: &Env) -> Result<Step> {
        let n = items.len();
        let catch = items.last().and_then(|f| f.list_headed_by(sym::CATCH));
        let body_end = if catch.is_some() { n - 1 } else { n };
        let mut result = Ok(Value::Nil);
        for form in items.iter().skip(1).take(body_end.saturating_sub(1)) {
            result = self.eval(form, env);
            if result.is_err() {
                break;
            }
        }
        match (result, catch) {
            (Ok(v), _) => Ok(Step::Done(v)),
            (Err(e), None) => Err(e),
            (Err(e), Some(c)) => {
                // (catch e body...) or Clojure-style (catch Exception e body...)
                let mut idx = 1;
                if c.len() >= 4
                    && let (Some(Value::Symbol(class)), Some(Value::Symbol(_))) =
                        (c.get(1), c.get(2))
                    && class.name().starts_with(|ch: char| ch.is_uppercase())
                {
                    idx = 2;
                }
                let Some(Value::Symbol(name)) = c.get(idx) else {
                    return err("catch needs a name for the error: (catch e body)");
                };
                let frame = env::child(env, smallvec![(*name, e.value())]);
                self.body_step(c, idx + 1, frame)
            }
        }
    }

    fn quasi(&self, form: &Value, env: &Env) -> Result<Value> {
        match form {
            Value::List(l) => {
                if let Some(items) = form.list_headed_by(sym::UNQUOTE) {
                    return self.eval(&items[1], env);
                }
                if form.list_headed_by(sym::UNQUOTE_SPLICING).is_some() {
                    return err("~@ (unquote-splicing) only works inside a list or vector");
                }
                Ok(Value::list(self.quasi_items(l.items.iter(), env)?))
            }
            Value::Vector(v) => Ok(Value::vector(self.quasi_items(v.iter(), env)?)),
            Value::Map(m) => {
                let mut out = RMap::default();
                for (k, v) in m.iter() {
                    out.insert(self.quasi(k, env)?, self.quasi(v, env)?);
                }
                Ok(Value::map(out))
            }
            Value::Set(s) => Ok(Value::set(
                self.quasi_items(s.iter(), env)?.into_iter().collect(),
            )),
            _ => Ok(form.clone()),
        }
    }

    fn quasi_items<'a>(&self, items: impl Iterator<Item = &'a Value>, env: &Env) -> Result<RVec> {
        let mut out = RVec::new();
        for item in items {
            if let Some(inner) = item.list_headed_by(sym::UNQUOTE_SPLICING) {
                let v = self.eval(&inner[1], env)?;
                out.extend(seq::to_vec(&v, "~@")?);
            } else {
                out.push_back(self.quasi(item, env)?);
            }
        }
        Ok(out)
    }

    // -- functions ----------------------------------------------------------

    fn make_fn(&self, l: &Rc<List>, env: &Env) -> Result<Rc<Lambda>> {
        let key = Rc::as_ptr(l) as usize;
        let cached = self.fn_cache.borrow().get(&key).cloned();
        let template = match cached {
            Some(t) => t,
            None => {
                let mut forms: Vec<Value> = l.items.iter().skip(1).cloned().collect();
                let name = match forms.first() {
                    Some(Value::Symbol(s)) => {
                        let s = *s;
                        forms.remove(0);
                        Some(s)
                    }
                    _ => None,
                };
                let arities = self.parse_arities(&forms, "fn")?;
                let self_ref = name.is_some_and(|n| {
                    arities
                        .iter()
                        .any(|a| a.body.iter().any(|f| mentions(f, n)))
                });
                let t = Rc::new(FnTemplate {
                    _form: l.clone(),
                    name,
                    arities: Rc::from(arities),
                    self_ref,
                });
                self.fn_cache.borrow_mut().insert(key, t.clone());
                t
            }
        };
        Ok(Rc::new(Lambda {
            name: template.name,
            arities: template.arities.clone(),
            env: env.clone(),
            self_ref: template.self_ref,
        }))
    }

    /// Parse `[params] body...` or `([params] body...) ([params] body...)`.
    fn parse_arities(&self, forms: &[Value], what: &str) -> Result<Vec<Arity>> {
        match forms.first() {
            Some(Value::Vector(params)) => Ok(vec![parse_arity(params, &forms[1..])?]),
            Some(Value::List(_)) => forms
                .iter()
                .map(|clause| match clause {
                    Value::List(c) => match c.items.front() {
                        Some(Value::Vector(params)) => {
                            let body: Vec<Value> = c.items.iter().skip(1).cloned().collect();
                            parse_arity(params, &body)
                        }
                        _ => err(format!(
                            "{what}: each arity must look like ([params] body...)"
                        )),
                    },
                    _ => err(format!(
                        "{what}: each arity must look like ([params] body...)"
                    )),
                })
                .collect(),
            _ => err(format!(
                "{what} needs a parameter vector, like ({what} [x] (* x 2))"
            )),
        }
    }

    /// Choose the arity that fits `args`, and bind the parameters in a new
    /// frame. Returns the frame and the index of the chosen arity.
    fn bind_call(&self, lam: &Rc<Lambda>, args: Args) -> Result<(Env, usize)> {
        let n = args.len();
        let idx = lam
            .arities
            .iter()
            .position(|a| a.rest.is_none() && a.params.len() == n)
            .or_else(|| {
                lam.arities
                    .iter()
                    .position(|a| a.rest.is_some() && n >= a.params.len())
            });
        let Some(idx) = idx else {
            return Err(arity_error(lam, n));
        };
        let arity = &lam.arities[idx];
        let mut vars = Vars::new();
        if lam.self_ref
            && let Some(name) = lam.name
        {
            vars.push((name, Value::Fn(lam.clone())));
        }
        if arity.uses_recur {
            vars.push((sym::RECUR, Value::Fn(lam.clone())));
        }
        if arity.simple && arity.rest.is_none() {
            for (p, a) in arity.params.iter().zip(args) {
                if let Value::Symbol(s) = p {
                    vars.push((*s, a));
                }
            }
            return Ok((env::child(&lam.env, vars), idx));
        }
        let frame = env::child(&lam.env, vars);
        let mut args = args.into_iter();
        for p in arity.params.iter() {
            let a = args.next().unwrap_or(Value::Nil);
            self.bind_pattern(p, a, &frame)?;
        }
        if let Some(rest) = &arity.rest {
            let remaining: Vec<Value> = args.collect();
            let v = if remaining.is_empty() {
                Value::Nil
            } else {
                Value::vector_from(remaining)
            };
            self.bind_pattern(rest, v, &frame)?;
        }
        Ok((frame, idx))
    }

    /// Destructuring: bind `pat` to `val` in `frame`.
    fn bind_pattern(&self, pat: &Value, val: Value, frame: &Env) -> Result<()> {
        match pat {
            Value::Symbol(s) => {
                if *s != sym::UNDERSCORE {
                    frame.vars.borrow_mut().push((*s, val));
                }
                Ok(())
            }
            Value::Vector(pats) => {
                let mut i = 0;
                let mut it = pats.iter();
                while let Some(p) = it.next() {
                    match p {
                        Value::Symbol(s) if *s == sym::AMP => {
                            let Some(rp) = it.next() else {
                                return err("& in a binding vector must be followed by a name");
                            };
                            let rest = seq::rest_from(&val, i)?;
                            self.bind_pattern(rp, rest, frame)?;
                        }
                        Value::Keyword(k) if *k == sym::AS => {
                            let Some(ap) = it.next() else {
                                return err(":as in a binding vector must be followed by a name");
                            };
                            self.bind_pattern(ap, val.clone(), frame)?;
                        }
                        _ => {
                            let item = seq::nth_or_nil(&val, i)?;
                            self.bind_pattern(p, item, frame)?;
                            i += 1;
                        }
                    }
                }
                Ok(())
            }
            Value::Map(m) => {
                let defaults = m.get(&Value::Keyword(sym::OR)).cloned();
                let default_for = |s: Sym| -> Result<Option<Value>> {
                    if let Some(Value::Map(d)) = &defaults
                        && let Some(expr) = d.get(&Value::Symbol(s))
                    {
                        return Ok(Some(self.eval(expr, frame)?));
                    }
                    Ok(None)
                };
                for (k, v) in m.iter() {
                    match k {
                        Value::Keyword(kw) if *kw == sym::KEYS => {
                            let Value::Vector(names) = v else {
                                return err("{:keys [...]} needs a vector of names");
                            };
                            for name in names.iter() {
                                let Value::Symbol(s) = name else {
                                    return err("{:keys [...]} needs a vector of names");
                                };
                                let mut x = seq::get(&val, &Value::Keyword(*s));
                                if x.is_nil()
                                    && let Some(d) = default_for(*s)?
                                {
                                    x = d;
                                }
                                frame.vars.borrow_mut().push((*s, x));
                            }
                        }
                        Value::Keyword(kw) if *kw == sym::AS => {
                            self.bind_pattern(v, val.clone(), frame)?
                        }
                        Value::Keyword(kw) if *kw == sym::OR => {}
                        _ => {
                            let mut x = seq::get(&val, v);
                            if x.is_nil()
                                && let Value::Symbol(s) = k
                                && let Some(d) = default_for(*s)?
                            {
                                x = d;
                            }
                            self.bind_pattern(k, x, frame)?;
                        }
                    }
                }
                Ok(())
            }
            _ => err(format!(
                "can't bind to {}: binding forms are names, [vectors] or {{maps}}",
                short(pat)
            )),
        }
    }

    pub fn call_lambda(&self, lam: &Rc<Lambda>, args: Args) -> Result<Value> {
        let (frame, idx) = self.bind_call(lam, args)?;
        let body = lam.arities[idx].body.clone();
        let Some((last, init)) = body.split_last() else {
            return Ok(Value::Nil);
        };
        for form in init {
            self.eval(form, &frame)?;
        }
        self.eval(last, &frame)
    }

    fn call_native(&self, n: &Native, args: Args) -> Result<Value> {
        let count = args.len();
        if count < n.min || n.max.is_some_and(|m| count > m) {
            let expected = match n.max {
                Some(m) if m == n.min => format!("{m}"),
                Some(m) => format!("{} to {m}", n.min),
                None => format!("at least {}", n.min),
            };
            return err(format!(
                "wrong number of arguments to `{}`: got {count}, expected {expected}",
                n.name
            ));
        }
        (n.f)(self, args)
    }

    /// Call any callable value: functions, built-ins, and the data
    /// structures that act like functions (keywords, maps, sets, vectors).
    pub fn apply(&self, f: &Value, args: Args) -> Result<Value> {
        match f {
            Value::Fn(lam) => self.call_lambda(lam, args),
            Value::Native(n) => self.call_native(n, args),
            Value::Keyword(_)
            | Value::Map(_)
            | Value::Set(_)
            | Value::SortedSet(_)
            | Value::Vector(_) => {
                if args.is_empty() || args.len() > 2 {
                    return err(format!(
                        "{} used as a function takes 1 or 2 arguments, got {}",
                        short(f),
                        args.len()
                    ));
                }
                let default = args.get(1).cloned().unwrap_or(Value::Nil);
                let (coll, key) = match f {
                    Value::Keyword(_) => (&args[0], f),
                    _ => (f, &args[0]),
                };
                if let (Value::Vector(v), Value::Int(i)) = (coll, key)
                    && args.len() == 1
                    && (*i < 0 || *i as usize >= v.len())
                {
                    return err(format!(
                        "index {i} is out of bounds for a vector of length {}",
                        v.len()
                    ));
                }
                let found = seq::get(coll, key);
                Ok(if found.is_nil() { default } else { found })
            }
            Value::Macro(m) => err(format!(
                "`{}` is a macro, so it can't be passed around as a value",
                m.name.map(|n| n.name().to_string()).unwrap_or_default()
            )),
            _ => err(format!("not a function: {} ({})", short(f), f.type_name())),
        }
    }

    // -- macro expansion ----------------------------------------------------

    /// Expand every macro call in `form`, recursively. `locals` are names
    /// bound by enclosing `fn`/`let`/`loop` forms; a local shadows a macro.
    pub fn expand_all(&self, form: &Value, locals: &mut Vec<Sym>) -> Result<Value> {
        match form {
            Value::List(l) if !l.items.is_empty() => {
                if let Value::Symbol(s) = &l.items[0] {
                    let s = *s;
                    match s {
                        sym::QUOTE => return Ok(form.clone()),
                        sym::QUASIQUOTE => {
                            let items = l
                                .items
                                .iter()
                                .map(|f| self.expand_qq(f, locals))
                                .collect::<Result<RVec>>()?;
                            return Ok(Value::list_at(items, l.span));
                        }
                        sym::FN => return self.expand_fn(l, 1, locals),
                        sym::DEFMACRO => {
                            let mut start = 2;
                            if matches!(l.items.get(2), Some(Value::Str(_))) && l.items.len() > 3 {
                                start = 3;
                            }
                            return self.expand_fn(l, start, locals);
                        }
                        sym::LET | sym::LOOP => return self.expand_let(l, locals),
                        _ => {}
                    }
                    if !locals.contains(&s)
                        && let Some(Value::Macro(m)) = self.get_global(s)
                    {
                        let args = l.items.iter().skip(1).cloned().collect();
                        let expansion = self.call_lambda(&m, args).map_err(|e| at(e, l.span))?;
                        let expansion = fill_spans(&expansion, l.span);
                        return self.expand_all(&expansion, locals);
                    }
                }
                let items = l
                    .items
                    .iter()
                    .map(|f| self.expand_all(f, locals))
                    .collect::<Result<RVec>>()?;
                Ok(Value::list_at(items, l.span))
            }
            Value::Vector(v) => Ok(Value::vector(
                v.iter()
                    .map(|f| self.expand_all(f, locals))
                    .collect::<Result<RVec>>()?,
            )),
            Value::Map(m) => {
                let mut out = RMap::default();
                for (k, v) in m.iter() {
                    out.insert(self.expand_all(k, locals)?, self.expand_all(v, locals)?);
                }
                Ok(Value::map(out))
            }
            Value::Set(s) => Ok(Value::set(
                s.iter()
                    .map(|f| self.expand_all(f, locals))
                    .collect::<Result<RSet>>()?,
            )),
            _ => Ok(form.clone()),
        }
    }

    /// Expand a `fn` (or `defmacro`) form; `start` is where the optional
    /// name, parameters or arity clauses begin.
    fn expand_fn(&self, l: &Rc<List>, start: usize, locals: &mut Vec<Sym>) -> Result<Value> {
        let mark = locals.len();
        let mut out: Vec<Value> = l.items.iter().take(start).cloned().collect();
        let mut i = start;
        if let Some(Value::Symbol(name)) = l.items.get(i) {
            locals.push(*name);
            out.push(l.items[i].clone());
            i += 1;
        }
        match l.items.get(i) {
            Some(Value::Vector(params)) => {
                out.push(l.items[i].clone());
                pattern_syms(&Value::Vector(params.clone()), locals);
                for f in l.items.iter().skip(i + 1) {
                    out.push(self.expand_all(f, locals)?);
                }
            }
            Some(Value::List(_)) => {
                for clause in l.items.iter().skip(i) {
                    match clause {
                        Value::List(c) if matches!(c.items.front(), Some(Value::Vector(_))) => {
                            let inner = locals.len();
                            pattern_syms(&c.items[0], locals);
                            let mut cl = vec![c.items[0].clone()];
                            for f in c.items.iter().skip(1) {
                                cl.push(self.expand_all(f, locals)?);
                            }
                            locals.truncate(inner);
                            out.push(Value::list_at(cl.into_iter().collect(), c.span));
                        }
                        other => out.push(other.clone()),
                    }
                }
            }
            _ => out.extend(l.items.iter().skip(i).cloned()),
        }
        locals.truncate(mark);
        Ok(Value::list_at(out.into_iter().collect(), l.span))
    }

    fn expand_let(&self, l: &Rc<List>, locals: &mut Vec<Sym>) -> Result<Value> {
        let mark = locals.len();
        let mut out = vec![l.items[0].clone()];
        match l.items.get(1) {
            Some(Value::Vector(bindings)) => {
                let mut nb = RVec::new();
                let mut it = bindings.iter();
                while let Some(pat) = it.next() {
                    nb.push_back(pat.clone());
                    if let Some(val) = it.next() {
                        nb.push_back(self.expand_all(val, locals)?);
                    }
                    pattern_syms(pat, locals);
                }
                out.push(Value::vector(nb));
            }
            Some(other) => out.push(other.clone()),
            None => {}
        }
        for f in l.items.iter().skip(2) {
            out.push(self.expand_all(f, locals)?);
        }
        locals.truncate(mark);
        Ok(Value::list_at(out.into_iter().collect(), l.span))
    }

    /// Inside a quasiquote only the unquoted parts are code.
    fn expand_qq(&self, form: &Value, locals: &mut Vec<Sym>) -> Result<Value> {
        match form {
            Value::List(l) => {
                if form.list_headed_by(sym::UNQUOTE).is_some()
                    || form.list_headed_by(sym::UNQUOTE_SPLICING).is_some()
                {
                    let items = l
                        .items
                        .iter()
                        .enumerate()
                        .map(|(i, f)| {
                            if i == 0 {
                                Ok(f.clone())
                            } else {
                                self.expand_all(f, locals)
                            }
                        })
                        .collect::<Result<RVec>>()?;
                    return Ok(Value::list_at(items, l.span));
                }
                let items = l
                    .items
                    .iter()
                    .map(|f| self.expand_qq(f, locals))
                    .collect::<Result<RVec>>()?;
                Ok(Value::list_at(items, l.span))
            }
            Value::Vector(v) => Ok(Value::vector(
                v.iter()
                    .map(|f| self.expand_qq(f, locals))
                    .collect::<Result<RVec>>()?,
            )),
            Value::Map(m) => {
                let mut out = RMap::default();
                for (k, v) in m.iter() {
                    out.insert(self.expand_qq(k, locals)?, self.expand_qq(v, locals)?);
                }
                Ok(Value::map(out))
            }
            _ => Ok(form.clone()),
        }
    }

    /// Expand a macro call once (for `macroexpand-1`). Returns the form
    /// unchanged if it isn't a macro call.
    pub fn macroexpand_1(&self, form: &Value) -> Result<(Value, bool)> {
        if let Value::List(l) = form
            && let Some(Value::Symbol(s)) = l.items.front()
            && let Some(Value::Macro(m)) = self.get_global(*s)
        {
            let args = l.items.iter().skip(1).cloned().collect();
            return Ok((self.call_lambda(&m, args)?, true));
        }
        Ok((form.clone(), false))
    }
}

// -- helpers ------------------------------------------------------------------

fn make_arity(params: Vec<Value>, rest: Option<Value>, body: Rc<[Value]>) -> Arity {
    let uses_recur = body.iter().any(|f| mentions(f, sym::RECUR));
    let simple = params.iter().all(|p| matches!(p, Value::Symbol(_)));
    Arity {
        params,
        rest,
        body,
        uses_recur,
        simple,
    }
}

fn parse_arity(params: &RVec, body: &[Value]) -> Result<Arity> {
    let mut fixed = Vec::new();
    let mut rest = None;
    let mut it = params.iter();
    while let Some(p) = it.next() {
        if matches!(p, Value::Symbol(s) if *s == sym::AMP) {
            let Some(r) = it.next() else {
                return err("& in a parameter list must be followed by a name");
            };
            if it.next().is_some() {
                return err("only one name can follow & in a parameter list");
            }
            rest = Some(r.clone());
            break;
        }
        fixed.push(p.clone());
    }
    Ok(make_arity(fixed, rest, body.iter().cloned().collect()))
}

/// Does `form` mention the symbol `s` anywhere?
fn mentions(form: &Value, s: Sym) -> bool {
    match form {
        Value::Symbol(x) => *x == s,
        Value::List(l) => l.items.iter().any(|f| mentions(f, s)),
        Value::Vector(v) => v.iter().any(|f| mentions(f, s)),
        Value::Map(m) => m.iter().any(|(k, v)| mentions(k, s) || mentions(v, s)),
        Value::Set(set) => set.iter().any(|f| mentions(f, s)),
        _ => false,
    }
}

/// Collect the names a binding pattern introduces.
fn pattern_syms(pat: &Value, out: &mut Vec<Sym>) {
    match pat {
        Value::Symbol(s) if *s != sym::AMP && *s != sym::UNDERSCORE => out.push(*s),
        Value::Vector(v) => v.iter().for_each(|p| pattern_syms(p, out)),
        Value::Map(m) => {
            for (k, v) in m.iter() {
                match k {
                    Value::Keyword(kw) if *kw == sym::KEYS => {
                        if let Value::Vector(names) = v {
                            names.iter().for_each(|p| pattern_syms(p, out));
                        }
                    }
                    Value::Keyword(kw) if *kw == sym::AS => pattern_syms(v, out),
                    Value::Keyword(_) => {}
                    _ => pattern_syms(k, out),
                }
            }
        }
        _ => {}
    }
}

/// Give every list in a macro expansion a source location, so errors in
/// expanded code point at the macro call in your file.
fn fill_spans(form: &Value, span: Option<Span>) -> Value {
    if span.is_none() {
        return form.clone();
    }
    match form {
        Value::List(l) => Value::list_at(
            l.items.iter().map(|f| fill_spans(f, span)).collect(),
            l.span.or(span),
        ),
        Value::Vector(v) => Value::vector(v.iter().map(|f| fill_spans(f, span)).collect()),
        _ => form.clone(),
    }
}

fn arity_error(lam: &Lambda, got: usize) -> Box<Error> {
    let mut options: Vec<String> = lam
        .arities
        .iter()
        .map(|a| match a.rest {
            Some(_) => format!("{} or more", a.params.len()),
            None => a.params.len().to_string(),
        })
        .collect();
    options.dedup();
    let name = lam
        .name
        .map(|n| format!("`{}`", n.name()))
        .unwrap_or_else(|| "this fn".to_string());
    Error::msg(format!(
        "wrong number of arguments to {name}: got {got}, expected {}",
        options.join(" or ")
    ))
}

fn edit_distance(a: &str, b: &str) -> usize {
    // Levenshtein distance, plus swapped neighbours ("cuont" -> "count")
    // counting as a single edit.
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let (n, m) = (a.len(), b.len());
    let mut d = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=n {
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[n][m]
}
