use crate::tracking;
use anyhow::{Context, Result};
use lazy_static::lazy_static;
use regex::Regex;
use std::process::Command;

lazy_static! {
    static ref VIRTUAL_FS: Regex = Regex::new(
        r"(?x)
        ^(tmpfs|devtmpfs|devfs|map\s|none|
          overlay|shm|nsfs|cgroup|proc|sysfs|
          securityfs|debugfs|fusectl|configfs|
          hugetlbfs|mqueue|pstore|binfmt_misc|
          autofs|tracefs|squashfs)
    "
    )
    .unwrap();
}

pub fn run_du(args: &[String], verbose: u8) -> Result<()> {
    let timer = tracking::TimedExecution::start();

    let mut cmd = Command::new("du");
    for arg in args {
        cmd.arg(arg);
    }

    if verbose > 0 {
        eprintln!("Running: du {}", args.join(" "));
    }

    let output = cmd.output().context("Failed to run du")?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let raw = format!("{}\n{}", stdout, stderr);

    let filtered = filter_du_output(&stdout);

    // Show permission errors from stderr if any
    let err_lines: Vec<&str> = stderr
        .lines()
        .filter(|l| l.contains("Permission denied") || l.contains("Operation not permitted"))
        .collect();

    let mut final_output = filtered.clone();
    if !err_lines.is_empty() {
        final_output.push_str(&format!(
            "\n⚠ {} permission errors suppressed",
            err_lines.len()
        ));
    }

    println!("{}", final_output);

    timer.track(
        &format!("du {}", args.join(" ")),
        &format!("rtk du {}", args.join(" ")),
        &raw,
        &final_output,
    );

    if !output.status.success() {
        // du often returns non-zero on permission errors but still has useful output
        // Only exit non-zero if stdout was empty
        if stdout.trim().is_empty() {
            std::process::exit(output.status.code().unwrap_or(1));
        }
    }

    Ok(())
}

pub fn run_df(args: &[String], verbose: u8) -> Result<()> {
    let timer = tracking::TimedExecution::start();

    let mut cmd = Command::new("df");
    for arg in args {
        cmd.arg(arg);
    }

    if verbose > 0 {
        eprintln!("Running: df {}", args.join(" "));
    }

    let output = cmd.output().context("Failed to run df")?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let raw = format!("{}\n{}", stdout, stderr);

    let filtered = filter_df_output(&stdout);
    println!("{}", filtered);

    timer.track(
        &format!("df {}", args.join(" ")),
        &format!("rtk df {}", args.join(" ")),
        &raw,
        &filtered,
    );

    if !output.status.success() {
        std::process::exit(output.status.code().unwrap_or(1));
    }

    Ok(())
}

fn filter_du_output(output: &str) -> String {
    let mut entries: Vec<(String, String, u64)> = Vec::new(); // (size_str, path, sort_key)

    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        // du output: SIZE\tPATH or SIZE PATH
        let parts: Vec<&str> = trimmed
            .splitn(2, |c: char| {
                c == '\t' || (c == ' ' && !trimmed.starts_with(' '))
            })
            .collect();
        if parts.len() >= 2 {
            let size_str = parts[0].trim();
            let path = parts[1].trim();
            let sort_key = parse_size_for_sort(size_str);
            entries.push((size_str.to_string(), path.to_string(), sort_key));
        }
    }

    if entries.is_empty() {
        return "du: no entries".to_string();
    }

    // Sort by size descending
    entries.sort_by(|a, b| b.2.cmp(&a.2));

    let total = entries.len();
    let show_count = 10.min(total);

    let mut result = String::new();
    result.push_str(&format!("du: {} entries (top {})\n", total, show_count));

    for (size, path, _) in entries.iter().take(show_count) {
        result.push_str(&format!("  {:>8}  {}\n", size, path));
    }

    if total > 10 {
        // Aggregate remaining
        let remaining: u64 = entries.iter().skip(10).map(|(_, _, k)| k).sum();
        let remaining_display = format_bytes(remaining);
        result.push_str(&format!(
            "  ... +{} items ({} combined)\n",
            total - 10,
            remaining_display
        ));
    }

    result.trim_end().to_string()
}

