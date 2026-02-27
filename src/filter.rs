use lazy_static::lazy_static;
use regex::Regex;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterLevel {
    None,
    Minimal,
    Aggressive,
}

impl FromStr for FilterLevel {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "none" => Ok(FilterLevel::None),
            "minimal" => Ok(FilterLevel::Minimal),
            "aggressive" => Ok(FilterLevel::Aggressive),
            _ => Err(format!("Unknown filter level: {}", s)),
        }
    }
}

impl std::fmt::Display for FilterLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FilterLevel::None => write!(f, "none"),
            FilterLevel::Minimal => write!(f, "minimal"),
            FilterLevel::Aggressive => write!(f, "aggressive"),
        }
    }
}

pub trait FilterStrategy {
    fn filter(&self, content: &str, lang: &Language) -> String;
    #[allow(dead_code)]
    fn name(&self) -> &'static str;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Rust,
    Python,
    JavaScript,
    TypeScript,
    Go,
    C,
    Cpp,
    Java,
    Ruby,
    Shell,
    Unknown,
}

impl Language {
    pub fn from_extension(ext: &str) -> Self {
        match ext.to_lowercase().as_str() {
            "rs" => Language::Rust,
            "py" | "pyw" => Language::Python,
            "js" | "mjs" | "cjs" => Language::JavaScript,
            "ts" | "tsx" => Language::TypeScript,
            "go" => Language::Go,
            "c" | "h" => Language::C,
            "cpp" | "cc" | "cxx" | "hpp" | "hh" => Language::Cpp,
            "java" => Language::Java,
            "rb" => Language::Ruby,
            "sh" | "bash" | "zsh" => Language::Shell,
            _ => Language::Unknown,
        }
    }

    pub fn comment_patterns(&self) -> CommentPatterns {
        match self {
            Language::Rust => CommentPatterns {
                line: Some("//"),
                block_start: Some("/*"),
                block_end: Some("*/"),
                doc_line: Some("///"),
                doc_block_start: Some("/**"),
            },
            Language::Python => CommentPatterns {
                line: Some("#"),
                block_start: Some("\"\"\""),
                block_end: Some("\"\"\""),
                doc_line: None,
                doc_block_start: Some("\"\"\""),
            },
            Language::JavaScript
            | Language::TypeScript
            | Language::Go
            | Language::C
            | Language::Cpp
            | Language::Java => CommentPatterns {
                line: Some("//"),
                block_start: Some("/*"),
                block_end: Some("*/"),
                doc_line: None,
                doc_block_start: Some("/**"),
            },
            Language::Ruby => CommentPatterns {
                line: Some("#"),
                block_start: Some("=begin"),
                block_end: Some("=end"),
                doc_line: None,
                doc_block_start: None,
            },
            Language::Shell => CommentPatterns {
                line: Some("#"),
                block_start: None,
                block_end: None,
                doc_line: None,
                doc_block_start: None,
            },
            Language::Unknown => CommentPatterns {
                line: Some("//"),
                block_start: Some("/*"),
                block_end: Some("*/"),
                doc_line: None,
                doc_block_start: None,
            },
        }
    }
}

#[derive(Debug, Clone)]
pub struct CommentPatterns {
    pub line: Option<&'static str>,
    pub block_start: Option<&'static str>,
    pub block_end: Option<&'static str>,
    pub doc_line: Option<&'static str>,
    pub doc_block_start: Option<&'static str>,
}

pub struct NoFilter;

impl FilterStrategy for NoFilter {
    fn filter(&self, content: &str, _lang: &Language) -> String {
        content.to_string()
    }

    fn name(&self) -> &'static str {
        "none"
    }
}

pub struct MinimalFilter;

lazy_static! {
    static ref MULTIPLE_BLANK_LINES: Regex = Regex::new(r"\n{3,}").unwrap();
    static ref TRAILING_WHITESPACE: Regex = Regex::new(r"[ \t]+$").unwrap();
}

