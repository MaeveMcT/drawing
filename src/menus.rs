use crate::{
    commands::PressCommand,
    state::{Mode, State},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuSection {
    File,
    Edit,
    View,
}

impl MenuSection {
    pub const ALL: [Self; 3] = [Self::File, Self::Edit, Self::View];

    pub fn label(self) -> &'static str {
        match self {
            Self::File => "File",
            Self::Edit => "Edit",
            Self::View => "View",
        }
    }

    pub fn items(self) -> &'static [(PressCommand, &'static str)] {
        use PressCommand::*;
        match self {
            Self::File => &[
                (Load, "Open…"),
                (Save, "Save"),
                (SaveAs, "Save As…"),
                (Quit, "Quit"),
            ],
            Self::Edit => &[
                (Undo, "Undo"),
                (Redo, "Redo"),
                (CutSelection, "Cut"),
                (CopySelection, "Copy"),
                (Paste, "Paste"),
                (DuplicateSelection, "Duplicate"),
                (DeleteSelection, "Delete"),
                (GroupSelection, "Group"),
                (UngroupSelection, "Ungroup"),
                (BringToFront, "Bring to Front"),
                (BringForward, "Bring Forward"),
                (SendBackward, "Send Backward"),
                (SendToBack, "Send to Back"),
                (OpenCard, "Open Link or File…"),
                (ReloadHtml, "Reload HTML Preview"),
                (ToggleHistory, "History"),
            ],
            Self::View => &[
                (FitAll, "Fit all content"),
                (NextArea, "Next area"),
                (NameLocation, "Name this location…"),
                (AskPi, "Ask Pi…"),
                (ToggleLocations, "Toggle locations"),
                (ToggleDock, "Toggle tools"),
                (ToggleClean, "Clean mode"),
                (PickBackgroundColor, "Background…"),
                (CycleUiScale, "Interface size"),
                (ResetChrome, "Reset panel positions"),
                (ToggleKeymapWindow, "Keyboard shortcuts"),
                (LiveBoard, "Live Board…"),
            ],
        }
    }
}

