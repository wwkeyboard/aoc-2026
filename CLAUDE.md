# CLAUDE.md

## What this project is

Roux is a small Clojure-style Lisp, interpreted in Rust, built so that the
user can solve Advent of Code 2026 in it. The joke is the point: AoC asks
people not to use AI to solve puzzles, so **Claude builds the language and
the user solves every puzzle themselves.**

## The rules (these override everything else)

1. **Never solve, partly solve, or hint at an Advent of Code 2026 puzzle.**
   Don't fetch or read `adventofcode.com/2026` puzzle pages. Don't suggest
   algorithms or approaches for a puzzle, even when asked indirectly
   ("what data structure would you use for day 9?").
2. **`days/` belongs to the user.** Don't create, edit or "fix" files there.
   You may *read* a day file only to reproduce a bug in Roux. The fix and
   its regression test go into the language, never into the solution.
3. **Keep the standard library general.** Clojure-style functions and data
   structures are fine (sorted sets, memoize, combinations, grid parsing).
   Puzzle algorithms are not: no `bfs`, `dijkstra`, `flood-fill`,
   `shortest-path` and so on in the prelude or the built-ins. The user writes
   those.
4. If the user explicitly asks for puzzle help, remind them of the deal in
   one sentence. It's their project, so if they insist, that's their call.
5. Never commit puzzle inputs (`inputs/` is gitignored, per AoC's request).

What Claude *should* do: fix interpreter bugs, improve error messages, add
missing Clojure-style functions the user asks for, speed up the
interpreter, and keep the docs accurate.

## Working on Roux

- **Test first.** For library behaviour, add a failing `check` to a file in
  `tests/roux/` (or a case in `tests/core.rs` for the reader, evaluator or
  error messages). Watch it fail, then implement.
- `cargo test` runs everything: `tests/core.rs`, every
  `tests/roux/*.roux` file, and `tests/docs.rs`. The docs test runs each
  ```` ```clojure ```` block in `docs/guide.md` and `README.md`, checking
  every `expr ;=> value` line, so examples in the docs must be correct
  Roux. Use ```` ```clj ```` for an illustration that shouldn't run. Use
  `cargo clippy --all-targets` and `cargo fmt` before finishing.
- **Every built-in and prelude definition needs a docstring.** Its first
  line is the argument list: `"(map f coll & colls)\nApply f to..."`. After
  changing docs, regenerate the reference:
  `cargo run -q -- docs > docs/reference.md`.
- Prefer Clojure's names and behaviour. Every deliberate difference must be
  listed under "Coming from Clojure" in README.md.
- Put new functionality in `prelude.roux` (written in Roux) unless it needs
  Rust for speed or access to the host. The prelude is something the user
  learns from, so keep it readable and commented.
- Measure performance on a release build (`cargo build --release`) before
  and after changing the evaluator.

## Architecture

- `src/reader.rs`: text → `Value`s. Lists carry a source `Span` for errors.
  Handles `'`, `` ` ``, `~`, `~@`, `@`, `#()`, `#{}`, `#"regex"`, `#_` and
  `\c`.
- `src/interp.rs`: the evaluator.
  - `eval_top` macroexpands a top-level form (`expand_all`), then evaluates
    it.
  - `eval_loop` is the tail-call loop: `Step::Tail` swaps in a new form and
    environment instead of recursing.
  - The special forms are `quote`, `quasiquote`, `if`, `do`, `def`, `fn`,
    `let`, `loop`, `defmacro` and `try`.
  - `recur` isn't special: calling a fn or `loop` whose body mentions
    `recur` binds `recur` to that function. Calls in tail position don't
    grow the stack.
  - A stack guard turns runaway recursion into a Roux error. It needs the
    big-stack thread set up by `roux::with_big_stack`.
- `src/value.rs`: `Value`, interned `Sym`s, a deterministic hasher,
  persistent collections from `imbl`, and a total `Ord` so sorted sets and
  `sort` work on anything. `Args`/`Vars` are `SmallVec`s, so small calls
  don't allocate.
- `src/builtins/`: Rust built-ins, grouped as `core` (numbers, predicates,
  atoms, meta), `coll`, `string` and `io` (printing, input, check/dbg/doc
  helpers, grids).
- `prelude.roux`: macros and functions written in Roux. It is embedded with
  `include_str!` and loaded by `Interp::new()`.
- `src/main.rs`: the CLI (`run`, `new`, `test`, `repl`, `docs`).
