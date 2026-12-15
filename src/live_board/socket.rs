use std::{io, path::Path, sync::mpsc, time::Instant};

use super::{Reply, Request};

pub(super) struct Exchange {
    pub request: Request,
    pub deadline: Instant,
    pub reply: mpsc::Sender<Reply>,
}

#[cfg(any(unix, windows))]
mod local {
    use super::*;
    use crate::live_board::{ErrorCode, MAX_REPLY, MAX_REQUEST};
    #[cfg(unix)]
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::{
        io::{BufRead, BufReader, Read, Write},
        path::PathBuf,
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        },
        thread,
        time::Duration,
    };
    #[cfg(windows)]
    use uds_windows::{UnixListener, UnixStream};

    const IO_TIMEOUT: Duration = Duration::from_secs(2);
    const UI_TIMEOUT: Duration = Duration::from_secs(2);

    pub(crate) struct Inbox {
        _directory: Option<tempfile::TempDir>,
        path: PathBuf,
        requests: mpsc::Receiver<Exchange>,
        closing: Arc<AtomicBool>,
    }

    impl Inbox {
        pub fn bind() -> io::Result<Self> {
            // Unix-domain socket paths are short on macOS. Keep the entire
            // socket in a private, randomly named directory under /tmp.
            #[cfg(unix)]
            use std::{fs::Permissions, os::unix::fs::PermissionsExt};
            #[cfg(unix)]
            let directory = tempfile::Builder::new()
                .prefix("draw-board-")
                .permissions(Permissions::from_mode(0o700))
                .tempdir_in("/tmp")?;
            // Inherit the user's profile ACL, not a system-wide temporary directory.
            #[cfg(windows)]
            let directory = {
                let local = std::env::var_os("LOCALAPPDATA")
                    .ok_or_else(|| io::Error::other("Live Board requires LOCALAPPDATA"))?;
                tempfile::Builder::new().prefix("draw-").tempdir_in(local)?
            };
            Self::listen(directory.path().join("board.sock"), Some(directory))
        }

        pub fn bind_in(directory: &Path) -> io::Result<Self> {
            Self::listen(directory.join("board.sock"), None)
        }

        fn listen(path: PathBuf, directory: Option<tempfile::TempDir>) -> io::Result<Self> {
            let listener = UnixListener::bind(&path)?;
            listener.set_nonblocking(true)?;
            let (send, requests) = mpsc::sync_channel(4);
            let closing = Arc::new(AtomicBool::new(false));
            let should_close = closing.clone();
            thread::Builder::new()
                .name("live-board".into())
                .spawn(move || {
                    while !should_close.load(Ordering::Relaxed) {
                        match listener.accept() {
                            Ok((stream, _)) => {
                                if let Err(error) = serve(stream, &send) {
                                    log::debug!("Live-board connection: {error}");
                                }
                            }
                            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                                thread::sleep(Duration::from_millis(10))
                            }
                            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                            Err(error) => {
                                log::warn!("Live-board listener: {error}");
                                break;
                            }
                        }
                    }
                })?;
            Ok(Self {
                _directory: directory,
                path,
                requests,
                closing,
            })
        }

        pub fn path(&self) -> &Path {
            &self.path
        }
        pub(in crate::live_board) fn next(&self) -> Option<Exchange> {
            self.requests.try_recv().ok()
        }
    }

    impl Drop for Inbox {
        fn drop(&mut self) {
            self.closing.store(true, Ordering::Relaxed);
        }
    }

    fn read_frame(stream: &UnixStream, limit: usize) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        BufReader::new(stream.take(limit as u64 + 1)).read_until(b'\n', &mut bytes)?;
        if bytes.len() > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "live-board frame exceeded its size limit",
            ));
        }
        if bytes.last() != Some(&b'\n') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected a newline-terminated JSON frame",
            ));
        }
        Ok(bytes)
    }

    fn serve(mut stream: UnixStream, queue: &mpsc::SyncSender<Exchange>) -> io::Result<()> {
        // Accepted sockets can inherit the nonblocking listener mode (macOS).
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(IO_TIMEOUT))?;
        stream.set_write_timeout(Some(IO_TIMEOUT))?;
        let request =
            read_frame(&stream, MAX_REQUEST).and_then(|bytes| Ok(serde_json::from_slice(&bytes)?));
        let response = match request {
            Ok(request) => {
                let (reply, receive) = mpsc::channel();
                let deadline = Instant::now() + UI_TIMEOUT;
                if queue
                    .try_send(Exchange {
                        request,
                        reply,
                        deadline,
                    })
                    .is_ok()
                {
                    receive.recv_timeout(UI_TIMEOUT).unwrap_or_else(|_| {
                        Reply::error(
                            None,
                            ErrorCode::Busy,
                            "the app did not answer in time; inspect before retrying",
                        )
                    })
                } else {
                    Reply::error(
                        None,
                        ErrorCode::Busy,
                        "the app is not ready; inspect before retrying",
                    )
                }
            }
            Err(error) => Reply::error(None, ErrorCode::Invalid, error.to_string()),
        };
        let mut bytes = serde_json::to_vec(&response)?;
        if bytes.len() >= MAX_REPLY {
            bytes = serde_json::to_vec(&Reply::error(
                None,
                ErrorCode::TooLarge,
                "board snapshot exceeds the live-board response limit",
            ))?;
        }
        bytes.push(b'\n');
        stream.write_all(&bytes)
    }

    pub(crate) fn request(path: &Path, request: &Request) -> io::Result<Reply> {
        let mut bytes = serde_json::to_vec(request)?;
        if bytes.len() >= MAX_REQUEST {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "request exceeds 64 KiB",
            ));
        }
        bytes.push(b'\n');
        let mut stream = UnixStream::connect(path)?;
        stream.set_read_timeout(Some(IO_TIMEOUT + UI_TIMEOUT))?;
        stream.set_write_timeout(Some(IO_TIMEOUT))?;
        stream.write_all(&bytes)?;
        Ok(serde_json::from_slice(&read_frame(&stream, MAX_REPLY)?)?)
    }
}

#[cfg(any(unix, windows))]
pub(crate) use local::{request, Inbox};

#[cfg(not(any(unix, windows)))]
mod unsupported {
    use super::*;

    pub(crate) struct Inbox;

    fn unavailable() -> io::Error {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "live board requires Unix-domain sockets",
        )
    }

    impl Inbox {
        pub fn bind() -> io::Result<Self> {
            Err(unavailable())
        }
        pub fn bind_in(_directory: &Path) -> io::Result<Self> {
            Self::bind()
        }

        pub fn path(&self) -> &Path {
            unreachable!("No live-board endpoint on this platform")
        }
        pub(in crate::live_board) fn next(&self) -> Option<Exchange> {
            None
        }
    }

    pub(crate) fn request(_: &Path, _: &Request) -> io::Result<Reply> {
        Err(unavailable())
    }
}

#[cfg(not(any(unix, windows)))]
pub(crate) use unsupported::{request, Inbox};
