use std::{
    io::{self, Read, Write},
    path::PathBuf,
    time::Duration,
};

use app::TestSettings;
use clap::{Parser, Subcommand};

mod app;
mod canvas;
mod card;
mod clipboard;
mod commands;
mod diagnostics;
mod document;
mod drawing;
mod gui;
mod icons;
mod input;
mod live_board;
mod media;
mod menus;
mod navigation;
mod persistence;
mod render;
mod replay;
mod spatial;
mod state;
mod test_snapshot;
mod whiteboard_ui;

#[derive(Parser)]
struct Args {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    Test {
        #[arg(long, requires = "save_path")]
        save_after_replay: bool,
        #[arg(long)]
        quit_after_replay: bool,
        /// Run without showing a window or using the system clipboard.
        #[arg(
            long,
            requires = "quit_after_replay",
            conflicts_with = "pause_at_frame"
        )]
        background: bool,
        #[arg(long)]
        save_path: Option<PathBuf>,
        #[arg(long)]
        snapshot_path: Option<PathBuf>,
        /// Open the in-window frame/event/stroke debugger.
        #[arg(long)]
        debug_replay: bool,
        /// Run from the start and pause after this zero-based frame.
        #[arg(long, requires = "debug_replay")]
        pause_at_frame: Option<usize>,
        /// Write one JSON line per simulated replay update to a new file.
        #[arg(long)]
        trace_path: Option<PathBuf>,
        /// Seed the replay test clipboard with this PNG.
        #[arg(long, conflicts_with = "clipboard_text_path")]
        clipboard_image_path: Option<PathBuf>,
        /// Seed the replay test clipboard with this text file.
        #[arg(long, conflicts_with = "clipboard_image_path")]
        clipboard_text_path: Option<PathBuf>,
        #[arg(long)]
        replay_path: PathBuf,
    },
    Run {
        #[arg(long)]
        replay_path: Option<PathBuf>,
        /// Share this window with an agent on a private local socket.
        #[arg(long, conflicts_with = "replay_path")]
        live_board: bool,
    },
    /// Work with an already-open, opted-in drawing from a terminal.
    Board {
        /// Socket path printed by `run --live-board` (or DRAW_APP_BOARD_SOCKET).
        #[arg(long, global = true)]
        socket: Option<PathBuf>,
        #[command(subcommand)]
        command: BoardCommand,
    },
}

#[derive(Subcommand)]
enum BoardCommand {
    /// Read the open board, its selection, object IDs, and revision as JSON.
    Inspect,
    /// Submit an atomic JSON array of edits on stdin.
    Apply {
        #[arg(long)]
        revision: u64,
    },
    /// Stream changed board states as JSON lines until interrupted.
    Watch,
}

fn main() {
    env_logger::init();
    let args = Args::parse();

    match args.command {
        Some(command) => match command {
            Commands::Test {
                save_after_replay,
                save_path,
                replay_path,
                snapshot_path,
                debug_replay,
                pause_at_frame,
                trace_path,
                clipboard_image_path,
                clipboard_text_path,
                quit_after_replay,
                background,
            } => {
                let (board, _clipboard_guard) = prepare_test_clipboard(
                    background,
                    clipboard_image_path.as_deref(),
                    clipboard_text_path.as_deref(),
                );
                app::run(
                    Some(replay_path),
                    Some(TestSettings {
                        save_after_replay,
                        save_path,
                        snapshot_path,
                        debug_replay,
                        pause_at_frame,
                        trace_path,
                        quit_after_replay,
                        background,
                    }),
                    board,
                    None,
                )
            }
            Commands::Run {
                replay_path,
                live_board,
            } => {
                let board = live_board.then(|| {
                    live_board::LiveBoard::start().unwrap_or_else(|error| {
                        eprintln!("Could not start live board: {error}");
                        std::process::exit(1);
                    })
                });
                if let Some(board) = &board {
                    eprintln!("Live board socket: {}", board.endpoint().display());
                    eprintln!(
                        "\nCopy this prompt to your agent and add your task:\n\n\
                         Help me with my open Draw-app board. First read the live board guide at `{}`.\n\
                         From that checkout, run `cargo run --locked --quiet -- board inspect` with \
                         `DRAW_APP_BOARD_SOCKET` set to `{}` to confirm you can see my board.\n\
                         Follow the guide for any edits I ask for. If I haven't given you a task, \
                         just confirm the connection without editing.\n",
                        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                            .join("docs/live-board-agent-guide.md")
                            .display(),
                        board.endpoint().display(),
                    );
                }
                app::run(replay_path, None, Default::default(), board);
            }
            Commands::Board { socket, command } => match board_command(socket, command) {
                Ok(true) => {}
                Ok(false) => std::process::exit(1),
                Err(error) => {
                    eprintln!("Live board: {error}");
                    std::process::exit(1);
                }
            },
        },
        None => app::run(None, None, Default::default(), None),
    }
}

