use std::{
    io::{self, Read, Write},
    path::PathBuf,
    time::Duration,
};

use app::TestSettings;
use clap::{Parser, Subcommand};

include!("modules.rs");
#[cfg(all(target_os = "macos", feature = "shared-raylib"))]
mod reload_host;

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
        /// Enable Live Board at launch instead of from the View menu.
        #[arg(long, conflicts_with = "replay_path")]
        live_board: bool,
        /// Open/create an autosaved board under this project's .draw-app directory.
        #[arg(long, conflicts_with_all = ["replay_path", "recover"])]
        project: Option<PathBuf>,
        /// A named project board; without this, use "default".
        #[arg(long, requires = "project")]
        board: Option<String>,
        /// Open a crash-recovery snapshot as an untitled drawing.
        #[arg(long, conflicts_with = "replay_path")]
        recover: Option<PathBuf>,
    },
    /// List recovery snapshots that can be opened with run --recover.
    Recovery,
    #[command(hide = true)]
    DevWorker {
        #[arg(long)]
        directory: PathBuf,
        #[arg(long, conflicts_with = "resume")]
        open: Option<PathBuf>,
        #[arg(long)]
        resume: bool,
    },
    #[cfg(all(target_os = "macos", feature = "shared-raylib"))]
    #[command(hide = true)]
    HotHost {
        #[arg(long)]
        directory: PathBuf,
        #[arg(long)]
        editor: PathBuf,
        #[arg(long)]
        open: Option<PathBuf>,
        #[arg(long)]
        background: bool,
    },
    /// Work with an already-open, opted-in drawing from a terminal.
    Board {
        /// Socket path from View → Live Board (or DRAW_APP_BOARD_SOCKET).
        #[arg(long, global = true)]
        socket: Option<PathBuf>,
        #[command(subcommand)]
        command: BoardCommand,
    },
}

#[derive(Subcommand)]
enum BoardCommand {
    /// Read board context, a page of objects, and the revision as JSON.
    Inspect {
        /// Include object geometry and style for this page.
        #[arg(long, conflicts_with_all = ["selection", "region", "id"])]
        details: bool,
        /// Inspect only selected objects, with details.
        #[arg(long, conflicts_with_all = ["region", "id"])]
        selection: bool,
        /// Inspect objects intersecting a named region, with details.
        #[arg(long, conflicts_with = "id")]
        region: Option<String>,
        /// Inspect an object and nearby notes and marks with details.
        #[arg(long, conflicts_with_all = ["details", "selection", "region", "id"])]
        near: Option<String>,
        /// Inspect this object with details; repeat for multiple IDs.
        #[arg(long)]
        id: Vec<String>,
        /// Continue from context.next_offset to read the next page.
        #[arg(long, default_value_t = 0)]
        offset: usize,
    },
    /// Refresh an already approved, open HTML preview. Never opens a page.
    ReloadHtml {
        #[arg(long)]
        id: String,
        #[arg(long)]
        revision: u64,
    },
    /// Submit an atomic JSON array of edits on stdin.
    Apply {
        #[arg(long)]
        revision: u64,
    },
    /// List saved locations, with their current zero-based indices.
    Locations {
        #[arg(long, default_value_t = 0)]
        offset: usize,
    },
    /// Undo the last edit on the inspected revision.
    Undo {
        #[arg(long)]
        revision: u64,
    },
    /// Redo the last undone edit on the inspected revision.
    Redo {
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
                    &mut desktop::DesktopWindow::open(background),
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
                    app::Startup::Standard,
                );
            }
            Commands::Run {
                replay_path,
                live_board,
                project,
                board: name,
                recover,
            } => {
                let startup = board_startup(if let Some(path) = project {
                    match name.as_deref() {
                        Some(name) => autosave::Launch::project(&path, name),
                        None => autosave::Launch::default_board(&path),
                    }
                    .map(Some)
                } else if let Some(path) = recover {
                    autosave::Launch::recovery(&path).map(Some)
                } else if replay_path.is_none() {
                    launch_directory_board().map(Some)
                } else {
                    Ok(None)
                });
                let board = live_board.then(|| {
                    live_board::LiveBoard::start().unwrap_or_else(|error| {
                        eprintln!("Could not start live board: {error}");
                        std::process::exit(1);
                    })
                });
                if let Some(board) = &board {
                    print_live_board_prompt(board.endpoint());
                }
                app::run(
                    &mut desktop::DesktopWindow::open(false),
                    replay_path,
                    None,
                    Default::default(),
                    board,
                    startup,
                );
            }
            Commands::Recovery => match autosave::recoverable() {
                Ok(paths) => {
                    for path in paths {
                        println!("{}", path.display());
                    }
                }
                Err(error) => {
                    eprintln!("Could not list recovery snapshots: {error}");
                    std::process::exit(1);
                }
            },
            Commands::DevWorker {
                directory,
                open,
                resume,
            } => {
                let (reload, board) = dev_reload::DevReload::start(directory, open, resume)
                    .unwrap_or_else(|error| {
                        eprintln!("Could not start dev worker: {error}");
                        std::process::exit(1);
                    });
                if !resume {
                    print_live_board_prompt(board.endpoint());
                }
                if app::run(
                    &mut desktop::DesktopWindow::open(false),
                    None,
                    None,
                    Default::default(),
                    Some(board),
                    app::Startup::Reload(reload),
                ) {
                    std::process::exit(dev_reload::RELOAD_EXIT);
                }
            }
            #[cfg(all(target_os = "macos", feature = "shared-raylib"))]
            Commands::HotHost {
                directory,
                editor,
                open,
                background,
            } => {
                if let Err(error) =
                    reload_host::run(&directory, &editor, open.as_deref(), background)
                {
                    eprintln!("In-place reload: {error}");
                    std::process::exit(1);
                }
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
        None => {
            let startup = board_startup(launch_directory_board().map(Some));
            app::run(
                &mut desktop::DesktopWindow::open(false),
                None,
                None,
                Default::default(),
                None,
                startup,
            );
        }
    }
}

