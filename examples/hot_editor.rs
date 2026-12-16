//! The complete Draw-app editor runtime, built as a reloadable macOS dylib.
#![allow(dead_code, unused_imports)] // Shared with the executable; the library has no CLI.

#[cfg(target_os = "macos")]
include!("../src/modules.rs");

#[cfg(target_os = "macos")]
mod entry {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use raylib::prelude::{RaylibHandle, RaylibThread};

    use crate::{
        app,
        dev_reload::DevReload,
        live_board::LiveBoard,
        reload_abi::{self as abi, Bytes, Launch},
    };

    const _: () = assert!(std::mem::size_of::<RaylibHandle>() == 0);
    const _: () = assert!(std::mem::size_of::<RaylibThread>() == 0);

    #[unsafe(no_mangle)]
    pub extern "C" fn draw_hot_version() -> u32 {
        abi::VERSION
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn draw_hot_validate(directory: Bytes) -> u32 {
        catch_unwind(|| {
            match DevReload::prepare(unsafe { directory.as_path() }.to_owned(), None, true) {
                Ok(_) => 1,
                Err(error) => {
                    eprintln!("Could not restore reload checkpoint: {error}");
                    0
                }
            }
        })
        .unwrap_or(0)
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn draw_hot_run(launch: *const Launch) -> i32 {
        catch_unwind(AssertUnwindSafe(|| unsafe { run(&*launch) })).unwrap_or(abi::FAILED)
    }

    unsafe fn run(launch: &Launch) -> i32 {
        let _ = env_logger::try_init();
        let directory = unsafe { launch.directory.as_path() }.to_owned();
        let open = (launch.open.len != 0).then(|| unsafe { launch.open.as_path() }.to_owned());
        let (mut reload, identity) = match DevReload::prepare(directory, open, launch.resume != 0) {
            Ok(session) => session,
            Err(error) => {
                eprintln!("Could not open editor session: {error}");
                return abi::FAILED;
            }
        };
        reload.connect_host(launch.host);
        let board = LiveBoard::connect_host(launch.host, identity);
        // The host lends its actual tokens for this synchronous window-thread
        // call. We neither own them nor create another Raylib context.
        let window = unsafe { &mut *launch.window.cast::<RaylibHandle>() };
        let thread = unsafe { &*launch.thread.cast::<RaylibThread>() };
        if app::run_in_context(
            window,
            thread,
            None,
            None,
            Default::default(),
            Some(board),
            app::Startup::Reload(reload),
        ) {
            abi::RELOAD
        } else {
            abi::CLOSED
        }
    }
}
