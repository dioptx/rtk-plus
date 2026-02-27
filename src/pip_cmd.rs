use crate::tracking;
use anyhow::{Context, Result};
use serde::Deserialize;
use std::process::Command;

#[derive(Debug, Deserialize)]
struct Package {
    name: String,
    version: String,
    #[serde(default)]
    latest_version: Option<String>,
}

pub fn run(args: &[String], verbose: u8) -> Result<()> {
    let timer = tracking::TimedExecution::start();

    // Auto-detect uv vs pip
    let use_uv = which_command("uv").is_some();
    let base_cmd = if use_uv { "uv" } else { "pip" };

    if verbose > 0 && use_uv {
        eprintln!("Using uv (pip-compatible)");
    }

    // Detect subcommand
    let subcommand = args.first().map(|s| s.as_str()).unwrap_or("");

    let (cmd_str, filtered) = match subcommand {
        "list" => run_list(base_cmd, &args[1..], verbose)?,
        "outdated" => run_outdated(base_cmd, &args[1..], verbose)?,
        "install" => run_install(base_cmd, &args[1..], verbose)?,
        "uninstall" | "show" => {
            // Passthrough for write operations
            run_passthrough(base_cmd, args, verbose)?
        }
        _ => {
            anyhow::bail!(
                "rtk pip: unsupported subcommand '{}'\nSupported: list, outdated, install, uninstall, show",
                subcommand
            );
        }
    };

    timer.track(
        &format!("{} {}", base_cmd, args.join(" ")),
        &format!("rtk {} {}", base_cmd, args.join(" ")),
        &cmd_str,
        &filtered,
    );

    Ok(())
}

fn run_list(base_cmd: &str, args: &[String], verbose: u8) -> Result<(String, String)> {
    let mut cmd = Command::new(base_cmd);

    if base_cmd == "uv" {
        cmd.arg("pip");
    }

    cmd.arg("list").arg("--format=json");

    for arg in args {
        cmd.arg(arg);
    }

    if verbose > 0 {
        eprintln!("Running: {} pip list --format=json", base_cmd);
    }

    let output = cmd
        .output()
        .with_context(|| format!("Failed to run {} pip list", base_cmd))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let raw = format!("{}\n{}", stdout, stderr);

    let filtered = filter_pip_list(&stdout);
    println!("{}", filtered);

    if !output.status.success() {
        std::process::exit(output.status.code().unwrap_or(1));
    }

    Ok((raw, filtered))
}

fn run_outdated(base_cmd: &str, args: &[String], verbose: u8) -> Result<(String, String)> {
    let mut cmd = Command::new(base_cmd);

    if base_cmd == "uv" {
        cmd.arg("pip");
    }

    cmd.arg("list").arg("--outdated").arg("--format=json");

    for arg in args {
        cmd.arg(arg);
    }

    if verbose > 0 {
        eprintln!("Running: {} pip list --outdated --format=json", base_cmd);
    }

    let output = cmd
        .output()
        .with_context(|| format!("Failed to run {} pip list --outdated", base_cmd))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let raw = format!("{}\n{}", stdout, stderr);

    let filtered = filter_pip_outdated(&stdout);
    println!("{}", filtered);

    if !output.status.success() {
        std::process::exit(output.status.code().unwrap_or(1));
    }

    Ok((raw, filtered))
}

fn run_install(base_cmd: &str, args: &[String], verbose: u8) -> Result<(String, String)> {
    let mut cmd = Command::new(base_cmd);

    if base_cmd == "uv" {
        cmd.arg("pip");
    }

    cmd.arg("install");

    for arg in args {
        cmd.arg(arg);
    }

    if verbose > 0 {
        eprintln!("Running: {} pip install {}", base_cmd, args.join(" "));
    }

    let output = cmd
        .output()
        .with_context(|| format!("Failed to run {} pip install", base_cmd))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let raw = format!("{}\n{}", stdout, stderr);

    let exit_code = output
        .status
        .code()
        .unwrap_or(if output.status.success() { 0 } else { 1 });
    let filtered = filter_pip_install(&raw);

    if let Some(hint) = crate::tee::tee_and_hint(&raw, "pip_install", exit_code) {
        println!("{}\n{}", filtered, hint);
    } else {
        println!("{}", filtered);
    }

    if !output.status.success() {
        std::process::exit(exit_code);
    }

    Ok((raw, filtered))
}

