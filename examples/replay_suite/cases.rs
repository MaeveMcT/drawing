use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use serde_json::Value;

pub(crate) const DEBUG_SCENARIO: &str = "tests/debug_tools.steps";

pub(crate) struct Success<T> {
    pub value: T,
    pub detail: String,
}

impl<T> Success<T> {
    fn new(value: T, detail: impl Into<String>) -> Self {
        Self {
            value,
            detail: detail.into(),
        }
    }
}

pub(crate) struct Failure {
    pub reason: String,
    pub evidence: Option<Evidence>,
}

pub(crate) enum Evidence {
    Log(PathBuf),
    Diff(PathBuf),
}

impl Failure {
    fn because(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            evidence: None,
        }
    }

    fn logged(reason: impl Into<String>, log: &Path) -> Self {
        Self {
            reason: reason.into(),
            evidence: Some(Evidence::Log(log.into())),
        }
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::because(error.to_string())
    }
}

pub(crate) type Check<T = ()> = Result<Success<T>, Failure>;

pub(crate) fn shell_quote(word: &str) -> String {
    if !word.is_empty()
        && word
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.:/".contains(&c))
    {
        word.into()
    } else {
        format!("'{}'", word.replace('\'', "'\"'\"'"))
    }
}

fn file_name(path: &Path) -> &str {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("artifact")
}

fn run_logged(
    command: &mut Command,
    log: &Path,
    stdout: Option<&Path>,
    timeout: Option<Duration>,
) -> Result<(), Failure> {
    let program = file_name(Path::new(command.get_program())).to_owned();
    let command_line = std::iter::once(command.get_program())
        .chain(command.get_args())
        .map(|word| shell_quote(&word.to_string_lossy()))
        .collect::<Vec<_>>()
        .join(" ");
    let mut log_file = fs::File::create(log)?;
    writeln!(log_file, "$ {command_line}")?;
    let output = match stdout {
        Some(path) => fs::File::create(path)?,
        None => log_file.try_clone()?,
    };
    let mut command = command
        .stdout(Stdio::from(output))
        .stderr(Stdio::from(log_file));
    if env::var_os("RUST_BACKTRACE").is_none() {
        command = command.env("RUST_BACKTRACE", "1");
    }
    let mut child = command
        .spawn()
        .map_err(|error| Failure::logged(format!("could not start {program}: {error}"), log))?;
    let wait = |error| Failure::logged(format!("could not wait for {program}: {error}"), log);
    let status: ExitStatus = if let Some(limit) = timeout {
        let start = Instant::now();
        loop {
            if let Some(status) = child.try_wait().map_err(wait)? {
                break status;
            }
            let Some(remaining) = limit.checked_sub(start.elapsed()) else {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Failure::logged(
                    format!("timed out after {}s", limit.as_secs()),
                    log,
                ));
            };
            thread::sleep(remaining.min(Duration::from_millis(20)));
        }
    } else {
        child.wait().map_err(wait)?
    };
    if !status.success() {
        return Err(Failure::logged(format!("{program}: {status}"), log));
    }
    Ok(())
}

fn cargo() -> Command {
    Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
}

pub(crate) fn rust_tests(dir: &Path) -> Check {
    let log = dir.join("rust.log");
    run_logged(cargo().args(["test", "--locked"]), &log, None, None)?;
    let detail = fs::read_to_string(&log)?
        .lines()
        .filter_map(|line| {
            line.strip_prefix("test result: ok. ")?
                .split_once("; 0 failed; ")
        })
        .map(|(passed, rest)| format!("{passed}, {}", rest.split(';').next().unwrap_or(rest)))
        .collect::<Vec<_>>()
        .join(" · ");
    Ok(Success::new((), detail))
}

