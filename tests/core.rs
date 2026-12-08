//! Core language tests: reader, printer, special forms, macros, errors.
//!
//! Each case evaluates a snippet of Roux in a fresh interpreter and compares
//! the printed (`pr-str`) result of the last form.

use roux::Interp;

fn run(src: &str) -> String {
    let interp = Interp::new();
    match interp.eval_str(src, "<test>") {
        Ok(v) => roux::pr_str(&v),
        Err(e) => format!("ERROR: {}", e.message()),
    }
}

fn check_all(cases: &[(&str, &str)]) {
    let mut failures = Vec::new();
    for (src, expected) in cases {
        let got = run(src);
        if got != *expected {
            failures.push(format!(
                "  {src}\n    expected: {expected}\n    got:      {got}"
            ));
        }
    }
    assert!(failures.is_empty(), "\n{}\n", failures.join("\n"));
}

fn check_errors(cases: &[(&str, &str)]) {
    let mut failures = Vec::new();
    for (src, fragment) in cases {
        let got = run(src);
        if !got.starts_with("ERROR:") || !got.contains(fragment) {
            failures.push(format!(
                "  {src}\n    expected error containing: {fragment}\n    got: {got}"
            ));
        }
    }
    assert!(failures.is_empty(), "\n{}\n", failures.join("\n"));
}

