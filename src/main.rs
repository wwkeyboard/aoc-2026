//! The `roux` command.

use std::io::IsTerminal;
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use roux::value::Sym;
use roux::{Interp, Value, display_str, pr_str, with_big_stack};

const USAGE: &str = "\
roux: a small Lisp for Advent of Code

usage:
  roux run <day>          run days/dayNN.roux: its checks, then part1 and part2 on inputs/dayNN.txt
  roux run <file.roux>    run any .roux file the same way
  roux new <day>          create days/dayNN.roux from a template
  roux test [files...]    run the checks in .roux files (default: every file in days/)
  roux repl [file.roux]   start a REPL, optionally loading a file first
  roux docs               print the reference for every built-in function and macro
  roux <file.roux>        run a file
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    with_big_stack(move || {
        let args: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        match args.as_slice() {
            ["run", target] => run(target),
            ["new", day] => new_day(day),
            ["test", files @ ..] => test(files),
            ["repl"] => repl(None),
            ["repl", file] => repl(Some(file)),
            ["docs"] => docs(),
            [file] if file.ends_with(".roux") => run(file),
            _ => {
                eprint!("{USAGE}");
                ExitCode::from(2)
            }
        }
    })
}

fn color(code: &str, text: &str) -> String {
    if std::io::stdout().is_terminal() {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

fn report_error(e: &roux::Error) {
    let report = e.report();
    let (first, rest) = report.split_once('\n').unwrap_or((&report, ""));
    eprintln!("{}", color("31", first));
    if !rest.is_empty() {
        eprintln!("{rest}");
    }
}

fn parse_day(s: &str) -> Option<u32> {
    s.parse::<u32>().ok().filter(|d| (1..=25).contains(d))
}

/// The day number in a file name like days/day07.roux.
fn day_from_path(path: &str) -> Option<u32> {
    let name = Path::new(path).file_stem()?.to_str()?;
    let digits: String = name
        .strip_prefix("day")?
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    parse_day(&digits)
}

fn format_ms(ms: f64) -> String {
    if ms < 1.0 {
        format!("{:.3} ms", ms)
    } else if ms < 1000.0 {
        format!("{:.1} ms", ms)
    } else {
        format!("{:.2} s", ms / 1000.0)
    }
}

fn run(target: &str) -> ExitCode {
    let (path, day) = match parse_day(target) {
        Some(d) => (format!("days/day{d:02}.roux"), Some(d)),
        None => (target.to_string(), day_from_path(target)),
    };
    if !Path::new(&path).exists() {
        eprintln!(
            "{} doesn't exist yet. Create it with: roux new {}",
            path,
            day.unwrap_or(0)
        );
        return ExitCode::FAILURE;
    }
    println!("{}", color("1", &format!("── {path} ──")));
    let interp = Interp::new();
    if let Err(e) = interp.load_file(&path) {
        report_error(&e);
        return ExitCode::FAILURE;
    }
    let failed = interp.checks_failed.get();

    let parts: Vec<(&str, Value)> = ["part1", "part2"]
        .into_iter()
        .filter_map(|name| interp.get_global(Sym::new(name)).map(|f| (name, f)))
        .collect();
    if let (Some(day), false) = (day, parts.is_empty()) {
        let input_path = format!("inputs/day{day:02}.txt");
        match std::fs::read_to_string(&input_path) {
            Err(_) => println!(
                "{}",
                color(
                    "2",
                    &format!(
                        "(no puzzle input yet: save it as {input_path} to run part1 and part2)"
                    )
                )
            ),
            Ok(text) => {
                let input = Value::str(text.trim_end_matches(['\n', '\r']));
                for (name, f) in parts {
                    let start = Instant::now();
                    match interp.apply(&f, roux::value::Args::from_elem(input.clone(), 1)) {
                        Ok(v) => {
                            let ms = start.elapsed().as_secs_f64() * 1000.0;
                            let shown = match &v {
                                Value::Str(_) => display_str(&v),
                                _ => pr_str(&v),
                            };
                            println!(
                                "{} {}  {}",
                                color("1", &format!("{}:", name.replace("part", "part "))),
                                color("1;32", &shown),
                                color("2", &format!("({})", format_ms(ms)))
                            );
                        }
                        Err(e) => {
                            eprintln!("{} failed:", name);
                            report_error(&e);
                            return ExitCode::FAILURE;
                        }
                    }
                }
            }
        }
    }
    if failed > 0 {
        println!("{}", color("31", &format!("{failed} check(s) failed")));
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn new_day(day: &str) -> ExitCode {
    let Some(d) = parse_day(day) else {
        eprintln!("roux new: expected a day number, like `roux new 9`");
        return ExitCode::from(2);
    };
    let path = format!("days/day{d:02}.roux");
    if Path::new(&path).exists() {
        eprintln!("{path} already exists; not overwriting it");
        return ExitCode::FAILURE;
    }
    let template = format!(
        r#";; Advent of Code 2026, day {d}
;; https://adventofcode.com/2026/day/{d}
;;
;; roux run {d}    runs the checks below, then part1 and part2 on inputs/day{d:02}.txt

(def example "paste the example here")

(defn part1 [input]
  nil)

(defn part2 [input]
  nil)

;; (check (part1 example) ...)
;; (check (part2 example) ...)
"#
    );
    if let Err(e) = std::fs::create_dir_all("days").and_then(|_| std::fs::write(&path, template)) {
        eprintln!("couldn't write {path}: {e}");
        return ExitCode::FAILURE;
    }
    println!("created {path}");
    if !Path::new(&format!("inputs/day{d:02}.txt")).exists() {
        println!("save your puzzle input as inputs/day{d:02}.txt");
    }
    ExitCode::SUCCESS
}

fn test(files: &[&str]) -> ExitCode {
    let mut paths: Vec<String> = files.iter().map(|s| s.to_string()).collect();
    if paths.is_empty() {
        let mut found: Vec<String> = std::fs::read_dir("days")
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.path().to_string_lossy().to_string())
                    .filter(|p| p.ends_with(".roux"))
                    .collect()
            })
            .unwrap_or_default();
        found.sort();
        paths = found;
    }
    if paths.is_empty() {
        eprintln!("no .roux files to test");
        return ExitCode::FAILURE;
    }
    let (mut passed, mut failed, mut errors) = (0, 0, 0);
    for path in &paths {
        let interp = Interp::new();
        interp.quiet_checks.set(true);
        let result = interp.load_file(path);
        passed += interp.checks_passed.get();
        failed += interp.checks_failed.get();
        match result {
            Ok(_) => println!(
                "{} {path}: {} passed, {} failed",
                if interp.checks_failed.get() == 0 {
                    color("32", "✓")
                } else {
                    color("31", "✗")
                },
                interp.checks_passed.get(),
                interp.checks_failed.get()
            ),
            Err(e) => {
                errors += 1;
                println!("{} {path}", color("31", "✗"));
                report_error(&e);
            }
        }
    }
    println!("{passed} passed, {failed} failed, {errors} file(s) with errors");
    if failed > 0 || errors > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn repl(file: Option<&str>) -> ExitCode {
    let interp = Interp::new();
    if let Some(path) = file {
        match interp.load_file(path) {
            Ok(_) => println!("loaded {path}"),
            Err(e) => report_error(&e),
        }
    }
    println!(
        "Roux REPL. Try (doc map), (macroexpand '(when x y)), or (load \"days/day01.roux\"). Ctrl-D quits."
    );
    let mut rl = match rustyline::DefaultEditor::new() {
        Ok(rl) => rl,
        Err(e) => {
            eprintln!("couldn't start the line editor: {e}");
            return ExitCode::FAILURE;
        }
    };
    let history = std::env::var("HOME")
        .map(|h| format!("{h}/.roux_history"))
        .ok();
    if let Some(h) = &history {
        let _ = rl.load_history(h);
    }
    let mut buffer = String::new();
    loop {
        let prompt = if buffer.is_empty() {
            "roux=> "
        } else {
            "   ..> "
        };
        let line = match rl.readline(prompt) {
            Ok(line) => line,
            Err(rustyline::error::ReadlineError::Interrupted) => {
                buffer.clear();
                continue;
            }
            Err(_) => break,
        };
        buffer.push_str(&line);
        buffer.push('\n');
        let id = roux::value::register_file("<repl>", &buffer);
        let forms = match roux::reader::read_all(&buffer, id) {
            Ok(forms) => forms,
            Err(e) if e.is_incomplete() => continue,
            Err(e) => {
                report_error(&e);
                buffer.clear();
                continue;
            }
        };
        let _ = rl.add_history_entry(buffer.trim_end());
        buffer.clear();
        for form in forms {
            match interp.eval_top(&form) {
                Ok(v) => {
                    println!("{}", pr_str(&v));
                    interp.set_global(Sym::new("*1"), v);
                }
                Err(e) => report_error(&e),
            }
        }
    }
    if let Some(h) = &history {
        let _ = rl.save_history(h);
    }
    ExitCode::SUCCESS
}

fn docs() -> ExitCode {
    let interp = Interp::new();
    let mut names: Vec<(String, Sym)> = interp
        .global_names()
        .into_iter()
        .map(|s| (s.name().to_string(), s))
        .filter(|(n, _)| !n.ends_with('*') && n != "*1")
        .collect();
    names.sort_by(|a, b| a.0.cmp(&b.0));
    println!("# Roux reference\n");
    println!(
        "Every built-in function and macro. Generated by `roux docs`; in the REPL, `(doc name)` shows the same text.\n"
    );
    for (name, s) in names {
        let Some(doc) = interp.doc(s) else { continue };
        let is_macro = matches!(interp.get_global(s), Some(Value::Macro(_)));
        let mut lines = doc.lines();
        let first = lines.next().unwrap_or("");
        let (signature, rest): (String, Vec<&str>) = if first.starts_with('(') {
            (first.to_string(), lines.collect())
        } else {
            (
                format!("({name} ...)"),
                std::iter::once(first).chain(lines).collect(),
            )
        };
        println!("### `{name}`{}\n", if is_macro { " (macro)" } else { "" });
        println!("`{signature}`\n");
        let text: Vec<String> = rest
            .iter()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        if !text.is_empty() {
            println!("{}\n", text.join(" "));
        }
    }
    ExitCode::SUCCESS
}
