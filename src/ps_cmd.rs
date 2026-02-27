use crate::tracking;
use anyhow::{Context, Result};
use lazy_static::lazy_static;
use regex::Regex;
use std::process::Command;

lazy_static! {
    static ref KERNEL_PROCESS: Regex = Regex::new(
        r"(?x)
        \[.*\]$|                          # kernel threads in brackets
        \bkworker/|                       # kernel workers
        \bksoftirqd/|                     # soft IRQ daemons
        \bmigration/|                     # CPU migration threads
        \brcu_|                           # RCU callbacks
        \bwatchdog/|                      # watchdog threads
        \bkcompactd|                      # memory compaction
        \bkhugepaged|                     # huge pages
        \bkswapd|                         # swap daemon
        \bkdevtmpfs|                      # devtmpfs
        \birq/|                           # IRQ threads
        \bwriteback|                      # dirty page writeback
        \bkblockd|                        # block I/O
        \bscsi_|                          # SCSI threads
        \bata_|                           # ATA threads
        \bcrypto|                         # crypto threads
        \bkthreadd                        # kernel thread daemon
    "
    )
    .unwrap();
}

pub fn run(args: &[String], verbose: u8) -> Result<()> {
    let timer = tracking::TimedExecution::start();

    let mut cmd = Command::new("ps");
    for arg in args {
        cmd.arg(arg);
    }

    if verbose > 0 {
        eprintln!("Running: ps {}", args.join(" "));
    }

    let output = cmd.output().context("Failed to run ps")?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let raw = format!("{}\n{}", stdout, stderr);

    let filtered = filter_ps_output(&stdout);
    println!("{}", filtered);

    timer.track(
        &format!("ps {}", args.join(" ")),
        &format!("rtk ps {}", args.join(" ")),
        &raw,
        &filtered,
    );

    if !output.status.success() {
        std::process::exit(output.status.code().unwrap_or(1));
    }

    Ok(())
}

fn filter_ps_output(output: &str) -> String {
    let mut lines: Vec<&str> = output.lines().collect();
    if lines.is_empty() {
        return "ps: no processes".to_string();
    }

    let header = lines.remove(0);

    // Parse header to find column positions
    let cpu_col = find_column_index(header, "%CPU");
    let cmd_col_start = find_column_start(header, "COMMAND")
        .or_else(|| find_column_start(header, "CMD"));

    let mut user_processes: Vec<(&str, f64)> = Vec::new();
    let mut system_count: usize = 0;
    let mut low_cpu_user_count: usize = 0;

    for line in &lines {
        if line.trim().is_empty() {
            continue;
        }

        // Check if it's a kernel/system process
        let cmd_part = if let Some(start) = cmd_col_start {
            if start < line.len() {
                &line[start..]
            } else {
                line
            }
        } else {
            // Fallback: use last field
            line.split_whitespace().last().unwrap_or("")
        };

        if is_kernel_process(cmd_part) {
            system_count += 1;
            continue;
        }

        // Extract CPU usage
        let cpu = if let Some(col) = cpu_col {
            line.split_whitespace()
                .nth(col)
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0)
        } else {
            0.0
        };

        if cpu < 0.1 {
            low_cpu_user_count += 1;
        }
        user_processes.push((line, cpu));
    }

    // Sort by CPU descending
    user_processes.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    let total = user_processes.len() + system_count;
    let mut result = String::new();

    result.push_str(&format!(
        "ps: {} processes ({} user, {} system)\n",
        total,
        user_processes.len(),
        system_count,
    ));

    // Show compact header
    result.push_str(&format!("{}\n", compact_header(header)));

    // Show top 15 user processes
    let show_count = 15.min(user_processes.len());
    for (line, _cpu) in user_processes.iter().take(show_count) {
        result.push_str(&format!("{}\n", line));
    }

    if user_processes.len() > 15 {
        result.push_str(&format!(
            "  ... +{} more user processes",
            user_processes.len() - 15
        ));
        if low_cpu_user_count > 0 {
            result.push_str(&format!(" ({} idle)", low_cpu_user_count));
        }
        result.push('\n');
    }

    result.trim_end().to_string()
}

fn find_column_index(header: &str, name: &str) -> Option<usize> {
    header
        .split_whitespace()
        .position(|col| col == name)
}

fn find_column_start(header: &str, name: &str) -> Option<usize> {
    header.find(name)
}

fn compact_header(header: &str) -> &str {
    header.trim()
}