#[test]
fn reader_and_printer_round_trip() {
    check_all(&[
        ("42", "42"),
        ("-7", "-7"),
        ("3.5", "3.5"),
        ("2.0", "2.0"),
        (r#""hi\n""#, r#""hi\n""#),
        (":north", ":north"),
        ("nil", "nil"),
        ("true", "true"),
        ("false", "false"),
        ("'(a b c)", "(a b c)"),
        ("[1 2 3]", "[1 2 3]"),
        ("[1, 2, 3]", "[1 2 3]"),
        ("{:b 2 :a 1}", "{:a 1, :b 2}"),
        ("#{3 1 2}", "#{1 2 3}"),
        ("; a comment\n 5", "5"),
        ("#_ 1 2", "2"),
        ("''a", "(quote a)"),
        (
            "'`(a ~b ~@c)",
            "(quasiquote (a (unquote b) (unquote-splicing c)))",
        ),
        ("'@a", "(deref a)"),
        (r#"#"\d+""#, r#"#"\d+""#),
        ("'[a-b c? d! ->> <=]", "[a-b c? d! ->> <=]"),
    ]);
}

#[test]
fn reader_errors() {
    check_errors(&[
        ("(1 2", "end of input"),
        (")", "unexpected )"),
        ("{1}", "even number"),
        (r#""abc"#, "end of input"),
        ("99999999999999999999", "too large"),
    ]);
}

#[test]
fn special_forms() {
    check_all(&[
        ("(+ 1 2)", "3"),
        ("(if true 1 2)", "1"),
        ("(if nil 1 2)", "2"),
        ("(if false 1)", "nil"),
        ("(if 0 :t :f)", ":t"),
        ("(do 1 2 3)", "3"),
        ("(def x 10) x", "10"),
        ("(def x \"the doc\" 5) x", "5"),
        ("(let [a 1 b (+ a 1)] (* a b))", "2"),
        ("((fn [x] (* x 2)) 21)", "42"),
        ("(def add (fn [n] (fn [x] (+ x n)))) ((add 5) 10)", "15"),
        ("((fn [a & more] more) 1 2 3)", "[2 3]"),
        ("((fn [a & more] more) 1)", "nil"),
        (
            "(def f (fn ([x] x) ([x y] (+ x y)))) [(f 1) (f 1 2)]",
            "[1 3]",
        ),
        (
            "((fn fact [n] (if (= n 0) 1 (* n (fact (- n 1))))) 5)",
            "120",
        ),
        ("[1 (+ 1 1) {:a (+ 1 2)} #{(+ 2 2)}]", "[1 2 {:a 3} #{4}]"),
    ]);
}

#[test]
fn destructuring() {
    check_all(&[
        ("(let [[a b & r] [1 2 3 4]] [a b r])", "[1 2 [3 4]]"),
        ("(let [[a [b c]] [1 [2 3]]] (+ a b c))", "6"),
        ("(let [[a b] [1]] [a b])", "[1 nil]"),
        ("(let [[_ b] [1 2]] b)", "2"),
        ("(let [[a :as all] [1 2]] [a all])", "[1 [1 2]]"),
        ("(let [{:keys [a b]} {:a 1 :b 2}] (+ a b))", "3"),
        ("(let [{:keys [a] :or {a 5}} {}] a)", "5"),
        ("(let [{x :x y :y} {:x 1 :y 2}] [x y])", "[1 2]"),
        ("((fn [[r c]] (* r c)) [3 4])", "12"),
        ("(let [[a b] \"xy\"] [a b])", r#"["x" "y"]"#),
    ]);
}

#[test]
fn loops_and_tail_calls() {
    check_all(&[
        (
            "(loop [i 0 acc 0] (if (< i 5) (recur (+ i 1) (+ acc i)) acc))",
            "10",
        ),
        (
            "((fn [n acc] (if (= n 0) acc (recur (- n 1) (+ acc n)))) 100 0)",
            "5050",
        ),
        // A million self-calls in tail position must not grow the stack.
        (
            "(def down (fn [n] (if (= n 0) :done (down (- n 1))))) (down 1000000)",
            ":done",
        ),
        (
            "(loop [i 0] (if (< i 1000000) (recur (+ i 1)) i))",
            "1000000",
        ),
    ]);
}

#[test]
fn quasiquote_and_macros() {
    check_all(&[
        ("(def b 2) `(a ~b ~@[3 4])", "(a 2 3 4)"),
        ("`[1 ~(+ 1 1)]", "[1 2]"),
        ("`{:k ~(+ 1 1)}", "{:k 2}"),
        (
            "(defmacro unless [t & body] `(if ~t nil (do ~@body))) (unless false 1 2)",
            "2",
        ),
        (
            "(defmacro m [x] `(+ ~x 1)) (macroexpand-1 '(m 5))",
            "(+ 5 1)",
        ),
        ("(defmacro m [x] `(+ ~x 1)) (m 5)", "6"),
        // Macros can call ordinary functions while expanding.
        (
            "(def twice (fn [f] (list 'do f f))) (defmacro tw [f] (twice f)) (def a (atom 0)) (tw (swap! a + 1)) @a",
            "2",
        ),
        ("(symbol? (gensym))", "true"),
    ]);
}

#[test]
fn callable_values() {
    check_all(&[
        ("(:a {:a 1})", "1"),
        ("(:z {:a 1} :none)", ":none"),
        ("({:a 1} :a)", "1"),
        ("(#{1 2} 2)", "2"),
        ("(#{1 2} 3)", "nil"),
        ("([10 20] 1)", "20"),
        ("(#(+ % 1) 2)", "3"),
        ("(#(* %1 %2) 3 4)", "12"),
        ("(#(count %&) 1 2 3)", "3"),
    ]);
}

#[test]
fn atoms_and_exceptions() {
    check_all(&[
        ("(def a (atom 0)) (swap! a + 1) (swap! a + 10) @a", "11"),
        ("(def a (atom 0)) (reset! a 7) (deref a)", "7"),
        (
            r#"(try (throw "boom") (catch e (str "caught " e)))"#,
            r#""caught boom""#,
        ),
        ("(try (+ 1 :a) (catch e :caught))", ":caught"),
        ("(try 1 (catch e 2))", "1"),
        ("(try (throw {:code 7}) (catch e (:code e)))", "7"),
    ]);
}

#[test]
fn runtime_errors() {
    check_errors(&[
        ("foo", "`foo` is not defined"),
        ("(1 2)", "not a function"),
        ("((fn [x] x))", "wrong number of arguments"),
        ("(+ 1 :a)", "expected a number"),
        ("(* 9223372036854775807 2)", "integer overflow"),
        ("(throw \"custom\")", "custom"),
        ("(str/split \"a b\" \" \")", "no namespaces"),
        ("(cuont [1])", "did you mean `count`"),
        ("(len [1])", "use `count`"),
    ]);
}

#[test]
fn errors_report_line_and_column() {
    let interp = Interp::new();
    let err = interp
        .eval_str("(def f (fn [x]\n  (+ x :oops)))\n(f 1)", "demo.roux")
        .unwrap_err();
    let report = err.report();
    assert!(report.contains("demo.roux:2:3"), "report was:\n{report}");
    assert!(
        report.contains("(+ x :oops)"),
        "report should quote the source line:\n{report}"
    );
}
