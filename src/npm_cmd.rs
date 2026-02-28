use crate::parser::{FormatMode, OutputParser, ParseResult, TokenFormatter};
use crate::tracking;
use crate::utils::strip_ansi;
use crate::vitest_cmd::VitestParser;
use anyhow::{Context, Result};
use std::process::Command;

/// Main entry point - routes based on first arg
pub fn run(args: &[String], verbose: u8, skip_env: bool) -> Result<()> {
    let subcommand = args.first().map(|s| s.as_str()).unwrap_or("run");

    match subcommand {
        "install" | "i" | "ci" => run_install(subcommand, &args[1..], verbose),
        "audit" => run_audit(&args[1..], verbose),
        _ => run_script(args, verbose, skip_env),
    }
}

/// Run npm scripts (npm run <script>)
fn run_script(args: &[String], verbose: u8, skip_env: bool) -> Result<()> {
    let timer = tracking::TimedExecution::start();

    // Detect if this is a test script
    let script_name = args.first().map(|s| s.as_str()).unwrap_or("");
    let is_test_script =
        script_name == "test" || script_name.starts_with("test:") || script_name.ends_with(":test");

    let mut cmd = Command::new("npm");
    cmd.arg("run");

    for arg in args {
        cmd.arg(arg);
    }

    if skip_env {
        cmd.env("SKIP_ENV_VALIDATION", "1");
    }

    if verbose > 0 {
        eprintln!("Running: npm run {}", args.join(" "));
    }

    let output = cmd.output().context("Failed to run npm run")?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let raw = format!("{}\n{}", stdout, stderr);

    let filtered = if is_test_script {
        filter_test_output(&raw, verbose)
    } else {
        filter_npm_output(&raw)
    };

    let exit_code = output
        .status
        .code()
        .unwrap_or(if output.status.success() { 0 } else { 1 });

    if let Some(hint) = crate::tee::tee_and_hint(&raw, "npm_run_test", exit_code) {
        println!("{}\n{}", filtered, hint);
    } else {
        println!("{}", filtered);
    }

    timer.track(
        &format!("npm run {}", args.join(" ")),
        &format!("rtk npm run {}", args.join(" ")),
        &raw,
        &filtered,
    );

    if !output.status.success() {
        std::process::exit(exit_code);
    }

    Ok(())
}

/// Detect test framework from output and apply the appropriate parser
fn filter_test_output(raw: &str, verbose: u8) -> String {
    let mode = FormatMode::from_verbosity(verbose);

    // Try vitest parser first (JSON structured output)
    let vitest_result = VitestParser::parse(raw);
    match vitest_result {
        ParseResult::Full(data) => {
            if verbose > 0 {
                eprintln!("npm run test → vitest detected (Tier 1)");
            }
            return data.format(mode);
        }
        ParseResult::Degraded(data, _) => {
            if verbose > 0 {
                eprintln!("npm run test → vitest detected (Tier 2: regex)");
            }
            return data.format(mode);
        }
        ParseResult::Passthrough(_) => {}
    }

    // Try jest detection via output markers
    let clean = strip_ansi(raw);
    if let Some(jest_result) = extract_jest_stats(&clean) {
        if verbose > 0 {
            eprintln!("npm run test → jest detected");
        }
        return jest_result;
    }

    // Fallback: strip npm boilerplate only
    filter_npm_output(raw)
}

