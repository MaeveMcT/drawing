use std::path::PathBuf;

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
    },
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
                )
            }
            Commands::Run { replay_path } => app::run(replay_path, None, Default::default()),
        },
        None => app::run(None, None, Default::default()),
    }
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
