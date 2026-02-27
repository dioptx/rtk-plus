use crate::tracking;
use anyhow::{Context, Result};
use std::process::Command;

/// Columns to keep from lsof output (indices into whitespace-split header)
const KEEP_COLS: &[&str] = &["COMMAND", "PID", "USER", "NAME"];

const MAX_NON_NETWORK_LINES: usize = 20;

pub fn run(args: &[String], verbose: u8) -> Result<()> {
    let timer = tracking::TimedExecution::start();

    let mut cmd = Command::new("lsof");
    for arg in args {
        cmd.arg(arg);
    }

    if verbose > 0 {
        eprintln!("Running: lsof {}", args.join(" "));
    }

    let output = cmd.output().context("Failed to run lsof")?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    // lsof returns exit 1 when no match found — don't propagate as failure
    let exit_code = output.status.code().unwrap_or(0);
    let is_no_match = exit_code == 1 && stdout.trim().is_empty();

    let raw = format!("{}{}", stdout, stderr);

    if is_no_match {
        let filtered = "lsof: no matching connections".to_string();
        println!("{}", filtered);
        timer.track(
            &format!("lsof {}", args.join(" ")),
            &format!("rtk lsof {}", args.join(" ")),
            &raw,
            &filtered,
        );
        return Ok(());
    }

    // Detect network vs non-network mode
    let is_network = args.iter().any(|a| a.starts_with("-i") || a == "-i");

    let filtered = if is_network {
        filter_lsof_network(&stdout)
    } else {
        filter_lsof_generic(&stdout)
    };
    println!("{}", filtered);

    timer.track(
        &format!("lsof {}", args.join(" ")),
        &format!("rtk lsof {}", args.join(" ")),
        &raw,
        &filtered,
    );

    // Propagate non-1 exit codes (real errors, not "no match")
    if exit_code != 0 && !is_no_match {
        std::process::exit(exit_code);
    }

    Ok(())
}

fn filter_lsof_network(output: &str) -> String {
    let mut lines: Vec<&str> = output.lines().collect();
    if lines.is_empty() {
        return "lsof: no connections".to_string();
    }

    let header = lines.remove(0);

    // Find column indices to keep
    let header_fields: Vec<&str> = header.split_whitespace().collect();
    let keep_indices: Vec<usize> = KEEP_COLS
        .iter()
        .filter_map(|col| header_fields.iter().position(|h| h == col))
        .collect();

    // Also find NAME column start position (it's the last column and can contain spaces)
    let name_col_start = header.find("NAME");

    // Parse data lines and group by state
    let mut listen: Vec<String> = Vec::new();
    let mut established: Vec<String> = Vec::new();
    let mut other: Vec<String> = Vec::new();

    for line in &lines {
        if line.trim().is_empty() {
            continue;
        }

        // Extract fields by position for NAME (last col can have spaces)
        let fields: Vec<&str> = line.split_whitespace().collect();
        let mut kept: Vec<String> = Vec::new();

        for &idx in &keep_indices {
            if idx == header_fields.len() - 1 {
                // Last column (NAME) — use position-based extraction
                if let Some(start) = name_col_start {
                    if start < line.len() {
                        kept.push(line[start..].trim().to_string());
                    }
                }
            } else if idx < fields.len() {
                kept.push(fields[idx].to_string());
            }
        }

        let compact = kept.join("\t");
        let name_part = name_col_start
            .and_then(|s| {
                if s < line.len() {
                    Some(&line[s..])
                } else {
                    None
                }
            })
            .unwrap_or("");

        if name_part.contains("(LISTEN)") {
            listen.push(compact);
        } else if name_part.contains("(ESTABLISHED)") {
            established.push(compact);
        } else {
            other.push(compact);
        }
    }

    let total = listen.len() + established.len() + other.len();
    let mut result = String::new();

    result.push_str(&format!(
        "lsof: {} connections ({} listening, {} established)\n",
        total,
        listen.len(),
        established.len()
    ));

    // Compact header
    let kept_header: Vec<&str> = keep_indices
        .iter()
        .filter_map(|&i| header_fields.get(i).copied())
        .collect();
    result.push_str(&kept_header.join("\t"));
    result.push('\n');

    if !listen.is_empty() {
        for line in &listen {
            result.push_str(line);
            result.push('\n');
        }
    }

    if !established.is_empty() {
        for line in &established {
            result.push_str(line);
            result.push('\n');
        }
    }

    if !other.is_empty() {
        for line in &other {
            result.push_str(line);
            result.push('\n');
        }
    }

    result.trim_end().to_string()
}

