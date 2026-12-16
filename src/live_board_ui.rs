use std::path::{Path, PathBuf};

use rfd::{MessageButtons, MessageDialog, MessageDialogResult};

use crate::{clipboard::BoardClipboard, gui::Notice, live_board::LiveBoard};

pub(crate) fn agent_prompt(endpoint: &Path) -> String {
    format!(
        "Help me with my open Draw-app board. First read the live board guide at `{}`.\n\n\
         From that checkout, run `cargo run --locked --quiet -- board inspect` with \
         `DRAW_APP_BOARD_SOCKET` set to `{}` to confirm you can see my board.\n\n\
         Follow the guide for any edits I ask for. If I haven't given you a task, \
         just confirm the connection without editing.",
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("docs/live-board-agent-guide.md")
            .display(),
        endpoint.display(),
    )
}

pub(crate) fn show(
    board: &mut Option<LiveBoard>,
    dev_endpoint: Option<&Path>,
    clipboard: &mut BoardClipboard,
    notice: &mut Notice,
) {
    if board.is_none() {
        let result = MessageDialog::new()
            .set_title("Enable Live Board?")
            .set_description(
                "Allow a coding agent running under your account on this machine to read and edit drawings you open in this window and load web views or refresh approved HTML previews on macOS and Windows. You can stop sharing at any time from the LIVE button or View → Live Board.",
            )
            .set_buttons(MessageButtons::OkCancelCustom("Enable".into(), "Cancel".into()))
            .show();
        if !matches!(result, MessageDialogResult::Custom(label) if label == "Enable") {
            return;
        }
        match LiveBoard::start() {
            Ok(session) => *board = Some(session),
            Err(error) => {
                MessageDialog::new()
                    .set_level(rfd::MessageLevel::Error)
                    .set_title("Could not enable Live Board")
                    .set_description(error.to_string())
                    .show();
                return;
            }
        }
    }

    let Some(board_session) = board.as_ref() else { return };
    let prompt = agent_prompt(dev_endpoint.unwrap_or_else(|| board_session.endpoint()));
    let sharing = if dev_endpoint.is_some() {
        "This development runner keeps sharing on until it exits."
    } else {
        "Sharing stays on until you stop it here or close this window."
    };
    let buttons = if dev_endpoint.is_some() {
        MessageButtons::OkCancelCustom("Copy prompt".into(), "Done".into())
    } else {
        MessageButtons::YesNoCancelCustom("Copy prompt".into(), "Stop sharing".into(), "Done".into())
    };
    let result = MessageDialog::new()
        .set_title("Live Board is on")
        .set_description(format!(
            "{sharing}\n\nCopy this prompt into your coding agent on this machine, then add your task:\n\n{prompt}"
        ))
        .set_buttons(buttons)
        .show();
    match result {
        MessageDialogResult::Custom(label) if label == "Copy prompt" => {
            match clipboard.copy_text(&prompt, false) {
                Ok(()) => notice.show("Agent prompt copied"),
                Err(error) => notice.show(error),
            }
        }
        MessageDialogResult::Custom(label) if label == "Stop sharing" => {
            *board = None;
            notice.show("Live Board is off");
        }
        _ => {}
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn re_enabling_sharing_gives_the_agent_a_new_endpoint() {
        let first = LiveBoard::start().unwrap();
        let old_path = first.endpoint().to_owned();
        assert!(old_path.exists());
        drop(first);
        assert!(!old_path.exists());

        let new_session = LiveBoard::start().unwrap();
        let prompt = agent_prompt(new_session.endpoint());
        assert_ne!(new_session.endpoint(), old_path);
        assert!(prompt.contains(&new_session.endpoint().display().to_string()));
        assert!(prompt.contains("board inspect"));
        assert!(prompt.contains("without editing"));
    }
}
