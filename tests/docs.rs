//! Keeps the documentation honest: runs the ```clojure blocks in
//! docs/guide.md and README.md.
//!
//! Inside a block, `expr ;=> value` means "expr evaluates to value". The code
//! before each `;=>` is evaluated in one interpreter (so earlier `def`s stay
//! visible), and its last value must equal `value` read as data. Blocks
//! marked ```clj instead of ```clojure are illustrations and are not run.

use roux::{Interp, Value, pr_str};

/// The runnable code blocks of a markdown file, with the line each starts on.
fn clojure_blocks(md: &str) -> Vec<(usize, Vec<&str>)> {
    let mut blocks = Vec::new();
    let mut current: Option<(usize, Vec<&str>)> = None;
    for (i, line) in md.lines().enumerate() {
        match &mut current {
            None if line.trim_end() == "```clojure" => current = Some((i + 2, Vec::new())),
            None => {}
            Some(_) if line.trim_end() == "```" => blocks.push(current.take().unwrap()),
            Some((_, lines)) => lines.push(line),
        }
    }
    blocks
}

fn run_markdown(path: &str) -> (usize, Vec<String>) {
    let md = std::fs::read_to_string(path).unwrap();
    let interp = Interp::new();
    interp.quiet_checks.set(true);
    let mut examples = 0;
    let mut failures = Vec::new();

    for (first_line, lines) in clojure_blocks(&md) {
        let mut pending = String::new();
        for (offset, line) in lines.iter().enumerate() {
            let line_no = first_line + offset;
            let Some((code, expected)) = line.split_once(";=>") else {
                pending.push_str(line);
                pending.push('\n');
                continue;
            };
            pending.push_str(code);
            let got = interp.eval_str(&pending, path);
            pending.clear();
            examples += 1;
            let want = interp.eval_str(&format!("(quote {})", expected.trim()), path);
            match (got, want) {
                (Ok(got), Ok(want)) if got == want => {}
                (Ok(got), Ok(want)) => failures.push(format!(
                    "{path}:{line_no}: expected {}, got {}",
                    pr_str(&want),
                    pr_str(&got)
                )),
                (Err(e), _) => failures.push(format!("{path}:{line_no}: {}", e.report())),
                (_, Err(e)) => failures.push(format!(
                    "{path}:{line_no}: can't read the expected value: {}",
                    e.report()
                )),
            }
        }
        if !pending.trim().is_empty()
            && let Err(e) = interp.eval_str(&pending, path)
        {
            failures.push(format!(
                "{path}: block at line {first_line}: {}",
                e.report()
            ));
        }
    }
    if interp.checks_failed.get() > 0 {
        failures.push(format!(
            "{path}: {} check(s) failed",
            interp.checks_failed.get()
        ));
    }
    (examples, failures)
}

fn assert_docs_run(path: &'static str, min_examples: usize) {
    let (examples, failures) = roux::with_big_stack(move || run_markdown(path));
    assert!(
        failures.is_empty(),
        "\n{} example(s) in {path} are wrong:\n\n{}\n",
        failures.len(),
        failures.join("\n\n")
    );
    assert!(
        examples >= min_examples,
        "only {examples} `;=>` examples found in {path}; did the format change?"
    );
}

#[test]
fn guide_examples_are_correct() {
    assert_docs_run("docs/guide.md", 80);
}

#[test]
fn readme_example_runs() {
    assert_docs_run("README.md", 0);
}

#[test]
fn values_compare_as_data() {
    // The comparison above relies on lists and vectors with the same items
    // being equal, as they are in Clojure.
    let interp = Interp::new();
    let list = interp.eval_str("'(1 2)", "<test>").unwrap();
    let vector = interp.eval_str("[1 2]", "<test>").unwrap();
    assert_eq!(list, vector);
    assert_ne!(list, Value::Nil);
}
