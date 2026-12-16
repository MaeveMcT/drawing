use std::path::Path;

use rfd::{MessageButtons, MessageDialog, MessageDialogResult};

use crate::{clipboard::BoardClipboard, gui::Notice, live_board::LiveBoard};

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
                "This is separate from Ask Pi. Allow local clients running under your account to read and edit drawings you open in this window and load web views or refresh approved HTML previews on macOS and Windows. You can stop sharing at any time from the LIVE button or View → Live Board.",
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
    let path = dev_endpoint.unwrap_or_else(|| board_session.endpoint()).display().to_string();
    let sharing = if dev_endpoint.is_some() {
        "This development runner keeps sharing on until it exits."
    } else {
        "Sharing stays on until you stop it here or close this window."
    };
    let buttons = if dev_endpoint.is_some() {
        MessageButtons::OkCancelCustom("Copy socket".into(), "Done".into())
    } else {
        MessageButtons::YesNoCancelCustom("Copy socket".into(), "Stop sharing".into(), "Done".into())
    };
    let result = MessageDialog::new()
        .set_title("Live Board is on")
        .set_description(format!(
            "{sharing}\n\nSocket for trusted local clients only. Ask Pi does not need this connection.\n\n{path}"
        ))
        .set_buttons(buttons)
        .show();
    match result {
        MessageDialogResult::Custom(label) if label == "Copy socket" => {
            match clipboard.copy_text(&path, false) {
                Ok(()) => notice.show("Board socket path copied"),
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
        assert_ne!(new_session.endpoint(), old_path);
        assert!(new_session.endpoint().exists());
    }
}
