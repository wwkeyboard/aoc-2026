//! The `Value` type: everything a Roux program can hold, including its own code.
//!
//! Code is data: the reader produces these same values, so a list like
//! `(+ 1 2)` is a `Value::List` holding a symbol and two integers.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashMap as StdHashMap;
use std::hash::{BuildHasherDefault, Hash, Hasher};
use std::rc::Rc;

use imbl::shared_ptr::DefaultSharedPtr;
use smallvec::SmallVec;

use crate::env::Env;
use crate::error::Result;
use crate::interp::Interp;

// ---------------------------------------------------------------------------
// Hashing: a small deterministic hasher, so map iteration order is the same
// on every run (debugging is much easier when output doesn't shuffle).
// ---------------------------------------------------------------------------

#[derive(Default, Clone, Copy)]
pub struct FxHasher {
    hash: u64,
}

const SEED: u64 = 0x51_7c_c1_b7_27_22_0a_95;

impl FxHasher {
    #[inline]
    fn add(&mut self, word: u64) {
        self.hash = (self.hash.rotate_left(5) ^ word).wrapping_mul(SEED);
    }
}

impl Hasher for FxHasher {
    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut buf = [0u8; 8];
            buf[..chunk.len()].copy_from_slice(chunk);
            self.add(u64::from_le_bytes(buf));
        }
    }
    fn write_u8(&mut self, i: u8) {
        self.add(i as u64);
    }
    fn write_u32(&mut self, i: u32) {
        self.add(i as u64);
    }
    fn write_u64(&mut self, i: u64) {
        self.add(i);
    }
    fn write_i64(&mut self, i: i64) {
        self.add(i as u64);
    }
    fn write_usize(&mut self, i: usize) {
        self.add(i as u64);
    }
    fn finish(&self) -> u64 {
        // Final avalanche so the trie in the hash map sees well-mixed bits.
        let mut x = self.hash;
        x ^= x >> 33;
        x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
        x ^= x >> 33;
        x
    }
}

pub type BuildFx = BuildHasherDefault<FxHasher>;
pub type RVec = imbl::Vector<Value>;
pub type RMap = imbl::GenericHashMap<Value, Value, BuildFx, DefaultSharedPtr>;
pub type RSet = imbl::GenericHashSet<Value, BuildFx, DefaultSharedPtr>;
pub type RSorted = imbl::OrdSet<Value>;

pub fn hash_one<T: Hash>(t: &T) -> u64 {
    let mut h = FxHasher::default();
    t.hash(&mut h);
    h.finish()
}

// ---------------------------------------------------------------------------
// Symbols and keywords are interned: each distinct name gets a small integer,
// so comparing and looking them up is cheap.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Sym(pub u32);

struct Interner {
    ids: StdHashMap<Rc<str>, u32>,
    names: Vec<Rc<str>>,
}

/// Names the evaluator needs to recognise quickly. They are interned first, in
/// this order, so each one has a fixed id (see the `sym` module below).
const PREINTERNED: &[&str] = &[
    "quote",
    "quasiquote",
    "unquote",
    "unquote-splicing",
    "if",
    "do",
    "def",
    "fn",
    "let",
    "loop",
    "recur",
    "defmacro",
    "try",
    "catch",
    "deref",
    "&",
    "_",
    "as",
    "keys",
    "or",
    "%&",
];

pub mod sym {
    use super::Sym;
    pub const QUOTE: Sym = Sym(0);
    pub const QUASIQUOTE: Sym = Sym(1);
    pub const UNQUOTE: Sym = Sym(2);
    pub const UNQUOTE_SPLICING: Sym = Sym(3);
    pub const IF: Sym = Sym(4);
    pub const DO: Sym = Sym(5);
    pub const DEF: Sym = Sym(6);
    pub const FN: Sym = Sym(7);
    pub const LET: Sym = Sym(8);
    pub const LOOP: Sym = Sym(9);
    pub const RECUR: Sym = Sym(10);
    pub const DEFMACRO: Sym = Sym(11);
    pub const TRY: Sym = Sym(12);
    pub const CATCH: Sym = Sym(13);
    pub const DEREF: Sym = Sym(14);
    pub const AMP: Sym = Sym(15);
    pub const UNDERSCORE: Sym = Sym(16);
    pub const AS: Sym = Sym(17);
    pub const KEYS: Sym = Sym(18);
    pub const OR: Sym = Sym(19);
    pub const PCT_AMP: Sym = Sym(20);

    /// Special forms are the ids up to and including `catch`.
    pub fn is_special(s: Sym) -> bool {
        s.0 <= CATCH.0 && s != UNQUOTE && s != UNQUOTE_SPLICING && s != RECUR && s != CATCH
    }
}