/// Filter pip install output - strip noise, keep summary
fn filter_pip_install(output: &str) -> String {
    let mut installed: Vec<String> = Vec::new();
    let mut already_satisfied: usize = 0;
    let mut cached: usize = 0;
    let mut collecting: usize = 0;
    let mut downloading: usize = 0;
    let mut building: usize = 0;
    let mut errors: Vec<String> = Vec::new();
    let mut first_deprecation: Option<String> = None;
    let mut deprecation_count: usize = 0;

    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if trimmed.starts_with("Collecting ") {
            collecting += 1;
            continue;
        }
        if trimmed.starts_with("Downloading ") {
            downloading += 1;
            continue;
        }
        if trimmed.starts_with("Using cached") {
            cached += 1;
            continue;
        }
        if trimmed.starts_with("Requirement already satisfied") {
            already_satisfied += 1;
            continue;
        }
        if trimmed.starts_with("Building wheel") || trimmed.starts_with("Building ") {
            building += 1;
            continue;
        }
        if trimmed.starts_with("Installing collected packages:") {
            continue;
        }
        if trimmed.starts_with("Successfully installed") {
            // Extract package names
            let pkgs = trimmed
                .strip_prefix("Successfully installed ")
                .unwrap_or("");
            installed = pkgs.split_whitespace().map(|s| s.to_string()).collect();
            continue;
        }
        if trimmed.contains("DEPRECATION:") || trimmed.contains("deprecated") {
            deprecation_count += 1;
            if first_deprecation.is_none() {
                first_deprecation = Some(trimmed.to_string());
            }
            continue;
        }
        if trimmed.starts_with("ERROR:") || trimmed.contains("error:") {
            errors.push(trimmed.to_string());
            continue;
        }
        // Skip progress bars and other noise
        if trimmed.contains("━") || trimmed.contains("█") || trimmed.contains("eta") {
            continue;
        }
    }

    let mut result = String::new();

    if !errors.is_empty() {
        result.push_str(&format!("pip install: {} error(s)\n", errors.len()));
        result.push_str("\n❌ Errors:\n");
        for err in errors.iter().take(5) {
            result.push_str(&format!("  {}\n", err));
        }
        return result.trim_end().to_string();
    }

    // Summary line
    let mut parts: Vec<String> = Vec::new();
    if !installed.is_empty() {
        parts.push(format!("{} installed", installed.len()));
    }
    if already_satisfied > 0 {
        parts.push(format!("{} already satisfied", already_satisfied));
    }
    if cached > 0 {
        parts.push(format!("{} cached", cached));
    }

    if parts.is_empty() && collecting == 0 {
        result.push_str("pip install: ok ✓");
    } else if parts.is_empty() {
        result.push_str(&format!(
            "pip install: {} collected, processing",
            collecting
        ));
    } else {
        result.push_str(&format!("pip install: {}", parts.join(", ")));
    }

    // Show installed packages compactly
    if !installed.is_empty() && installed.len() <= 10 {
        result.push_str(&format!("\n  {}", installed.join(" ")));
    } else if installed.len() > 10 {
        result.push_str(&format!(
            "\n  {} ... +{} more",
            installed[..5].join(" "),
            installed.len() - 5
        ));
    }

    if deprecation_count > 0 {
        result.push_str(&format!("\n⚠ {} deprecation warning(s)", deprecation_count));
    }

    result.trim_end().to_string()
}

fn run_passthrough(base_cmd: &str, args: &[String], verbose: u8) -> Result<(String, String)> {
    let mut cmd = Command::new(base_cmd);

    if base_cmd == "uv" {
        cmd.arg("pip");
    }

    for arg in args {
        cmd.arg(arg);
    }

    if verbose > 0 {
        eprintln!("Running: {} pip {}", base_cmd, args.join(" "));
    }

    let output = cmd
        .output()
        .with_context(|| format!("Failed to run {} pip {}", base_cmd, args.join(" ")))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let raw = format!("{}\n{}", stdout, stderr);

    print!("{}", stdout);
    eprint!("{}", stderr);

    if !output.status.success() {
        std::process::exit(output.status.code().unwrap_or(1));
    }

    Ok((raw.clone(), raw))
}