fn is_kernel_process(cmd: &str) -> bool {
    let trimmed = cmd.trim();
    // Kernel threads are often in brackets: [kworker/0:1]
    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        return true;
    }
    KERNEL_PROCESS.is_match(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count_tokens(text: &str) -> usize {
        text.split_whitespace().count()
    }

    #[test]
    fn test_filter_ps_basic() {
        let output = "\
USER       PID %CPU %MEM    VSZ   RSS TTY      STAT START   TIME COMMAND
root         1  0.0  0.1 169388 11640 ?        Ss   Jan01   0:10 /sbin/init
root         2  0.0  0.0      0     0 ?        S    Jan01   0:00 [kthreadd]
root         3  0.0  0.0      0     0 ?        I<   Jan01   0:00 [rcu_gp]
root        10  0.0  0.0      0     0 ?        I<   Jan01   0:00 [kworker/0:1]
root        11  0.0  0.0      0     0 ?        S    Jan01   0:00 [migration/0]
user      1234 15.2  2.1 456789 12345 pts/0    Sl   10:00   1:23 node server.js
user      1235  5.0  1.0 234567  9876 pts/1    S+   10:01   0:05 python train.py
user      1236  0.0  0.5 123456  5432 pts/2    Ss   10:02   0:00 bash";

        let result = filter_ps_output(output);
        assert!(result.contains("8 processes"));
        assert!(result.contains("user"));
        assert!(result.contains("system"));
        assert!(result.contains("node server.js"));
        assert!(result.contains("python train.py"));
        assert!(!result.contains("[kthreadd]"));
        assert!(!result.contains("[rcu_gp]"));
        assert!(!result.contains("[kworker/0:1]"));
    }

    #[test]
    fn test_filter_ps_empty() {
        let result = filter_ps_output("");
        assert!(result.contains("no processes"));
    }

    #[test]
    fn test_is_kernel_process() {
        assert!(is_kernel_process("[kthreadd]"));
        assert!(is_kernel_process("[kworker/0:1H]"));
        assert!(is_kernel_process("[rcu_preempt]"));
        assert!(is_kernel_process("[migration/0]"));
        assert!(is_kernel_process("[ksoftirqd/0]"));
        assert!(!is_kernel_process("node server.js"));
        assert!(!is_kernel_process("/usr/bin/python"));
        assert!(!is_kernel_process("bash"));
    }

    #[test]
    fn test_filter_ps_savings() {
        let mut output = String::from(
            "USER       PID %CPU %MEM    VSZ   RSS TTY      STAT START   TIME COMMAND\n",
        );
        // Add 5 user processes
        for i in 0..5 {
            output.push_str(&format!(
                "user   {} {:4.1}  1.0 123456  5432 pts/0    S    10:00   0:00 app{}\n",
                1000 + i,
                (5 - i) as f64,
                i
            ));
        }
        // Add 100 kernel processes
        for i in 0..100 {
            output.push_str(&format!(
                "root     {}  0.0  0.0      0     0 ?        S    Jan01   0:00 [kworker/{}:0]\n",
                100 + i,
                i
            ));
        }

        let result = filter_ps_output(&output);
        let input_tokens = count_tokens(&output);
        let output_tokens = count_tokens(&result);
        let savings = 100.0 - (output_tokens as f64 / input_tokens as f64 * 100.0);
        assert!(
            savings >= 60.0,
            "Expected ≥60% savings, got {:.1}%",
            savings
        );
    }

    #[test]
    fn test_filter_ps_sorted_by_cpu() {
        let output = "\
USER       PID %CPU %MEM    VSZ   RSS TTY      STAT START   TIME COMMAND
user      100  1.0  0.5 123456  5432 pts/0    S    10:00   0:00 low_cpu
user      101 50.0  2.0 456789 12345 pts/1    R    10:00   1:00 high_cpu
user      102 10.0  1.0 234567  9876 pts/2    S    10:00   0:10 mid_cpu";

        let result = filter_ps_output(output);
        let lines: Vec<&str> = result.lines().collect();
        // After header summary and ps header, first process should be high_cpu
        let process_lines: Vec<&&str> = lines
            .iter()
            .filter(|l| l.contains("_cpu"))
            .collect();
        assert!(process_lines[0].contains("high_cpu"));
        assert!(process_lines[1].contains("mid_cpu"));
        assert!(process_lines[2].contains("low_cpu"));
    }
}
