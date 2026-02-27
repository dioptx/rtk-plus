use crate::tracking;
use anyhow::{Context, Result};
use lazy_static::lazy_static;
use regex::Regex;
use std::process::Command;

lazy_static! {
    static ref ASCII_BORDER: Regex = Regex::new(r"^\+[-+]+\+$").unwrap();
    static ref PROGRESS_LINE: Regex =
        Regex::new(r"(?i)^(Waiting on|Running|Current status|Job .* done)").unwrap();
    static ref ELAPSED_LINE: Regex = Regex::new(r"^\d+(\.\d+)?s\s+elapsed").unwrap();
}

const TRUNCATE_THRESHOLD: usize = 50;
const HEAD_ROWS: usize = 30;
const TAIL_ROWS: usize = 5;

pub fn run(args: &[String], verbose: u8) -> Result<()> {
    let timer = tracking::TimedExecution::start();

    // Check if this is a `bq query` invocation
    let is_query = args.first().map(|s| s.as_str()) == Some("query");

    let mut cmd = Command::new("bq");
    for arg in args {
        cmd.arg(arg);
    }

    if verbose > 0 {
        eprintln!("Running: bq {}", args.join(" "));
    }

    let output = cmd.output().context("Failed to run bq")?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    // Filter stderr: strip progress/waiting indicators
    let filtered_stderr = filter_bq_stderr(&stderr);
    let raw = format!("{}{}", stdout, stderr);

    if !output.status.success() {
        // Errors pass through (but still strip progress from stderr)
        let error_output = format!("{}{}", stdout, filtered_stderr);
        print!("{}", error_output);

        timer.track(
            &format!("bq {}", args.join(" ")),
            &format!("rtk bq {}", args.join(" ")),
            &raw,
            &error_output,
        );

        std::process::exit(output.status.code().unwrap_or(1));
    }

    // Only smart-filter bq query; other subcommands pass through
    let filtered = if is_query {
        filter_bq_query(&stdout)
    } else {
        stdout.trim().to_string()
    };

    let final_output = if filtered_stderr.is_empty() {
        filtered.clone()
    } else {
        format!("{}\n{}", filtered_stderr.trim(), filtered)
    };

    println!("{}", final_output);

    timer.track(
        &format!("bq {}", args.join(" ")),
        &format!("rtk bq {}", args.join(" ")),
        &raw,
        &final_output,
    );

    Ok(())
}

fn filter_bq_stderr(stderr: &str) -> String {
    stderr
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                return false;
            }
            if PROGRESS_LINE.is_match(trimmed) {
                return false;
            }
            if ELAPSED_LINE.is_match(trimmed) {
                return false;
            }
            true
        })
        .collect::<Vec<&str>>()
        .join("\n")
}

fn filter_bq_query(output: &str) -> String {
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return "bq: empty result".to_string();
    }

    // Detect format
    if trimmed.starts_with('+') && ASCII_BORDER.is_match(trimmed.lines().next().unwrap_or("")) {
        filter_ascii_table(trimmed)
    } else if trimmed.starts_with('[') || trimmed.starts_with('{') {
        filter_json_output(trimmed)
    } else {
        // Unknown format — pass through with truncation
        let lines: Vec<&str> = trimmed.lines().collect();
        if lines.len() > TRUNCATE_THRESHOLD {
            let mut result = String::new();
            for line in lines.iter().take(HEAD_ROWS) {
                result.push_str(line);
                result.push('\n');
            }
            result.push_str(&format!(
                "... +{} more rows\n",
                lines.len() - HEAD_ROWS - TAIL_ROWS
            ));
            for line in lines.iter().skip(lines.len() - TAIL_ROWS) {
                result.push_str(line);
                result.push('\n');
            }
            result.push_str(&format!("bq: {} rows", lines.len()));
            result
        } else {
            trimmed.to_string()
        }
    }
}

fn filter_ascii_table(output: &str) -> String {
    let lines: Vec<&str> = output.lines().collect();
    let mut header: Option<String> = None;
    let mut data_rows: Vec<String> = Vec::new();
    let mut col_count = 0;

    for line in &lines {
        let trimmed = line.trim();

        // Skip border lines (+---+---+)
        if ASCII_BORDER.is_match(trimmed) {
            continue;
        }

        // Data/header row: strip leading/trailing |, split by |
        if trimmed.starts_with('|') && trimmed.ends_with('|') {
            let inner = &trimmed[1..trimmed.len() - 1];
            let fields: Vec<&str> = inner.split('|').map(|f| f.trim()).collect();
            let row = fields.join("\t");

            if header.is_none() {
                col_count = fields.len();
                header = Some(row);
            } else {
                data_rows.push(row);
            }
        }
    }

    let total = data_rows.len();
    let mut result = String::new();

    if let Some(h) = &header {
        result.push_str(h);
        result.push('\n');
    }

    if total <= TRUNCATE_THRESHOLD {
        for row in &data_rows {
            result.push_str(row);
            result.push('\n');
        }
    } else {
        for row in data_rows.iter().take(HEAD_ROWS) {
            result.push_str(row);
            result.push('\n');
        }
        result.push_str(&format!(
            "... +{} more rows\n",
            total - HEAD_ROWS - TAIL_ROWS
        ));
        for row in data_rows.iter().skip(total - TAIL_ROWS) {
            result.push_str(row);
            result.push('\n');
        }
    }

    result.push_str(&format!("bq: {} rows x {} cols", total, col_count));
    result
}