pub(crate) fn build(dir: &Path) -> Check<PathBuf> {
    let log = dir.join("build.log");
    run_logged(
        cargo().args([
            "build",
            "--locked",
            "--bin",
            "draw-app",
            "--message-format=json-render-diagnostics",
        ]),
        &log,
        None,
        None,
    )?;
    for line in fs::read_to_string(&log)?.lines() {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if message["reason"] == "compiler-artifact" {
            if let Some(path) = message["executable"].as_str() {
                return Ok(Success::new(PathBuf::from(path), "replay binary ready"));
            }
        }
    }
    Err(Failure::logged(
        "Cargo did not report a runnable binary",
        &log,
    ))
}

fn compile(source: &Path, dir: &Path) -> Result<PathBuf, Failure> {
    let replay = dir.join("input.rae");
    run_logged(
        Command::new("python3")
            .args(["-B", "tests/replay.py"])
            .arg(source),
        &dir.join("compile.log"),
        Some(&replay),
        None,
    )?;
    Ok(replay)
}

struct Replay {
    snapshot: PathBuf,
    trace: PathBuf,
}

fn play(
    binary: &Path,
    input: &Path,
    dir: &Path,
    name: &str,
    timeout: Duration,
    options: &[&Path],
) -> Result<Replay, Failure> {
    let log = dir.join(format!("{name}.log"));
    let snapshot = dir.join(format!("{name}.json"));
    let trace = dir.join(format!("{name}.jsonl"));
    run_logged(
        Command::new(binary)
            .arg("test")
            .arg("--replay-path")
            .arg(input)
            .arg("--snapshot-path")
            .arg(&snapshot)
            .arg("--trace-path")
            .arg(&trace)
            .args(["--quit-after-replay", "--background"])
            .args(options),
        &log,
        None,
        Some(timeout),
    )?;
    if !fs::metadata(&snapshot).is_ok_and(|meta| meta.len() > 0) {
        return Err(Failure::logged(
            format!("{name}: no snapshot produced"),
            &log,
        ));
    }
    if !fs::metadata(&trace).is_ok_and(|meta| meta.len() > 0) {
        return Err(Failure::logged(
            format!("{name}: no simulated frames in {}", file_name(&trace)),
            &log,
        ));
    }
    Ok(Replay { snapshot, trace })
}

fn compare_snapshots(expected: &Path, actual: &Path, dir: &Path) -> Result<(), Failure> {
    if fs::read(expected)? == fs::read(actual)? {
        return Ok(());
    }
    let reason = format!(
        "snapshot differs: {} vs {}",
        expected.display(),
        file_name(actual)
    );
    let diff = dir.join("snapshot.diff");
    let output = Command::new("diff")
        .arg("-u")
        .arg(expected)
        .arg(actual)
        .output()
        .map_err(|error| Failure::because(format!("{reason}; could not run diff: {error}")))?;
    fs::write(&diff, [output.stdout, output.stderr].concat())?;
    Err(Failure {
        reason,
        evidence: Some(Evidence::Diff(diff)),
    })
}

pub(crate) fn fixture(binary: &Path, source: &Path, dir: &Path, timeout: Duration) -> Check {
    let name = file_name(source);
    let steps = source.join(format!("{name}.steps"));
    let raw = source.join(format!("{name}.rae"));
    let input = if steps.is_file() {
        compile(&steps, dir)?
    } else if raw.is_file() {
        raw
    } else {
        return Err(Failure::because(format!(
            "no replay input; expected {} or {}",
            steps.display(),
            raw.display()
        )));
    };
    let clipboard = [
        ("clipboard.png", "--clipboard-image-path"),
        ("clipboard.txt", "--clipboard-text-path"),
    ]
    .into_iter()
    .find_map(|(filename, option)| {
        let path = source.join(filename);
        path.is_file().then_some((option, path))
    });
    let mut options = Vec::new();
    if let Some((flag, path)) = &clipboard {
        options.extend([Path::new(flag), path]);
    }
    let replay = play(binary, &input, dir, "actual", timeout, &options)?;
    compare_snapshots(&source.join("expected-state.json"), &replay.snapshot, dir)?;
    Ok(Success::new((), "snapshot matches"))
}