fn filter_df_output(output: &str) -> String {
    let mut lines: Vec<&str> = output.lines().collect();
    if lines.is_empty() {
        return "df: no filesystems".to_string();
    }

    let header = lines.remove(0);

    // Detect column layout from header
    // Linux: Filesystem Size Used Avail Use% Mounted on  (6+ cols, Use% at index 4)
    // macOS: Filesystem Size Used Avail Capacity iused ifree %iused Mounted on (9+ cols)
    let header_parts: Vec<&str> = header.split_whitespace().collect();
    let is_macos = header_parts
        .iter()
        .any(|&h| h == "Capacity" || h == "iused");
    let pct_col = if is_macos {
        // Capacity is index 4 on macOS (with -h), or detect dynamically
        header_parts.iter().position(|&h| h == "Capacity")
    } else {
        header_parts.iter().position(|&h| h == "Use%")
    };
    // Mounted on is always the last column(s)
    let mount_col = if is_macos {
        header_parts
            .iter()
            .position(|&h| h == "Mounted")
            .unwrap_or(8)
    } else {
        header_parts
            .iter()
            .position(|&h| h == "Mounted")
            .unwrap_or(5)
    };

    let mut real_disks: Vec<String> = Vec::new();
    let mut virtual_count: usize = 0;

    for line in &lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let fs_name = trimmed.split_whitespace().next().unwrap_or("");

        if VIRTUAL_FS.is_match(fs_name) || fs_name == "Filesystem" {
            virtual_count += 1;
            continue;
        }

        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() >= 6 {
            let fs = parts[0];
            let size = parts.get(1).unwrap_or(&"-");
            let used = parts.get(2).unwrap_or(&"-");
            let avail = parts.get(3).unwrap_or(&"-");
            let use_pct = pct_col.and_then(|i| parts.get(i)).unwrap_or(&"0%");
            let mount = parts[mount_col..].join(" ");

            let pct_num: u32 = use_pct.trim_end_matches('%').parse().unwrap_or(0);
            let warning = if pct_num >= 90 {
                " ❗"
            } else if pct_num >= 80 {
                " ⚠"
            } else {
                ""
            };

            real_disks.push(format!(
                "  {} {} ({} used, {} free, {}){} on {}",
                fs, size, used, avail, use_pct, warning, mount
            ));
        } else {
            real_disks.push(format!("  {}", trimmed));
        }
    }

    let mut result = String::new();
    result.push_str(&format!("df: {} real filesystem(s)", real_disks.len()));
    if virtual_count > 0 {
        result.push_str(&format!(", {} virtual hidden", virtual_count));
    }
    result.push('\n');

    for disk in &real_disks {
        result.push_str(&format!("{}\n", disk));
    }

    result.trim_end().to_string()
}

/// Parse human-readable size string for sorting (e.g., "4.5G", "128M", "500K", "1024")
fn parse_size_for_sort(s: &str) -> u64 {
    let s = s.trim();
    if s.is_empty() {
        return 0;
    }

    let last = s.chars().last().unwrap_or('0');
    let multiplier = match last {
        'T' | 't' => 1_000_000_000_000u64,
        'G' | 'g' => 1_000_000_000,
        'M' | 'm' => 1_000_000,
        'K' | 'k' => 1_000,
        'B' | 'b' => 1,
        _ => 1, // raw bytes or blocks
    };

    let num_str = if last.is_ascii_alphabetic() {
        &s[..s.len() - 1]
    } else {
        s
    };

    num_str
        .parse::<f64>()
        .map(|n| (n * multiplier as f64) as u64)
        .unwrap_or(0)
}

