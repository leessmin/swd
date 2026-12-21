mod help;
mod local;
mod pty;
mod server;
mod terminal_tail;

use std::{
    env,
    ffi::OsString,
    io::{self, BufRead, BufReader, IsTerminal, Write},
    net::Ipv4Addr,
    os::unix::process::CommandExt,
    process::{Command, Stdio},
};

use anyhow::{Context, Result, bail};
use clap::{Args, FromArgMatches, Parser, Subcommand};
use nix::libc;

const NAME: &str = env!("CARGO_PKG_NAME");
const SESSION_NAMESPACES: [&str; 2] = [NAME, "web_ssh"];

#[derive(Parser)]
#[command(
    version,
    about = "Share a background terminal session locally and on the web",
    after_help = "New sessions use a random five-letter name by default; use -n/--name NAME to choose a name.\nUse ls (or -ls) to list sessions and -r NAME to resume one."
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Action>,
}

#[derive(Subcommand)]
enum Action {
    /// Start a session and attach the current terminal (also the default)
    New(New),
    /// List active sessions
    #[command(name = "ls", visible_alias = "list")]
    List,
    /// Resume a session by name or full ID
    #[command(short_flag = 'r')]
    Attach {
        session: String,
        /// Take over a session that already has an attached terminal
        #[arg(short, long)]
        force: bool,
    },
    /// Print the web links for a running session
    Link { session: String },
    /// Close a session and its web link
    Stop { session: String },
    #[command(hide = true)]
    Serve(Serve),
}

#[derive(Args, Default)]
struct New {
    /// Session name (defaults to five random lowercase letters)
    #[arg(short, long, value_parser = parse_name)]
    name: Option<String>,
    /// IPv4 listen address: '#' means 127.0.0.1, '*' means 0.0.0.0 (the default)
    #[arg(long, value_parser = parse_bind)]
    bind: Option<Ipv4Addr>,
    /// Web port (0 selects a free port)
    #[arg(short, long, default_value_t = 0)]
    port: u16,
    /// Print the session details and return immediately
    #[arg(short, long, alias = "no-terminal")]
    detach: bool,
    /// Program to run instead of the default shell
    #[arg(last = true)]
    program: Vec<OsString>,
}

#[derive(Args)]
struct Serve {
    #[arg(value_parser = parse_name)]
    name: String,
    bind: Ipv4Addr,
    port: u16,
    cols: u16,
    rows: u16,
    #[arg(last = true)]
    program: Vec<OsString>,
}

fn main() -> Result<()> {
    // Screen accepts the multi-character flag -ls. Normalize only the top-level command.
    let mut args: Vec<_> = env::args_os().collect();
    if let Some(command) = args.get_mut(1)
        && command == "-ls"
    {
        *command = "ls".into();
    }
    let matches = help::command().get_matches_from(args);
    match Cli::from_arg_matches(&matches)
        .unwrap_or_else(|error| error.exit())
        .command
    {
        Some(Action::New(options)) => start(options),
        Some(Action::List) => list_sessions(),
        Some(Action::Attach { session, force }) => local::attach(&resolve_session(&session)?, force),
        Some(Action::Link { session }) => {
            let links = local::links(&resolve_session(&session)?)?;
            io::stdout().write_all(links.as_bytes())?;
            Ok(())
        }
        Some(Action::Stop { session }) => local::stop(&resolve_session(&session)?),
        Some(Action::Serve(options)) => {
            let result = server::run(options);
            if let Err(error) = &result {
                let _ = writeln!(io::stdout(), "ERROR {error:#}");
            }
            result
        }
        None => start(New::default()),
    }
}

