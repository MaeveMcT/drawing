//! Background regression runner. Use `./run-test.sh` from the repository.
mod cases;
mod report;

use std::{env, fs, io, path::PathBuf, process::ExitCode, time::Duration};

use clap::{error::ErrorKind, Parser, ValueEnum};

use report::Report;

#[derive(Clone, Copy, ValueEnum)]
enum Color {
    Auto,
    Always,
    Never,
}

#[derive(Parser)]
#[command(
    name = "run-test.sh",
    about = "Run draw-app's background regression suite"
)]
struct Args {
    /// Cases to run (default: all).
    cases: Vec<String>,
    /// List available cases and exit.
    #[arg(long)]
    list: bool,
    /// Keep logs and traces even if all checks pass.
    #[arg(long)]
    keep_artifacts: bool,
    /// Time limit for each replay process.
    #[arg(long, default_value_t = 90, value_name = "SECONDS", value_parser = clap::value_parser!(u64).range(1..))]
    timeout: u64,
    /// Colorize and decorate the report when writing to a terminal.
    #[arg(long, value_enum, default_value = "auto")]
    color: Color,
}

enum Case {
    Rust,
    Fixture(PathBuf),
    Debugger,
}

impl Case {
    fn name(&self) -> &str {
        match self {
            Self::Rust => "rust",
            Self::Fixture(dir) => dir.file_name().unwrap().to_str().unwrap(),
            Self::Debugger => "debug_tools",
        }
    }
}

fn discover() -> io::Result<Vec<Case>> {
    let mut fixtures = fs::read_dir("tests")?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<io::Result<Vec<_>>>()?;
    fixtures.retain(|path| path.join("expected-state.json").is_file());
    fixtures.sort();
    Ok(std::iter::once(Case::Rust)
        .chain(fixtures.into_iter().map(Case::Fixture))
        .chain(std::iter::once(Case::Debugger))
        .collect())
}

fn run(args: Args) -> io::Result<bool> {
    env::set_current_dir(env!("CARGO_MANIFEST_DIR"))?;
    let mut all = discover()?;
    if args.list {
        for case in all {
            println!("{}", case.name());
        }
        return Ok(true);
    }
    for requested in &args.cases {
        if !all.iter().any(|case| case.name() == requested) {
            clap::Error::raw(
                ErrorKind::InvalidValue,
                format!("unknown case {requested:?}; use --list"),
            )
            .exit();
        }
    }
    if !args.cases.is_empty() {
        all.retain(|case| args.cases.iter().any(|name| name == case.name()));
    }
    let artifacts = tempfile::Builder::new()
        .prefix("draw-app-tests-")
        .tempdir()?;
    let replay_count = all
        .iter()
        .filter(|case| !matches!(case, Case::Rust))
        .count();
    let mut report = Report::new(args.color, all.len() + usize::from(replay_count > 0));
    report.header(all.len(), artifacts.path());
    let timeout = Duration::from_secs(args.timeout);
    let mut binary = None;
    if matches!(all.first(), Some(Case::Rust)) {
        report.check(
            artifacts.path(),
            "rust",
            "Rust test names and source lines in rust.log",
            "./run-test.sh rust",
            cases::rust_tests,
        );
    }
    if replay_count > 0 {
        binary = report.check(
            artifacts.path(),
            "build",
            "Cargo diagnostics in build.log",
            "cargo build --locked --bin draw-app",
            cases::build,
        );
    }
    for case in all.iter().filter(|case| !matches!(case, Case::Rust)) {
        let name = case.name();
        let Some(binary) = &binary else {
            report.skip(name, "replay build failed");
            continue;
        };
        let rerun = format!(
            "./run-test.sh {} --timeout {}",
            cases::shell_quote(name),
            args.timeout
        );
        match case {
            Case::Fixture(source) => report.check(
                artifacts.path(),
                name,
                &source.display().to_string(),
                &rerun,
                |output| cases::fixture(binary, source, output, timeout),
            ),
            Case::Debugger => report.check(
                artifacts.path(),
                name,
                cases::DEBUG_SCENARIO,
                &rerun,
                |output| cases::debugger(binary, output, timeout),
            ),
            Case::Rust => unreachable!(),
        };
    }
    let ok = report.summary();
    if !ok || args.keep_artifacts {
        println!("  Artifacts  {}", artifacts.keep().display());
    }
    Ok(ok)
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("Could not run tests: {error}");
            ExitCode::FAILURE
        }
    }
}
