use crate::tracking;
use anyhow::{Context, Result};
use regex::Regex;
use std::process::{Command, Stdio};

/// Run a command and filter output to show only errors/warnings
pub fn run_err(command: &str, verbose: u8) -> Result<()> {
    let timer = tracking::TimedExecution::start();

    if verbose > 0 {
        eprintln!("Running: {}", command);
    }

    let output = if cfg!(target_os = "windows") {
        Command::new("cmd")
            .args(["/C", command])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
    } else {
        Command::new("sh")
            .args(["-c", command])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
    }
    .context("Failed to execute command")?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let raw = format!("{}\n{}", stdout, stderr);
    let filtered = filter_errors(&raw);
    let mut rtk = String::new();

    if filtered.is_empty() {
        if output.status.success() {
            rtk.push_str("✅ Command completed successfully (no errors)");
        } else {
            rtk.push_str(&format!(
                "❌ Command failed (exit code: {:?})\n",
                output.status.code()
            ));
            let lines: Vec<&str> = raw.lines().collect();
            for line in lines.iter().rev().take(10).rev() {
                rtk.push_str(&format!("  {}\n", line));
            }
        }
    } else {
        rtk.push_str(&filtered);
    }

    let exit_code = output
        .status
        .code()
        .unwrap_or(if output.status.success() { 0 } else { 1 });
    if let Some(hint) = crate::tee::tee_and_hint(&raw, "err", exit_code) {
        println!("{}\n{}", rtk, hint);
    } else {
        println!("{}", rtk);
    }
    timer.track(command, "rtk run-err", &raw, &rtk);
    Ok(())
}

/// Run tests and show only failures
pub fn run_test(command: &str, verbose: u8) -> Result<()> {
    let timer = tracking::TimedExecution::start();

    if verbose > 0 {
        eprintln!("Running tests: {}", command);
    }

    let output = if cfg!(target_os = "windows") {
        Command::new("cmd")
            .args(["/C", command])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
    } else {
        Command::new("sh")
            .args(["-c", command])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
    }
    .context("Failed to execute test command")?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let raw = format!("{}\n{}", stdout, stderr);

    let exit_code = output
        .status
        .code()
        .unwrap_or(if output.status.success() { 0 } else { 1 });
    let summary = extract_test_summary(&raw, command);
    if let Some(hint) = crate::tee::tee_and_hint(&raw, "test", exit_code) {
        println!("{}\n{}", summary, hint);
    } else {
        println!("{}", summary);
    }
    timer.track(command, "rtk run-test", &raw, &summary);
    Ok(())
}

