use crate::tracking;
use anyhow::{Context, Result};
use lazy_static::lazy_static;
use regex::Regex;
use std::process::Command;

lazy_static! {
    static ref ENTERING_DIR: Regex =
        Regex::new(r"^make\[\d+\]: (Entering|Leaving) directory").unwrap();
    static ref COMPILE_LINE: Regex =
        Regex::new(r"^\s*(cc|gcc|g\+\+|clang|clang\+\+|c\+\+|ar |ld |ranlib |libtool )\s").unwrap();
    static ref ERROR_LINE: Regex = Regex::new(r"(?i)\berror[:\[]").unwrap();
    static ref WARNING_LINE: Regex = Regex::new(r"(?i)\bwarning[:\[]").unwrap();
    static ref NOTHING_TO_DO: Regex = Regex::new(r"Nothing to be done for").unwrap();
    static ref MAKE_TARGET: Regex = Regex::new(r"^make\[\d+\]: .+ is up to date").unwrap();
}

pub fn run(args: &[String], verbose: u8) -> Result<()> {
    let timer = tracking::TimedExecution::start();

    let mut cmd = Command::new("make");
    for arg in args {
        cmd.arg(arg);
    }

    if verbose > 0 {
        eprintln!("Running: make {}", args.join(" "));
    }

    let output = cmd.output().context("Failed to run make")?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let raw = format!("{}\n{}", stdout, stderr);

    let exit_code = output
        .status
        .code()
        .unwrap_or(if output.status.success() { 0 } else { 1 });
    let filtered = filter_make_output(&raw);

    if let Some(hint) = crate::tee::tee_and_hint(&raw, "make", exit_code) {
        println!("{}\n{}", filtered, hint);
    } else {
        println!("{}", filtered);
    }

    timer.track(
        &format!("make {}", args.join(" ")),
        &format!("rtk make {}", args.join(" ")),
        &raw,
        &filtered,
    );

    if !output.status.success() {
        std::process::exit(exit_code);
    }

    Ok(())
}

