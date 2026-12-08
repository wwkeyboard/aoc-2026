//! Runs every `tests/roux/*.roux` file. Each file is a list of `check` forms;
//! the test fails if any check fails or the file raises an error.

use roux::Interp;

fn run_file(path: &str) -> Result<(), String> {
    // Some tests recurse deeply, so run on the same big stack `roux` uses.
    let path = path.to_string();
    roux::with_big_stack(move || {
        let interp = Interp::new();
        interp.quiet_checks.set(true);
        match interp.load_file(&path) {
            Err(e) => Err(format!("{path}:\n{}", e.report())),
            Ok(_) if interp.checks_failed.get() > 0 => Err(format!(
                "{path}: {} of {} checks failed (see output above)",
                interp.checks_failed.get(),
                interp.checks_failed.get() + interp.checks_passed.get()
            )),
            Ok(_) if interp.checks_passed.get() == 0 => Err(format!("{path}: no checks ran")),
            Ok(_) => Ok(()),
        }
    })
}

macro_rules! roux_file_tests {
    ($($name:ident),* $(,)?) => {
        $(
            #[test]
            fn $name() {
                let path = concat!("tests/roux/", stringify!($name), ".roux");
                if let Err(msg) = run_file(path) {
                    panic!("\n{msg}\n");
                }
            }
        )*
    };
}

roux_file_tests!(numbers, collections, sequences, strings, macros, aoc);