impl FilterStrategy for MinimalFilter {
    fn filter(&self, content: &str, lang: &Language) -> String {
        let patterns = lang.comment_patterns();
        let mut result = String::with_capacity(content.len());
        let mut in_block_comment = false;
        let mut in_docstring = false;

        for line in content.lines() {
            let trimmed = line.trim();

            // Handle block comments
            if let (Some(start), Some(end)) = (patterns.block_start, patterns.block_end) {
                if !in_docstring
                    && trimmed.contains(start)
                    && !trimmed.starts_with(patterns.doc_block_start.unwrap_or("###"))
                {
                    in_block_comment = true;
                }
                if in_block_comment {
                    if trimmed.contains(end) {
                        in_block_comment = false;
                    }
                    continue;
                }
            }

            // Handle Python docstrings (keep them in minimal mode)
            if *lang == Language::Python && trimmed.starts_with("\"\"\"") {
                in_docstring = !in_docstring;
                result.push_str(line);
                result.push('\n');
                continue;
            }

            if in_docstring {
                result.push_str(line);
                result.push('\n');
                continue;
            }

            // Skip single-line comments (but keep doc comments)
            if let Some(line_comment) = patterns.line {
                if trimmed.starts_with(line_comment) {
                    // Keep doc comments
                    if let Some(doc) = patterns.doc_line {
                        if trimmed.starts_with(doc) {
                            result.push_str(line);
                            result.push('\n');
                        }
                    }
                    continue;
                }
            }

            // Skip empty lines at this point, we'll normalize later
            if trimmed.is_empty() {
                result.push('\n');
                continue;
            }

            result.push_str(line);
            result.push('\n');
        }

        // Normalize multiple blank lines to max 2
        let result = MULTIPLE_BLANK_LINES.replace_all(&result, "\n\n");
        result.trim().to_string()
    }

    fn name(&self) -> &'static str {
        "minimal"
    }
}

pub struct AggressiveFilter;

lazy_static! {
    static ref IMPORT_PATTERN: Regex =
        Regex::new(r"^(use |import |from |require\(|#include)").unwrap();
    static ref FUNC_SIGNATURE: Regex = Regex::new(
        r"^(pub\s+)?(async\s+)?(fn|def|function|func|class|struct|enum|trait|interface|type)\s+\w+"
    )
    .unwrap();
}

impl FilterStrategy for AggressiveFilter {
    fn filter(&self, content: &str, lang: &Language) -> String {
        let minimal = MinimalFilter.filter(content, lang);
        let mut result = String::with_capacity(minimal.len() / 2);
        let mut brace_depth = 0;
        let mut in_impl_body = false;

        for line in minimal.lines() {
            let trimmed = line.trim();

            // Always keep imports
            if IMPORT_PATTERN.is_match(trimmed) {
                result.push_str(line);
                result.push('\n');
                continue;
            }

            // Always keep function/struct/class signatures
            if FUNC_SIGNATURE.is_match(trimmed) {
                result.push_str(line);
                result.push('\n');
                in_impl_body = true;
                brace_depth = 0;
                continue;
            }

            // Track brace depth for implementation bodies
            let open_braces = trimmed.matches('{').count();
            let close_braces = trimmed.matches('}').count();

            if in_impl_body {
                brace_depth += open_braces as i32;
                brace_depth -= close_braces as i32;

                // Only keep the opening and closing braces
                if brace_depth <= 1 && (trimmed == "{" || trimmed == "}" || trimmed.ends_with('{'))
                {
                    result.push_str(line);
                    result.push('\n');
                }

                if brace_depth <= 0 {
                    in_impl_body = false;
                    if !trimmed.is_empty() && trimmed != "}" {
                        result.push_str("    // ... implementation\n");
                    }
                }
                continue;
            }

            // Keep type definitions, constants, etc.
            if trimmed.starts_with("const ")
                || trimmed.starts_with("static ")
                || trimmed.starts_with("let ")
                || trimmed.starts_with("pub const ")
                || trimmed.starts_with("pub static ")
            {
                result.push_str(line);
                result.push('\n');
            }
        }

        result.trim().to_string()
    }