fn read_trace(path: &Path) -> Result<Vec<Value>, Failure> {
    fs::read_to_string(path)?
        .lines()
        .enumerate()
        .map(|(line, text)| {
            serde_json::from_str(text).map_err(|error| {
                Failure::because(format!(
                    "{}:{}: invalid trace JSON: {error}",
                    file_name(path),
                    line + 1
                ))
            })
        })
        .collect()
}

fn trace_problem(normal: &[Value], debug: &[Value], expected: usize) -> Option<String> {
    for i in 0..normal.len().max(debug.len()) {
        let (Some(left), Some(right)) = (normal.get(i), debug.get(i)) else {
            let missing = if i == normal.len() {
                "normal"
            } else {
                "debugger"
            };
            return Some(format!(
                "{missing} trace ends at update {i}; expected {expected} updates"
            ));
        };
        if left["frame"] != i || right["frame"] != i {
            return Some(format!(
                "update {i} should simulate frame {i} once; normal frame={}, debugger frame={}",
                left["frame"], right["frame"]
            ));
        }
        if left != right {
            let fields = left
                .as_object()
                .into_iter()
                .flatten()
                .chain(right.as_object().into_iter().flatten())
                .map(|(field, _)| field.as_str())
                .filter(|&field| left.get(field) != right.get(field))
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
                .join(", ");
            return Some(format!(
                "normal and debugger diverge at frame {i} (JSONL line {}); different fields: {fields}",
                i + 1
            ));
        }
    }
    if normal.len() != expected {
        return Some(format!(
            "both traces have {} updates; expected {expected}",
            normal.len()
        ));
    }
    if !normal
        .iter()
        .any(|row| row["render"]["visible"] == 150 && row["render"]["indexed"] == 250)
    {
        return Some(
            "offscreen culling: expected a frame with 150 visible and 250 indexed objects".into(),
        );
    }
    let render = &normal[expected - 1]["render"];
    if render["visible"] != 0 {
        return Some(format!(
            "frame {}: expected next area to show 0 objects, got {}",
            expected - 1,
            render["visible"]
        ));
    }
    if render["inventory"]["strokes"] != 250 {
        return Some(format!(
            "frame {}: expected 250 stress strokes, got {}",
            expected - 1,
            render["inventory"]["strokes"]
        ));
    }
    None
}

pub(crate) fn debugger(binary: &Path, dir: &Path, timeout: Duration) -> Check {
    let input = compile(Path::new(DEBUG_SCENARIO), dir)?;
    let last = fs::read_to_string(&input)?
        .lines()
        .last()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|frame| frame.parse::<usize>().ok())
        .ok_or_else(|| Failure::because("could not read final frame from input.rae"))?;
    let normal = play(binary, &input, dir, "normal", timeout, &[])?;
    let debug = play(
        binary,
        &input,
        dir,
        "debug",
        timeout,
        &[Path::new("--debug-replay")],
    )?;
    if let Some(problem) = trace_problem(
        &read_trace(&normal.trace)?,
        &read_trace(&debug.trace)?,
        last + 1,
    ) {
        return Err(Failure::because(format!(
            "{problem}; compare normal.jsonl and debug.jsonl"
        )));
    }
    compare_snapshots(&normal.snapshot, &debug.snapshot, dir)?;
    Ok(Success::new(
        (),
        format!(
            "{count} updates agree across both replay modes",
            count = last + 1
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn debugger_reports_the_first_divergent_frame_and_field() {
        let start = json!({ "frame": 0, "undo": 0 });
        let normal = [start.clone(), json!({ "frame": 1, "undo": 1 })];
        let debug = [start, json!({ "frame": 1, "undo": 2 })];
        let problem = trace_problem(&normal, &debug, 2).unwrap();
        assert!(problem.contains("frame 1 (JSONL line 2)"));
        assert!(problem.contains("different fields: undo"));
        assert!(
            trace_problem(&normal, &debug[..1], 2)
                .unwrap()
                .contains("debugger trace ends at update 1")
        );
    }
}