/// Format bytes into human-readable string
fn format_bytes(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1}G", bytes as f64 / 1_000_000_000.0)
    } else if bytes >= 1_000_000 {
        format!("{:.1}M", bytes as f64 / 1_000_000.0)
    } else if bytes >= 1_000 {
        format!("{:.1}K", bytes as f64 / 1_000.0)
    } else {
        format!("{}B", bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count_tokens(text: &str) -> usize {
        text.split_whitespace().count()
    }

    // ── du tests ──────────────────────────────────────

    #[test]
    fn test_filter_du_basic() {
        let output = "\
4.0K\t./file1.txt
8.0K\t./file2.txt
1.0M\t./dir1
500K\t./dir2
2.0M\t./dir3
100K\t./small1
50K\t./small2
200K\t./medium
1.5M\t./large
3.0M\t./biggest";

        let result = filter_du_output(output);
        assert!(result.contains("10 entries"));
        // Biggest should be first
        let lines: Vec<&str> = result.lines().collect();
        assert!(lines[1].contains("biggest"));
    }

    #[test]
    fn test_filter_du_truncation() {
        let mut output = String::new();
        for i in 0..20 {
            output.push_str(&format!("{}K\t./file{}\n", (20 - i) * 10, i));
        }

        let result = filter_du_output(&output);
        assert!(result.contains("+10 items"));
        assert!(result.contains("combined"));
    }

    #[test]
    fn test_filter_du_empty() {
        let result = filter_du_output("");
        assert!(result.contains("no entries"));
    }

    #[test]
    fn test_filter_du_savings() {
        let mut output = String::new();
        for i in 0..50 {
            output.push_str(&format!(
                "{}K\t./some/long/nested/path/to/directory{}\n",
                i * 100,
                i
            ));
        }

        let result = filter_du_output(&output);
        let input_tokens = count_tokens(&output);
        let output_tokens = count_tokens(&result);
        let savings = 100.0 - (output_tokens as f64 / input_tokens as f64 * 100.0);
        assert!(
            savings >= 60.0,
            "Expected ≥60% savings, got {:.1}%",
            savings
        );
    }

    // ── df tests ──────────────────────────────────────

    #[test]
    fn test_filter_df_basic() {
        let output = "\
Filesystem     Size  Used Avail Use% Mounted on
/dev/disk1s1   466G  364G  102G  78% /
devfs          197K  197K     0 100% /dev
tmpfs          2.0G  124K  2.0G   1% /dev/shm
/dev/disk1s4   466G  364G  102G  78% /System/Volumes/VM";

        let result = filter_df_output(output);
        assert!(result.contains("2 real filesystem(s)"));
        assert!(result.contains("2 virtual hidden"));
        assert!(result.contains("/dev/disk1s1"));
        assert!(!result.contains("tmpfs"));
        assert!(!result.contains("devfs"));
    }

    #[test]
    fn test_filter_df_high_usage_warning() {
        let output = "\
Filesystem     Size  Used Avail Use% Mounted on
/dev/sda1      100G   92G    8G  92% /
/dev/sdb1      500G  410G   90G  82% /data
/dev/sdc1      200G   50G  150G  25% /backup";

        let result = filter_df_output(output);
        assert!(result.contains("❗")); // 92% -> critical
        assert!(result.contains("⚠")); // 82% -> warning
        assert!(
            !result.contains("/backup")
                || !result
                    .lines()
                    .any(|l| l.contains("/backup") && l.contains("⚠"))
        );
    }

    #[test]
    fn test_filter_df_empty() {
        let result = filter_df_output("");
        assert!(result.contains("no filesystems"));
    }

    #[test]
    fn test_filter_df_savings() {
        let output = "\
Filesystem     Size  Used Avail Use% Mounted on
/dev/disk1s1   466G  364G  102G  78% /
devfs          197K  197K     0 100% /dev
tmpfs          2.0G  124K  2.0G   1% /dev/shm
tmpfs          2.0G     0  2.0G   0% /run
tmpfs          2.0G     0  2.0G   0% /run/lock
tmpfs          2.0G     0  2.0G   0% /run/user/1000
overlay        466G  364G  102G  78% /var/lib/docker/overlay2/abc123/merged
overlay        466G  364G  102G  78% /var/lib/docker/overlay2/def456/merged
overlay        466G  364G  102G  78% /var/lib/docker/overlay2/ghi789/merged
/dev/sdb1      1.0T  500G  500G  50% /data";

        let result = filter_df_output(output);
        let input_tokens = count_tokens(output);
        let output_tokens = count_tokens(&result);
        let savings = 100.0 - (output_tokens as f64 / input_tokens as f64 * 100.0);
        assert!(
            savings >= 30.0,
            "Expected ≥30% savings, got {:.1}%",
            savings
        );
    }

    #[test]
    fn test_filter_df_macos() {
        let output = "\
Filesystem        Size    Used   Avail Capacity iused ifree %iused  Mounted on
/dev/disk3s3s1   1,8Ti    15Gi   843Gi     2%    453k  4,3G    0%   /
devfs            213Ki   213Ki     0Bi   100%     736     0  100%   /dev
/dev/disk3s6     1,8Ti    27Gi   843Gi     4%      27  8,8G    0%   /System/Volumes/VM
/dev/disk3s1     1,8Ti   953Gi   843Gi    93%   3,8M  8,8G    0%   /System/Volumes/Data";

        let result = filter_df_output(output);
        assert!(
            result.contains("3 real filesystem(s)"),
            "result: {}",
            result
        );
        assert!(result.contains("1 virtual hidden"), "result: {}", result);
        assert!(result.contains("2%"), "should show Capacity percentage");
        assert!(result.contains("93%"), "should show high usage");
        assert!(result.contains("❗"), "93% should trigger critical warning");
        assert!(!result.contains("devfs"), "should hide devfs");
    }

    // ── parse_size_for_sort tests ─────────────────────

    #[test]
    fn test_parse_size_for_sort() {
        assert!(parse_size_for_sort("1G") > parse_size_for_sort("500M"));
        assert!(parse_size_for_sort("500M") > parse_size_for_sort("100K"));
        assert!(parse_size_for_sort("100K") > parse_size_for_sort("50K"));
        assert_eq!(parse_size_for_sort(""), 0);
    }

    #[test]
    fn test_format_bytes() {
        assert_eq!(format_bytes(1_500_000_000), "1.5G");
        assert_eq!(format_bytes(2_500_000), "2.5M");
        assert_eq!(format_bytes(1_500), "1.5K");
        assert_eq!(format_bytes(500), "500B");
    }
}
