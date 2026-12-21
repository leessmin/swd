use std::{
    fs,
    io::{self, IsTerminal, Read, Write},
    os::{
        fd::{AsRawFd, OwnedFd},
        linux::net::SocketAddrExt,
        unix::net::{SocketAddr, UnixListener as StdListener, UnixStream as StdStream},
    },
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use nix::{
    fcntl::{OFlag, open},
    libc,
    sys::{stat::Mode, termios},
    unistd::{read, write},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, Interest, unix::AsyncFd},
    net::{UnixListener, UnixStream, unix::OwnedWriteHalf},
    signal::unix::{SignalKind, signal},
    sync::Notify,
    time::timeout,
};

use crate::{
    SESSION_NAMESPACES,
    pty::{Event, Session, Size, View},
    session_parts,
};

fn socket_prefix(namespace: &str) -> String {
    let uid = unsafe { libc::geteuid() };
    format!("{namespace}/{uid}/")
}

fn address(id: &str) -> Result<SocketAddr> {
    let (namespace, _) = session_parts(id).context("invalid session ID")?;
    Ok(SocketAddr::from_abstract_name(format!(
        "{}{id}",
        socket_prefix(namespace)
    ))?)
}

pub fn sessions() -> Result<Vec<String>> {
    // Abstract sockets appear in the kernel's Unix socket table with an @ prefix.
    let sockets = fs::read("/proc/net/unix").context("read the local Unix socket table")?;
    let prefixes = SESSION_NAMESPACES.map(|namespace| format!("@{}", socket_prefix(namespace)));
    let mut sessions: Vec<_> = String::from_utf8_lossy(&sockets)
        .lines()
        .filter_map(|line| {
            let path = line.split_whitespace().nth(7)?;
            prefixes.iter().find_map(|prefix| path.strip_prefix(prefix))
        })
        .filter(|id| session_parts(id).is_some())
        .map(str::to_owned)
        .collect();
    sessions.sort_unstable();
    sessions.dedup();
    // Check that the listener is still reachable and belongs to this user.
    sessions.retain(|id| connect(id).is_ok());
    Ok(sessions)
}

pub fn listen(id: &str) -> Result<UnixListener> {
    let listener =
        StdListener::bind_addr(&address(id)?).context("bind the local session socket")?;
    listener.set_nonblocking(true)?;
    Ok(UnixListener::from_std(listener)?)
}

pub async fn serve(
    listener: UnixListener,
    session: Arc<Session>,
    stop: Arc<Notify>,
    links: Arc<[String]>,
) -> Result<()> {
    loop {
        let (socket, _) = listener.accept().await?;
        if !socket
            .peer_cred()
            .is_ok_and(|cred| cred.uid() == unsafe { libc::geteuid() })
        {
            continue;
        }
        let session = session.clone();
        let stop = stop.clone();
        let links = links.clone();
        tokio::spawn(async move {
            let _ = handle(socket, &session, &stop, &links).await;
        });
    }
}

async fn handle(
    mut socket: UnixStream,
    session: &Arc<Session>,
    stop: &Notify,
    links: &[String],
) -> Result<()> {
    match timeout(Duration::from_secs(2), socket.read_u8()).await?? {
        b'L' => {
            for link in links {
                socket.write_all(link.as_bytes()).await?;
                socket.write_all(b"\n").await?;
            }
            Ok(())
        }
        b'S' => {
            stop.notify_one();
            // Keep the stream open until the daemon has finished shutting down.
            std::future::pending::<()>().await;
            Ok(())
        }
        b'Q' => {
            socket.write_u8(u8::from(session.occupied())).await?;
            Ok(())
        }
        b'A' => {
            let force = socket.read_u8().await? != 0;
            let size = timeout(Duration::from_secs(2), read_size(&mut socket)).await??;
            ensure!(size.valid(), "invalid terminal size");
            let Some(View {
                lease,
                snapshot,
                mut events,
                ..
            }) = session.connect(true, force, size)
            else {
                socket.write_u8(1).await?;
                return Ok(());
            };
            socket.write_u8(0).await?;
            let (mut incoming, mut outgoing) = socket.into_split();
            let input = async {
                let mut buffer = [0; 8192];
                loop {
                    let kind = match incoming.read_u8().await {
                        Ok(kind) => kind,
                        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => break,
                        Err(error) => return Err(error.into()),
                    };
                    match kind {
                        b'I' => {
                            let len = incoming.read_u16().await? as usize;
                            ensure!(len <= buffer.len(), "invalid terminal input length");
                            incoming.read_exact(&mut buffer[..len]).await?;
                            lease.write(&buffer[..len]).await?;
                        }
                        b'R' => lease.resize(read_size(&mut incoming).await?),
                        _ => bail!("invalid terminal input"),
                    }
                }
                Ok::<(), anyhow::Error>(())
            };
            let output = async {
                outgoing.write_all(&snapshot).await?;
                while let Ok(event) = events.recv().await {
                    match event {
                        Event::Data(bytes) => outgoing.write_all(&bytes).await?,
                        Event::Replaced(id) if id != lease.id => break,
                        _ => {}
                    }
                }
                Ok(())
            };
            tokio::select! {
                result = input => result,
                result = output => result,
            }
        }
        _ => bail!("unknown local session operation"),
    }
}

pub fn links(id: &str) -> Result<String> {
    let mut socket = connect(id)?;
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    socket.write_all(b"L")?;
    let mut links = String::new();
    socket
        .read_to_string(&mut links)
        .context("read session web links")?;
    ensure!(
        !links.is_empty(),
        "session {id} does not support looking up web links; use its original startup output"
    );
    Ok(links)
}