fn filter_errors(output: &str) -> String {
    lazy_static::lazy_static! {
        static ref ERROR_PATTERNS: Vec<Regex> = vec![
            // Generic errors
            Regex::new(r"(?i)^.*error[\s:\[].*$").unwrap(),
            Regex::new(r"(?i)^.*\berr\b.*$").unwrap(),
            Regex::new(r"(?i)^.*warning[\s:\[].*$").unwrap(),
            Regex::new(r"(?i)^.*\bwarn\b.*$").unwrap(),
            Regex::new(r"(?i)^.*failed.*$").unwrap(),
            Regex::new(r"(?i)^.*failure.*$").unwrap(),
            Regex::new(r"(?i)^.*exception.*$").unwrap(),
            Regex::new(r"(?i)^.*panic.*$").unwrap(),
            // Rust specific
            Regex::new(r"^error\[E\d+\]:.*$").unwrap(),
            Regex::new(r"^\s*--> .*:\d+:\d+$").unwrap(),
            // Python
            Regex::new(r"^Traceback.*$").unwrap(),
            Regex::new(r#"^\s*File ".*", line \d+.*$"#).unwrap(),
            // JavaScript/TypeScript
            Regex::new(r"^\s*at .*:\d+:\d+.*$").unwrap(),
            // Go
            Regex::new(r"^.*\.go:\d+:.*$").unwrap(),
        ];
    }

    let mut result = Vec::new();
    let mut in_error_block = false;
    let mut blank_count = 0;

    for line in output.lines() {
        let is_error_line = ERROR_PATTERNS.iter().any(|p| p.is_match(line));

        if is_error_line {
            in_error_block = true;
            blank_count = 0;
            result.push(line.to_string());
        } else if in_error_block {
            if line.trim().is_empty() {
                blank_count += 1;
                if blank_count >= 2 {
                    in_error_block = false;
                } else {
                    result.push(line.to_string());
                }
            } else if line.starts_with(' ') || line.starts_with('\t') {
                // Continuation of error
                result.push(line.to_string());
                blank_count = 0;
            } else {
                in_error_block = false;
            }
        }
    }

    result.join("\n")
}

fn extract_test_summary(output: &str, command: &str) -> String {
    let mut result = Vec::new();
    let lines: Vec<&str> = output.lines().collect();

    // Detect test framework
    let is_cargo = command.contains("cargo test");
    let is_pytest = command.contains("pytest");
    let is_jest =
        command.contains("jest") || command.contains("npm test") || command.contains("yarn test");
    let is_go = command.contains("go test");

    // Collect failures
    let mut failures = Vec::new();
    let mut in_failure = false;
    let mut failure_lines = Vec::new();

    for line in lines.iter() {
        // Cargo test
        if is_cargo {
            if line.contains("test result:") {
                result.push(line.to_string());
            }
            if line.contains("FAILED") && !line.contains("test result") {
                failures.push(line.to_string());
            }
            if line.starts_with("failures:") {
                in_failure = true;
            }
            if in_failure && line.starts_with("    ") {
                failure_lines.push(line.to_string());
            }
        }

        // Pytest
        if is_pytest {
            if line.contains(" passed") || line.contains(" failed") || line.contains(" error") {
                result.push(line.to_string());
            }
            if line.contains("FAILED") {
                failures.push(line.to_string());
            }
        }

        // Jest
        if is_jest {
            if line.contains("Tests:") || line.contains("Test Suites:") {
                result.push(line.to_string());
            }
            if line.contains("✕") || line.contains("FAIL") {
                failures.push(line.to_string());
            }
        }

        // Go test
        if is_go {
            if line.starts_with("ok") || line.starts_with("FAIL") || line.starts_with("---") {
                result.push(line.to_string());
            }
            if line.contains("FAIL") {
                failures.push(line.to_string());
            }
        }
    }

    // Build output
    let mut output = String::new();

    if !failures.is_empty() {
        output.push_str("❌ FAILURES:\n");
        for f in failures.iter().take(10) {
            output.push_str(&format!("  {}\n", f));
        }
        if failures.len() > 10 {
            output.push_str(&format!("  ... +{} more failures\n", failures.len() - 10));
        }
        output.push('\n');
    }

    if !result.is_empty() {
        output.push_str("📊 SUMMARY:\n");
        for r in &result {
            output.push_str(&format!("  {}\n", r));
        }
    } else {
        // Fallback: show last few lines
        output.push_str("📊 OUTPUT (last 5 lines):\n");
        let start = lines.len().saturating_sub(5);
        for line in &lines[start..] {
            if !line.trim().is_empty() {
                output.push_str(&format!("  {}\n", line));
            }
        }
    }

    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_filter_errors() {
        let output = "info: compiling\nerror: something failed\n  at line 10\ninfo: done";
        let filtered = filter_errors(output);
        assert!(filtered.contains("error"));
        assert!(!filtered.contains("info"));
    }

    // ── filter_errors tests ──────────────────────────────────────────

    #[test]
    fn test_filter_errors_empty_input() {
        let filtered = filter_errors("");
        assert_eq!(filtered, "");
    }

    #[test]
    fn test_filter_errors_only_info_lines() {
        let input = "info: compiling crate v0.1.0\n\
                     Compiling rtk v0.22.2\n\
                     Finished dev [unoptimized + debuginfo] target(s) in 2.34s\n\
                     Running `target/debug/rtk`";
        let filtered = filter_errors(input);
        assert_eq!(filtered, "");
    }

    #[test]
    fn test_filter_errors_rust_compiler_error() {
        let input = "Compiling rtk v0.22.2\n\
                     error[E0308]: mismatched types\n\
                       --> src/main.rs:10:5\n\
                        |\n\
                     10 |     foo()\n\
                        |     ^^^^^ expected `i32`, found `()`\n\
                     \n\
                     \n\
                     info: aborting due to previous error";
        let filtered = filter_errors(input);
        assert!(
            filtered.contains("error[E0308]: mismatched types"),
            "Should capture Rust compiler error, got: {}",
            filtered
        );
    }

    #[test]
    fn test_filter_errors_location_arrow() {
        let input = "error[E0433]: failed to resolve\n\
                       --> src/main.rs:10:5\n\
                        |\n\
                     10 |     use foo::bar;\n\
                        |         ^^^ not found\n\
                     \n\
                     \n\
                     Done.";
        let filtered = filter_errors(input);
        assert!(
            filtered.contains("--> src/main.rs:10:5"),
            "Should capture location arrow, got: {}",
            filtered
        );
    }

    #[test]
    fn test_filter_errors_python_traceback() {
        let input = "Starting server...\n\
                     Traceback (most recent call last)\n\
                       File \"app.py\", line 10\n\
                         import nonexistent\n\
                     ModuleNotFoundError: No module named 'nonexistent'\n\
                     Done.";
        let filtered = filter_errors(input);
        assert!(
            filtered.contains("Traceback (most recent call last)"),
            "Should capture Python traceback header, got: {}",
            filtered
        );
        assert!(
            filtered.contains("File \"app.py\", line 10"),
            "Should capture Python file reference, got: {}",
            filtered
        );
    }

    #[test]
    fn test_filter_errors_js_stack_trace() {
        let input = "Server started on port 3000\n\
                     TypeError: Cannot read property 'foo' of undefined\n\
                       at Object.<anonymous> (file.js:10:5)\n\
                       at Module._compile (internal/modules/cjs/loader.js:999:30)\n\
                     Process exited.";
        let filtered = filter_errors(input);
        assert!(
            filtered.contains("at Object.<anonymous> (file.js:10:5)"),
            "Should capture JS stack trace frame, got: {}",
            filtered
        );
    }

    #[test]
    fn test_filter_errors_go_error() {
        let input = "# command-line-arguments\n\
                     main.go:15: undefined: foo\n\
                     main.go:22: cannot use x (type string) as type int\n\
                     Build complete.";
        let filtered = filter_errors(input);
        assert!(
            filtered.contains("main.go:15: undefined"),
            "Should capture Go error line, got: {}",
            filtered
        );
        assert!(
            filtered.contains("main.go:22: cannot use x"),
            "Should capture second Go error line, got: {}",
            filtered
        );
    }

    #[test]
    fn test_filter_errors_warnings_captured() {
        let input = "Compiling rtk v0.22.2\n\
                     warning: unused variable: `x`\n\
                       --> src/lib.rs:5:9\n\
                        |\n\
                     5  |     let x = 42;\n\
                        |         ^ help: consider prefixing with underscore: `_x`\n\
                     \n\
                     \n\
                     Finished dev target(s) in 1.5s";
        let filtered = filter_errors(input);
        assert!(
            filtered.contains("warning: unused variable"),
            "Should capture warning lines, got: {}",
            filtered
        );
    }

    #[test]
    fn test_filter_errors_block_ends_after_two_blanks() {
        // Use concat! to preserve exact whitespace without backslash-continuation stripping
        let input = concat!(
            "error: first problem\n",
            "  detail line 1\n",
            "  detail line 2\n",
            "\n",
            "\n",
            "this line should NOT be captured\n",
            "nor should this one",
        );
        let filtered = filter_errors(input);
        assert!(
            filtered.contains("error: first problem"),
            "Should capture the error line"
        );
        assert!(
            filtered.contains("detail line 1"),
            "Should capture indented continuation lines"
        );
        assert!(
            !filtered.contains("this line should NOT be captured"),
            "Should NOT capture lines after two blank lines, got: {}",
            filtered
        );
        assert!(
            !filtered.contains("nor should this one"),
            "Should NOT capture lines after block ended, got: {}",
            filtered
        );
    }

    #[test]
    fn test_filter_errors_mixed_success_and_errors() {
        let input = "Compiling foo v1.0.0\n\
                     Compiling bar v2.0.0\n\
                     warning: unused import\n\
                       --> src/lib.rs:1:5\n\
                     \n\
                     \n\
                     Compiling baz v3.0.0\n\
                     Finished dev target(s) in 5.0s\n\
                     Running `target/debug/app`\n\
                     error: connection refused\n\
                       at retry handler\n\
                     \n\
                     \n\
                     Application shutting down gracefully";
        let filtered = filter_errors(input);
        // Should capture the warning block
        assert!(
            filtered.contains("warning: unused import"),
            "Should capture warning"
        );
        assert!(
            filtered.contains("--> src/lib.rs:1:5"),
            "Should capture warning location"
        );
        // Should capture the error block
        assert!(
            filtered.contains("error: connection refused"),
            "Should capture error"
        );
        // Should NOT capture success lines
        assert!(
            !filtered.contains("Compiling foo"),
            "Should not capture success lines, got: {}",
            filtered
        );
        assert!(
            !filtered.contains("Finished dev"),
            "Should not capture success lines, got: {}",
            filtered
        );
        assert!(
            !filtered.contains("Application shutting down"),
            "Should not capture post-error-block lines, got: {}",
            filtered
        );
    }

    // ── extract_test_summary tests ───────────────────────────────────

    #[test]
    fn test_summary_cargo_test_all_passing() {
        let output = "running 5 tests\n\
                      test tests::test_a ... ok\n\
                      test tests::test_b ... ok\n\
                      test tests::test_c ... ok\n\
                      test tests::test_d ... ok\n\
                      test tests::test_e ... ok\n\
                      \n\
                      test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s";
        let summary = extract_test_summary(output, "cargo test");
        assert!(
            summary.contains("test result: ok. 5 passed"),
            "Should extract 'test result:' line, got: {}",
            summary
        );
        assert!(
            summary.contains("SUMMARY"),
            "Should show SUMMARY section, got: {}",
            summary
        );
        assert!(
            !summary.contains("FAILURES"),
            "Should NOT show FAILURES section for all-passing, got: {}",
            summary
        );
    }

    #[test]
    fn test_summary_cargo_test_with_failures() {
        let output = "running 3 tests\n\
                      test tests::test_a ... ok\n\
                      test tests::test_b ... FAILED\n\
                      test tests::test_c ... ok\n\
                      \n\
                      failures:\n\
                      \n\
                      ---- tests::test_b stdout ----\n\
                      thread 'tests::test_b' panicked at 'assertion failed'\n\
                      \n\
                      failures:\n\
                          tests::test_b\n\
                      \n\
                      test result: FAILED. 2 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s";
        let summary = extract_test_summary(output, "cargo test");
        assert!(
            summary.contains("FAILURES"),
            "Should show FAILURES section, got: {}",
            summary
        );
        assert!(
            summary.contains("test_b"),
            "Should list the failed test, got: {}",
            summary
        );
        assert!(
            summary.contains("test result: FAILED"),
            "Should include the test result line, got: {}",
            summary
        );
    }

    #[test]
    fn test_summary_pytest_output() {
        let output =
            "============================= test session starts ==============================\n\
                      collected 12 items\n\
                      \n\
                      tests/test_api.py ....F....... [100%]\n\
                      \n\
                      FAILED tests/test_api.py::test_login\n\
                      ================ 1 failed, 11 passed in 3.45s ================";
        let summary = extract_test_summary(output, "pytest");
        assert!(
            summary.contains("1 failed, 11 passed"),
            "Should extract pytest passed/failed line, got: {}",
            summary
        );
        assert!(
            summary.contains("FAILURES"),
            "Should show FAILURES section for pytest, got: {}",
            summary
        );
        assert!(
            summary.contains("test_login"),
            "Should list the failed pytest test, got: {}",
            summary
        );
    }

    #[test]
    fn test_summary_jest_output() {
        let output = "PASS src/utils.test.ts\n\
                      FAIL src/api.test.ts\n\
                        ✕ should handle errors (5 ms)\n\
                      \n\
                      Test Suites: 1 failed, 1 passed, 2 total\n\
                      Tests:       1 failed, 5 passed, 6 total\n\
                      Time:        2.34 s";
        let summary = extract_test_summary(output, "npm test");
        assert!(
            summary.contains("Test Suites:"),
            "Should extract Jest 'Test Suites:' line, got: {}",
            summary
        );
        assert!(
            summary.contains("Tests:"),
            "Should extract Jest 'Tests:' line, got: {}",
            summary
        );
        assert!(
            summary.contains("FAILURES"),
            "Should show FAILURES for failed Jest tests, got: {}",
            summary
        );
    }

    #[test]
    fn test_summary_go_test_output() {
        let output = "=== RUN   TestAdd\n\
                      --- PASS: TestAdd (0.00s)\n\
                      === RUN   TestSub\n\
                      --- FAIL: TestSub (0.00s)\n\
                          math_test.go:15: expected 3, got 5\n\
                      FAIL\n\
                      FAIL\tgithub.com/user/pkg\t0.005s";
        let summary = extract_test_summary(output, "go test ./...");
        assert!(
            summary.contains("FAIL"),
            "Should extract Go test FAIL line, got: {}",
            summary
        );
        assert!(
            summary.contains("FAILURES"),
            "Should show FAILURES section for Go test failures, got: {}",
            summary
        );
    }

    #[test]
    fn test_summary_unknown_command_fallback() {
        let output = "line 1\n\
                      line 2\n\
                      line 3\n\
                      line 4\n\
                      line 5\n\
                      line 6\n\
                      line 7\n\
                      line 8";
        let summary = extract_test_summary(output, "some-unknown-runner test");
        assert!(
            summary.contains("OUTPUT (last 5 lines)"),
            "Should fall back to last 5 lines for unknown command, got: {}",
            summary
        );
        assert!(
            summary.contains("line 8"),
            "Should include the last line, got: {}",
            summary
        );
        assert!(
            summary.contains("line 4"),
            "Should include the 5th-to-last line, got: {}",
            summary
        );
        assert!(
            !summary.contains("line 3"),
            "Should NOT include lines before last 5, got: {}",
            summary
        );
    }

    #[test]
    fn test_summary_empty_output() {
        let summary = extract_test_summary("", "cargo test");
        assert!(
            summary.contains("OUTPUT (last 5 lines)"),
            "Empty output should fall back to last-5-lines section, got: {}",
            summary
        );
        // Should not panic and should produce some output
        assert!(!summary.is_empty(), "Summary should not be empty");
    }
}