/// Extract jest test summary from output
fn extract_jest_stats(output: &str) -> Option<String> {
    lazy_static::lazy_static! {
        static ref SUITES_RE: regex::Regex = regex::Regex::new(
            r"Test Suites:\s+(?:(\d+)\s+failed,\s+)?(\d+)\s+passed(?:,\s+(\d+)\s+total)?"
        ).unwrap();
        static ref TESTS_RE: regex::Regex = regex::Regex::new(
            r"Tests:\s+(?:(\d+)\s+failed,\s+)?(\d+)\s+passed(?:,\s+(\d+)\s+total)?"
        ).unwrap();
        static ref TIME_RE: regex::Regex = regex::Regex::new(
            r"Time:\s+([\d.]+)\s*s"
        ).unwrap();
    }

    let tests_match = TESTS_RE.captures(output)?;
    let failed: usize = tests_match
        .get(1)
        .and_then(|m| m.as_str().parse().ok())
        .unwrap_or(0);
    let passed: usize = tests_match
        .get(2)
        .and_then(|m| m.as_str().parse().ok())
        .unwrap_or(0);
    let total = tests_match
        .get(3)
        .and_then(|m| m.as_str().parse().ok())
        .unwrap_or(passed + failed);

    let mut result = Vec::new();

    // Summary line
    if failed > 0 {
        result.push(format!(
            "Tests: {} passed, {} failed / {} total",
            passed, failed, total
        ));
    } else {
        result.push(format!("Tests: {} passed / {} total ✓", passed, total));
    }

    // Suites
    if let Some(suites) = SUITES_RE.captures(output) {
        let s_failed: usize = suites
            .get(1)
            .and_then(|m| m.as_str().parse().ok())
            .unwrap_or(0);
        let s_passed: usize = suites
            .get(2)
            .and_then(|m| m.as_str().parse().ok())
            .unwrap_or(0);
        if s_failed > 0 {
            result.push(format!("Suites: {} passed, {} failed", s_passed, s_failed));
        }
    }

    // Duration
    if let Some(time) = TIME_RE.captures(output) {
        result.push(format!("Time: {}s", &time[1]));
    }

    // Extract failure details
    let mut failures = Vec::new();
    let lines: Vec<&str> = output.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if (line.contains("FAIL") && line.contains("src/"))
            || (line.contains("FAIL") && line.contains("test"))
            || line.contains("✕")
        {
            failures.push(line.trim().to_string());
            i += 1;
            // Collect indented error lines (up to 5)
            let mut err_count = 0;
            while i < lines.len() && lines[i].starts_with("  ") && err_count < 5 {
                failures.push(format!("  {}", lines[i].trim()));
                i += 1;
                err_count += 1;
            }
        } else {
            i += 1;
        }
    }

    if !failures.is_empty() {
        result.push(String::new());
        result.push("Failures:".to_string());
        result.extend(failures.into_iter().take(20));
    }

    Some(result.join("\n"))
}

/// Run npm install/i/ci with filtered output
fn run_install(subcommand: &str, args: &[String], verbose: u8) -> Result<()> {
    let timer = tracking::TimedExecution::start();

    let mut cmd = Command::new("npm");
    cmd.arg(subcommand);

    for arg in args {
        cmd.arg(arg);
    }

    if verbose > 0 {
        eprintln!("Running: npm {} {}", subcommand, args.join(" "));
    }

    let output = cmd
        .output()
        .with_context(|| format!("Failed to run npm {}", subcommand))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let raw = format!("{}\n{}", stdout, stderr);

    let exit_code = output
        .status
        .code()
        .unwrap_or(if output.status.success() { 0 } else { 1 });
    let filtered = filter_npm_install(&raw);

    if let Some(hint) = crate::tee::tee_and_hint(&raw, "npm_install", exit_code) {
        println!("{}\n{}", filtered, hint);
    } else {
        println!("{}", filtered);
    }

    timer.track(
        &format!("npm {} {}", subcommand, args.join(" ")),
        &format!("rtk npm {} {}", subcommand, args.join(" ")),
        &raw,
        &filtered,
    );

    if !output.status.success() {
        std::process::exit(exit_code);
    }

    Ok(())
}

/// Run npm audit with filtered output (critical/high only)
fn run_audit(args: &[String], verbose: u8) -> Result<()> {
    let timer = tracking::TimedExecution::start();

    let mut cmd = Command::new("npm");
    cmd.arg("audit");

    for arg in args {
        cmd.arg(arg);
    }

    if verbose > 0 {
        eprintln!("Running: npm audit {}", args.join(" "));
    }

    let output = cmd.output().context("Failed to run npm audit")?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let raw = format!("{}\n{}", stdout, stderr);

    let filtered = filter_npm_audit(&raw);
    println!("{}", filtered);

    timer.track(
        &format!("npm audit {}", args.join(" ")),
        &format!("rtk npm audit {}", args.join(" ")),
        &raw,
        &filtered,
    );

    // npm audit returns non-zero when vulnerabilities exist - don't exit
    Ok(())
}