/// Check if a command exists in PATH
fn which_command(cmd: &str) -> Option<String> {
    Command::new("which")
        .arg(cmd)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Filter pip list JSON output
fn filter_pip_list(output: &str) -> String {
    let packages: Vec<Package> = match serde_json::from_str(output) {
        Ok(p) => p,
        Err(e) => {
            return format!("pip list (JSON parse failed: {})", e);
        }
    };

    if packages.is_empty() {
        return "pip list: No packages installed".to_string();
    }

    let mut result = String::new();
    result.push_str(&format!("pip list: {} packages\n", packages.len()));
    result.push_str("═══════════════════════════════════════\n");

    // Group by first letter for easier scanning
    let mut by_letter: std::collections::HashMap<char, Vec<&Package>> =
        std::collections::HashMap::new();

    for pkg in &packages {
        let first_char = pkg.name.chars().next().unwrap_or('?').to_ascii_lowercase();
        by_letter.entry(first_char).or_default().push(pkg);
    }

    let mut letters: Vec<_> = by_letter.keys().collect();
    letters.sort();

    for letter in letters {
        let pkgs = by_letter.get(letter).unwrap();
        result.push_str(&format!("\n[{}]\n", letter.to_uppercase()));

        for pkg in pkgs.iter().take(10) {
            result.push_str(&format!("  {} ({})\n", pkg.name, pkg.version));
        }

        if pkgs.len() > 10 {
            result.push_str(&format!("  ... +{} more\n", pkgs.len() - 10));
        }
    }

    result.trim().to_string()
}

/// Filter pip outdated JSON output
fn filter_pip_outdated(output: &str) -> String {
    let packages: Vec<Package> = match serde_json::from_str(output) {
        Ok(p) => p,
        Err(e) => {
            return format!("pip outdated (JSON parse failed: {})", e);
        }
    };

    if packages.is_empty() {
        return "✓ pip outdated: All packages up to date".to_string();
    }

    let mut result = String::new();
    result.push_str(&format!("pip outdated: {} packages\n", packages.len()));
    result.push_str("═══════════════════════════════════════\n");

    for (i, pkg) in packages.iter().take(20).enumerate() {
        let latest = pkg
            .latest_version
            .as_ref()
            .map(|v| v.as_str())
            .unwrap_or("unknown");
        result.push_str(&format!(
            "{}. {} ({} → {})\n",
            i + 1,
            pkg.name,
            pkg.version,
            latest
        ));
    }

    if packages.len() > 20 {
        result.push_str(&format!("\n... +{} more packages\n", packages.len() - 20));
    }

    result.push_str("\n💡 Run `pip install --upgrade <package>` to update\n");

    result.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_filter_pip_list() {
        let output = r#"[
  {"name": "requests", "version": "2.31.0"},
  {"name": "pytest", "version": "7.4.0"},
  {"name": "rich", "version": "13.0.0"}
]"#;

        let result = filter_pip_list(output);
        assert!(result.contains("3 packages"));
        assert!(result.contains("requests"));
        assert!(result.contains("2.31.0"));
        assert!(result.contains("pytest"));
    }

    #[test]
    fn test_filter_pip_list_empty() {
        let output = "[]";
        let result = filter_pip_list(output);
        assert!(result.contains("No packages installed"));
    }

    #[test]
    fn test_filter_pip_outdated_none() {
        let output = "[]";
        let result = filter_pip_outdated(output);
        assert!(result.contains("✓"));
        assert!(result.contains("All packages up to date"));
    }

    #[test]
    fn test_filter_pip_install_basic() {
        let output = r#"Collecting requests
  Downloading requests-2.31.0-py3-none-any.whl (62 kB)
     ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━ 62.6/62.6 kB 1.2 MB/s eta 0:00:00
Collecting urllib3<3,>=1.21.1
  Using cached urllib3-2.1.0-py3-none-any.whl
Collecting certifi>=2017.4.17
  Downloading certifi-2024.2.2-py3-none-any.whl
Requirement already satisfied: charset-normalizer<4,>=2 in /usr/lib/python3/dist-packages
Requirement already satisfied: idna<4,>=2.5 in /usr/lib/python3/dist-packages
Installing collected packages: urllib3, certifi, requests
Successfully installed certifi-2024.2.2 requests-2.31.0 urllib3-2.1.0"#;

        let result = filter_pip_install(output);
        assert!(result.contains("3 installed"));
        assert!(result.contains("2 already satisfied"));
        assert!(result.contains("1 cached"));
        assert!(!result.contains("Collecting"));
        assert!(!result.contains("Downloading"));
        assert!(!result.contains("━"));
    }

    #[test]
    fn test_filter_pip_install_already_satisfied() {
        let output = "Requirement already satisfied: requests in /usr/lib/python3/dist-packages (2.31.0)\nRequirement already satisfied: urllib3<3,>=1.21.1 in /usr/lib/python3/dist-packages";
        let result = filter_pip_install(output);
        assert!(result.contains("2 already satisfied"));
    }

    #[test]
    fn test_filter_pip_install_error() {
        let output =
            "ERROR: Could not find a version that satisfies the requirement nonexistent-pkg";
        let result = filter_pip_install(output);
        assert!(result.contains("error"));
        assert!(result.contains("nonexistent-pkg"));
    }

    #[test]
    fn test_filter_pip_install_savings() {
        let mut output = String::new();
        for i in 0..20 {
            output.push_str(&format!("Collecting package-{}\n", i));
            output.push_str(&format!(
                "  Downloading package-{}-1.0.0-py3-none-any.whl (100 kB)\n",
                i
            ));
            output.push_str(
                "     ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━ 100.0/100.0 kB 5.0 MB/s eta 0:00:00\n",
            );
        }
        output.push_str("Successfully installed ");
        for i in 0..20 {
            output.push_str(&format!("package-{}-1.0.0 ", i));
        }

        let result = filter_pip_install(&output);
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
    fn test_filter_pip_outdated_some() {
        let output = r#"[
  {"name": "requests", "version": "2.31.0", "latest_version": "2.32.0"},
  {"name": "pytest", "version": "7.4.0", "latest_version": "8.0.0"}
]"#;

        let result = filter_pip_outdated(output);
        assert!(result.contains("2 packages"));
        assert!(result.contains("requests"));
        assert!(result.contains("2.31.0 → 2.32.0"));
        assert!(result.contains("pytest"));
        assert!(result.contains("7.4.0 → 8.0.0"));
    }
}