pub(crate) fn enabled(command: PressCommand, state: &State) -> bool {
    use PressCommand::*;
    if state.mode == Mode::TypingText {
        return matches!(
            command,
            Load | Save | SaveAs | Quit | CutSelection | CopySelection | Paste
        );
    }
    let selected = &state.selected_things;
    let (undo, redo) = state.drawing.history_depths();
    match command {
        LiveBoard | AskPi => cfg!(any(unix, windows)),
        Undo => undo > 0,
        Redo => redo > 0,
        CutSelection | CopySelection | DuplicateSelection | DeleteSelection
        | BringToFront | SendToBack | BringForward | SendBackward => !selected.is_empty(),
        GroupSelection => selected.len() >= 2,
        OpenCard => state.selected_card_target().is_some(),
        ReloadHtml => crate::media::HTML_PREVIEW_AVAILABLE
            && state.selected_card_target().and_then(crate::card::CardTarget::html_path).is_some(),
        UngroupSelection => {
            !selected.is_empty() && state.drawing.groups_intersecting(selected).next().is_some()
        }
        _ => true,
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod native {
    use muda::{Menu, MenuEvent, MenuItem, Submenu};
    use raylib::RaylibHandle;

    use super::*;

    pub(crate) struct NativeMenu {
        menu: Menu,
        items: Vec<(MenuItem, PressCommand)>,
        #[cfg(target_os = "windows")]
        hwnd: isize,
    }

    impl NativeMenu {
        pub fn install(window: &mut RaylibHandle) -> Option<Self> {
            Self::attach(window)
                .inspect_err(|error| log::warn!("Could not install native menu: {error}"))
                .ok()
        }

        fn attach(_window: &mut RaylibHandle) -> muda::Result<Self> {
            let menu = Menu::new();
            let mut items = Vec::new();

            #[cfg(target_os = "macos")]
            {
                use muda::PredefinedMenuItem;
                let app = Submenu::new("Draw", true);
                let quit = MenuItem::new("Quit Draw", true, None);
                app.append_items(&[
                    &PredefinedMenuItem::hide(Some("Hide Draw")),
                    &PredefinedMenuItem::hide_others(None),
                    &PredefinedMenuItem::show_all(None),
                    &PredefinedMenuItem::separator(),
                    &quit,
                ])?;
                items.push((quit, PressCommand::Quit));
                menu.append(&app)?;
            }

            for section in MenuSection::ALL {
                let submenu = Submenu::new(section.label(), true);
                for &(command, label) in section.items() {
                    if cfg!(target_os = "macos") && command == PressCommand::Quit {
                        continue;
                    }
                    // Document shortcuts remain routed through the editable keymap.
                    let item = MenuItem::new(label, true, None);
                    submenu.append(&item)?;
                    items.push((item, command));
                }
                menu.append(&submenu)?;
            }

            #[cfg(target_os = "macos")]
            menu.init_for_nsapp();
            #[cfg(target_os = "windows")]
            let hwnd = {
                // SAFETY: Raylib's GLFW backend returns the live HWND. The menu
                // is installed on the UI thread and dropped before the window.
                let hwnd = unsafe { _window.get_window_handle() } as isize;
                unsafe { menu.init_for_hwnd(hwnd) }?;
                hwnd
            };

            Ok(Self {
                menu,
                items,
                #[cfg(target_os = "windows")]
                hwnd,
            })
        }

        pub fn update(&self, state: &State) {
            for (item, command) in &self.items {
                let enabled = enabled(*command, state);
                if item.is_enabled() != enabled {
                    item.set_enabled(enabled);
                }
            }
        }

        fn queued_commands(&self) -> impl Iterator<Item = PressCommand> + '_ {
            MenuEvent::receiver().try_iter().filter_map(|event| {
                self.items.iter().find(|(item, _)| item.id() == event.id()).map(|(_, command)| *command)
            })
        }

        pub fn take_commands(&self, state: &State) -> Vec<PressCommand> {
            self.queued_commands().filter(|command| enabled(*command, state)).collect()
        }

        #[cfg(all(target_os = "macos", feature = "shared-raylib"))]
        pub fn exchange(&self, input: &[u8]) -> Vec<u8> {
            if input.is_empty() {
                return serde_json::to_vec(&self.queued_commands().collect::<Vec<_>>()).unwrap_or_default();
            }
            if let Ok(states) = serde_json::from_slice::<Vec<(PressCommand, bool)>>(input) {
                for (item, command) in &self.items {
                    if let Some((_, enabled)) = states.iter().find(|(key, _)| key == command) {
                        if item.is_enabled() != *enabled {
                            item.set_enabled(*enabled);
                        }
                    }
                }
            }
            Vec::new()
        }
    }

    impl Drop for NativeMenu {
        fn drop(&mut self) {
            #[cfg(target_os = "macos")]
            self.menu.remove_for_nsapp();
            #[cfg(target_os = "windows")]
            {
                // SAFETY: The menu owns its attachment to this still-live HWND.
                let _ = unsafe { self.menu.remove_for_hwnd(self.hwnd) };
            }
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) use native::NativeMenu;

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) enum RuntimeMenu {
    Local(NativeMenu),
    #[cfg(all(target_os = "macos", feature = "shared-raylib"))]
    Hosted(crate::reload_abi::Host),
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
impl RuntimeMenu {
    pub fn install(window: &mut raylib::RaylibHandle, _reload: Option<&crate::dev_reload::DevReload>) -> Option<Self> {
        #[cfg(all(target_os = "macos", feature = "shared-raylib"))]
        if let Some(host) = _reload.and_then(crate::dev_reload::DevReload::host) {
            return Some(Self::Hosted(host));
        }
        NativeMenu::install(window).map(Self::Local)
    }

    pub fn take_commands(&self, state: &State) -> Vec<PressCommand> {
        match self {
            Self::Local(menu) => menu.take_commands(state),
            #[cfg(all(target_os = "macos", feature = "shared-raylib"))]
            Self::Hosted(host) => serde_json::from_slice::<Vec<PressCommand>>(&host.request(crate::reload_abi::NATIVE_MENU, &[])).unwrap_or_default()
                .into_iter().filter(|command| enabled(*command, state)).collect(),
        }
    }

    pub fn update(&self, state: &State) {
        match self {
            Self::Local(menu) => menu.update(state),
            #[cfg(all(target_os = "macos", feature = "shared-raylib"))]
            Self::Hosted(host) => {
                let states: Vec<_> = MenuSection::ALL.iter().flat_map(|section| section.items()).map(|(command, _)| (*command, enabled(*command, state))).collect();
                if let Ok(bytes) = serde_json::to_vec(&states) {
                    host.request(crate::reload_abi::NATIVE_MENU, &bytes);
                }
            }
        }
    }
}
