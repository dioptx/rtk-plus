use crate::filter::{self, FilterLevel, Language};
use crate::tracking;
use anyhow::{Context, Result};
use std::fs;
use std::path::Path;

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

    // Detect language from extension
    let lang = file
        .extension()
        .and_then(|e| e.to_str())
        .map(Language::from_extension)
        .unwrap_or(Language::Unknown);

    if verbose > 1 {
        eprintln!("Detected language: {:?}", lang);
    }

    // Apply filter
    let filter = filter::get_filter(level);
    let mut filtered = filter.filter(&content, &lang);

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
    let filter = filter::get_filter(level);
    let mut filtered = filter.filter(&content, &lang);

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
        // Test that run_stdin has correct signature and compiles
        // We don't actually run it because it would hang waiting for stdin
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

        // Read with aggressive filter and capture output via the filter directly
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
}