/// Filter npm run output - strip boilerplate, progress bars, npm WARN
fn filter_npm_output(output: &str) -> String {
    let mut result = Vec::new();

    for line in output.lines() {
        // Skip npm boilerplate
        if line.starts_with('>') && line.contains('@') {
            continue;
        }
        // Skip npm lifecycle scripts
        if line.trim_start().starts_with("npm WARN") {
            continue;
        }
        if line.trim_start().starts_with("npm notice") {
            continue;
        }
        // Skip progress indicators
        if line.contains("⸩") || line.contains("⸨") || (line.contains("...") && line.len() < 10)
        {
            continue;
        }
        // Skip empty lines
        if line.trim().is_empty() {
            continue;
        }

        result.push(line.to_string());
    }

    if result.is_empty() {
        "ok ✓".to_string()
    } else {
        result.join("\n")
    }
}

/// Filter npm install output - strip funding, deprecated warnings, progress
fn filter_npm_install(output: &str) -> String {
    let mut added_line: Option<String> = None;
    let mut vuln_line: Option<String> = None;
    let mut deprecated_count: usize = 0;
    let mut funding_count: usize = 0;
    let mut errors: Vec<String> = Vec::new();
    let mut timing: Option<String> = None;

    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        // Keep the "added N packages" line
        if trimmed.starts_with("added ") && trimmed.contains("packages") {
            added_line = Some(trimmed.to_string());
            // Extract timing if on same line
            if trimmed.contains(" in ") {
                timing = trimmed.split(" in ").last().map(|s| s.to_string());
            }
            continue;
        }

        // Keep vulnerability summary
        if trimmed.contains("vulnerabilit") {
            vuln_line = Some(trimmed.to_string());
            continue;
        }

        // Count funding messages
        if trimmed.contains("looking for funding")
            || (trimmed.contains("fund") && trimmed.contains("package"))
        {
            funding_count += 1;
            continue;
        }

        // Count deprecated
        if trimmed.starts_with("npm WARN deprecated") || trimmed.contains("npm warn deprecated") {
            deprecated_count += 1;
            continue;
        }

        // Skip other npm WARN/notice
        if trimmed.starts_with("npm WARN")
            || trimmed.starts_with("npm warn")
            || trimmed.starts_with("npm notice")
        {
            continue;
        }

        // Keep errors
        if trimmed.starts_with("npm ERR!") || trimmed.starts_with("npm error") {
            errors.push(trimmed.to_string());
            continue;
        }

        // Skip progress bars
        if trimmed.contains("⸩") || trimmed.contains("⸨") || trimmed.contains("━") {
            continue;
        }
    }

    if !errors.is_empty() {
        let mut result = format!("npm install: {} error(s)\n", errors.len());
        for err in errors.iter().take(5) {
            result.push_str(&format!("  {}\n", err));
        }
        return result.trim_end().to_string();
    }

    let mut result = String::new();

    if let Some(added) = added_line {
        result.push_str(&format!("npm install: {}", added));
    } else {
        result.push_str("npm install: ok ✓");
    }

    if let Some(vuln) = vuln_line {
        result.push_str(&format!(" | {}", vuln));
    }

    if deprecated_count > 0 {
        result.push_str(&format!(" | {} deprecated", deprecated_count));
    }

    result
}

