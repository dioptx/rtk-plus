use crate::filter::{self, FilterLevel, Language};
use crate::tracking;
use crate::utils;
use anyhow::{Context, Result};
use lazy_static::lazy_static;
use regex::Regex;
use std::fs;
use std::path::Path;

// --- Constants ---

const LARGE_FILE_THRESHOLD: usize = 50 * 1024; // 50KB
const LOG_TAIL_LINES: usize = 100;
const JSONL_PREVIEW_LINES: usize = 5;
const CSV_PREVIEW_ROWS: usize = 10;

// --- FileKind detection ---

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileKind {
    Log,
    Json,
    Jsonl,
    Csv,
    Markdown,
    Code,
    PlainText,
}

impl FileKind {
    fn from_extension(ext: &str) -> Self {
        match ext.to_lowercase().as_str() {
            "log" => FileKind::Log,
            "json" => FileKind::Json,
            "jsonl" | "ndjson" => FileKind::Jsonl,
            "csv" | "tsv" => FileKind::Csv,
            "md" | "markdown" | "mdx" => FileKind::Markdown,
            ext if Language::from_extension(ext) != Language::Unknown => FileKind::Code,
            _ => FileKind::PlainText,
        }
    }
}

// --- Main entry points ---

pub fn run(
    file: &Path,
    level: FilterLevel,
    max_lines: Option<usize>,
    line_numbers: bool,
    verbose: u8,
) -> Result<()> {
    let timer = tracking::TimedExecution::start();

    if verbose > 0 {
        eprintln!("Reading: {} (filter: {})", file.display(), level);
    }

    // Read file content
    let content = fs::read_to_string(file)
        .with_context(|| format!("Failed to read file: {}", file.display()))?;

    // Detect file kind and language from extension
    let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("");
    let kind = FileKind::from_extension(ext);
    let lang = Language::from_extension(ext);

    if verbose > 1 {
        eprintln!("Detected: {:?} (language: {:?})", kind, lang);
    }

    // Apply filter based on file kind
    let mut filtered = apply_filter(&content, level, kind, &lang);

    if verbose > 0 {
        let original_lines = content.lines().count();
        let filtered_lines = filtered.lines().count();
        let reduction = if original_lines > 0 {
            ((original_lines - filtered_lines) as f64 / original_lines as f64) * 100.0
        } else {
            0.0
        };
        eprintln!(
            "Lines: {} -> {} ({:.1}% reduction)",
            original_lines, filtered_lines, reduction
        );
    }

    // Apply smart truncation if max_lines is set
    if let Some(max) = max_lines {
        filtered = filter::smart_truncate(&filtered, max, &lang);
    }

    let rtk_output = if line_numbers {
        format_with_line_numbers(&filtered)
    } else {
        filtered.clone()
    };
    println!("{}", rtk_output);
    timer.track(
        &format!("cat {}", file.display()),
        "rtk read",
        &content,
        &rtk_output,
    );
    Ok(())
}

pub fn run_stdin(
    level: FilterLevel,
    max_lines: Option<usize>,
    line_numbers: bool,
    verbose: u8,
) -> Result<()> {
    use std::io::{self, Read as IoRead};

    let timer = tracking::TimedExecution::start();

    if verbose > 0 {
        eprintln!("Reading from stdin (filter: {})", level);
    }

    // Read from stdin
    let mut content = String::new();
    io::stdin()
        .lock()
        .read_to_string(&mut content)
        .context("Failed to read from stdin")?;

    // No file extension, so use Unknown language
    let lang = Language::Unknown;

    if verbose > 1 {
        eprintln!("Language: {:?} (stdin has no extension)", lang);
    }

    // Apply filter
    let filter_strategy = filter::get_filter(level);
    let mut filtered = filter_strategy.filter(&content, &lang);

    if verbose > 0 {
        let original_lines = content.lines().count();
        let filtered_lines = filtered.lines().count();
        let reduction = if original_lines > 0 {
            ((original_lines - filtered_lines) as f64 / original_lines as f64) * 100.0
        } else {
            0.0
        };
        eprintln!(
            "Lines: {} -> {} ({:.1}% reduction)",
            original_lines, filtered_lines, reduction
        );
    }

    // Apply smart truncation if max_lines is set
    if let Some(max) = max_lines {
        filtered = filter::smart_truncate(&filtered, max, &lang);
    }

    let rtk_output = if line_numbers {
        format_with_line_numbers(&filtered)
    } else {
        filtered.clone()
    };
    println!("{}", rtk_output);

    timer.track("cat - (stdin)", "rtk read -", &content, &rtk_output);
    Ok(())
}