pub fn occupied(id: &str) -> Result<bool> {
    let mut socket = connect(id)?;
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;
    socket.write_all(b"Q")?;
    let mut reply = [0];
    match socket.read(&mut reply) {
        Ok(1) => Ok(reply[0] != 0),
        // A daemon started by an older swd binary does not know the status
        // request and closes the socket. Treat that state conservatively.
        Ok(0) => Ok(true),
        Ok(_) => unreachable!(),
        Err(error) => Err(error).context("read session attachment status"),
    }
}

pub fn stop(id: &str) -> Result<()> {
    let mut socket = connect(id)?;
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    socket.write_all(b"S")?;
    let mut reply = [0];
    ensure!(socket.read(&mut reply)? == 0, "invalid response to stop");
    Ok(())
}

fn connect(id: &str) -> Result<StdStream> {
    let socket = StdStream::connect_addr(&address(id)?)
        .with_context(|| format!("could not connect to session {id}"))?;
    let mut credential: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of_val(&credential) as libc::socklen_t;
    nix::errno::Errno::result(unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credential as *mut libc::ucred).cast(),
            &mut len,
        )
    })?;
    ensure!(
        credential.uid == unsafe { libc::geteuid() },
        "session belongs to another user"
    );
    Ok(socket)
}

#[tokio::main(flavor = "current_thread")]
pub async fn attach(id: &str, force: bool) -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "attach requires a terminal"
    );
    let socket = connect(id)?;
    socket.set_nonblocking(true)?;
    let mut socket = UnixStream::from_std(socket)?;
    let fd = open(
        "/dev/tty",
        OFlag::O_RDWR | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
        Mode::empty(),
    )
    .context("open the current terminal")?;

    let mut winch = signal(SignalKind::window_change())?;
    let mut hangup = signal(SignalKind::hangup())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut quit = signal(SignalKind::quit())?;

    let mut size = vec![b'A', u8::from(force)];
    size.extend_from_slice(&encode_size(b'R', Size::read(fd.as_raw_fd()))[1..]);
    socket.write_all(&size).await?;
    ensure!(
        timeout(Duration::from_secs(3), socket.read_u8()).await?? == 0,
        "the session is already attached; use -f to take it over"
    );
    let tty = RawTty::new(fd)?;
    let (mut incoming, mut outgoing) = socket.into_split();
    let input = async {
        let mut buffer = [0; 4096];
        let mut escape = false;
        loop {
            tokio::select! {
                count = tty.fd.async_io(Interest::READABLE, |fd| read(fd, &mut buffer).map_err(io::Error::from)) => {
                    let count = count?;
                    if count == 0 {
                        break;
                    }
                    let mut input = Vec::with_capacity(count + 1);
                    let mut detach = false;
                    for &byte in &buffer[..count] {
                        if escape {
                            escape = false;
                            if byte == b'd' {
                                detach = true;
                                break;
                            }
                            if byte != 0x1d {
                                input.push(0x1d);
                            }
                            input.push(byte);
                        } else if byte == 0x1d {
                            escape = true;
                        } else {
                            input.push(byte);
                        }
                    }
                    if !input.is_empty() {
                        send_input(&mut outgoing, &input).await?;
                    }
                    if detach {
                        break;
                    }
                }
                _ = winch.recv() => {
                    outgoing.write_all(&encode_size(b'R', Size::read(tty.fd.as_raw_fd()))).await?;
                }
            }
        }
        Ok(())
    };
    let output = async {
        let mut buffer = [0; 8192];
        loop {
            let count = incoming.read(&mut buffer).await?;
            if count == 0 {
                break;
            }
            tty.write(&buffer[..count]).await?;
        }
        Ok(())
    };
    tokio::select! {
        result = input => result,
        result = output => result,
        _ = hangup.recv() => Ok(()),
        _ = terminate.recv() => Ok(()),
        _ = interrupt.recv() => Ok(()),
        _ = quit.recv() => Ok(()),
    }
}

async fn send_input(socket: &mut OwnedWriteHalf, bytes: &[u8]) -> io::Result<()> {
    socket.write_u8(b'I').await?;
    socket.write_u16(bytes.len() as u16).await?;
    socket.write_all(bytes).await
}

fn encode_size(kind: u8, size: Size) -> [u8; 5] {
    let [c1, c2] = size.cols.to_be_bytes();
    let [r1, r2] = size.rows.to_be_bytes();
    [kind, c1, c2, r1, r2]
}

async fn read_size(socket: &mut (impl AsyncReadExt + Unpin)) -> io::Result<Size> {
    Ok(Size {
        cols: socket.read_u16().await?,
        rows: socket.read_u16().await?,
    })
}

struct RawTty {
    fd: AsyncFd<OwnedFd>,
    original: termios::Termios,
}

impl RawTty {
    fn new(fd: OwnedFd) -> Result<Self> {
        // AsyncFd owns the descriptor for the duration of the attachment.
        let fd = unsafe { AsyncFd::register(fd) }?;
        let original = termios::tcgetattr(fd.get_ref())?;
        let mut raw = original.clone();
        termios::cfmakeraw(&mut raw);
        termios::tcsetattr(fd.get_ref(), termios::SetArg::TCSANOW, &raw)?;
        Ok(Self { fd, original })
    }

    async fn write(&self, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            let count = self
                .fd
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
}

impl Drop for RawTty {
    fn drop(&mut self) {
        let fd = self.fd.get_ref();
        // Reset common interactive modes so the invoking shell remains usable after detach.
        let _ = write(fd, b"\x1b[?2026l\x1b[<u\x1b[?1049l\x1b[?1l\x1b>\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1004l\x1b[?1006l\x1b[?2004l\x1b[0m\x1b[?25h");
        let _ = termios::tcsetattr(fd, termios::SetArg::TCSANOW, &self.original);
    }
}