fn launch_directory_board() -> io::Result<autosave::Launch> {
    autosave::Launch::default_board(&std::env::current_dir()?)
}

fn board_startup(launch: io::Result<Option<autosave::Launch>>) -> app::Startup {
    launch
        .unwrap_or_else(|error| {
            eprintln!("Could not open board: {error}");
            std::process::exit(1);
        })
        .map(app::Startup::Board)
        .unwrap_or_default()
}

fn print_live_board_prompt(endpoint: &std::path::Path) {
    eprintln!("Live board socket: {}", endpoint.display());
    eprintln!(
        "\nCopy this prompt to your agent and add your task:\n\n{}\n",
        live_board_ui::agent_prompt(endpoint),
    );
}

fn board_command(socket: Option<PathBuf>, command: BoardCommand) -> io::Result<bool> {
    use live_board::{ErrorCode, Reply, Request, Scope};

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
        BoardCommand::ReloadHtml { id, revision } => Request::ReloadHtml { id, revision },
        BoardCommand::Locations { offset } => Request::Locations { offset },
        BoardCommand::Undo { revision } => Request::Undo { revision },
        BoardCommand::Redo { revision } => Request::Redo { revision },
        BoardCommand::Inspect {
            near,
            details,
            selection,
            region,
            id,
            offset,
        } => Request::Query {
            since: None,
            scope: if let Some(region) = region {
                Scope::Region(region)
            } else if let Some(id) = near {
                Scope::Near(id)
            } else if !id.is_empty() {
                Scope::Ids(id)
            } else if selection {
                Scope::Selection
            } else if details {
                Scope::Details
            } else {
                Scope::Overview
            },
            offset,
        },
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
                let reply = live_board::request(
                    &socket,
                    &Request::Query {
                        since: seen,
                        scope: Scope::Overview,
                        offset: 0,
                    },
                )?;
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