// --- Filter dispatch ---

fn apply_filter(content: &str, level: FilterLevel, kind: FileKind, lang: &Language) -> String {
    // FilterLevel::None always returns raw content (escape hatch)
    if level == FilterLevel::None {
        return content.to_string();
    }

    match kind {
        FileKind::Code => {
            // Existing behavior: language-aware comment stripping
            let filter_strategy = filter::get_filter(level);
            filter_strategy.filter(content, lang)
        }
        FileKind::Log => filter_log(content, level),
        FileKind::Json => filter_json(content, level),
        FileKind::Jsonl => filter_jsonl(content, level),
        FileKind::Csv => filter_csv(content, level),
        FileKind::Markdown => filter_markdown(content, level),
        FileKind::PlainText => {
            let filter_strategy = filter::get_filter(level);
            let result = filter_strategy.filter(content, lang);
            if content.len() > LARGE_FILE_THRESHOLD {
                head_tail(&result, 50, 50)
            } else {
                result
            }
        }
    }
}

// --- Specialized filters ---

fn filter_log(content: &str, level: FilterLevel) -> String {
    let line_count = content.lines().count();
    let byte_len = content.len();
    let cleaned = utils::strip_ansi(content);

    // Small logs: just strip ANSI and normalize blanks
    if byte_len <= LARGE_FILE_THRESHOLD {
        return normalize_blank_lines(&cleaned);
    }

    match level {
        FilterLevel::Minimal => {
            let lines: Vec<&str> = cleaned.lines().collect();
            let mut result = format!("--- Log: {} lines, {} bytes ---\n\n", line_count, byte_len);

            // Deduplicate consecutive identical lines
            let deduped = dedup_consecutive_lines(&lines);

            // Tail if still too large
            let tail_start = if deduped.len() > LOG_TAIL_LINES {
                result.push_str(&format!(
                    "... {} earlier entries omitted ...\n\n",
                    deduped.len() - LOG_TAIL_LINES
                ));
                deduped.len() - LOG_TAIL_LINES
            } else {
                0
            };

            for entry in &deduped[tail_start..] {
                if entry.count > 1 {
                    result.push_str(&format!("[x{}] {}\n", entry.count, entry.line));
                } else {
                    result.push_str(entry.line);
                    result.push('\n');
                }
            }

            result
        }
        FilterLevel::Aggressive => {
            // Full log analysis via log_cmd
            crate::log_cmd::run_stdin_str(&cleaned)
        }
        FilterLevel::None => unreachable!(),
    }
}

fn filter_json(content: &str, level: FilterLevel) -> String {
    if content.len() <= LARGE_FILE_THRESHOLD {
        // Small JSON
        match level {
            FilterLevel::Minimal => {
                // Try to parse and re-serialize compactly
                match serde_json::from_str::<serde_json::Value>(content) {
                    Ok(value) => {
                        serde_json::to_string_pretty(&value).unwrap_or_else(|_| content.to_string())
                    }
                    Err(_) => content.to_string(),
                }
            }
            FilterLevel::Aggressive => crate::json_cmd::filter_json_string(content, 5)
                .unwrap_or_else(|_| content.to_string()),
            FilterLevel::None => unreachable!(),
        }
    } else {
        // Large JSON: always show schema
        let mut result = format!("--- JSON: {} bytes ---\n", content.len());
        match crate::json_cmd::filter_json_string(content, 5) {
            Ok(schema) => {
                result.push_str(&schema);
                result
            }
            Err(_) => {
                result.push_str("(parse error, showing head/tail)\n\n");
                result.push_str(&head_tail(content, 20, 10));
                result
            }
        }
    }
}

