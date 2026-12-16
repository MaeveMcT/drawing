//! Background regression runner. Use `./run-test.sh` from the repository.
mod cases;
mod report;

use std::{
    env, fs, io,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use clap::{Parser, ValueEnum, error::ErrorKind};

use report::{Completed, Report};

fn default_jobs() -> NonZeroUsize {
    thread::available_parallelism()
        .unwrap_or(NonZeroUsize::MIN)
        .min(NonZeroUsize::new(4).unwrap())
}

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
    /// Maximum concurrent replay cases (default: up to 4 based on available CPUs).
    #[arg(short, long, default_value_t = default_jobs())]
    jobs: NonZeroUsize,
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

    fn run_replay(&self, binary: &Path, output: &Path, timeout: Duration) -> cases::Check {
        match self {
            Self::Fixture(source) => cases::fixture(binary, source, output, timeout),
            Self::Debugger => cases::debugger(binary, output, timeout),
            Self::Rust => unreachable!("Rust tests run before the replay workers"),
        }
    }

    fn replay_source(&self) -> &Path {
        match self {
            Self::Fixture(source) => source,
            Self::Debugger => Path::new(cases::DEBUG_SCENARIO),
            Self::Rust => unreachable!("Rust tests run before the replay workers"),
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

fn run_replays(queue: &[&Case], binary: &Path, artifacts: &Path, args: &Args, report: &mut Report) {
    let workers = args.jobs.get().min(queue.len());
    report.replay_batch(queue.len(), workers);
    let timeout = Duration::from_secs(args.timeout);
    let next = AtomicUsize::new(0);
    thread::scope(|scope| {
        let (send, receive) = mpsc::channel();
        for _ in 0..workers {
            let send = send.clone();
            let next = &next;
            scope.spawn(move || {
                // A claim only reserves an index; results are synchronized by the channel.
                while let Some(&case) = queue.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let completed = Completed::run(artifacts.join(case.name()), |output| {
                        case.run_replay(binary, output, timeout)
                    });
                    if send.send((case, completed)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(send);
        for (case, completed) in receive {
            let name = case.name();
            let rerun = format!(
                "./run-test.sh {} --timeout {}",
                cases::shell_quote(name),
                args.timeout
            );
            report.finish(
                name,
                &case.replay_source().display().to_string(),
                &rerun,
                completed,
            );
        }
    });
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
    let replays: Vec<_> = all
        .iter()
        .filter(|case| !matches!(case, Case::Rust))
        .collect();
    let mut report = Report::new(args.color, all.len() + usize::from(!replays.is_empty()));
    report.header(all.len(), artifacts.path());
    if matches!(all.first(), Some(Case::Rust)) {
        report.check(
            artifacts.path(),
            "rust",
            "Rust test names and source lines in rust.log",
            "./run-test.sh rust",
            cases::rust_tests,
        );
    }
    if !replays.is_empty() {
        if let Some(binary) = report.check(
            artifacts.path(),
            "build",
            "Cargo diagnostics in build.log",
            "cargo build --locked --bin draw-app",
            cases::build,
        ) {
            run_replays(&replays, &binary, artifacts.path(), &args, &mut report);
        } else {
            for case in replays {
                report.skip(case.name(), "replay build failed");
            }
        }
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
