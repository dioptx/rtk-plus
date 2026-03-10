---
name: rtk-command-dev
description: >
  Full pipeline for adding new RTK filter commands: discover, triage,
  implement (TDD), benchmark, verify, and promote. Codifies the manual
  workflow into a repeatable, semi-automated process.
tier: 1
category: workflow
trigger: /rtk-command-dev, add rtk command, new filter, rtk discover, implement command, new rtk command
---

# RTK Command Development

End-to-end workflow for adding new filter commands to RTK. Six phases from discovery through promotion.

## When to Use

- User says "add a new rtk command", "new filter", or invokes `/rtk-command-dev`
- After `rtk discover` reveals high-value unsupported commands
- When implementing a batch of new filters

## Phase 1 — Discovery

**Skip if user already named a specific command.**

Run discovery to find high-value candidates:

```bash
cd /path/to/rtk-plus
cargo run -- discover --all --since 30
```

Parse the `unsupported` list. Present a triage table:

| Rank | Command | Count (30d) | Example | Est. Savings |
|------|---------|-------------|---------|--------------|
| 1    | ...     | ...         | ...     | ...          |

Wait for user to select which command(s) to implement.

## Phase 2 — Research

For each target command:

### 2.1 Capture Raw Output

Run the target command in a real project to get representative output:

```bash
# Run the actual command and capture output
<command> 2>&1 | head -200
```

### 2.2 Classify Output Type

| Output Type | Description | RTK Example |
|-------------|-------------|-------------|
| JSON | Structured JSON object/array | `gh_cmd.rs` (json_cmd.rs) |
| NDJSON | Newline-delimited JSON | `log_cmd.rs` |
| text-with-sections | Headers + body blocks | `cargo_cmd.rs` |
| text-with-patterns | Regex-matchable lines | `grep_cmd.rs` |
| tabular | Column-aligned rows | `ps_cmd.rs` |

### 2.3 Estimate Savings

Compare raw output tokens vs what an LLM actually needs. **Abort if estimated savings < 60%.** Not worth the maintenance cost.

### 2.4 Choose Filter Strategy

Based on output type, pick the approach:
- **JSON**: Parse with `serde_json`, extract key fields
- **NDJSON**: Line-by-line parse, filter/summarize
- **text-with-sections**: Section detection via regex, keep relevant sections
- **text-with-patterns**: Line-level regex matching, drop noise
- **tabular**: Parse columns, drop redundant rows/columns

## Phase 3 — Implementation (TDD)

**Load the `rtk-tdd` skill.** Follow Red-Green-Refactor strictly.

### 3.1 Create Module

Create `src/<cmd>_cmd.rs` using the module template (see `references/module-template.md`).

### 3.2 Write Tests First (RED)

Minimum test cases:
1. **Happy path** — representative input produces expected filtered output
2. **Empty input** — graceful handling, no panic
3. **Token savings >= 60%** — `count_tokens(filtered) <= count_tokens(raw) * 0.4`
4. **Error case** — malformed input falls back to raw output

```bash
cargo test <cmd>_cmd::tests -- --nocapture  # Must FAIL (red)
```

### 3.3 Implement Filter (GREEN)

Write the minimum code to pass all tests.

```bash
cargo test <cmd>_cmd::tests  # Must PASS (green)
```

### 3.4 Register in main.rs

1. Add `mod <cmd>_cmd;` in the module declarations (alphabetical order)
2. Add enum variant to `Commands` (PascalCase)
3. Add match arm routing to `<cmd>_cmd::run()`

### 3.5 Register in discover/registry.rs

**PATTERNS and RULES must stay in lockstep** — same index position.

1. Add regex pattern to `PATTERNS` array
2. Add corresponding `RtkRule` to `RULES` array at the same index
3. Run the alignment test:

```bash
cargo test discover::registry::tests  # Verifies PATTERNS.len() == RULES.len()
```

### 3.6 Refactor

Clean up, extract helpers if needed. Re-run full suite.

### 3.7 Quality Gate

**All three must pass. No exceptions.**

```bash
cargo fmt --all --check
cargo clippy --all-targets
cargo test
```

## Phase 4 — Benchmark

Build release and measure:

```bash
cargo build --release
```

### Startup Time

```bash
hyperfine 'target/release/rtk <cmd> --help' --warmup 3
```

**Target: < 10ms mean.**

### Memory Usage

```bash
/usr/bin/time -l target/release/rtk <cmd> <representative-args> 2>&1 | grep "maximum resident"
```

**Target: < 5MB maximum resident set size.**

Record both metrics for the promotion proposal.

## Phase 5 — Manual Verification

Run `rtk <cmd>` on a real project with real data:

1. **Output is shorter** — visually confirm filtering works
2. **Signal preserved** — important information still present
3. **Exit code correct** — non-zero on failure, zero on success
4. **Edge cases**:
   - Empty output (no data)
   - Error output (command fails)
   - Large output (100+ lines)

## Phase 6 — Promotion Proposal

Present the structured proposal to user (see `references/promotion-template.md`).

### Metrics Summary

| Metric | Value | Target | Status |
|--------|-------|--------|--------|
| Token savings | XX% | >= 60% | ... |
| Startup time | Xms | < 10ms | ... |
| Memory | X MB | < 5MB | ... |
| Tests passing | X/X | All | ... |
| Clippy clean | Yes/No | Yes | ... |
| Manual verified | Yes/No | Yes | ... |

### Before / After Sample

Show truncated raw vs filtered output side by side.

### Decision

State **READY** or **NEEDS WORK** with rationale.

**Never commit without explicit user approval.**

After approval:

```bash
git add src/<cmd>_cmd.rs src/main.rs src/discover/registry.rs
git commit -m "feat: add rtk <cmd> (XX% savings)

- Filter strategy: <type>
- Tests: X passing
- Startup: <N>ms, Memory: <N>MB

Co-Authored-By: Claude Opus 4.6 <noreply@anthropic.com>"
```

Update CHANGELOG.md if one exists.

## Batch Mode

When implementing multiple commands:

1. Run Phase 1 once (discovery + triage)
2. Run Phases 2-5 per command sequentially
3. Collect all into a single Phase 6 multi-row proposal

### Parallel Batch (subagents)

If user says **"use subagents"**, spawn parallel Task agents per command:
- Each agent runs Phases 2-5 independently
- Collect results into a single Phase 6 proposal
- Use `isolation: "worktree"` for each agent to avoid conflicts

## Reference Files

- `references/module-template.md` — Rust boilerplate for new command modules
- `references/promotion-template.md` — Structured proposal format

## Dependencies

- **rtk-tdd skill** — Loaded in Phase 3 for TDD enforcement
- **performance skill** — Referenced patterns for Phase 4 benchmarking