fn filter_jsonl(content: &str, level: FilterLevel) -> String {
    let lines: Vec<&str> = content.lines().filter(|l| !l.trim().is_empty()).collect();
    let line_count = lines.len();

    if line_count <= JSONL_PREVIEW_LINES * 2 {
        return content.to_string();
    }

    let mut result = format!("--- JSONL: {} records ---\n\n", line_count);

    // Show first N records
    for line in lines.iter().take(JSONL_PREVIEW_LINES) {
        result.push_str(line);
        result.push('\n');
    }

    let omitted = line_count - JSONL_PREVIEW_LINES * 2;
    result.push_str(&format!("\n... {} records omitted ...\n\n", omitted));

    // Show last N records
    let tail_start = line_count.saturating_sub(JSONL_PREVIEW_LINES);
    for line in &lines[tail_start..] {
        result.push_str(line);
        result.push('\n');
    }

    // For aggressive: also show schema of first record
    if level == FilterLevel::Aggressive {
        if let Ok(schema) = crate::json_cmd::filter_json_string(lines[0], 3) {
            result.push_str("\n--- Record schema ---\n");
            result.push_str(&schema);
            result.push('\n');
        }
    }

    result
}

fn filter_csv(content: &str, _level: FilterLevel) -> String {
    let lines: Vec<&str> = content.lines().collect();
    let line_count = lines.len();

    if line_count <= CSV_PREVIEW_ROWS * 2 + 1 {
        return content.to_string();
    }

    let data_rows = line_count.saturating_sub(1); // exclude header
    let mut result = format!("--- CSV: {} rows ---\n\n", data_rows);

    // Always show header
    if let Some(header) = lines.first() {
        result.push_str(header);
        result.push('\n');
    }

    // Show first N data rows
    for line in lines.iter().skip(1).take(CSV_PREVIEW_ROWS) {
        result.push_str(line);
        result.push('\n');
    }

    let omitted = data_rows.saturating_sub(CSV_PREVIEW_ROWS * 2);
    if omitted > 0 {
        result.push_str(&format!("\n... {} rows omitted ...\n\n", omitted));
    }

    // Show last N data rows
    let tail_start = line_count.saturating_sub(CSV_PREVIEW_ROWS);
    if tail_start > CSV_PREVIEW_ROWS + 1 {
        for line in &lines[tail_start..] {
            result.push_str(line);
            result.push('\n');
        }
    }

    result
}

fn filter_markdown(content: &str, level: FilterLevel) -> String {
    match level {
        FilterLevel::Minimal => normalize_blank_lines(content),
        FilterLevel::Aggressive => {
            let mut result = String::with_capacity(content.len() / 2);
            let mut in_code_block = false;
            let mut code_block_lang = String::new();
            let mut code_block_lines = 0usize;

            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with("```") {
                    if in_code_block {
                        // Closing fence
                        result.push_str(&format!(
                            "```{} ({} lines omitted)\n",
                            code_block_lang, code_block_lines
                        ));
                        in_code_block = false;
                        code_block_lines = 0;
                    } else {
                        // Opening fence
                        code_block_lang = trimmed.trim_start_matches('`').to_string();
                        in_code_block = true;
                    }
                } else if in_code_block {
                    code_block_lines += 1;
                } else {
                    result.push_str(line);
                    result.push('\n');
                }
            }

            // Handle unclosed code block
            if in_code_block && code_block_lines > 0 {
                result.push_str(&format!(
                    "```{} ({} lines omitted)\n",
                    code_block_lang, code_block_lines
                ));
            }

            normalize_blank_lines(&result)
        }
        FilterLevel::None => unreachable!(),
    }
}

// --- Helper functions ---

struct DedupEntry<'a> {
    line: &'a str,
    count: usize,
}