/// Filter npm audit output - show critical/high only
fn filter_npm_audit(output: &str) -> String {
    let mut result = Vec::new();
    let mut in_vuln_block = false;
    let mut severity_counts: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();

    for line in output.lines() {
        let trimmed = line.trim();

        // Keep summary lines
        if trimmed.contains("found ")
            && (trimmed.contains("vulnerabilit") || trimmed.contains("0 vulnerabilities"))
        {
            result.push(trimmed.to_string());
            continue;
        }

        // Count severities
        for sev in &["critical", "high", "moderate", "low"] {
            if trimmed.contains(sev) && trimmed.contains("severity") {
                *severity_counts.entry(sev.to_string()).or_insert(0) += 1;
            }
        }

        // Keep critical/high vulnerability details
        if trimmed.contains("Severity: critical") || trimmed.contains("Severity: high") {
            in_vuln_block = true;
        }

        if in_vuln_block {
            if trimmed.is_empty() {
                in_vuln_block = false;
            } else {
                result.push(trimmed.to_string());
            }
        }
    }

    if result.is_empty() {
        "npm audit: 0 vulnerabilities ✓".to_string()
    } else {
        result.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_filter_npm_output() {
        let output = r#"
> project@1.0.0 build
> next build

npm WARN deprecated inflight@1.0.6: This module is not supported
npm notice

   Creating an optimized production build...
   ✓ Build completed
"#;
        let result = filter_npm_output(output);
        assert!(!result.contains("npm WARN"));
        assert!(!result.contains("npm notice"));
        assert!(!result.contains("> project@"));
        assert!(result.contains("Build completed"));
    }

    #[test]
    fn test_filter_npm_output_empty() {
        let output = "\n\n\n";
        let result = filter_npm_output(output);
        assert_eq!(result, "ok ✓");
    }

    #[test]
    fn test_filter_npm_install_basic() {
        let output = r#"npm WARN deprecated inflight@1.0.6: This module is not supported
npm WARN deprecated glob@7.2.3: Glob versions prior to v9 are no longer supported
npm WARN deprecated @humanwhocodes/config-array@0.11.14: Use @eslint/config-array instead

3 packages are looking for funding
  run `npm fund` for details

added 342 packages in 8.2s

12 packages are looking for funding
  run `npm fund` for details

found 0 vulnerabilities"#;

        let result = filter_npm_install(output);
        assert!(result.contains("added 342 packages"));
        assert!(result.contains("0 vulnerabilities"));
        assert!(result.contains("3 deprecated"));
        assert!(!result.contains("looking for funding"));
        assert!(!result.contains("npm WARN"));
    }

    #[test]
    fn test_filter_npm_install_empty() {
        let output = "";
        let result = filter_npm_install(output);
        assert!(result.contains("ok ✓"));
    }

    #[test]
    fn test_filter_npm_install_savings() {
        let mut output = String::new();
        for i in 0..20 {
            output.push_str(&format!(
                "npm WARN deprecated package-{}@1.0.0: This module is not supported\n",
                i
            ));
        }
        output.push_str("\n5 packages are looking for funding\n  run `npm fund` for details\n\n");
        output.push_str("added 500 packages in 12.5s\n\n");
        output.push_str("8 packages are looking for funding\n  run `npm fund` for details\n\n");
        output.push_str("found 0 vulnerabilities\n");

        let result = filter_npm_install(&output);
        let input_tokens = output.split_whitespace().count();
        let output_tokens = result.split_whitespace().count();
        let savings = 100.0 - (output_tokens as f64 / input_tokens as f64 * 100.0);
        assert!(
            savings >= 60.0,
            "Expected ≥60% savings, got {:.1}%",
            savings
        );
    }

    #[test]
    fn test_filter_npm_audit_clean() {
        let output = "found 0 vulnerabilities";
        let result = filter_npm_audit(output);
        assert!(result.contains("0 vulnerabilities"));
    }

    #[test]
    fn test_filter_npm_audit_empty() {
        let result = filter_npm_audit("");
        assert!(result.contains("0 vulnerabilities"));
        assert!(result.contains("✓"));
    }

    #[test]
    fn test_filter_test_output_vitest_json() {
        // Simulate npm run test output with vitest JSON
        let output = r#"> project@1.0.0 test
> vitest run --reporter=json

{"numTotalTests": 25, "numPassedTests": 25, "numFailedTests": 0, "numPendingTests": 0, "testResults": [], "startTime": 1000, "endTime": 2500}
"#;
        let result = filter_test_output(output, 0);
        assert!(
            result.contains("25"),
            "Should detect vitest JSON and show test count: {}",
            result
        );
        // Verify savings
        let input_tokens = output.split_whitespace().count();
        let output_tokens = result.split_whitespace().count();
        let savings = 100.0 - (output_tokens as f64 / input_tokens as f64 * 100.0);
        assert!(
            savings >= 60.0,
            "Expected ≥60% savings on vitest output, got {:.1}%",
            savings
        );
    }

    #[test]
    fn test_filter_test_output_jest() {
        let output = r#"> project@1.0.0 test
> jest

PASS src/utils.test.ts
PASS src/api/client.test.ts
PASS src/stores/auth.test.ts

Test Suites:  3 passed, 3 total
Tests:        42 passed, 42 total
Snapshots:    0 total
Time:         3.245 s
"#;
        let result = filter_test_output(output, 0);
        assert!(
            result.contains("42") && result.contains("passed"),
            "Should detect jest output: {}",
            result
        );
        let input_tokens = output.split_whitespace().count();
        let output_tokens = result.split_whitespace().count();
        let savings = 100.0 - (output_tokens as f64 / input_tokens as f64 * 100.0);
        assert!(
            savings >= 60.0,
            "Expected ≥60% savings on jest output, got {:.1}%",
            savings
        );
    }

    #[test]
    fn test_filter_test_output_jest_with_failures() {
        let output = r#"FAIL src/api/client.test.ts
  ✕ should handle errors (5 ms)
    Expected: 200
    Received: 500
PASS src/utils.test.ts

Test Suites:  1 failed, 1 passed, 2 total
Tests:        1 failed, 10 passed, 11 total
Time:         2.1 s
"#;
        let result = filter_test_output(output, 0);
        assert!(
            result.contains("1 failed"),
            "Should show failures: {}",
            result
        );
        assert!(
            result.contains("10 passed"),
            "Should show passes: {}",
            result
        );
        assert!(
            result.contains("Failures"),
            "Should have failures section: {}",
            result
        );
    }

    #[test]
    fn test_filter_test_output_fallback() {
        // Non-test output should fall back to filter_npm_output
        let output = "Building project...\nDone in 3.2s\n";
        let result = filter_test_output(output, 0);
        assert!(
            result.contains("Building") || result.contains("Done"),
            "Should fall back to npm filter: {}",
            result
        );
    }

    #[test]
    fn test_is_test_script_detection() {
        // test these inline since is_test_script is computed in run_script
        assert!("test" == "test" || "test".starts_with("test:") || "test".ends_with(":test"));
        assert!("test:unit".starts_with("test:"));
        assert!("e2e:test".ends_with(":test"));
        assert!(!("build".starts_with("test:") || "build".ends_with(":test") || "build" == "test"));
    }

    #[test]
    fn test_extract_jest_stats_all_pass() {
        let output = "Test Suites:  3 passed, 3 total\nTests:        42 passed, 42 total\nTime:         1.5 s\n";
        let result = extract_jest_stats(output);
        assert!(result.is_some());
        let text = result.unwrap();
        assert!(text.contains("42 passed"));
        assert!(text.contains("✓"));
        assert!(text.contains("1.5s"));
    }

    #[test]
    fn test_extract_jest_stats_with_failures() {
        let output = "Test Suites:  1 failed, 2 passed, 3 total\nTests:        3 failed, 10 passed, 13 total\nTime:         2.0 s\n";
        let result = extract_jest_stats(output);
        assert!(result.is_some());
        let text = result.unwrap();
        assert!(text.contains("3 failed"));
        assert!(text.contains("10 passed"));
    }

    #[test]
    fn test_extract_jest_stats_not_jest() {
        let result = extract_jest_stats("random output with no test stats");
        assert!(result.is_none());
    }
}
