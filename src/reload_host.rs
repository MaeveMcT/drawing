//! Resident macOS loader. All calls into a generation are synchronous on the window thread.
use std::{
    error::Error, ffi::c_void, fs, io, mem::ManuallyDrop, os::unix::ffi::OsStrExt, path::Path,
};

use libloading::Library;
use raylib::prelude::{RaylibHandle, RaylibThread};

use crate::{
    desktop::DesktopWindow,
    live_board::HostInbox,
    menus::NativeMenu,
    reload_abi::{self as abi, Bytes, Host, Launch},
};

const _: () = assert!(std::mem::size_of::<RaylibHandle>() == 0);
const _: () = assert!(std::mem::size_of::<RaylibThread>() == 0);

type Result<T> = std::result::Result<T, Box<dyn Error>>;

struct Editor {
    run: abi::Run,
    validate: abi::Validate,
    // Native code or Rust TLS may retain code pointers after the editor exits.
    // Keep compatible images mapped until the process exits.
    _image: ManuallyDrop<Library>,
}

impl Editor {
    fn load(path: &Path) -> Result<Self> {
        // Only the local dev runner publishes candidates, in a private directory.
        // Never call a symbol other than the version before checking the ABI.
        unsafe {
            let image = Library::new(path)?;
            let version = image.get::<abi::Version>(b"draw_hot_version\0")?;
            if version() != abi::VERSION {
                return Err(
                    "incompatible editor ABI; restart the host after an interface change".into(),
                );
            }
            Ok(Self {
                run: *image.get::<abi::Run>(b"draw_hot_run\0")?,
                validate: *image.get::<abi::Validate>(b"draw_hot_validate\0")?,
                _image: ManuallyDrop::new(image),
            })
        }
    }
}

struct Services<'a> {
    directory: &'a Path,
    board: HostInbox,
    menu: Option<NativeMenu>,
    output: Vec<u8>,
    candidate: Option<Editor>,
    started: bool,
}

impl Services<'_> {
    fn prepare_candidate(&mut self) -> Result<bool> {
        let marker = self.directory.join("candidate");
        let name = match fs::read_to_string(&marker) {
            Ok(name) => name,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        fs::remove_file(marker)?;
        let name = name.trim();
        if !name.starts_with("editor-") || !name.ends_with(".dylib") || name.contains('/') {
            return Err("invalid candidate name".into());
        }
        self.candidate = Some(Editor::load(&self.directory.join(name))?);
        Ok(true)
    }

    unsafe extern "C" fn call(context: *mut c_void, op: u32, input: Bytes) -> Bytes {
        // The generation calls this with the original pointer, only during `run`.
        let services = unsafe { &mut *context.cast::<Self>() };
        let input = unsafe { input.as_slice() };
        services.output = match op {
            abi::NEXT_BOARD_REQUEST => services.board.next(),
            abi::REPLY_TO_BOARD => {
                services.board.reply(input);
                Vec::new()
            }
            abi::RELOAD_READY => match services.prepare_candidate() {
                Ok(true) => vec![1],
                Ok(false) => Vec::new(),
                Err(error) => {
                    eprintln!("Reload candidate rejected; continuing with current editor: {error}");
                    Vec::new()
                }
            },
            abi::NATIVE_MENU => services
                .menu
                .as_ref()
                .map_or_else(Vec::new, |menu| menu.exchange(input)),
            abi::EDITOR_STARTED => {
                services.started = true;
                Vec::new()
            }
            _ => Vec::new(),
        };
        Bytes::new(&services.output)
    }
}

pub(crate) fn run(
    directory: &Path,
    initial: &Path,
    open: Option<&Path>,
    background: bool,
) -> Result<()> {
    let mut editor = Editor::load(initial)?;
    let board = HostInbox::bind(directory)?;
    let mut window = DesktopWindow::open(background);
    let menu = if background {
        None
    } else {
        NativeMenu::install(window.context().0)
    };
    crate::print_live_board_prompt(board.endpoint());
    let mut services = Services {
        directory,
        board,
        menu,
        output: Vec::new(),
        candidate: None,
        started: false,
    };
    let mut resume = false;
    let mut fallback = None;
    let path_bytes = |path: &Path| Bytes::new(path.as_os_str().as_bytes());
    let (handle, thread) = window.context();
    let native_window = unsafe { raylib::ffi::GetWindowHandle() };
    loop {
        services.started = false;
        let launch = Launch {
            host: Host {
                context: (&mut services as *mut Services<'_>).cast(),
                call: Services::call,
            },
            directory: path_bytes(directory),
            open: open.filter(|_| !resume).map_or(Bytes::new(&[]), path_bytes),
            resume: u32::from(resume),
            window: (handle as *mut RaylibHandle).cast(),
            thread: (thread as *const RaylibThread).cast(),
        };
        match unsafe { (editor.run)(&launch) } {
            abi::CLOSED => return Ok(()),
            abi::RELOAD => {}
            abi::FAILED if !services.started && fallback.is_some() => {
                eprintln!("Candidate could not start; restoring the previous editor.");
                editor = fallback.take().expect("previous editor is available");
                continue;
            }
            _ => {
                return Err(
                    "editor failed; the last reload checkpoint is available if one exists".into(),
                );
            }
        }
        if native_window != unsafe { raylib::ffi::GetWindowHandle() } {
            return Err("editor released the resident native window".into());
        }
        let next = services
            .candidate
            .take()
            .ok_or("editor yielded without a candidate")?;
        resume = true;
        fallback = None;
        if unsafe { (next.validate)(path_bytes(directory)) } == 1 {
            fallback = Some(std::mem::replace(&mut editor, next));
            eprintln!("Switching editor in place (PID {})", std::process::id());
        } else {
            eprintln!("Candidate rejected the session; restoring it in the previous editor.");
        }
    }
}
