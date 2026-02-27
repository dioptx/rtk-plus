use crate::tracking;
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

    let filtered = filter_npm_output(&raw);
    println!("{}", filtered);

    timer.track(
        &format!("npm run {}", args.join(" ")),
        &format!("rtk npm run {}", args.join(" ")),
        &raw,
        &filtered,
    );

    if !output.status.success() {
        std::process::exit(output.status.code().unwrap_or(1));
    }

    Ok(())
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

    let output = cmd
        .output()
        .context("Failed to run npm audit")?;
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
        if line.contains("⸩") || line.contains("⸨") || (line.contains("...") && line.len() < 10) {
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
        if trimmed.starts_with("npm ERR!")
            || trimmed.starts_with("npm error")
        {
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
}