impl Interner {
    fn new() -> Self {
        let mut i = Interner {
            ids: StdHashMap::new(),
            names: Vec::new(),
        };
        for name in PREINTERNED {
            i.intern(name);
        }
        i
    }

    fn intern(&mut self, name: &str) -> u32 {
        if let Some(&id) = self.ids.get(name) {
            return id;
        }
        let id = self.names.len() as u32;
        let rc: Rc<str> = Rc::from(name);
        self.names.push(rc.clone());
        self.ids.insert(rc, id);
        id
    }
}

thread_local! {
    static INTERNER: RefCell<Interner> = RefCell::new(Interner::new());
}

impl Sym {
    pub fn new(name: &str) -> Sym {
        INTERNER.with(|i| Sym(i.borrow_mut().intern(name)))
    }

    pub fn name(self) -> Rc<str> {
        INTERNER.with(|i| i.borrow().names[self.0 as usize].clone())
    }

    /// Every interned name (used for "did you mean" suggestions).
    pub fn all() -> Vec<(Sym, Rc<str>)> {
        INTERNER.with(|i| {
            i.borrow()
                .names
                .iter()
                .enumerate()
                .map(|(id, n)| (Sym(id as u32), n.clone()))
                .collect()
        })
    }
}

// ---------------------------------------------------------------------------
// Source locations, so errors can point at the line that caused them.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub file: u32,
    pub line: u32,
    pub col: u32,
}

thread_local! {
    static FILES: RefCell<Vec<(String, Rc<str>)>> = const { RefCell::new(Vec::new()) };
}

pub fn register_file(name: &str, source: &str) -> u32 {
    FILES.with(|f| {
        let mut f = f.borrow_mut();
        f.push((name.to_string(), Rc::from(source)));
        (f.len() - 1) as u32
    })
}

/// The file name and the text of the line a span points at.
pub fn span_source(span: Span) -> Option<(String, String)> {
    FILES.with(|f| {
        let f = f.borrow();
        let (name, src) = f.get(span.file as usize)?;
        let line = src.lines().nth(span.line.saturating_sub(1) as usize)?;
        Some((name.clone(), line.to_string()))
    })
}

// ---------------------------------------------------------------------------
// Functions
// ---------------------------------------------------------------------------

/// One parameter list and body of a function (a function can have several).
pub struct Arity {
    pub params: Vec<Value>,
    pub rest: Option<Value>,
    pub body: Rc<[Value]>,
    /// True when the body mentions `recur`, so the call binds it.
    pub uses_recur: bool,
    /// True when every parameter is a plain symbol (no destructuring).
    pub simple: bool,
}

/// A function written in Roux: code plus the environment it was created in.
pub struct Lambda {
    pub name: Option<Sym>,
    pub arities: Rc<[Arity]>,
    pub env: Env,
    /// True when the body refers to the function's own name.
    pub self_ref: bool,
}

/// Arguments to a function call. Most calls have four or fewer, which then
/// live on the stack instead of needing an allocation.
pub type Args = SmallVec<[Value; 4]>;

pub type NativeFn = dyn Fn(&Interp, Args) -> Result<Value>;

/// A function implemented in Rust.
pub struct Native {
    pub name: Rc<str>,
    pub min: usize,
    pub max: Option<usize>,
    pub f: Box<NativeFn>,
}

// ---------------------------------------------------------------------------
// Values
// ---------------------------------------------------------------------------

/// A list also remembers where it was read from, for error messages.
pub struct List {
    pub items: RVec,
    pub span: Option<Span>,
    /// The items as a plain slice, made the first time the list is evaluated
    /// as code. Walking a slice is much faster than walking a persistent vector.
    code: std::cell::OnceCell<Rc<[Value]>>,
}

impl List {
    pub fn new(items: RVec, span: Option<Span>) -> List {
        List {
            items,
            span,
            code: std::cell::OnceCell::new(),
        }
    }

    pub fn code(&self) -> &[Value] {
        self.code
            .get_or_init(|| self.items.iter().cloned().collect())
    }
}

#[derive(Clone)]
pub enum Value {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(Rc<str>),
    Keyword(Sym),
    Symbol(Sym),
    List(Rc<List>),
    Vector(Rc<RVec>),
    Map(Rc<RMap>),
    Set(Rc<RSet>),
    SortedSet(Rc<RSorted>),
    Fn(Rc<Lambda>),
    Macro(Rc<Lambda>),
    Native(Rc<Native>),
    Atom(Rc<RefCell<Value>>),
    Regex(Rc<regex::Regex>),
}

