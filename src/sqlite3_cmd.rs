use crate::tracking;
use anyhow::{Context, Result};
use lazy_static::lazy_static;
use regex::Regex;
use std::process::Command;

lazy_static! {
    static ref SEPARATOR_LINE: Regex = Regex::new(r"^[\s-]+$").unwrap();
    static ref SCHEMA_LINE: Regex = Regex::new(r"(?i)^CREATE\s").unwrap();
    static ref BOX_CHARS: Regex = Regex::new(r"[┌┐└┘├┤┬┴┼─│╔╗╚╝╠╣╦╩╬═║]").unwrap();
}

const TRUNCATE_THRESHOLD: usize = 50;
const HEAD_ROWS: usize = 30;
const TAIL_ROWS: usize = 5;

pub fn run(args: &[String], verbose: u8) -> Result<()> {
    let timer = tracking::TimedExecution::start();

    let mut cmd = Command::new("sqlite3");
    for arg in args {
        cmd.arg(arg);
    }

    if verbose > 0 {
        eprintln!("Running: sqlite3 {}", args.join(" "));
    }

    let output = cmd.output().context("Failed to run sqlite3")?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let raw = format!("{}{}", stdout, stderr);

    // Errors go straight through
    if !output.status.success() {
        let filtered = filter_sqlite3_output(&raw);
        print!("{}", filtered);

        timer.track(
            &format!("sqlite3 {}", args.join(" ")),
            &format!("rtk sqlite3 {}", args.join(" ")),
            &raw,
            &filtered,
        );

        std::process::exit(output.status.code().unwrap_or(1));
    }

    let filtered = filter_sqlite3_output(&stdout);
    println!("{}", filtered);

    timer.track(
        &format!("sqlite3 {}", args.join(" ")),
        &format!("rtk sqlite3 {}", args.join(" ")),
        &raw,
        &filtered,
    );

    Ok(())
}

fn filter_sqlite3_output(output: &str) -> String {
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return "sqlite3: empty result".to_string();
    }

    // Detect mode
    let mode = detect_mode(trimmed);

    match mode {
        OutputMode::Error => trimmed.to_string(),
        OutputMode::Schema => trimmed.to_string(),
        OutputMode::Column => filter_column_mode(trimmed),
        OutputMode::List => filter_list_mode(trimmed),
    }
}

#[derive(Debug, PartialEq)]
enum OutputMode {
    List,
    Column,
    Schema,
    Error,
}

fn detect_mode(output: &str) -> OutputMode {
    let first_line = output.lines().next().unwrap_or("");

    // Error detection
    if first_line.starts_with("Error:") || first_line.starts_with("Parse error") {
        return OutputMode::Error;
    }

    // Schema detection
    if SCHEMA_LINE.is_match(first_line) {
        return OutputMode::Schema;
    }

    // Check for column mode: look for separator line (--- --- ---)
    let lines: Vec<&str> = output.lines().collect();
    if lines.len() >= 2 && SEPARATOR_LINE.is_match(lines[1]) {
        return OutputMode::Column;
    }

    // Box drawing chars
    if BOX_CHARS.is_match(output) {
        return OutputMode::Column;
    }

    // Default to list mode
    OutputMode::List
}

fn filter_list_mode(output: &str) -> String {
    let lines: Vec<&str> = output.lines().collect();
    let total = lines.len();

    // Count columns from first data line
    let cols = lines.first().map(|l| l.split('|').count()).unwrap_or(1);

    if total <= TRUNCATE_THRESHOLD {
        return format!("{}\nsqlite3: {} rows x {} cols", output, total, cols);
    }

    // Truncate: first HEAD_ROWS + last TAIL_ROWS
    let mut result = Vec::with_capacity(HEAD_ROWS + TAIL_ROWS + 2);
    for line in lines.iter().take(HEAD_ROWS) {
        result.push(*line);
    }
    result.push("");
    let skip_msg = format!("... +{} more rows", total - HEAD_ROWS - TAIL_ROWS);
    result.push(""); // placeholder, replaced below

    let tail_start = total - TAIL_ROWS;
    for line in lines.iter().skip(tail_start) {
        result.push(*line);
    }

    let mut text = String::new();
    for line in lines.iter().take(HEAD_ROWS) {
        text.push_str(line);
        text.push('\n');
    }
    text.push_str(&skip_msg);
    text.push('\n');
    for line in lines.iter().skip(tail_start) {
        text.push_str(line);
        text.push('\n');
    }
    text.push_str(&format!("sqlite3: {} rows x {} cols", total, cols));
    text
}

