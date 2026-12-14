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
            ],
            Self::View => &[
                (FitAll, "Fit all content"),
                (NextArea, "Next area"),
                (ToggleLocations, "Toggle locations"),
                (ToggleDock, "Toggle tools"),
                (ToggleClean, "Clean mode"),
                (PickBackgroundColor, "Background…"),
                (CycleUiScale, "Interface size"),
                (ToggleKeymapWindow, "Keyboard shortcuts"),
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
        Undo => undo > 0,
        Redo => redo > 0,
        CutSelection | CopySelection | DuplicateSelection | DeleteSelection => !selected.is_empty(),
        GroupSelection => selected.len() >= 2,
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
                use muda::{
                    accelerator::{Accelerator, Code, Modifiers},
                    PredefinedMenuItem,
                };
                let app = Submenu::new("Draw", true);
                let quit = MenuItem::new(
                    "Quit Draw",
                    true,
                    Some(Accelerator::new(Modifiers::META, Code::KeyQ)),
                );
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

        pub fn take_commands(&self, state: &State) -> Vec<PressCommand> {
            MenuEvent::receiver()
                .try_iter()
                .filter_map(|event| {
                    let (_, command) = self
                        .items
                        .iter()
                        .find(|(item, _)| item.id() == event.id())?;
                    enabled(*command, state).then_some(*command)
                })
                .collect()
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