impl Value {
    pub fn str(s: &str) -> Value {
        Value::Str(Rc::from(s))
    }
    pub fn string(s: String) -> Value {
        Value::Str(Rc::from(s))
    }
    pub fn kw(name: &str) -> Value {
        Value::Keyword(Sym::new(name))
    }
    pub fn sym(name: &str) -> Value {
        Value::Symbol(Sym::new(name))
    }
    pub fn list(items: RVec) -> Value {
        Value::List(Rc::new(List::new(items, None)))
    }
    pub fn list_from(items: Vec<Value>) -> Value {
        Value::list(items.into_iter().collect())
    }
    pub fn list_at(items: RVec, span: Option<Span>) -> Value {
        Value::List(Rc::new(List::new(items, span)))
    }
    pub fn vector(items: RVec) -> Value {
        Value::Vector(Rc::new(items))
    }
    pub fn vector_from(items: Vec<Value>) -> Value {
        Value::Vector(Rc::new(items.into_iter().collect()))
    }
    pub fn map(m: RMap) -> Value {
        Value::Map(Rc::new(m))
    }
    pub fn set(s: RSet) -> Value {
        Value::Set(Rc::new(s))
    }

    pub fn truthy(&self) -> bool {
        !matches!(self, Value::Nil | Value::Bool(false))
    }

    pub fn is_nil(&self) -> bool {
        matches!(self, Value::Nil)
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Nil => "nil",
            Value::Bool(_) => "boolean",
            Value::Int(_) => "int",
            Value::Float(_) => "float",
            Value::Str(_) => "string",
            Value::Keyword(_) => "keyword",
            Value::Symbol(_) => "symbol",
            Value::List(_) => "list",
            Value::Vector(_) => "vector",
            Value::Map(_) => "map",
            Value::Set(_) => "set",
            Value::SortedSet(_) => "sorted-set",
            Value::Fn(_) => "fn",
            Value::Macro(_) => "macro",
            Value::Native(_) => "fn",
            Value::Atom(_) => "atom",
            Value::Regex(_) => "regex",
        }
    }

    pub fn as_symbol(&self) -> Option<Sym> {
        match self {
            Value::Symbol(s) => Some(*s),
            _ => None,
        }
    }

    /// The items of a list, if this is a non-empty list starting with `head`.
    pub fn list_headed_by(&self, head: Sym) -> Option<&[Value]> {
        match self {
            Value::List(l) if matches!(l.items.front(), Some(Value::Symbol(s)) if *s == head) => {
                Some(l.code())
            }
            _ => None,
        }
    }

    fn rank(&self) -> u8 {
        match self {
            Value::Nil => 0,
            Value::Bool(_) => 1,
            Value::Int(_) | Value::Float(_) => 2,
            Value::Str(_) => 3,
            Value::Keyword(_) => 4,
            Value::Symbol(_) => 5,
            Value::List(_) | Value::Vector(_) => 6,
            Value::Map(_) => 7,
            Value::Set(_) | Value::SortedSet(_) => 8,
            Value::Fn(_) | Value::Macro(_) | Value::Native(_) => 9,
            Value::Atom(_) => 10,
            Value::Regex(_) => 11,
        }
    }

    /// Lists and vectors compare equal when their items do, as in Clojure.
    pub fn seq_items(&self) -> Option<&RVec> {
        match self {
            Value::List(l) => Some(&l.items),
            Value::Vector(v) => Some(v),
            _ => None,
        }
    }

    fn set_items(&self) -> Option<Vec<&Value>> {
        match self {
            Value::Set(s) => Some(s.iter().collect()),
            Value::SortedSet(s) => Some(s.iter().collect()),
            _ => None,
        }
    }

    fn ptr(&self) -> usize {
        match self {
            Value::Fn(f) | Value::Macro(f) => Rc::as_ptr(f) as *const u8 as usize,
            Value::Native(n) => Rc::as_ptr(n) as *const u8 as usize,
            Value::Atom(a) => Rc::as_ptr(a) as *const u8 as usize,
            _ => 0,
        }
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Value) -> bool {
        use Value::*;
        match (self, other) {
            (Nil, Nil) => true,
            (Bool(a), Bool(b)) => a == b,
            (Int(a), Int(b)) => a == b,
            (Float(a), Float(b)) => a == b,
            (Str(a), Str(b)) => a == b,
            (Keyword(a), Keyword(b)) => a == b,
            (Symbol(a), Symbol(b)) => a == b,
            (List(_) | Vector(_), List(_) | Vector(_)) => {
                let (a, b) = (self.seq_items().unwrap(), other.seq_items().unwrap());
                a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x == y)
            }
            (Map(a), Map(b)) => a == b,
            (Set(a), Set(b)) => a == b,
            (SortedSet(a), SortedSet(b)) => a == b,
            (Set(a), SortedSet(b)) | (SortedSet(b), Set(a)) => {
                a.len() == b.len() && b.iter().all(|x| a.contains(x))
            }
            (Regex(a), Regex(b)) => a.as_str() == b.as_str(),
            (Fn(_), Fn(_)) | (Macro(_), Macro(_)) | (Native(_), Native(_)) | (Atom(_), Atom(_)) => {
                self.ptr() == other.ptr()
            }
            _ => false,
        }
    }
}