fn filter_make_output(output: &str) -> String {
    let mut errors: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut compile_count: usize = 0;
    let mut nothing_done = false;
    let mut final_target: Option<String> = None;
    let mut up_to_date: Vec<String> = Vec::new();

    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if ENTERING_DIR.is_match(trimmed) {
            continue;
        }

        if COMPILE_LINE.is_match(trimmed) {
            compile_count += 1;
            continue;
        }

        if ERROR_LINE.is_match(trimmed) {
            errors.push(trimmed.to_string());
            continue;
        }

        if WARNING_LINE.is_match(trimmed) {
            if warnings.len() < 5 {
                warnings.push(trimmed.to_string());
            } else if warnings.len() == 5 {
                warnings.push("...".to_string());
            }
            continue;
        }

        if NOTHING_TO_DO.is_match(trimmed) {
            nothing_done = true;
            continue;
        }

        if MAKE_TARGET.is_match(trimmed) {
            up_to_date.push(trimmed.to_string());
            continue;
        }

        // Keep linking/install lines as potential final target info
        if trimmed.contains("Linking") || trimmed.starts_with("install ") {
            final_target = Some(trimmed.to_string());
        }
    }

    let mut result = String::new();

    // Summary line
    let warning_count = if warnings.last().map(|s| s.as_str()) == Some("...") {
        warnings.len() - 1 // don't count the "..." sentinel
    } else {
        warnings.len()
    };

    if nothing_done && errors.is_empty() {
        result.push_str("make: Nothing to be done ✓");
        return result;
    }

    if !up_to_date.is_empty() && compile_count == 0 && errors.is_empty() {
        result.push_str(&format!(
            "make: {} target(s) up to date ✓",
            up_to_date.len()
        ));
        return result;
    }

    result.push_str(&format!("make: {} compilation steps", compile_count));
    if !errors.is_empty() {
        result.push_str(&format!(" | Errors: {}", errors.len()));
    }
    if warning_count > 0 {
        result.push_str(&format!(" | Warnings: {}", warning_count));
    }
    if let Some(ref target) = final_target {
        result.push_str(&format!(" | {}", target));
    }
    result.push('\n');

    // Show errors
    if !errors.is_empty() {
        result.push_str("\n❌ Errors:\n");
        for err in errors.iter().take(10) {
            result.push_str(&format!("  {}\n", err));
        }
        if errors.len() > 10 {
            result.push_str(&format!("  ... +{} more\n", errors.len() - 10));
        }
    }

    // Show warnings
    if !warnings.is_empty() {
        result.push_str("\n⚠ Warnings:\n");
        for warn in &warnings {
            if warn == "..." {
                result.push_str(&format!("  ... +more warnings truncated\n"));
            } else {
                result.push_str(&format!("  {}\n", warn));
            }
        }
    }

    result.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count_tokens(text: &str) -> usize {
        text.split_whitespace().count()
    }

    #[test]
    fn test_filter_make_nothing_to_do() {
        let output = "make: Nothing to be done for `all'.";
        let result = filter_make_output(output);
        assert!(result.contains("Nothing to be done"));
        assert!(result.contains("✓"));
    }

    #[test]
    fn test_filter_make_compilation() {
        let output = r#"make[1]: Entering directory '/home/user/project/src'
cc -c -o main.o main.c
cc -c -o utils.o utils.c
cc -c -o parser.o parser.c
gcc -c -o lexer.o lexer.c
g++ -c -o engine.o engine.cpp
clang -c -o render.o render.c
make[1]: Leaving directory '/home/user/project/src'
make[1]: Entering directory '/home/user/project/src'
cc -o myapp main.o utils.o parser.o lexer.o engine.o render.o
Linking myapp
make[1]: Leaving directory '/home/user/project/src'
"#;
        let result = filter_make_output(output);
        assert!(result.contains("7 compilation steps"));
        assert!(result.contains("Linking myapp"));
        assert!(!result.contains("Entering directory"));
        assert!(!result.contains("Leaving directory"));

        let input_tokens = count_tokens(output);
        let output_tokens = count_tokens(&result);
        let savings = 100.0 - (output_tokens as f64 / input_tokens as f64 * 100.0);
        assert!(
            savings >= 60.0,
            "Expected ≥60% savings, got {:.1}%",
            savings
        );
    }

    #[test]
    fn test_filter_make_with_errors() {
        let output = r#"cc -c -o main.o main.c
cc -c -o utils.o utils.c
main.c:42:5: error: use of undeclared identifier 'foo'
main.c:50:10: warning: unused variable 'x'
make[1]: Entering directory '/tmp/build'
make[1]: Leaving directory '/tmp/build'
"#;
        let result = filter_make_output(output);
        assert!(result.contains("Errors: 1"));
        assert!(result.contains("Warnings: 1"));
        assert!(result.contains("undeclared identifier"));
        assert!(result.contains("unused variable"));
    }

    #[test]
    fn test_filter_make_up_to_date() {
        let output = "make[1]: 'mylib.a' is up to date";
        let result = filter_make_output(output);
        assert!(result.contains("up to date"));
        assert!(result.contains("✓"));
    }

    #[test]
    fn test_filter_make_empty() {
        let result = filter_make_output("");
        assert!(result.contains("0 compilation steps"));
    }

    #[test]
    fn test_filter_make_large_build_savings() {
        let mut output = String::new();
        for i in 0..50 {
            output.push_str(&format!(
                "make[1]: Entering directory '/home/user/project/src'\n"
            ));
            output.push_str(&format!("cc -c -o file{}.o file{}.c\n", i, i));
            output.push_str(&format!(
                "make[1]: Leaving directory '/home/user/project/src'\n"
            ));
        }
        output.push_str("Linking myapp\n");

        let result = filter_make_output(&output);
        let input_tokens = count_tokens(&output);
        let output_tokens = count_tokens(&result);
        let savings = 100.0 - (output_tokens as f64 / input_tokens as f64 * 100.0);
        assert!(
            savings >= 80.0,
            "Large build expected ≥80% savings, got {:.1}%",
            savings
        );
    }
}
