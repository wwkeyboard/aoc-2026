# Learning Roux

A tour of Roux for someone who knows how to program but hasn't used a Lisp
in a while. Keep a REPL open while you read (`roux repl`) and type the
examples in. `;=>` shows what an expression evaluates to.

1. [Reading Lisp](#1-reading-lisp)
2. [Values](#2-values)
3. [Naming things](#3-naming-things)
4. [Making decisions](#4-making-decisions)
5. [Destructuring](#5-destructuring)
6. [Data that doesn't change](#6-data-that-doesnt-change)
7. [Sequences and threading](#7-sequences-and-threading)
8. [Repetition without loops](#8-repetition-without-loops)
9. [Parsing puzzle input](#9-parsing-puzzle-input)
10. [A toolbox of data structures](#10-a-toolbox-of-data-structures)
11. [Macros](#macros)
12. [Debugging](#12-debugging)

---

## 1. Reading Lisp

Everything is an expression, and every expression with parentheses is a
call: the first thing in the list is the function, the rest are its
arguments.

```clojure
(+ 1 2)            ;=> 3
(* 2 (+ 3 4))      ;=> 14
(max 3 9 4)        ;=> 9
(< 1 2 3)          ;=> true
```

That's nearly all the syntax there is. There is no operator precedence to
remember (`(* 2 (+ 3 4))` can only mean one thing), no statements, and no
semicolons. Commas count as whitespace, so `[1, 2, 3]` is fine if you like
them. `;` starts a comment.

Nested calls read inside out: `(* 2 (+ 3 4))` adds first, then
multiplies. When nesting gets deep, the threading macros in
[section 7](#7-sequences-and-threading) let you write a pipeline top to
bottom instead.

## 2. Values

```clj
42  -7  3.5            ; integers (64-bit) and floats
"hello"                ; strings
\a                     ; the one-character string "a" (Roux has no char type)
:north                 ; a keyword: a name that stands for itself, like an Elixir atom
nil  true  false       ; only nil and false count as false
[1 2 3]                ; a vector: the everyday sequence
{:x 1, :y 2}           ; a map
#{1 2 3}               ; a set
'(1 2 3)               ; a list: the shape of code (quote it to use it as data)
```

```clojure
(count [1 2 3])        ;=> 3
(get {:x 1 :y 2} :x)   ;=> 1
(:x {:x 1 :y 2})       ;=> 1
(#{1 2 3} 2)           ;=> 2
([10 20 30] 1)         ;=> 20
(if 0 :yes :no)        ;=> :yes
```

Keywords, maps, sets and vectors can all be called like functions to look
something up, as the middle lines show. Unlike in Python or JavaScript, `0`
and `""` are truthy: only `nil` and `false` aren't.

Equality compares contents, so two vectors with the same items are equal.
That means vectors work as map keys, which is how grids work in Roux:

```clojure
(= [1 2] [1 2])               ;=> true
(get {[0 0] "#"} [0 0])       ;=> "#"
```

## 3. Naming things

```clojure
(def width 10)
(defn area [w h] (* w h))
(area 3 4)                         ;=> 12
(let [a 1
      b (+ a 1)]
  [a b])                           ;=> [1 2]
```

`def` names a global value. `defn` names a function. `let` names values
inside its body; each binding can use the ones before it.

Functions are values. `fn` makes one without a name, and `#(...)` is
shorthand for small ones, with `%` as the argument (or `%1`, `%2`...):

```clojure
(map (fn [x] (* x x)) [1 2 3])     ;=> [1 4 9]
(map #(* % %) [1 2 3])             ;=> [1 4 9]
(map #(+ %1 %2) [1 2] [10 20])     ;=> [11 22]
```

A function can take a variable number of arguments after `&`, and it can
have several arities:

```clojure
(defn greet
  "Say hello. Docstrings show up in (doc greet)."
  ([] (greet "world"))
  ([name] (str "hello, " name)))
(greet)                            ;=> "hello, world"
(defn total [& nums] (apply + nums))
(total 1 2 3)                      ;=> 6
```

## 4. Making decisions

```clojure
(if (> 3 2) "yes" "no")            ;=> "yes"
(when (> 3 2) "only a then-branch") ;=> "only a then-branch"
(cond (< 5 0) :negative
      (= 5 0) :zero
      :else   :positive)           ;=> :positive
(case "R"
  "L" :left
  "R" :right
  :unknown)                        ;=> :right
(and 1 2 3)                        ;=> 3
(or nil false :default)            ;=> :default
```

`and` returns the first falsy value (or the last value); `or` returns the
first truthy one. `(or x default)` is the usual way to fill in a default.

## 5. Destructuring

Anywhere you bind a name (`let`, `fn` parameters, `loop`, `for`), you can
write a *pattern* instead, and Roux pulls the value apart for you.

```clojure
(let [[a b & more] [1 2 3 4]] [a b more])    ;=> [1 2 [3 4]]
(let [[_ second-item] [:a :b]] second-item)  ;=> :b
(let [{:keys [x y]} {:x 1 :y 2}] (+ x y))    ;=> 3
(defn manhattan [[r1 c1] [r2 c2]]
  (+ (abs (- r1 r2)) (abs (- c1 c2))))
(manhattan [0 0] [3 4])                      ;=> 7
```

Maps are sequences of `[key value]` pairs, so destructuring pairs is how
you walk a map:

```clojure
(map (fn [[k v]] (str k "=" v)) {:a 1})      ;=> [":a=1"]
```

## 6. Data that doesn't change

Nothing in Roux changes in place. `assoc`, `update`, `conj` and friends
return a *new* collection, and the old one is untouched:

```clojure
(def before {:hp 10 :name "elf"})
(def after (update before :hp - 3))
before                             ;=> {:hp 10, :name "elf"}
after                              ;=> {:hp 7, :name "elf"}
(assoc [1 2 3] 0 :x)               ;=> [:x 2 3]
(conj [1 2] 3)                     ;=> [1 2 3]
(conj #{1 2} 3)                    ;=> #{1 2 3}
(dissoc {:a 1 :b 2} :a)            ;=> {:b 2}
```

This isn't as wasteful as it sounds. The collections are *persistent*: the
new map shares almost all of its memory with the old one, and only the path
to the changed entry is copied. That's how Clojure and Elixir make
immutable data fast. It also means you can keep old versions around for
free. That's handy for "the state before this step", or for detecting a
repeated state in a simulation.

For nested data, use the `-in` versions:

```clojure
(def world {:elves {:alice {:x 0}}})
(get-in world [:elves :alice :x])                   ;=> 0
(update-in world [:elves :alice :x] inc)            ;=> {:elves {:alice {:x 1}}}
(assoc-in {} [:a :b] 1)                             ;=> {:a {:b 1}}
```

When you really do want something that changes, use an atom: a box whose
contents you replace with `swap!` or `reset!`, and read with `@`.

```clojure
(def counter (atom 0))
(swap! counter inc)
(swap! counter + 10)
@counter                           ;=> 11
```

## 7. Sequences and threading

The sequence functions take any collection and return a vector:

```clojure
(map inc [1 2 3])                  ;=> [2 3 4]
(filter odd? [1 2 3 4 5])          ;=> [1 3 5]
(reduce + [1 2 3 4])               ;=> 10
(reduce + 100 [1 2 3 4])           ;=> 110
(sort-by count ["ccc" "a" "bb"])   ;=> ["a" "bb" "ccc"]
(frequencies "hello")              ;=> {"e" 1, "h" 1, "l" 2, "o" 1}
(group-by even? [1 2 3 4])         ;=> {false [1 3], true [2 4]}
(partition 2 1 [1 2 3 4])          ;=> [[1 2] [2 3] [3 4]]
(map-indexed vector [:a :b])       ;=> [[0 :a] [1 :b]]
(reductions + [1 2 3 4])           ;=> [1 3 6 10]
(apply max [3 9 4])                ;=> 9
```

`reduce` is the workhorse. It folds a collection into one value, and that
value can be anything: a number, a map, a set, or a whole simulation state.

**Threading.** Nesting reads inside out, which gets hard to follow:

```clojure
(reduce + (map #(* % 10) (filter odd? [1 2 3 4 5])))   ;=> 90
```

`->>` lets you write the same thing as a pipeline. Each result is passed as
the *last* argument of the next step, just like Elixir's `|>` but at the
other end:

```clojure
(->> [1 2 3 4 5]
     (filter odd?)
     (map #(* % 10))
     (reduce +))                   ;=> 90
```

`->` passes the value as the *first* argument instead, which suits
functions that take the "thing" first, like `assoc`, `update` and `get`:

```clojure
(-> {:hp 10}
    (update :hp - 3)
    (assoc :alive true))           ;=> {:alive true, :hp 7}
```

Collection functions put the collection *last* (`map`, `filter`, `reduce`),
so they go with `->>`. Functions on one thing put it *first* (`assoc`,
`update`, `conj`), so they go with `->`.

## 8. Repetition without loops

Roux has no `for (i = 0; ...)` loop. In rough order of how often you'll want
them:

**Sequence functions.** Most loops are really a `map`, `filter` or
`reduce`, as in section 7.

**`for` comprehensions** build every combination of the bindings. They're
great for walking grids:

```clojure
(for [r (range 2) c (range 3)] [r c])
;=> [[0 0] [0 1] [0 2] [1 0] [1 1] [1 2]]
(for [x (range 10) :when (odd? x) :let [y (* x x)]] y)
;=> [1 9 25 49 81]
```

**Recursion.** A function can call itself. When the call is the *last*
thing the function does (a *tail call*), it doesn't use up the stack, so it
can repeat millions of times:

```clojure
(defn count-down [n]
  (if (zero? n)
    :liftoff
    (count-down (dec n))))         ; a tail call: nothing left to do afterwards
(count-down 1000000)               ;=> :liftoff
```

**`loop`/`recur`** is the same idea without naming a function. `loop` sets
up names, like `let` does, and `recur` jumps back to the top with new
values:

```clojure
(loop [i 0 acc []]
  (if (< i 3)
    (recur (inc i) (conj acc (* i i)))
    acc))                          ;=> [0 1 4]
```

The common simulation shape is a `loop` whose state is a map or vector,
where each `recur` passes the next state.

**Side effects.** `doseq` (like `for`, but for printing or updating atoms),
`dotimes` and `while` exist for when you truly want imperative code.

## 9. Parsing puzzle input

`roux run` hands `part1` and `part2` your input as one string, without the
final newline. These are the tools for taking it apart:

```clojure
(split-lines "a\nb\nc")                    ;=> ["a" "b" "c"]
(split-blocks "1\n2\n\n3")                 ;=> ["1\n2" "3"]
(split "a, b, c" ", ")                     ;=> ["a" "b" "c"]
(split "a  b   c" #"\s+")                  ;=> ["a" "b" "c"]
(ints "Sensor at x=2, y=-18")              ;=> [2 -18]
(ints "4-7,8-12")                          ;=> [4 7 8 12]
(parse-int "42")                           ;=> 42
(re-find #"(\w+) (\d+)" "move 12")         ;=> ["move 12" "move" "12"]
(re-seq #"\d+" "a1b22c333")                ;=> ["1" "22" "333"]
(map (fn [line] (split line " ")) (split-lines "a 1\nb 2"))
;=> [["a" "1"] ["b" "2"]]
```

`ints` deserves a special mention. Many inputs are "some words with numbers
in them", and `ints` pulls out every number. A `-` counts as a minus sign
unless it sits between two digits, so ranges like `4-7` come out as `4` and
`7`.

**Grids.** `grid` turns a block of text into a map from `[row col]` to each
character (as a one-character string). Row 0 is the top line.

```clojure
(def g (grid "#.\n.#"))
(get g [0 0])                              ;=> "#"
(get g [5 5])                              ;=> nil
(grid-size g)                              ;=> [2 2]
(neighbors4 [1 1])                         ;=> [[0 1] [1 2] [2 1] [1 0]]
(count (neighbors8 [1 1]))                 ;=> 8
(keys (filter-vals #(= % "#") {[0 0] "#" [0 1] "."}))  ;=> [[0 0]]
```

`(get g pos)` returns `nil` for anything off the edge, so you rarely need
bounds checks. `print-grid` (or `grid->str`) draws a grid map back as text,
which helps when debugging.

## 10. A toolbox of data structures

These are the building blocks that puzzle solutions are made of. How to put
them together is the puzzle, and that part is yours.

**A queue.** Vectors are efficient at both ends for this: `conj` adds to
the back, and `first`/`rest` take from the front.

```clojure
(def q (conj [:a :b] :c))
[(first q) (rest q)]                       ;=> [:a [:b :c]]
```

**A stack.** `conj` onto a vector, then `peek` and `pop` at the same end.

```clojure
[(peek [1 2 3]) (pop [1 2 3])]             ;=> [3 [1 2]]
```

**"Have I seen this?"** Use a set, with `conj`, `contains?` and `disj`.

**A priority queue.** A `sorted-set` keeps its items in order, and `first`
is always the smallest. Store `[priority item]` vectors; they sort by
priority first.

```clojure
(def pq (sorted-set [5 :far] [1 :near] [3 :middle]))
(first pq)                                 ;=> [1 :near]
(first (disj pq [1 :near]))                ;=> [3 :middle]
```

**Counting.** Use `frequencies`, or `(update counts k (fnil inc 0))` one item
at a time.

**Remembering answers.** `defmemo` is `defn` that caches every result, so a
recursive function that revisits the same arguments only computes each one
once:

```clojure
(defmemo ways [n]
  (if (< n 2) 1 (+ (ways (- n 1)) (ways (- n 2)))))
(ways 80)                                  ;=> 37889062373143906
```

**Choosing.** `(combinations coll k)` and `(permutations coll)` generate
every choice or ordering.

<a id="macros"></a>
## 11. Macros

This is the part of Roux worth learning even if you never use a Lisp again.

### Code is data

When Roux reads `(+ 1 2)`, it produces a list containing the symbol `+` and
two numbers, the same thing `(list '+ 1 2)` builds. Quoting with `'` stops
that list from being evaluated, so you can look at it:

```clojure
(def code '(+ 1 2))
(count code)                               ;=> 3
(rest code)                                ;=> (1 2)
(eval code)                                ;=> 3
(eval (cons '* (rest code)))               ;=> 2
```

Code is a list, so anything that can build lists can build code.

### Templates

Building code with `list` and `cons` gets clumsy, so Lisps have templates.
A backquote `` ` `` starts one. Inside it, `~x` drops in the value of `x`,
and `~@xs` splices in the items of `xs`:

```clojure
(def n 5)
`(+ ~n 1)                                  ;=> (+ 5 1)
`(+ ~@[1 2 3])                             ;=> (+ 1 2 3)
```

### defmacro

A macro is a function that runs *before* your code is evaluated. It gets
its arguments as unevaluated code and returns new code, which then runs in
its place:

```clojure
(defmacro unless [test & body]
  `(if ~test nil (do ~@body)))
(unless false :ran)                        ;=> :ran
(macroexpand '(unless done? (println "working")))
;=> (if done? nil (do (println "working")))
```

`macroexpand` is your best friend here: it shows exactly what a macro
turns into. Try it on the prelude's macros:

```clojure
(macroexpand '(when x y))                  ;=> (if x (do y))
(macroexpand-1 '(->> xs (map f) (filter g)))
;=> (filter g (map f xs))
```

`->>` really is just a rewrite: by the time your code runs, the pipeline has
become ordinary nested calls.

### Why `or` has to be a macro

```clj
(or (cached-answer x) (expensive-search x))
```

If `or` were a function, both arguments would be evaluated before it ran,
so the expensive search would happen every time. Only a macro sees the code
before it runs and can decide not to run part of it. The same goes for
`and`, `when`, `cond`, and anything else that controls *whether* or *how
often* code runs.

### The classic macro bug

Here is a natural first try at `or`:

```clojure
(defmacro my-or [a b]
  `(let [v ~a]
     (if v v ~b)))
(my-or nil 5)                              ;=> 5
(let [v 5] (my-or false v))                ;=> false
```

The second answer should be 5. Expand it to see why:
`(let [v 5] (let [v false] (if v v v)))`. The macro's own `v` hid yours.
This bug is called **variable capture**. The fix is to have the macro
invent a name that can't clash with anything, using `gensym`:

```clojure
(defmacro my-or2 [a b]
  (let [v (gensym)]
    `(let [~v ~a]
       (if ~v ~v ~b))))
(let [v 5] (my-or2 false v))               ;=> 5
```

Notice that `(gensym)` runs *while the macro expands*, outside the
template. Roux's real `or` in `prelude.roux` works this way. (Some
languages, such as Scheme, make macros "hygienic" so this can't happen.
Clojure and Roux leave it to you.)

### Exercises

These are about the language, not the puzzles:

1. Write `inc!`, so that `(inc! counter)` means `(swap! counter inc)`.
2. Write your own `my->` (thread-first) with `reduce`, then compare it with
   the one in `prelude.roux`.
3. Read `for` in `prelude.roux` and run
   `(macroexpand '(for [x [1 2] y [3 4]] [x y]))`. Every `for` is a nest of
   `mapcat`s.
4. When you notice yourself writing the same shape of code in several
   days, try writing a macro that writes it for you. Keep it in
   `days/lib.roux` and `(load "days/lib.roux")` from your day files.

## 12. Debugging

- **`check`** compares a value with what you expect, and prints the code
  along with ✓ or ✗. Put one under each function as you write it, using
  the puzzle's example. `roux run` and `roux test` count the failures.
- **`dbg`** prints an expression, where it is, and its value, then returns
  the value. You can wrap it around anything in the middle of a pipeline:
  `(->> xs (map parse) dbg (filter ok?))`.
- **`time`** prints how long an expression took.
- **`(doc name)`** shows the documentation for any function or macro.
- **Errors** show the line that failed and the calls that led there:

```
error: parse-int: "x" isn't an integer
  at days/day04.roux:2:3
    |   (map parse-int (split-lines input)))
    |   ^
  from days/day04.roux:5:3
    |   (->> (parse input)
    |   ^
```

- **The REPL** is the fastest way to explore. `(load "days/day04.roux")`
  defines everything in your file, then you can call pieces by hand.
  `(input 4)` returns your puzzle input, and `*1` is the last result.