impl Eq for Value {}

impl Hash for Value {
    fn hash<H: Hasher>(&self, h: &mut H) {
        match self {
            Value::Nil => h.write_u8(0),
            Value::Bool(b) => h.write_u8(if *b { 2 } else { 1 }),
            Value::Int(i) => {
                h.write_u8(3);
                h.write_i64(*i);
            }
            Value::Float(f) => {
                h.write_u8(4);
                h.write_u64(if *f == 0.0 { 0 } else { f.to_bits() });
            }
            Value::Str(s) => {
                h.write_u8(5);
                s.hash(h);
            }
            Value::Keyword(k) => {
                h.write_u8(6);
                h.write_u32(k.0);
            }
            Value::Symbol(s) => {
                h.write_u8(7);
                h.write_u32(s.0);
            }
            Value::List(_) | Value::Vector(_) => {
                let items = self.seq_items().unwrap();
                h.write_u8(8);
                h.write_usize(items.len());
                for item in items.iter() {
                    item.hash(h);
                }
            }
            Value::Map(m) => {
                h.write_u8(9);
                let mut acc: u64 = 0;
                for (k, v) in m.iter() {
                    acc = acc.wrapping_add(hash_one(&(k, v)));
                }
                h.write_u64(acc);
            }
            Value::Set(_) | Value::SortedSet(_) => {
                h.write_u8(10);
                let mut acc: u64 = 0;
                for item in self.set_items().unwrap() {
                    acc = acc.wrapping_add(hash_one(item));
                }
                h.write_u64(acc);
            }
            Value::Regex(r) => {
                h.write_u8(11);
                r.as_str().hash(h);
            }
            other => {
                h.write_u8(12);
                h.write_usize(other.ptr());
            }
        }
    }
}

/// A total order over all values, so anything can go in a sorted set and
/// `sort` always works. Numbers compare by value; other types group by kind.
impl Ord for Value {
    fn cmp(&self, other: &Value) -> Ordering {
        use Value::*;
        let (ra, rb) = (self.rank(), other.rank());
        if ra != rb {
            return ra.cmp(&rb);
        }
        match (self, other) {
            (Bool(a), Bool(b)) => a.cmp(b),
            (Int(a), Int(b)) => a.cmp(b),
            (Float(a), Float(b)) => a.total_cmp(b),
            (Int(a), Float(b)) => match (*a as f64).partial_cmp(b) {
                Some(Ordering::Equal) | None => Ordering::Less,
                Some(o) => o,
            },
            (Float(a), Int(b)) => match a.partial_cmp(&(*b as f64)) {
                Some(Ordering::Equal) | None => Ordering::Greater,
                Some(o) => o,
            },
            (Str(a), Str(b)) => a.cmp(b),
            (Keyword(a), Keyword(b)) | (Symbol(a), Symbol(b)) => {
                if a == b {
                    Ordering::Equal
                } else {
                    a.name().cmp(&b.name())
                }
            }
            (List(_) | Vector(_), List(_) | Vector(_)) => {
                let (a, b) = (self.seq_items().unwrap(), other.seq_items().unwrap());
                a.iter().cmp(b.iter())
            }
            (Map(a), Map(b)) => {
                let mut ea: Vec<_> = a.iter().collect();
                let mut eb: Vec<_> = b.iter().collect();
                ea.sort();
                eb.sort();
                a.len().cmp(&b.len()).then_with(|| ea.cmp(&eb))
            }
            (Set(_) | SortedSet(_), Set(_) | SortedSet(_)) => {
                let mut ea = self.set_items().unwrap();
                let mut eb = other.set_items().unwrap();
                ea.sort();
                eb.sort();
                ea.len().cmp(&eb.len()).then_with(|| ea.cmp(&eb))
            }
            (Regex(a), Regex(b)) => a.as_str().cmp(b.as_str()),
            _ => self.ptr().cmp(&other.ptr()),
        }
    }
}

impl PartialOrd for Value {
    fn partial_cmp(&self, other: &Value) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Debug for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", crate::printer::pr_str(self))
    }
}