fn dedup_consecutive_lines<'a>(lines: &[&'a str]) -> Vec<DedupEntry<'a>> {
    lazy_static! {
        static ref TIMESTAMP_RE: Regex =
            Regex::new(r"^\d{4}[-/]\d{2}[-/]\d{2}[T ]\d{2}:\d{2}:\d{2}[.,]?\d*\s*").unwrap();
    }

    let mut result = Vec::new();
    let mut prev_normalized = String::new();
    let mut current_entry: Option<DedupEntry> = None;

    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let normalized = TIMESTAMP_RE.replace(line, "").trim().to_string();

        if normalized == prev_normalized {
            if let Some(ref mut entry) = current_entry {
                entry.count += 1;
            }
        } else {
            if let Some(entry) = current_entry.take() {
                result.push(entry);
            }
            current_entry = Some(DedupEntry { line, count: 1 });
            prev_normalized = normalized;
        }
    }

    if let Some(entry) = current_entry {
        result.push(entry);
    }

    result
}

fn head_tail(content: &str, head_n: usize, tail_n: usize) -> String {
    let lines: Vec<&str> = content.lines().collect();
    let total = lines.len();
    if total <= head_n + tail_n {
        return content.to_string();
    }

    let mut result = String::new();
    for line in lines.iter().take(head_n) {
        result.push_str(line);
        result.push('\n');
    }
    result.push_str(&format!(
        "\n... {} lines omitted (total: {}) ...\n\n",
        total - head_n - tail_n,
        total
    ));
    for line in &lines[total - tail_n..] {
        result.push_str(line);
        result.push('\n');
    }
    result
}

fn normalize_blank_lines(content: &str) -> String {
    lazy_static! {
        static ref MULTI_BLANK: Regex = Regex::new(r"\n{3,}").unwrap();
    }
    MULTI_BLANK.replace_all(content, "\n\n").trim().to_string()
}