fn filter_json_output(output: &str) -> String {
    // Try to parse as JSON array
    if let Ok(arr) = serde_json::from_str::<Vec<serde_json::Value>>(output) {
        let total = arr.len();
        let col_count = arr
            .first()
            .and_then(|v| v.as_object())
            .map(|o| o.len())
            .unwrap_or(0);

        let rows_to_show: Vec<&serde_json::Value> = if total <= TRUNCATE_THRESHOLD {
            arr.iter().collect()
        } else {
            let mut v: Vec<&serde_json::Value> = arr.iter().take(HEAD_ROWS).collect();
            v.extend(arr.iter().skip(total - TAIL_ROWS));
            v
        };

        let mut result = String::new();

        // Extract keys from first object for header
        if let Some(first) = arr.first().and_then(|v| v.as_object()) {
            let keys: Vec<&str> = first.keys().map(|k| k.as_str()).collect();
            result.push_str(&keys.join("\t"));
            result.push('\n');
        }

        let show_count = if total <= TRUNCATE_THRESHOLD {
            total
        } else {
            HEAD_ROWS
        };

        for (i, val) in rows_to_show.iter().enumerate() {
            if i == show_count && total > TRUNCATE_THRESHOLD {
                result.push_str(&format!(
                    "... +{} more rows\n",
                    total - HEAD_ROWS - TAIL_ROWS
                ));
            }

            if let Some(obj) = val.as_object() {
                let fields: Vec<String> = obj
                    .values()
                    .map(|v| match v {
                        serde_json::Value::String(s) => s.clone(),
                        serde_json::Value::Null => "null".to_string(),
                        other => other.to_string(),
                    })
                    .collect();
                result.push_str(&fields.join("\t"));
                result.push('\n');
            } else {
                // Non-object row: compact to single line
                result.push_str(&val.to_string());
                result.push('\n');
            }
        }

        result.push_str(&format!("bq: {} rows x {} cols", total, col_count));
        result
    } else {
        // Not valid JSON array — pass through
        output.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count_tokens(text: &str) -> usize {
        text.split_whitespace().count()
    }

    #[test]
    fn test_filter_ascii_table_basic() {
        let input = "\
+-----+--------+-------+
| id  | name   | value |
+-----+--------+-------+
| 1   | foo    | 42    |
| 2   | bar    | 99    |
+-----+--------+-------+";

        let result = filter_bq_query(input);
        assert!(result.contains("id\tname\tvalue"));
        assert!(result.contains("1\tfoo\t42"));
        assert!(result.contains("2\tbar\t99"));
        assert!(result.contains("bq: 2 rows x 3 cols"));
        // Borders stripped
        assert!(!result.contains("+-----+"));
        assert!(!result.contains("|"));
    }

    #[test]
    fn test_filter_ascii_table_truncation() {
        let mut input = String::from("+----+------+\n| id | name |\n+----+------+\n");
        for i in 0..100 {
            input.push_str(&format!("| {:<2} | n{:<3} |\n", i, i));
        }
        input.push_str("+----+------+\n");

        let result = filter_bq_query(&input);
        assert!(result.contains("... +65 more rows"));
        assert!(result.contains("bq: 100 rows x 2 cols"));
    }

    #[test]
    fn test_filter_json_basic() {
        let input = r#"[{"id": 1, "name": "foo"}, {"id": 2, "name": "bar"}]"#;
        let result = filter_bq_query(input);
        assert!(result.contains("id\tname"));
        assert!(result.contains("1\tfoo"));
        assert!(result.contains("2\tbar"));
        assert!(result.contains("bq: 2 rows x 2 cols"));
    }

    #[test]
    fn test_filter_json_truncation() {
        let arr: Vec<serde_json::Value> = (0..100)
            .map(|i| {
                serde_json::json!({
                    "id": i,
                    "name": format!("item_{}", i),
                    "value": i * 10
                })
            })
            .collect();
        let input = serde_json::to_string(&arr).unwrap();
        let result = filter_bq_query(&input);
        assert!(result.contains("... +65 more rows"));
        assert!(result.contains("bq: 100 rows x 3 cols"));
    }

    #[test]
    fn test_filter_empty() {
        let result = filter_bq_query("");
        assert!(result.contains("empty result"));
    }

    #[test]
    fn test_filter_stderr_progress() {
        let stderr = "\
Waiting on bqjob_r1234 ... (0s)
Waiting on bqjob_r1234 ... (1s)
Current status: RUNNING
Waiting on bqjob_r1234 ... (2s)
Current status: DONE
3.2s elapsed";

        let result = filter_bq_stderr(stderr);
        assert!(result.is_empty(), "All progress lines should be stripped");
    }

    #[test]
    fn test_filter_stderr_keeps_errors() {
        let stderr = "BigQuery error in query operation: Error processing job: invalid query";
        let result = filter_bq_stderr(stderr);
        assert!(result.contains("BigQuery error"));
    }

    #[test]
    fn test_filter_ascii_table_savings() {
        let mut input = String::from(
            "+------------+--------------------+------------+\n\
             | id         | description        | amount     |\n\
             +------------+--------------------+------------+\n",
        );
        for i in 0..80 {
            input.push_str(&format!(
                "| {:<10} | {:<18} | {:<10} |\n",
                i,
                format!("desc for item {}", i),
                i * 100
            ));
        }
        input.push_str("+------------+--------------------+------------+\n");

        let result = filter_bq_query(&input);
        let input_tokens = count_tokens(&input);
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

    #[test]
    fn test_filter_json_savings() {
        let arr: Vec<serde_json::Value> = (0..80)
            .map(|i| {
                serde_json::json!({
                    "id": i,
                    "name": format!("item_name_{}", i),
                    "description": format!("A longer description for item number {}", i),
                    "amount": i * 100,
                    "status": if i % 2 == 0 { "active" } else { "pending" }
                })
            })
            .collect();
        let input = serde_json::to_string_pretty(&arr).unwrap();
        let result = filter_bq_query(&input);
        let input_tokens = count_tokens(&input);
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
