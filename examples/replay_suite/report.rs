use std::{
    env, fs,
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use serde_json::Value;

use crate::{
    Color,
    cases::{Check, Evidence, Failure},
};

const CYAN: &str = "1;36";
const GREEN: &str = "1;32";
const RED: &str = "1;31";
const YELLOW: &str = "1;33";
const DIM: &str = "2";

/// Captured on a worker; only the reporter prints to the terminal.
pub(crate) struct Completed<T> {
    dir: PathBuf,
    elapsed: Duration,
    result: Check<T>,
}

impl<T> Completed<T> {
    pub fn run(dir: PathBuf, action: impl FnOnce(&Path) -> Check<T>) -> Self {
        let start = Instant::now();
        let result = fs::create_dir(&dir)
            .map_err(Failure::from)
            .and_then(|()| action(&dir));
        Self {
            dir,
            elapsed: start.elapsed(),
            result,
        }
    }
}

pub(crate) struct Report {
    fancy: bool,
    animate: bool,
    total: usize,
    started: Instant,
    passed: usize,
    failed: Vec<(String, String)>,
    skipped: usize,
}

impl Report {
    pub fn new(color: Color, total: usize) -> Self {
        let terminal = io::stdout().is_terminal();
        let fancy = match color {
            Color::Auto => {
                terminal
                    && env::var_os("NO_COLOR").is_none()
                    && env::var("TERM").as_deref() != Ok("dumb")
            }
            Color::Always => true,
            Color::Never => false,
        };
        Self {
            fancy,
            animate: fancy && terminal,
            total,
            started: Instant::now(),
            passed: 0,
            failed: Vec::new(),
            skipped: 0,
        }
    }

    fn ink(&self, color: &str, text: impl std::fmt::Display) -> String {
        if self.fancy {
            format!("\x1b[{color}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }

    pub fn header(&self, selected: usize, dir: &Path) {
        if self.fancy {
            println!("{}", self.ink(CYAN, "╭─ DRAW APP  /  TEST SUITE"));
            println!(
                "{} {selected} selected · background replay",
                self.ink(CYAN, "│")
            );
            println!(
                "{} {}",
                self.ink(CYAN, "│"),
                self.ink(DIM, format_args!("Artifacts on failure: {}", dir.display()))
            );
            println!("{}", self.ink(CYAN, "╰─"));
        } else {
            println!("Draw-app tests: {selected} selected (background replay)");
        }
    }

    fn progress(&self) -> String {
        let current = self.passed + self.failed.len() + self.skipped + 1;
        self.ink(DIM, format_args!("{current:02}/{:02}", self.total))
    }

    fn line(&self, progress: &str, name: &str, badge: &str, elapsed: Duration, detail: &str) {
        println!(
            "  {progress}  {badge}  {name:<24} {}{}",
            self.ink(DIM, format_args!("{:>6.2}s", elapsed.as_secs_f64())),
            if detail.is_empty() {
                String::new()
            } else {
                format!("  {detail}")
            }
        );
    }

    pub fn check<T>(
        &mut self,
        root: &Path,
        name: &str,
        source: &str,
        rerun: &str,
        action: impl FnOnce(&Path) -> Check<T>,
    ) -> Option<T> {
        let progress = self.progress();
        if self.animate {
            print!("  {progress}  {}  {name}", self.ink(CYAN, "◌ RUN "));
        } else {
            println!("  {progress}  RUN     {name}");
        }
        let _ = io::stdout().flush();
        let completed = Completed::run(root.join(name), action);
        if self.animate {
            print!("\r\x1b[2K");
        }
        self.finish(name, source, rerun, completed)
    }

    pub fn replay_batch(&self, count: usize, workers: usize) {
        let noun = if workers == 1 { "worker" } else { "workers" };
        println!(
            "  {}  {count} cases, {workers} {noun}",
            self.ink(CYAN, "REPLAYS")
        );
    }

    pub fn finish<T>(
        &mut self,
        name: &str,
        source: &str,
        rerun: &str,
        Completed {
            dir,
            elapsed,
            result,
        }: Completed<T>,
    ) -> Option<T> {
        let progress = self.progress();
        match result {
            Ok(success) => {
                self.passed += 1;
                self.line(
                    &progress,
                    name,
                    &self.ink(GREEN, if self.fancy { "✓ PASS" } else { "PASS" }),
                    elapsed,
                    &success.detail,
                );
                self.trace_details(&dir, false);
                Some(success.value)
            }
            Err(failure) => {
                self.line(
                    &progress,
                    name,
                    &self.ink(RED, if self.fancy { "✗ FAIL" } else { "FAIL" }),
                    elapsed,
                    &failure.reason,
                );
                println!(
                    "    Look at   {source}\n    Rerun     {rerun}\n    Artifacts {}",
                    dir.display()
                );
                match failure.evidence {
                    Some(Evidence::Log(log)) => self.log_excerpt(&log),
                    Some(Evidence::Diff(diff)) => self.diff_excerpt(&diff),
                    None => {}
                }
                self.trace_details(&dir, true);
                self.failed.push((name.into(), failure.reason));
                None
            }
        }
    }

    pub fn skip(&mut self, name: &str, reason: &str) {
        println!(
            "  {}  {}  {name:<24} {reason}",
            self.progress(),
            self.ink(YELLOW, "– SKIP")
        );
        self.skipped += 1;
    }

    pub fn summary(&self) -> bool {
        let elapsed = self.started.elapsed().as_secs_f64();
        let failed = self.failed.len();
        if self.fancy {
            let passed = self.ink(GREEN, format_args!("{} passed", self.passed));
            let failed = self.ink(
                if failed == 0 { DIM } else { RED },
                format_args!("{failed} failed"),
            );
            let skipped = self.ink(
                if self.skipped == 0 { DIM } else { YELLOW },
                format_args!("{} skipped", self.skipped),
            );
            println!(
                "\n{}\n{} {passed}  ·  {failed}  ·  {skipped}  ·  {elapsed:.2}s",
                self.ink(CYAN, "╭─ RESULTS"),
                self.ink(CYAN, "│")
            );
            for (name, reason) in &self.failed {
                println!(
                    "{} {} {name}: {reason}",
                    self.ink(CYAN, "│"),
                    self.ink(RED, "✗")
                );
            }
            println!("{}", self.ink(CYAN, "╰─"));
        } else {
            println!(
                "\nSummary: {} passed, {failed} failed, {} skipped in {elapsed:.2}s (including build if needed).",
                self.passed, self.skipped
            );
            for (name, reason) in &self.failed {
                println!("  FAIL {name}: {reason}");
            }
        }
        failed == 0
    }

    fn diff_excerpt(&self, diff: &Path) {
        let Ok(text) = fs::read_to_string(diff) else {
            return;
        };
        println!("    Full diff {}", diff.display());
        for line in text.lines().take(24) {
            let color = if line.starts_with('+') {
                GREEN
            } else if line.starts_with('-') {
                RED
            } else {
                DIM
            };
            println!("    {}", self.ink(color, line));
        }
        if text.lines().count() > 24 {
            println!("    {}", self.ink(DIM, "… more in snapshot.diff"));
        }
    }

    fn log_excerpt(&self, log: &Path) {
        let Ok(bytes) = fs::read(log) else { return };
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<_> = text
            .lines()
            .filter(|line| !(log.ends_with("build.log") && line.starts_with('{')))
            .collect();
        let tail = lines.len().saturating_sub(18);
        println!("    Full log  {}", log.display());
        let diagnostics: Vec<_> = lines[..tail]
            .iter()
            .enumerate()
            .filter_map(|(i, line)| {
                (line.contains("panicked at")
                    || line.starts_with("error:")
                    || line.starts_with("error["))
                .then_some(i)
            })
            .collect();
        for index in diagnostics.iter().rev().take(3).rev() {
            for line in &lines[*index..(*index + 3).min(tail)] {
                println!("      {line}");
            }
        }
        for line in &lines[tail..] {
            println!("      {line}");
        }
    }

    fn trace_details(&self, dir: &Path, failed: bool) {
        for name in ["actual.jsonl", "normal.jsonl", "debug.jsonl"] {
            // On a pass the two debugger traces match, so show their seeds once.
            if name == "debug.jsonl" && !failed {
                continue;
            }
            let Ok(text) = fs::read_to_string(dir.join(name)) else {
                continue;
            };
            let rows: Vec<Value> = text
                .lines()
                .map_while(|line| serde_json::from_str(line).ok())
                .collect();
            let Some(last) = rows.last() else { continue };
            let seeds: Vec<_> = rows
                .iter()
                .flat_map(|row| {
                    row["stress_seeds"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|seed| format!("{seed} (frame {})", row["frame"]))
                })
                .collect();
            if failed || !seeds.is_empty() {
                println!(
                    "    {}  {} updates, last frame {}",
                    self.ink(CYAN, name),
                    rows.len(),
                    last["frame"]
                );
            }
            if !seeds.is_empty() {
                let more = if seeds.len() > 10 {
                    format!(", … ({} batches; see trace)", seeds.len())
                } else {
                    String::new()
                };
                println!(
                    "    {} {}{more}",
                    self.ink(YELLOW, "Stress seeds"),
                    seeds[..seeds.len().min(10)].join(", ")
                );
            }
            if failed {
                for row in rows.iter().rev() {
                    let events: Vec<_> = row["events"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .filter(|event| *event != "No-op")
                        .collect();
                    if !events.is_empty() {
                        println!(
                            "    Last input (frame {}): {}",
                            row["frame"],
                            events.join(", ")
                        );
                        break;
                    }
                }
            }
        }
    }
}
