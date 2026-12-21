use std::{
    ffi::OsString,
    io,
    num::NonZeroU16,
    os::fd::{AsRawFd, OwnedFd, RawFd},
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use nix::{
    errno::Errno,
    fcntl::{OFlag, open},
    libc,
    pty::{Winsize, grantpt, posix_openpt, ptsname_r, unlockpt},
    sys::stat::Mode,
    unistd::{read, write},
};
use serde::Deserialize;
use tokio::{
    io::{Interest, unix::AsyncFd},
    process::{Child, Command},
    sync::{Mutex as AsyncMutex, broadcast},
};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
}

impl Size {
    pub const DEFAULT: Self = Self { cols: 80, rows: 24 };

    pub fn valid(self) -> bool {
        (2..=500).contains(&self.cols) && (1..=300).contains(&self.rows)
    }

    pub fn read(fd: RawFd) -> Self {
        let mut window = Self::DEFAULT.winsize();
        if unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut window) } != -1
            && window.ws_col != 0
            && window.ws_row != 0
        {
            return Self {
                cols: window.ws_col.clamp(2, 500),
                rows: window.ws_row.clamp(1, 300),
            };
        }
        Self::DEFAULT
    }

    fn winsize(self) -> Winsize {
        Winsize {
            ws_col: self.cols,
            ws_row: self.rows,
            ws_xpixel: 0,
            ws_ypixel: 0,
        }
    }

    fn dimensions(self) -> (NonZeroU16, NonZeroU16) {
        (
            NonZeroU16::new(self.rows).unwrap(),
            NonZeroU16::new(self.cols).unwrap(),
        )
    }

    fn apply(self, fd: RawFd) -> Result<()> {
        Errno::result(unsafe { libc::ioctl(fd, libc::TIOCSWINSZ, &self.winsize()) })?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub struct Layout {
    pub size: Size,
    pub owner: u64,
}

#[derive(Clone)]
pub enum Event {
    Data(axum::body::Bytes),
    Layout(Layout),
    Replaced(u64),
}

struct Client {
    id: u64,
    size: Size,
    local: bool,
}

struct Display {
    parser: vt100::Parser,
    tail: crate::terminal_tail::Tail,
    clients: Vec<Client>,
    layout: Layout,
    next_id: u64,
    startup: Option<Vec<u8>>,
    started: Instant,
}

pub struct Session {
    master: AsyncFd<OwnedFd>,
    display: Mutex<Display>,
    events: broadcast::Sender<Event>,
    // Prevent bytes from a large paste and another client from being interleaved.
    input: AsyncMutex<()>,
}

pub struct View {
    pub lease: Lease,
    pub snapshot: Vec<u8>,
    pub layout: Layout,
    pub events: broadcast::Receiver<Event>,
}

pub struct Lease {
    session: Arc<Session>,
    pub id: u64,
}

impl Session {
    pub fn occupied(&self) -> bool {
        !self.display.lock().unwrap().clients.is_empty()
    }

    pub fn spawn(program: Vec<OsString>, size: Size) -> Result<(Arc<Self>, Child)> {
        let flags = OFlag::O_RDWR | OFlag::O_NOCTTY | OFlag::O_CLOEXEC;
        let master = posix_openpt(flags | OFlag::O_NONBLOCK).context("open a pseudo-terminal")?;
        grantpt(&master)?;
        unlockpt(&master)?;
        let slave = open(ptsname_r(&master)?.as_str(), flags, Mode::empty())?;
        size.apply(master.as_raw_fd())?;
        // AsyncFd owns the descriptor and keeps the same open file description.
        let master = unsafe { AsyncFd::register(OwnedFd::from(master)) }?;

        let mut args = program.into_iter();
        let shell = args
            .next()
            .unwrap_or_else(|| std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into()));
        let mut command = Command::new(&shell);
        command
            .args(args)
            .env_remove("STY")
            .env_remove("TMUX")
            .env_remove("COLUMNS")
            .env_remove("LINES")
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave))
            .kill_on_drop(true);
        // Only async-signal-safe syscalls run between fork and exec.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 || libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY, 0) == -1
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = command
            .spawn()
            .with_context(|| format!("start {:?}", shell))?;
        let (events, _) = broadcast::channel(256);
        let (rows, cols) = size.dimensions();
        Ok((
            Arc::new(Self {
                master,
                display: Mutex::new(Display {
                    parser: vt100::Parser::new(rows, cols, 0),
                    tail: crate::terminal_tail::Tail::default(),
                    clients: Vec::new(),
                    layout: Layout { size, owner: 0 },
                    next_id: 1,
                    startup: Some(Vec::new()),
                    started: Instant::now(),
                }),
                events,
                input: AsyncMutex::new(()),
            }),
            child,
        ))
    }

    pub async fn read_output(&self) -> io::Result<()> {
        let mut bytes = [0; 8192];
        loop {
            let count = self
                .master
                .async_io(Interest::READABLE, |fd| {
                    read(fd, &mut bytes).map_err(io::Error::from)
                })
                .await;
            let count = match count {
                Ok(0) => return Ok(()),
                Err(error) if error.raw_os_error() == Some(libc::EIO) => return Ok(()),
                other => other?,
            };
            let mut state = self.display.lock().unwrap();
            let bytes = &bytes[..count];
            state.parser.process(bytes);
            state.tail.push(bytes);
            // A terminal attaching at startup must see the program's original capability
            // queries. Later views get a snapshot so old queries aren't sent again.
            if let Some(startup) = &mut state.startup {
                if startup.len() + bytes.len() <= 64 * 1024 {
                    startup.extend_from_slice(bytes);
                } else {
                    state.startup = None;
                }
            }
            let _ = self
                .events
                .send(Event::Data(axum::body::Bytes::copy_from_slice(bytes)));
        }
    }

    pub fn connect(self: &Arc<Self>, local: bool, force: bool, size: Size) -> Option<View> {
        let mut state = self.display.lock().unwrap();
        if !force && !state.clients.is_empty() {
            return None;
        }
        let id = state.next_id;
        state.next_id += 1;
        // A session has one controlling terminal. Tell its previous attachment to
        // close before installing the new reader/writer.
        let _ = self.events.send(Event::Replaced(id));
        state.clients.clear();
        let startup = state
            .startup
            .take()
            .filter(|_| state.started.elapsed() < Duration::from_secs(1));
        state.clients.push(Client { id, size, local });
        self.update_layout(&mut state);
        let snapshot = match startup {
            Some(bytes) => bytes,
            None => {
                let screen = state.parser.screen();
                let mut bytes = Vec::new();
                if screen.alternate_screen() {
                    bytes.extend_from_slice(b"\x1b[?1049h");
                }
                bytes.extend_from_slice(screen.state_formatted().as_bytes());
                bytes.extend_from_slice(state.tail.pending());
                bytes
            }
        };
        Some(View {
            lease: Lease {
                session: self.clone(),
                id,
            },
            snapshot,
            layout: state.layout,
            events: self.events.subscribe(),
        })
    }

    fn update_layout(&self, state: &mut Display) {
        let owner = state
            .clients
            .iter()
            .find(|client| client.local)
            .or(state.clients.first());
        // Fit every width. When the web is connected, use the available browser height
        // so a short desktop terminal doesn't leave a tall mobile viewport half empty.
        let size = state
            .clients
            .iter()
            .map(|client| client.size)
            .reduce(|a, b| Size {
                cols: a.cols.min(b.cols),
                rows: a.rows.min(b.rows),
            })
            .unwrap_or(state.layout.size);
        let rows = state
            .clients
            .iter()
            .filter(|client| !client.local)
            .map(|client| client.size.rows)
            .min()
            .unwrap_or(size.rows);
        let layout = Layout {
            size: Size { rows, ..size },
            owner: owner.map_or(0, |client| client.id),
        };
        if layout.size != state.layout.size {
            if layout.size.apply(self.master.as_raw_fd()).is_err() {
                return;
            }
            let (rows, cols) = layout.size.dimensions();
            state.parser.set_size(rows, cols);
        }
        if layout.size != state.layout.size || layout.owner != state.layout.owner {
            state.layout = layout;
            let _ = self.events.send(Event::Layout(layout));
        }
    }

    pub fn hangup(&self) {
        let group = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        if group > 0 {
            unsafe { libc::kill(-group, libc::SIGHUP) };
        }
    }
}

impl Lease {
    pub async fn write(&self, mut bytes: &[u8]) -> io::Result<()> {
        if !self.session.display.lock().unwrap().clients.iter().any(|client| client.id == self.id) {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let _guard = self.session.input.lock().await;
        while !bytes.is_empty() {
            let count = self
                .session
                .master
                .async_io(Interest::WRITABLE, |fd| {
                    write(fd, bytes).map_err(io::Error::from)
                })
                .await?;
            if count == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            bytes = &bytes[count..];
        }
        Ok(())
    }

    pub fn resize(&self, size: Size) {
        if size.valid() {
            let mut state = self.session.display.lock().unwrap();
            if let Some(client) = state.clients.iter_mut().find(|client| client.id == self.id) {
                client.size = size;
                self.session.update_layout(&mut state);
            }
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut state = self.session.display.lock().unwrap();
        state.clients.retain(|client| client.id != self.id);
        self.session.update_layout(&mut state);
    }
}