fn board_command(socket: Option<PathBuf>, command: BoardCommand) -> io::Result<bool> {
    use live_board::{ErrorCode, Reply, Request};

    let socket = socket
        .or_else(|| std::env::var_os("DRAW_APP_BOARD_SOCKET").map(PathBuf::from))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "pass --socket PATH or set DRAW_APP_BOARD_SOCKET",
            )
        })?;
    let mut stdout = io::stdout().lock();
    let request = match command {
        BoardCommand::Inspect => Request::Inspect { since: None },
        BoardCommand::Apply { revision } => {
            let mut input = Vec::new();
            io::stdin()
                .take(live_board::MAX_REQUEST as u64 + 1)
                .read_to_end(&mut input)?;
            if input.len() > live_board::MAX_REQUEST {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "edit input exceeds 64 KiB",
                ));
            }
            Request::Apply {
                revision,
                edits: serde_json::from_slice(&input)?,
            }
        }
        BoardCommand::Watch => {
            let mut seen = None;
            loop {
                let reply = live_board::request(&socket, &Request::Inspect { since: seen })?;
                match &reply {
                    Reply::Board { revision, .. } => {
                        seen = Some(*revision);
                        serde_json::to_writer(&mut stdout, &reply)?;
                        writeln!(stdout)?;
                        stdout.flush()?;
                    }
                    Reply::Unchanged { .. }
                    | Reply::Error {
                        code: ErrorCode::Busy,
                        ..
                    } => {}
                    _ => {
                        serde_json::to_writer(&mut stdout, &reply)?;
                        writeln!(stdout)?;
                        return Ok(false);
                    }
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    };
    let reply = live_board::request(&socket, &request)?;
    serde_json::to_writer_pretty(&mut stdout, &reply)?;
    writeln!(stdout)?;
    Ok(!matches!(reply, Reply::Error { .. }))
}

fn prepare_test_clipboard(
    background: bool,
    image: Option<&std::path::Path>,
    text: Option<&std::path::Path>,
) -> (
    clipboard::BoardClipboard,
    Option<clipboard::TestClipboardGuard>,
) {
    use canvas::Paste;
    use clipboard::BoardClipboard;

    let failed = |path: &std::path::Path, error: &dyn std::fmt::Display| -> ! {
        panic!(
            "Could not seed replay clipboard from {}: {error}",
            path.display()
        )
    };
    if background {
        let item = match (image, text) {
            (Some(path), None) => {
                Some(clipboard::dropped_image(path).unwrap_or_else(|err| failed(path, &err)))
            }
            (None, Some(path)) => Some(Paste::Text(
                std::fs::read_to_string(path).unwrap_or_else(|err| failed(path, &err)),
            )),
            (None, None) => None,
            _ => unreachable!("clap prevents conflicting clipboard fixtures"),
        };
        return (BoardClipboard::isolated(item), None);
    }
    let guard = match (image, text) {
        (Some(path), None) => Some(
            clipboard::set_clipboard_image_for_test(path).unwrap_or_else(|err| failed(path, &err)),
        ),
        (None, Some(path)) => Some(
            clipboard::set_clipboard_text_for_test(path).unwrap_or_else(|err| failed(path, &err)),
        ),
        (None, None) => None,
        _ => unreachable!("clap prevents conflicting clipboard fixtures"),
    };
    (BoardClipboard::default(), guard)
}
