//! Command-line form of the gates for reports and parity-manifest recording. The gates themselves run under
//! `cargo test -p freehand-gates`; this binary keeps `--json`, `--out`, `--report` and `--record` available.

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let action = args.get(1).cloned().unwrap_or_else(|| "check".to_string());
    let root = freehand_gates::repo_root();
    match action.as_str() {
        "check" => {
            let outcome = freehand_gates::check::run(&root);
            for note in &outcome.notes {
                println!("note: {note}");
            }
            if outcome.problems.is_empty() {
                println!("freehand-gates check: ok (structure + upstream checks, NUL bytes, Markdown controls, README test count, web manifest + patch replay)");
            } else {
                eprintln!("problems:");
                for problem in &outcome.problems {
                    eprintln!("  {problem}");
                }
                eprintln!("{} problem(s)", outcome.problems.len());
                std::process::exit(1);
            }
        }
        "acceptance" => std::process::exit(freehand_gates::acceptance::run(&root, &args[2..])),
        "guard" => std::process::exit(freehand_gates::guard::run(&root, &args[2..])),
        other => {
            eprintln!(
                "unknown action: {other}\nusage: cargo run -p freehand-gates -- <check|acceptance|guard> [--strict] [--json] [--out FILE]"
            );
            std::process::exit(2);
        }
    }
}