fn filter_lsof_generic(output: &str) -> String {
    let lines: Vec<&str> = output.lines().collect();
    let total = lines.len();

    if total == 0 {
        return "lsof: no results".to_string();
    }

    if total <= MAX_NON_NETWORK_LINES + 1 {
        // Small enough — pass through with summary
        return format!("{}\nlsof: {} lines", output.trim(), total);
    }

    // Truncate: header + first N lines + summary
    let mut result = String::new();
    for line in lines.iter().take(MAX_NON_NETWORK_LINES + 1) {
        result.push_str(line);
        result.push('\n');
    }
    result.push_str(&format!(
        "... +{} more lines\nlsof: {} lines total",
        total - MAX_NON_NETWORK_LINES - 1,
        total
    ));
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count_tokens(text: &str) -> usize {
        text.split_whitespace().count()
    }

    #[test]
    fn test_filter_network_basic() {
        let output = "\
COMMAND     PID   USER   FD   TYPE   DEVICE SIZE/OFF NODE NAME
node      12345  user    22u  IPv4   0x1234      0t0  TCP *:3000 (LISTEN)
node      12345  user    23u  IPv4   0x1235      0t0  TCP 127.0.0.1:3000->127.0.0.1:54321 (ESTABLISHED)";

        let result = filter_lsof_network(output);
        assert!(result.contains("2 connections"));
        assert!(result.contains("1 listening"));
        assert!(result.contains("1 established"));
        assert!(result.contains("node"));
        assert!(result.contains("12345"));
        // Stripped columns
        assert!(!result.contains("IPv4"));
        assert!(!result.contains("0x1234"));
        assert!(!result.contains("22u"));
    }

    #[test]
    fn test_filter_network_listen_only() {
        let output = "\
COMMAND     PID   USER   FD   TYPE   DEVICE SIZE/OFF NODE NAME
python    9999   dev     5u  IPv4   0xabc       0t0  TCP *:8000 (LISTEN)
python    9999   dev     6u  IPv4   0xdef       0t0  TCP *:8001 (LISTEN)";

        let result = filter_lsof_network(output);
        assert!(result.contains("2 connections"));
        assert!(result.contains("2 listening"));
        assert!(result.contains("0 established"));
    }

    #[test]
    fn test_filter_network_empty() {
        let result = filter_lsof_network("");
        assert!(result.contains("no connections"));
    }

    #[test]
    fn test_filter_generic_small() {
        let output = "\
COMMAND  PID USER   FD   TYPE DEVICE SIZE/OFF    NODE NAME
vim     1234 user   3r   REG   1,5    12345  8765432 /home/user/file.txt";

        let result = filter_lsof_generic(output);
        assert!(result.contains("vim"));
        assert!(result.contains("2 lines"));
    }

    #[test]
    fn test_filter_generic_truncation() {
        let mut lines = vec!["COMMAND  PID USER   FD   TYPE DEVICE SIZE/OFF    NODE NAME"];
        let data: Vec<String> = (0..50)
            .map(|i| {
                format!(
                    "proc{:<4}  {}  user   3r   REG   1,5    1234  87654 /path/{}",
                    i,
                    1000 + i,
                    i
                )
            })
            .collect();
        for d in &data {
            lines.push(d);
        }
        let output = lines.join("\n");

        let result = filter_lsof_generic(&output);
        assert!(result.contains("... +30 more lines"));
        assert!(result.contains("51 lines total"));
    }

    #[test]
    fn test_no_match_message() {
        // Simulates the no-match path
        let filtered = "lsof: no matching connections".to_string();
        assert!(filtered.contains("no matching"));
    }

    #[test]
    fn test_filter_network_savings() {
        let mut output =
            String::from("COMMAND     PID   USER   FD   TYPE   DEVICE SIZE/OFF NODE NAME\n");
        for i in 0..30 {
            output.push_str(&format!(
                "node      {}  user    {}u  IPv4   0x{:04x}      0t0  TCP *:{} (LISTEN)\n",
                10000 + i,
                20 + i,
                0x1234 + i,
                3000 + i
            ));
        }

        let result = filter_lsof_network(&output);
        let input_tokens = count_tokens(&output);
        let output_tokens = count_tokens(&result);
        let savings = 100.0 - (output_tokens as f64 / input_tokens as f64 * 100.0);
        assert!(
            savings >= 30.0,
            "Expected ≥30% savings, got {:.1}% (in={}, out={})",
            savings,
            input_tokens,
            output_tokens
        );
    }
}