fn filter_column_mode(output: &str) -> String {
    let lines: Vec<&str> = output.lines().collect();
    if lines.is_empty() {
        return "sqlite3: empty result".to_string();
    }

    let mut data_lines: Vec<String> = Vec::new();
    let mut header: Option<String> = None;
    let mut col_count = 0;

    for line in &lines {
        let stripped = line.trim();

        // Skip separator lines
        if SEPARATOR_LINE.is_match(stripped) {
            continue;
        }

        // Skip box drawing lines
        if BOX_CHARS.is_match(stripped) {
            // Strip box chars and extract content
            let clean: String = BOX_CHARS.replace_all(stripped, "").to_string();
            let clean = clean.trim();
            if clean.is_empty() {
                continue;
            }
            let fields: Vec<&str> = clean.split_whitespace().collect();
            if !fields.is_empty() {
                data_lines.push(fields.join("\t"));
            }
            continue;
        }

        // Column-mode: split by multiple spaces (2+) to get fields
        let fields: Vec<&str> = stripped.split_whitespace().collect();
        if fields.is_empty() {
            continue;
        }

        if header.is_none() {
            col_count = fields.len();
            header = Some(fields.join("\t"));
        } else {
            data_lines.push(fields.join("\t"));
        }
    }

    let total = data_lines.len();

    let mut result = String::new();
    if let Some(h) = &header {
        result.push_str(h);
        result.push('\n');
    }

    if total <= TRUNCATE_THRESHOLD {
        for line in &data_lines {
            result.push_str(line);
            result.push('\n');
        }
    } else {
        for line in data_lines.iter().take(HEAD_ROWS) {
            result.push_str(line);
            result.push('\n');
        }
        result.push_str(&format!(
            "... +{} more rows\n",
            total - HEAD_ROWS - TAIL_ROWS
        ));
        for line in data_lines.iter().skip(total - TAIL_ROWS) {
            result.push_str(line);
            result.push('\n');
        }
    }

    result.push_str(&format!("sqlite3: {} rows x {} cols", total, col_count));
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count_tokens(text: &str) -> usize {
        text.split_whitespace().count()
    }

    #[test]
    fn test_detect_list_mode() {
        assert_eq!(detect_mode("1|foo|42"), OutputMode::List);
    }

    #[test]
    fn test_detect_column_mode() {
        let input = "id  name  value\n--  ----  -----\n1   foo   42";
        assert_eq!(detect_mode(input), OutputMode::Column);
    }

    #[test]
    fn test_detect_schema_mode() {
        assert_eq!(
            detect_mode("CREATE TABLE users (id INTEGER PRIMARY KEY);"),
            OutputMode::Schema
        );
    }

    #[test]
    fn test_detect_error_mode() {
        assert_eq!(
            detect_mode("Error: no such table: missing"),
            OutputMode::Error
        );
    }

    #[test]
    fn test_filter_list_small() {
        let input = "1|foo|42\n2|bar|99\n3|baz|7";
        let result = filter_sqlite3_output(input);
        assert!(result.contains("1|foo|42"));
        assert!(result.contains("3|baz|7"));
        assert!(result.contains("sqlite3: 3 rows x 3 cols"));
    }

    #[test]
    fn test_filter_list_truncation() {
        let lines: Vec<String> = (0..100)
            .map(|i| format!("{}|name{}|{}", i, i, i * 10))
            .collect();
        let input = lines.join("\n");
        let result = filter_sqlite3_output(&input);
        // Should have first 30
        assert!(result.contains("0|name0|0"));
        assert!(result.contains("29|name29|290"));
        // Should have skip message
        assert!(result.contains("... +65 more rows"));
        // Should have last 5
        assert!(result.contains("99|name99|990"));
        assert!(result.contains("sqlite3: 100 rows x 3 cols"));
    }

    #[test]
    fn test_filter_column_mode() {
        let input = "id  name  value\n--  ----  -----\n1   foo   42\n2   bar   99";
        let result = filter_sqlite3_output(input);
        // Separator stripped
        assert!(!result.contains("--  ----"));
        // Data preserved as tab-separated
        assert!(result.contains("id\tname\tvalue"));
        assert!(result.contains("sqlite3: 2 rows x 3 cols"));
    }

    #[test]
    fn test_filter_schema_passthrough() {
        let input = "CREATE TABLE users (\n  id INTEGER PRIMARY KEY,\n  name TEXT NOT NULL\n);";
        let result = filter_sqlite3_output(input);
        assert_eq!(result, input);
    }

    #[test]
    fn test_filter_error_passthrough() {
        let input = "Error: no such table: missing";
        let result = filter_sqlite3_output(input);
        assert_eq!(result, input);
    }

    #[test]
    fn test_filter_empty() {
        let result = filter_sqlite3_output("");
        assert!(result.contains("empty result"));
    }

    #[test]
    fn test_filter_column_savings() {
        // Generate padded column output with separator
        let mut input =
            String::from("id          name                value       status      description\n");
        input.push_str(
            "----------  ------------------  ----------  ----------  --------------------\n",
        );
        for i in 0..80 {
            input.push_str(&format!(
                "{:<10}  {:<18}  {:<10}  {:<10}  {:<20}\n",
                i,
                format!("name_{}", i),
                i * 10,
                if i % 2 == 0 { "active" } else { "inactive" },
                format!("description for item {}", i)
            ));
        }

        let result = filter_sqlite3_output(&input);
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
    fn test_filter_list_savings() {
        let lines: Vec<String> = (0..100)
            .map(|i| {
                format!(
                    "{}|user_{}|{}|{}|long description value for row number {}",
                    i,
                    i,
                    i * 10,
                    i * 100,
                    i
                )
            })
            .collect();
        let input = lines.join("\n");
        let result = filter_sqlite3_output(&input);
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