fn start(options: New) -> Result<()> {
    let name = match options.name.clone() {
        Some(name) => name,
        None => random_session_name()?,
    };
    let executable = env::current_exe()?;
    let attach = !options.detach && io::stdin().is_terminal() && io::stdout().is_terminal();
    let size = if attach {
        pty::Size::read(libc::STDOUT_FILENO)
    } else {
        pty::Size::DEFAULT
    };
    let mut command = Command::new(&executable);
    command
        .args([
            "serve",
            &name,
            &options.bind.unwrap_or(Ipv4Addr::UNSPECIFIED).to_string(),
            &options.port.to_string(),
            &size.cols.to_string(),
            &size.rows.to_string(),
            "--",
        ])
        .args(options.program)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    // A new process session keeps the server alive when the invoking terminal closes.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }

    let mut child = command.spawn().context("start background server")?;
    let mut line = String::new();
    let ready =
        BufReader::new(child.stdout.take().context("missing startup pipe")?).read_line(&mut line);
    let line = line.trim_end();
    let details = ready.ok().and_then(|_| line.strip_prefix("READY "));
    let Some((session, links)) = details.and_then(|details| details.split_once(' ')) else {
        let _ = child.wait();
        bail!(
            "{}",
            line.strip_prefix("ERROR ")
                .unwrap_or("background server exited during startup")
        );
    };

    let mut stdout = io::stdout().lock();
    writeln!(stdout, "Session  {session}")?;
    for link in links.split_ascii_whitespace() {
        writeln!(stdout, "Web      {link}")?;
    }
    writeln!(stdout, "Links    {NAME} link {session}")?;
    writeln!(stdout, "Attach   {NAME} -r {session}")?;
    writeln!(stdout, "Stop     {NAME} stop {session}")?;
    if attach {
        writeln!(stdout, "Detach  Ctrl+] then d")?;
    }
    stdout.flush()?;
    drop(stdout);
    if attach {
        return local::attach(session, false);
    }
    Ok(())
}

fn random_session_name() -> Result<String> {
    let mut bytes = [0_u8; 5];
    getrandom::fill(&mut bytes).context("generate a session name")?;
    Ok(bytes
        .into_iter()
        .map(|byte| char::from(b'a' + byte % 26))
        .collect())
}

fn parse_name(name: &str) -> Result<String, String> {
    if (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
    {
        Ok(name.to_owned())
    } else {
        Err("use 1–32 letters, digits, underscores or hyphens".into())
    }
}

fn parse_bind(bind: &str) -> Result<Ipv4Addr, String> {
    match bind {
        "#" => Ok(Ipv4Addr::LOCALHOST),
        "*" => Ok(Ipv4Addr::UNSPECIFIED),
        _ => bind
            .parse()
            .map_err(|_| "use '#', '*', or a valid IPv4 address".into()),
    }
}

fn list_sessions() -> Result<()> {
    let sessions = local::sessions()?;
    if sessions.is_empty() {
        println!("No active sessions.");
    } else {
        println!("{:<32} {:<8} SESSION", "NAME", "STATUS");
        for session in sessions {
            let name = session_name(&session).expect("validated session ID");
            let status = if local::occupied(&session)? { "IN USE" } else { "FREE" };
            println!("{name:<32} {status:<8} {session}");
        }
    }
    Ok(())
}

fn resolve_session(query: &str) -> Result<String> {
    if session_name(query).is_some() {
        return Ok(query.to_owned());
    }
    parse_name(query).map_err(anyhow::Error::msg)?;
    let matches: Vec<_> = local::sessions()?
        .into_iter()
        .filter(|id| session_name(id) == Some(query))
        .collect();
    match matches.as_slice() {
        [] => bail!("no active session named {query:?}"),
        [id] => Ok(id.clone()),
        _ => bail!(
            "multiple sessions named {query:?}; use a full session ID: {}",
            matches.join(", ")
        ),
    }
}

fn session_name(session: &str) -> Option<&str> {
    session_parts(session).map(|(_, name)| name)
}

fn session_parts(session: &str) -> Option<(&str, &str)> {
    let (pid, rest) = session.split_once('.')?;
    let (namespace, name) = rest.split_once('-')?;
    (pid.bytes().all(|byte| byte.is_ascii_digit())
        && pid.parse::<u32>().is_ok_and(|pid| pid > 0)
        && SESSION_NAMESPACES.contains(&namespace)
        && parse_name(name).is_ok())
    .then_some((namespace, name))
}