    fn name(&self) -> &'static str {
        "aggressive"
    }
}

pub fn get_filter(level: FilterLevel) -> Box<dyn FilterStrategy> {
    match level {
        FilterLevel::None => Box::new(NoFilter),
        FilterLevel::Minimal => Box::new(MinimalFilter),
        FilterLevel::Aggressive => Box::new(AggressiveFilter),
    }
}

pub fn smart_truncate(content: &str, max_lines: usize, _lang: &Language) -> String {
    let lines: Vec<&str> = content.lines().collect();
    if lines.len() <= max_lines {
        return content.to_string();
    }

    let mut result = Vec::with_capacity(max_lines);
    let mut kept_lines = 0;
    let mut skipped_section = false;

    for line in &lines {
        let trimmed = line.trim();

        // Always keep signatures and important structural elements
        let is_important = FUNC_SIGNATURE.is_match(trimmed)
            || IMPORT_PATTERN.is_match(trimmed)
            || trimmed.starts_with("pub ")
            || trimmed.starts_with("export ")
            || trimmed == "}"
            || trimmed == "{";

        if is_important || kept_lines < max_lines / 2 {
            if skipped_section {
                result.push(format!(
                    "    // ... {} lines omitted",
                    lines.len() - kept_lines
                ));
                skipped_section = false;
            }
            result.push((*line).to_string());
            kept_lines += 1;
        } else {
            skipped_section = true;
        }

        if kept_lines >= max_lines - 1 {
            break;
        }
    }

    if skipped_section || kept_lines < lines.len() {
        result.push(format!(
            "// ... {} more lines (total: {})",
            lines.len() - kept_lines,
            lines.len()
        ));
    }

    result.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_filter_level_parsing() {
        assert_eq!(FilterLevel::from_str("none").unwrap(), FilterLevel::None);
        assert_eq!(
            FilterLevel::from_str("minimal").unwrap(),
            FilterLevel::Minimal
        );
        assert_eq!(
            FilterLevel::from_str("aggressive").unwrap(),
            FilterLevel::Aggressive
        );
    }

    #[test]
    fn test_language_detection() {
        assert_eq!(Language::from_extension("rs"), Language::Rust);
        assert_eq!(Language::from_extension("py"), Language::Python);
        assert_eq!(Language::from_extension("js"), Language::JavaScript);
    }

    #[test]
    fn test_minimal_filter_removes_comments() {
        let code = r#"
// This is a comment
fn main() {
    println!("Hello");
}
"#;
        let filter = MinimalFilter;
        let result = filter.filter(code, &Language::Rust);
        assert!(!result.contains("// This is a comment"));
        assert!(result.contains("fn main()"));
    }

    // ── FilterLevel::from_str case insensitivity ──────────────────────

    #[test]
    fn test_filter_level_from_str_case_insensitive() {
        // Mixed-case variants should all parse correctly
        assert_eq!(FilterLevel::from_str("None").unwrap(), FilterLevel::None);
        assert_eq!(FilterLevel::from_str("NONE").unwrap(), FilterLevel::None);
        assert_eq!(FilterLevel::from_str("NoNe").unwrap(), FilterLevel::None);
        assert_eq!(
            FilterLevel::from_str("Minimal").unwrap(),
            FilterLevel::Minimal
        );
        assert_eq!(
            FilterLevel::from_str("MINIMAL").unwrap(),
            FilterLevel::Minimal
        );
        assert_eq!(
            FilterLevel::from_str("mInImAl").unwrap(),
            FilterLevel::Minimal
        );
        assert_eq!(
            FilterLevel::from_str("Aggressive").unwrap(),
            FilterLevel::Aggressive
        );
        assert_eq!(
            FilterLevel::from_str("AGGRESSIVE").unwrap(),
            FilterLevel::Aggressive
        );
        assert_eq!(
            FilterLevel::from_str("AgGrEsSiVe").unwrap(),
            FilterLevel::Aggressive
        );
    }

    // ── FilterLevel::from_str invalid value ───────────────────────────

    #[test]
    fn test_filter_level_from_str_invalid_returns_error() {
        assert!(FilterLevel::from_str("unknown").is_err());
        assert!(FilterLevel::from_str("").is_err());
        assert!(FilterLevel::from_str("max").is_err());
        assert!(FilterLevel::from_str("moderate").is_err());

        let err = FilterLevel::from_str("bogus").unwrap_err();
        assert!(
            err.contains("bogus"),
            "Error message should contain the invalid value, got: {}",
            err
        );
    }

    // ── FilterLevel Display trait ─────────────────────────────────────

    #[test]
    fn test_filter_level_display() {
        assert_eq!(format!("{}", FilterLevel::None), "none");
        assert_eq!(format!("{}", FilterLevel::Minimal), "minimal");
        assert_eq!(format!("{}", FilterLevel::Aggressive), "aggressive");
    }

    // ── Language::from_extension all extensions ────────────────────────

    #[test]
    fn test_language_from_extension_all() {
        // Rust
        assert_eq!(Language::from_extension("rs"), Language::Rust);

        // Python
        assert_eq!(Language::from_extension("py"), Language::Python);
        assert_eq!(Language::from_extension("pyw"), Language::Python);

        // JavaScript
        assert_eq!(Language::from_extension("js"), Language::JavaScript);
        assert_eq!(Language::from_extension("mjs"), Language::JavaScript);
        assert_eq!(Language::from_extension("cjs"), Language::JavaScript);

        // TypeScript
        assert_eq!(Language::from_extension("ts"), Language::TypeScript);
        assert_eq!(Language::from_extension("tsx"), Language::TypeScript);

        // Go
        assert_eq!(Language::from_extension("go"), Language::Go);

        // C
        assert_eq!(Language::from_extension("c"), Language::C);
        assert_eq!(Language::from_extension("h"), Language::C);

        // C++
        assert_eq!(Language::from_extension("cpp"), Language::Cpp);
        assert_eq!(Language::from_extension("cc"), Language::Cpp);
        assert_eq!(Language::from_extension("cxx"), Language::Cpp);
        assert_eq!(Language::from_extension("hpp"), Language::Cpp);
        assert_eq!(Language::from_extension("hh"), Language::Cpp);

        // Java
        assert_eq!(Language::from_extension("java"), Language::Java);

        // Ruby
        assert_eq!(Language::from_extension("rb"), Language::Ruby);

        // Shell
        assert_eq!(Language::from_extension("sh"), Language::Shell);
        assert_eq!(Language::from_extension("bash"), Language::Shell);
        assert_eq!(Language::from_extension("zsh"), Language::Shell);
    }

    // ── Language::from_extension unknown ───────────────────────────────

    #[test]
    fn test_language_from_extension_unknown() {
        assert_eq!(Language::from_extension("xyz"), Language::Unknown);
        assert_eq!(Language::from_extension(""), Language::Unknown);
        assert_eq!(Language::from_extension("txt"), Language::Unknown);
        assert_eq!(Language::from_extension("md"), Language::Unknown);
        assert_eq!(Language::from_extension("toml"), Language::Unknown);
    }

    // ── Language::from_extension case insensitivity ────────────────────

    #[test]
    fn test_language_from_extension_case_insensitive() {
        assert_eq!(Language::from_extension("RS"), Language::Rust);
        assert_eq!(Language::from_extension("Rs"), Language::Rust);
        assert_eq!(Language::from_extension("PY"), Language::Python);
        assert_eq!(Language::from_extension("Js"), Language::JavaScript);
        assert_eq!(Language::from_extension("TS"), Language::TypeScript);
        assert_eq!(Language::from_extension("GO"), Language::Go);
        assert_eq!(Language::from_extension("CPP"), Language::Cpp);
        assert_eq!(Language::from_extension("JAVA"), Language::Java);
        assert_eq!(Language::from_extension("RB"), Language::Ruby);
        assert_eq!(Language::from_extension("SH"), Language::Shell);
    }

    // ── Language::comment_patterns Rust ────────────────────────────────

    #[test]
    fn test_comment_patterns_rust() {
        let patterns = Language::Rust.comment_patterns();
        assert_eq!(patterns.line, Some("//"));
        assert_eq!(patterns.block_start, Some("/*"));
        assert_eq!(patterns.block_end, Some("*/"));
        assert_eq!(patterns.doc_line, Some("///"));
        assert_eq!(patterns.doc_block_start, Some("/**"));
    }

    // ── Language::comment_patterns Python ──────────────────────────────

    #[test]
    fn test_comment_patterns_python() {
        let patterns = Language::Python.comment_patterns();
        assert_eq!(patterns.line, Some("#"));
        assert_eq!(patterns.block_start, Some("\"\"\""));
        assert_eq!(patterns.block_end, Some("\"\"\""));
        assert_eq!(patterns.doc_line, None);
        assert_eq!(patterns.doc_block_start, Some("\"\"\""));
    }

    // ── Language::comment_patterns Shell ───────────────────────────────

    #[test]
    fn test_comment_patterns_shell() {
        let patterns = Language::Shell.comment_patterns();
        assert_eq!(patterns.line, Some("#"));
        assert_eq!(patterns.block_start, None);
        assert_eq!(patterns.block_end, None);
        assert_eq!(patterns.doc_line, None);
        assert_eq!(patterns.doc_block_start, None);
    }

    // ── MinimalFilter: removes single-line comments in Rust ───────────

    #[test]
    fn test_minimal_filter_removes_single_line_comments_rust() {
        let code = "// a standalone comment\nfn foo() {}\n// another comment\nlet x = 1;\n";
        let filter = MinimalFilter;
        let result = filter.filter(code, &Language::Rust);
        assert!(
            !result.contains("// a standalone comment"),
            "Single-line comment should be removed"
        );
        assert!(
            !result.contains("// another comment"),
            "Single-line comment should be removed"
        );
        assert!(result.contains("fn foo()"));
        assert!(result.contains("let x = 1;"));
    }

    // ── MinimalFilter: removes block comments in Rust ─────────────────

    #[test]
    fn test_minimal_filter_removes_block_comments_rust() {
        let code = "fn before() {}\n/* this is\na block comment */\nfn after() {}\n";
        let filter = MinimalFilter;
        let result = filter.filter(code, &Language::Rust);
        assert!(
            !result.contains("block comment"),
            "Block comment content should be removed"
        );
        assert!(result.contains("fn before()"));
        assert!(result.contains("fn after()"));
    }

    // ── MinimalFilter: keeps doc comments (///) in Rust ───────────────

    #[test]
    fn test_minimal_filter_keeps_doc_comments_rust() {
        let code = "/// This is a doc comment\nfn documented() {}\n// regular comment\n";
        let filter = MinimalFilter;
        let result = filter.filter(code, &Language::Rust);
        assert!(
            result.contains("/// This is a doc comment"),
            "Doc comments should be preserved"
        );
        assert!(
            !result.contains("// regular comment"),
            "Regular comments should be removed"
        );
        assert!(result.contains("fn documented()"));
    }

    // ── MinimalFilter: Python # comments removed, docstrings kept ─────

    #[test]
    fn test_minimal_filter_python_comments_and_docstrings() {
        let code = "# a python comment\ndef foo():\n    \"\"\"A docstring.\"\"\"\n    pass\n";
        let filter = MinimalFilter;
        let result = filter.filter(code, &Language::Python);
        assert!(
            !result.contains("# a python comment"),
            "Python hash comments should be removed"
        );
        assert!(
            result.contains("\"\"\""),
            "Python docstrings should be preserved"
        );
        assert!(result.contains("def foo():"));
    }

    // ── MinimalFilter: normalizes multiple blank lines ─────────────────

    #[test]
    fn test_minimal_filter_normalizes_blank_lines() {
        let code = "fn a() {}\n\n\n\n\n\nfn b() {}\n";
        let filter = MinimalFilter;
        let result = filter.filter(code, &Language::Rust);
        // After normalization, there should be at most 2 consecutive newlines
        // (which means at most 1 blank line between content lines)
        assert!(
            !result.contains("\n\n\n"),
            "Should normalize to max 2 consecutive newlines, got: {:?}",
            result
        );
        assert!(result.contains("fn a()"));
        assert!(result.contains("fn b()"));
    }

    // ── MinimalFilter: empty input returns empty string ────────────────

    #[test]
    fn test_minimal_filter_empty_input() {
        let filter = MinimalFilter;
        let result = filter.filter("", &Language::Rust);
        assert_eq!(result, "", "Empty input should produce empty output");
    }

    // ── AggressiveFilter: keeps imports/use statements ─────────────────

    #[test]
    fn test_aggressive_filter_keeps_imports() {
        let code = "use std::io;\nimport os\nfrom pathlib import Path\nrequire('fs')\n#include <stdio.h>\nlet x = 42;\n";
        let filter = AggressiveFilter;
        let result = filter.filter(code, &Language::Rust);
        assert!(result.contains("use std::io;"), "Rust use should be kept");
        assert!(result.contains("import os"), "import should be kept");
        assert!(
            result.contains("from pathlib import Path"),
            "from import should be kept"
        );
        assert!(result.contains("require('fs')"), "require should be kept");
        assert!(
            result.contains("#include <stdio.h>"),
            "#include should be kept"
        );
    }

    // ── AggressiveFilter: keeps function signatures ────────────────────

    #[test]
    fn test_aggressive_filter_keeps_function_signatures() {
        let code = "fn hello() {\n    println!(\"hi\");\n}\n\npub fn world() {\n    println!(\"world\");\n}\n";
        let filter = AggressiveFilter;
        let result = filter.filter(code, &Language::Rust);
        assert!(
            result.contains("fn hello()"),
            "Function signature should be kept"
        );
        assert!(
            result.contains("pub fn world()"),
            "Pub function signature should be kept"
        );
    }

    // ── AggressiveFilter: removes function bodies ──────────────────────

    #[test]
    fn test_aggressive_filter_removes_function_bodies() {
        // The aggressive filter keeps the signature and strips interior
        // lines that are not structural (braces, signatures, imports).
        // It emits a "// ... implementation" marker when exiting a body.
        let code = "fn compute() {\n    let a = 1;\n    let b = 2;\n    println!(\"{}\", c);\n}\n";
        let filter = AggressiveFilter;
        let result = filter.filter(code, &Language::Rust);
        assert!(
            result.contains("fn compute()"),
            "Function signature should be kept"
        );
        // The println call (non-structural) should not appear
        assert!(
            !result.contains("println!"),
            "Non-structural body lines should be removed"
        );
        // The aggressive filter produces an implementation marker
        // or closing brace to indicate body was stripped
        let total_lines = result.lines().count();
        let input_lines = code.lines().count();
        assert!(
            total_lines < input_lines,
            "Aggressive filter should reduce total line count (got {} from {})",
            total_lines,
            input_lines
        );
    }

    // ── AggressiveFilter: keeps const/static declarations ──────────────

    #[test]
    fn test_aggressive_filter_keeps_const_static() {
        let code = "const MAX: usize = 100;\nstatic GLOBAL: &str = \"hello\";\npub const PI: f64 = 3.14;\npub static COUNT: u32 = 0;\nlet local = 42;\n";
        let filter = AggressiveFilter;
        let result = filter.filter(code, &Language::Rust);
        assert!(
            result.contains("const MAX: usize = 100;"),
            "const should be kept"
        );
        assert!(
            result.contains("static GLOBAL: &str = \"hello\";"),
            "static should be kept"
        );
        assert!(
            result.contains("pub const PI: f64 = 3.14;"),
            "pub const should be kept"
        );
        assert!(
            result.contains("pub static COUNT: u32 = 0;"),
            "pub static should be kept"
        );
        assert!(
            result.contains("let local = 42;"),
            "let binding should be kept"
        );
    }

    // ── AggressiveFilter: empty input returns empty string ─────────────

    #[test]
    fn test_aggressive_filter_empty_input() {
        let filter = AggressiveFilter;
        let result = filter.filter("", &Language::Rust);
        assert_eq!(result, "", "Empty input should produce empty output");
    }

    // ── NoFilter: returns content unchanged ────────────────────────────

    #[test]
    fn test_no_filter_returns_unchanged() {
        let code = "// comment\nfn main() {\n    /* block */\n    println!(\"hello\");\n}\n";
        let filter = NoFilter;
        let result = filter.filter(code, &Language::Rust);
        assert_eq!(result, code, "NoFilter should return content unchanged");
    }

    // ── get_filter: returns correct filter type for each level ─────────

    #[test]
    fn test_get_filter_returns_correct_type() {
        let none_filter = get_filter(FilterLevel::None);
        assert_eq!(none_filter.name(), "none");

        let minimal_filter = get_filter(FilterLevel::Minimal);
        assert_eq!(minimal_filter.name(), "minimal");

        let aggressive_filter = get_filter(FilterLevel::Aggressive);
        assert_eq!(aggressive_filter.name(), "aggressive");
    }

    // ── smart_truncate: short content returned unchanged ───────────────

    #[test]
    fn test_smart_truncate_short_content_unchanged() {
        let content = "line 1\nline 2\nline 3\n";
        let result = smart_truncate(content, 10, &Language::Rust);
        assert_eq!(
            result, content,
            "Content shorter than max_lines should be returned unchanged"
        );
    }

    // ── smart_truncate: long content truncated with indicator ──────────

    #[test]
    fn test_smart_truncate_long_content_has_omitted_indicator() {
        let lines: Vec<String> = (0..100)
            .map(|i| format!("    let x{} = {};", i, i))
            .collect();
        let content = lines.join("\n");
        let result = smart_truncate(&content, 10, &Language::Rust);

        // The result should be shorter than the original
        let result_line_count = result.lines().count();
        assert!(
            result_line_count <= 15,
            "Truncated result should be much shorter than 100 lines, got {}",
            result_line_count
        );

        // Should contain some form of omission indicator
        let has_omitted = result.contains("lines omitted") || result.contains("more lines");
        assert!(
            has_omitted,
            "Truncated output should contain omission indicator, got:\n{}",
            result
        );
    }

    // ── smart_truncate: important lines kept when truncating ───────────

    #[test]
    fn test_smart_truncate_keeps_important_lines() {
        let mut lines = Vec::new();
        lines.push("use std::io;".to_string());
        // Add many unimportant body lines
        for i in 0..50 {
            lines.push(format!("    let val{} = {};", i, i));
        }
        lines.push("fn important_function() {".to_string());
        for i in 50..80 {
            lines.push(format!("    let val{} = {};", i, i));
        }
        lines.push("}".to_string());

        let content = lines.join("\n");
        let result = smart_truncate(&content, 15, &Language::Rust);

        assert!(
            result.contains("use std::io;"),
            "Import statement should be preserved in truncated output"
        );
        assert!(
            result.contains("fn important_function()"),
            "Function signature should be preserved in truncated output"
        );
    }
}