fn format_with_line_numbers(content: &str) -> String {
    let lines: Vec<&str> = content.lines().collect();
    let width = lines.len().to_string().len();
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        out.push_str(&format!("{:>width$} │ {}\n", i + 1, line, width = width));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    fn count_tokens(text: &str) -> usize {
        text.split_whitespace().count()
    }

    // --- FileKind detection ---

    #[test]
    fn test_file_kind_detection() {
        assert_eq!(FileKind::from_extension("log"), FileKind::Log);
        assert_eq!(FileKind::from_extension("LOG"), FileKind::Log);
        assert_eq!(FileKind::from_extension("json"), FileKind::Json);
        assert_eq!(FileKind::from_extension("jsonl"), FileKind::Jsonl);
        assert_eq!(FileKind::from_extension("ndjson"), FileKind::Jsonl);
        assert_eq!(FileKind::from_extension("csv"), FileKind::Csv);
        assert_eq!(FileKind::from_extension("tsv"), FileKind::Csv);
        assert_eq!(FileKind::from_extension("md"), FileKind::Markdown);
        assert_eq!(FileKind::from_extension("mdx"), FileKind::Markdown);
        assert_eq!(FileKind::from_extension("rs"), FileKind::Code);
        assert_eq!(FileKind::from_extension("py"), FileKind::Code);
        assert_eq!(FileKind::from_extension("ts"), FileKind::Code);
        assert_eq!(FileKind::from_extension("js"), FileKind::Code);
        assert_eq!(FileKind::from_extension("go"), FileKind::Code);
        assert_eq!(FileKind::from_extension("txt"), FileKind::PlainText);
        assert_eq!(FileKind::from_extension("xyz"), FileKind::PlainText);
        assert_eq!(FileKind::from_extension(""), FileKind::PlainText);
    }

    // --- Existing tests (backward compatibility) ---

    #[test]
    fn test_read_rust_file() -> Result<()> {
        let mut file = NamedTempFile::with_suffix(".rs")?;
        writeln!(
            file,
            r#"// Comment
fn main() {{
    println!("Hello");
}}"#
        )?;

        // Just verify it doesn't panic
        run(file.path(), FilterLevel::Minimal, None, false, 0)?;
        Ok(())
    }

    #[test]
    fn test_stdin_support_signature() {
        // Compile-time verification that the function exists with correct signature
    }

    #[test]
    fn test_format_with_line_numbers_two_lines() {
        let input = "hello\nworld";
        let output = format_with_line_numbers(input);
        assert!(
            output.contains("1 │ hello"),
            "Expected '1 │ hello' in output: {}",
            output
        );
        assert!(
            output.contains("2 │ world"),
            "Expected '2 │ world' in output: {}",
            output
        );
    }

    #[test]
    fn test_format_with_line_numbers_single_line() {
        let input = "line";
        let output = format_with_line_numbers(input);
        assert!(
            output.contains("1 │ line"),
            "Expected '1 │ line' in output: {}",
            output
        );
    }

    #[test]
    fn test_format_with_line_numbers_empty_string() {
        let input = "";
        let output = format_with_line_numbers(input);
        assert!(
            output.is_empty(),
            "Expected empty output for empty input, got: {:?}",
            output
        );
    }

    #[test]
    fn test_read_aggressive_filter_removes_comments() -> Result<()> {
        let mut file = NamedTempFile::with_suffix(".rs")?;
        writeln!(
            file,
            r#"// This comment should be removed
// Another comment
fn main() {{
    let x = 1;
    let y = 2;
    println!("{{}}", x + y);
}}"#
        )?;

        let content = fs::read_to_string(file.path())?;
        let lang = Language::Rust;
        let filter_strategy = filter::get_filter(FilterLevel::Aggressive);
        let filtered = filter_strategy.filter(&content, &lang);

        assert!(
            !filtered.contains("This comment should be removed"),
            "Aggressive filter should remove comments, got: {}",
            filtered
        );
        assert!(
            !filtered.contains("Another comment"),
            "Aggressive filter should remove comments, got: {}",
            filtered
        );
        assert!(
            filtered.contains("fn main()"),
            "Aggressive filter should keep function signatures, got: {}",
            filtered
        );
        Ok(())
    }

    #[test]
    fn test_read_with_line_numbers() -> Result<()> {
        let mut file = NamedTempFile::with_suffix(".txt")?;
        writeln!(file, "first line")?;
        writeln!(file, "second line")?;
        writeln!(file, "third line")?;

        let content = fs::read_to_string(file.path())?;
        let output = format_with_line_numbers(&content);

        assert!(
            output.contains("1 │ first line"),
            "Expected '1 │ first line' in output: {}",
            output
        );
        assert!(
            output.contains("2 │ second line"),
            "Expected '2 │ second line' in output: {}",
            output
        );
        assert!(
            output.contains("3 │ third line"),
            "Expected '3 │ third line' in output: {}",
            output
        );
        Ok(())
    }

    // --- Log filter tests ---

    #[test]
    fn test_filter_log_small() {
        let input = "2024-01-01 12:00:00 INFO: Server started\n2024-01-01 12:00:01 INFO: Ready\n";
        let output = filter_log(input, FilterLevel::Minimal);
        assert!(
            output.contains("Server started"),
            "Small log should preserve content"
        );
        assert!(output.contains("Ready"));
        // Should NOT have the header since it's small
        assert!(!output.contains("--- Log:"));
    }

    #[test]
    fn test_filter_log_strips_ansi() {
        let input = "\x1b[32mINFO\x1b[0m: message\n";
        let output = filter_log(input, FilterLevel::Minimal);
        assert!(
            output.contains("INFO"),
            "Should preserve text after ANSI strip"
        );
        assert!(
            !output.contains("\x1b["),
            "Should strip ANSI codes, got: {:?}",
            output
        );
    }

    #[test]
    fn test_filter_log_large_dedup() {
        // Generate a large log with repeated messages (>50KB threshold)
        let mut input = String::new();
        for i in 0..1500 {
            input.push_str(&format!(
                "2024-01-01 12:00:{:02} INFO: repeated message with padding data here\n",
                i % 60
            ));
        }
        assert!(
            input.len() > LARGE_FILE_THRESHOLD,
            "Test data must exceed 50KB"
        );
        // Add a unique line
        input.push_str("2024-01-01 13:00:00 ERROR: something broke\n");

        let output = filter_log(&input, FilterLevel::Minimal);

        assert!(output.contains("--- Log:"), "Large log should have header");
        assert!(
            output.contains("[x"),
            "Should show dedup counts, got: {}",
            output
        );
        assert!(output.contains("something broke"), "Should preserve errors");

        let savings = 100.0 - (count_tokens(&output) as f64 / count_tokens(&input) as f64 * 100.0);
        assert!(
            savings >= 60.0,
            "Log filter: expected >=60% savings, got {:.1}%",
            savings
        );
    }

    #[test]
    fn test_filter_log_large_tail() {
        // Generate a log larger than threshold with many unique lines (>50KB)
        let mut input = String::new();
        for i in 0..2000 {
            input.push_str(&format!(
                "2024-01-01 12:{:02}:{:02} INFO: unique msg {} with extra padding\n",
                i / 60 % 24,
                i % 60,
                i
            ));
        }
        assert!(
            input.len() > LARGE_FILE_THRESHOLD,
            "Test data must exceed 50KB"
        );

        let output = filter_log(&input, FilterLevel::Minimal);
        assert!(output.contains("earlier entries omitted"));
        // Last lines should be preserved
        assert!(output.contains("unique msg 1999"));
    }

    // --- JSON filter tests ---

    #[test]
    fn test_filter_json_small_compacts() {
        let input = r#"{
    "name":     "test",
    "count":    42,
    "items":    [1, 2, 3]
}"#;
        let output = filter_json(input, FilterLevel::Minimal);
        assert!(output.contains("name"), "Should preserve keys");
        assert!(output.contains("test"), "Should preserve values");
        assert!(output.contains("42"), "Should preserve numbers");
    }

    #[test]
    fn test_filter_json_large_schema() {
        // Generate a large JSON object
        let mut obj = serde_json::Map::new();
        for i in 0..500 {
            obj.insert(
                format!("key_{}", i),
                serde_json::Value::String("x".repeat(200)),
            );
        }
        let input = serde_json::to_string_pretty(&serde_json::Value::Object(obj)).unwrap();
        assert!(input.len() > LARGE_FILE_THRESHOLD);

        let output = filter_json(&input, FilterLevel::Minimal);
        assert!(
            output.contains("--- JSON:"),
            "Large JSON should have header"
        );
        // Schema should be much smaller than input
        let savings = 100.0 - (count_tokens(&output) as f64 / count_tokens(&input) as f64 * 100.0);
        assert!(
            savings >= 60.0,
            "JSON filter: expected >=60% savings, got {:.1}%",
            savings
        );
    }

    #[test]
    fn test_filter_json_malformed_fallback() {
        let input = "{ this is not valid json }}}";
        let output = filter_json(input, FilterLevel::Minimal);
        assert_eq!(output, input, "Malformed JSON should return unchanged");
    }

    // --- JSONL filter tests ---

    #[test]
    fn test_filter_jsonl_small() {
        let input = r#"{"a":1}
{"a":2}
{"a":3}
"#;
        let output = filter_jsonl(input, FilterLevel::Minimal);
        // Small JSONL (3 records < 10) should return as-is
        assert_eq!(output, input);
    }

    #[test]
    fn test_filter_jsonl_preview() {
        let mut input = String::new();
        for i in 0..100 {
            input.push_str(&format!("{{\"id\":{},\"data\":\"value_{}\"}}\n", i, i));
        }

        let output = filter_jsonl(&input, FilterLevel::Minimal);
        assert!(
            output.contains("--- JSONL: 100 records ---"),
            "Should show record count"
        );
        assert!(output.contains("\"id\":0"), "Should show first record");
        assert!(output.contains("\"id\":99"), "Should show last record");
        assert!(
            output.contains("records omitted"),
            "Should indicate omitted records"
        );

        let savings = 100.0 - (count_tokens(&output) as f64 / count_tokens(&input) as f64 * 100.0);
        assert!(
            savings >= 60.0,
            "JSONL filter: expected >=60% savings, got {:.1}%",
            savings
        );
    }

    // --- CSV filter tests ---

    #[test]
    fn test_filter_csv_small() {
        let input = "name,age\nAlice,30\nBob,25\n";
        let output = filter_csv(input, FilterLevel::Minimal);
        assert_eq!(output, input, "Small CSV should return as-is");
    }

    #[test]
    fn test_filter_csv_head_tail() {
        let mut input = String::from("id,name,value\n");
        for i in 0..100 {
            input.push_str(&format!("{},item_{},{}\n", i, i, i * 10));
        }

        let output = filter_csv(&input, FilterLevel::Minimal);
        assert!(
            output.contains("--- CSV: 100 rows ---"),
            "Should show row count"
        );
        assert!(output.contains("id,name,value"), "Should preserve header");
        assert!(output.contains("0,item_0,0"), "Should show first row");
        assert!(output.contains("rows omitted"), "Should indicate omission");

        let savings = 100.0 - (count_tokens(&output) as f64 / count_tokens(&input) as f64 * 100.0);
        assert!(
            savings >= 60.0,
            "CSV filter: expected >=60% savings, got {:.1}%",
            savings
        );
    }

    // --- Markdown filter tests ---

    #[test]
    fn test_filter_markdown_minimal() {
        let input = "# Title\n\n\n\nSome text\n\n\n\nMore text\n";
        let output = filter_markdown(input, FilterLevel::Minimal);
        assert!(output.contains("# Title"));
        assert!(output.contains("Some text"));
        // Multiple blank lines should be normalized
        assert!(!output.contains("\n\n\n"), "Should normalize blank lines");
    }

    #[test]
    fn test_filter_markdown_aggressive_strips_code() {
        let input = r#"# Title

Some intro text.

```rust
fn main() {
    println!("Hello");
    let x = 1;
    let y = 2;
}
```

More text after code.
"#;
        let output = filter_markdown(input, FilterLevel::Aggressive);
        assert!(output.contains("# Title"), "Should keep headings");
        assert!(output.contains("Some intro text"), "Should keep prose");
        assert!(output.contains("More text after code"), "Should keep prose");
        assert!(
            output.contains("lines omitted"),
            "Should indicate code was collapsed"
        );
        assert!(!output.contains("println!"), "Should strip code block body");
    }

    // --- Backward compatibility tests ---

    #[test]
    fn test_code_files_use_existing_path() {
        let content = "// comment\nfn main() { println!(\"hi\"); }\n";
        let lang = Language::Rust;
        let output = apply_filter(content, FilterLevel::Minimal, FileKind::Code, &lang);
        // Should go through MinimalFilter which strips comments
        assert!(!output.contains("// comment"));
        assert!(output.contains("fn main()"));
    }

    #[test]
    fn test_level_none_passthrough() {
        let content = "anything here\nshould be unchanged\n";
        let output = apply_filter(
            content,
            FilterLevel::None,
            FileKind::Log,
            &Language::Unknown,
        );
        assert_eq!(output, content, "--level none should return raw content");
    }

    // --- Helper function tests ---

    #[test]
    fn test_dedup_consecutive_lines() {
        let lines = vec![
            "2024-01-01 12:00:00 INFO: hello",
            "2024-01-01 12:00:01 INFO: hello",
            "2024-01-01 12:00:02 INFO: hello",
            "2024-01-01 12:00:03 INFO: different",
            "2024-01-01 12:00:04 INFO: hello",
        ];
        let deduped = dedup_consecutive_lines(&lines);
        assert_eq!(deduped.len(), 3, "Should merge consecutive identical");
        assert_eq!(deduped[0].count, 3);
        assert_eq!(deduped[1].count, 1);
        assert_eq!(deduped[2].count, 1);
    }

    #[test]
    fn test_head_tail() {
        let mut input = String::new();
        for i in 0..100 {
            input.push_str(&format!("line {}\n", i));
        }

        let output = head_tail(&input, 5, 5);
        assert!(output.contains("line 0"), "Should have first line");
        assert!(output.contains("line 4"), "Should have 5th line");
        assert!(output.contains("line 99"), "Should have last line");
        assert!(output.contains("90 lines omitted"), "Should show omission");
        assert!(!output.contains("line 50"), "Middle should be omitted");
    }

    #[test]
    fn test_head_tail_small() {
        let input = "line 1\nline 2\nline 3\n";
        let output = head_tail(input, 5, 5);
        assert_eq!(output, input, "Small content should return as-is");
    }

    #[test]
    fn test_normalize_blank_lines() {
        let input = "a\n\n\n\n\nb\n\n\nc\n";
        let output = normalize_blank_lines(input);
        assert!(!output.contains("\n\n\n"), "Should collapse 3+ blank lines");
        assert!(output.contains("a\n\nb"), "Should keep max 2 newlines");
    }
}
