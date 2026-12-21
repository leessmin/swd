use std::{
    fmt::Write as _,
    io::Write as _,
    net::{Ipv4Addr, SocketAddrV4},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use axum::{
    Router,
    extract::{
        Query, State, WebSocketUpgrade,
        ws::{CloseFrame, Message, WebSocket},
    },
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware,
    response::{Html, IntoResponse, Response},
    routing::get,
};
use flate2::{Compression, write::ZlibEncoder};
use futures_util::{SinkExt, StreamExt};
use nix::{ifaddrs::getifaddrs, net::if_::InterfaceFlags};
use subtle::ConstantTimeEq;
use tokio::{
    net::TcpListener,
    sync::{Notify, Semaphore},
    time,
};
use tower_http::compression::CompressionLayer;

use crate::{
    NAME, Serve, local,
    pty::{self, Event, Layout, Size, View},
};

#[derive(Clone)]
struct WebSession {
    pty: Arc<pty::Session>,
    listen: SocketAddrV4,
    protocol: String,
    connections: Arc<Semaphore>,
}

#[tokio::main(flavor = "current_thread")]
pub async fn run(options: Serve) -> Result<()> {
    let listener = TcpListener::bind((options.bind, options.port))
        .await
        .with_context(|| format!("bind the web listener on {}:{}", options.bind, options.port))?;
    let listen = SocketAddrV4::new(options.bind, listener.local_addr()?.port());
    let token = random_token()?;
    let size = Size {
        cols: options.cols,
        rows: options.rows,
    };
    ensure!(size.valid(), "invalid terminal size");
    let id = format!("{}.{NAME}-{}", std::process::id(), options.name);
    let local_listener = local::listen(&id)?;
    let (pty, mut child) = pty::Session::spawn(options.program, size)?;
    let stop = Arc::new(Notify::new());

    let session = WebSession {
        pty: pty.clone(),
        listen,
        protocol: format!("{NAME}.{token}"),
        connections: Arc::new(Semaphore::new(8)),
    };
    let app = Router::new()
        .route("/", get(|| async { Html(include_str!("../web/index.html")) }))
        .route("/connect", get(connect))
        .route("/status", get(web_status))
        .merge(assets())
        .layer(middleware::from_fn(move |request: axum::extract::Request, next: middleware::Next| {
            let allowed = browser_origin(request.headers(), listen).is_some();
            async move {
                let mut response = if allowed {
                    next.run(request).await
                } else {
                    StatusCode::FORBIDDEN.into_response()
                };
                let headers = response.headers_mut();
                headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
                headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
                headers.insert(
                    header::CONTENT_SECURITY_POLICY,
                    HeaderValue::from_static("default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; frame-ancestors 'none'; form-action 'none'"),
                );
                response
            }
        }))
        .layer(CompressionLayer::new())
        .with_state(session);

    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let links: Arc<[String]> = web_links(listen, &token).into();
    println!("READY {id} {}", links.join(" "));
    std::io::stdout().flush()?;

    let output = pty.read_output();
    tokio::pin!(output);
    tokio::select! {
        result = &mut output => result.context("read the pseudo-terminal")?,
        _ = child.wait() => {
            let _ = time::timeout(Duration::from_millis(100), &mut output).await;
        }
        result = axum::serve(listener, app) => result.context("serve the web terminal")?,
        result = local::serve(local_listener, pty.clone(), stop.clone(), links) => result?,
        _ = stop.notified() => pty.hangup(),
        _ = terminate.recv() => pty.hangup(),
    }

    if child.try_wait()?.is_none()
        && time::timeout(Duration::from_millis(300), child.wait())
            .await
            .is_err()
    {
        child.kill().await?;
    }
    // Let connected clients receive the program's final output.
    time::sleep(Duration::from_millis(50)).await;
    Ok(())
}

fn web_links(listen: SocketAddrV4, token: &str) -> Vec<String> {
    let mut ips = Vec::new();
    if listen.ip().is_unspecified() {
        if let Ok(interfaces) = getifaddrs() {
            ips.extend(interfaces.filter_map(|interface| {
                if !interface.flags.contains(InterfaceFlags::IFF_UP) {
                    return None;
                }
                let ip = interface.address?.as_sockaddr_in()?.ip();
                (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
            }));
        }
        ips.sort_unstable();
        ips.dedup();
        ips.push(Ipv4Addr::LOCALHOST);
    } else {
        ips.push(*listen.ip());
    }
    ips.into_iter()
        .map(|ip| format!("{}/#{token}", origin(SocketAddrV4::new(ip, listen.port()))))
        .collect()
}

fn origin(address: SocketAddrV4) -> String {
    if address.port() == 80 {
        format!("http://{}", address.ip())
    } else {
        format!("http://{address}")
    }
}

fn browser_origin(headers: &HeaderMap, listen: SocketAddrV4) -> Option<String> {
    // Numeric hosts allow direct IP access while rejecting DNS rebinding hostnames.
    let host = headers.get(header::HOST)?.to_str().ok()?;
    let address = if host.contains(':') {
        host.parse::<SocketAddrV4>().ok()?
    } else {
        SocketAddrV4::new(host.parse().ok()?, 80)
    };
    let allowed = address.port() == listen.port()
        && !address.ip().is_unspecified()
        && (listen.ip().is_unspecified() || listen.ip() == address.ip());
    allowed.then(|| origin(address))
}

fn random_token() -> Result<String> {
    let mut random = [0; 32];
    getrandom::fill(&mut random).context("generate the web access key")?;
    let mut token = String::with_capacity(random.len() * 2);
    for byte in random {
        write!(token, "{byte:02x}")?;
    }
    Ok(token)
}

async fn connect(
    State(session): State<WebSession>,
    Query(query): Query<WebConnectQuery>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok());
    let authenticated = headers
        .get(header::SEC_WEBSOCKET_PROTOCOL)
        .is_some_and(|value| bool::from(value.as_bytes().ct_eq(session.protocol.as_bytes())));
    let expected = browser_origin(&headers, session.listen);
    if !authenticated || origin.is_none() || origin != expected.as_deref() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let size = Size {
        cols: query.cols,
        rows: query.rows,
    };
    if !size.valid() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Ok(permit) = session.connections.try_acquire_owned() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.protocols([session.protocol])
        .max_message_size(128 * 1024)
        .max_frame_size(128 * 1024)
        .on_upgrade(move |socket| async move {
            let _permit = permit;
            web_attach(socket, session.pty, size, query.force).await;
        })
}

#[derive(serde::Deserialize)]
struct WebConnectQuery {
    cols: u16,
    rows: u16,
    #[serde(default)]
    force: bool,
}

#[derive(serde::Deserialize)]
struct StatusQuery {
    key: String,
}

async fn web_status(
    State(session): State<WebSession>,
    Query(query): Query<StatusQuery>,
) -> Response {
    let expected = session.protocol.strip_prefix("swd.").unwrap_or_default();
    if !bool::from(query.key.as_bytes().ct_eq(expected.as_bytes())) {
        return StatusCode::FORBIDDEN.into_response();
    }
    (
        StatusCode::OK,
        if session.pty.occupied() {
            "occupied"
        } else {
            "free"
        },
    )
        .into_response()
}

async fn web_attach(mut socket: WebSocket, pty: Arc<pty::Session>, size: Size, force: bool) {
    let Some(View {
        lease,
        snapshot,
        layout,
        mut events,
    }) = pty.connect(false, force, size)
    else {
        let _ = socket
            .send(Message::Close(Some(CloseFrame {
                code: 4001,
                reason: "session occupied".into(),
            })))
            .await;
        return;
    };
    let (mut sender, mut receiver) = socket.split();
    let layout_message = |layout: Layout| {
        Message::Text(
            format!(
                "size {} {} {}",
                layout.size.cols,
                layout.size.rows,
                u8::from(layout.owner == lease.id)
            )
            .into(),
        )
    };
    let send = async {
        sender.send(layout_message(layout)).await?;
        for chunk in snapshot.chunks(8192) {
            sender.send(compress_terminal(chunk).into()).await?;
        }
        while let Ok(event) = events.recv().await {
            let message = match event {
                Event::Replaced(id) if id != lease.id => break,
                Event::Replaced(_) => continue,
                Event::Layout(layout) => layout_message(layout),
                Event::Data(bytes) => compress_terminal(&bytes),
            };
            if !matches!(
                time::timeout(Duration::from_secs(5), sender.send(message)).await,
                Ok(Ok(()))
            ) {
                break;
            }
        }
        Ok::<_, axum::Error>(())
    };
    let receive = async {
        while let Some(Ok(message)) = receiver.next().await {
            match message {
                Message::Binary(bytes) => {
                    if lease.write(&bytes).await.is_err() {
                        break;
                    }
                }
                Message::Text(text) => {
                    if let Some((cols, rows)) = text
                        .strip_prefix("resize ")
                        .and_then(|text| text.split_once(' '))
                        && let (Ok(cols), Ok(rows)) = (cols.parse(), rows.parse())
                    {
                        lease.resize(Size { cols, rows });
                    }
                }
                Message::Close(_) => break,
                Message::Ping(_) | Message::Pong(_) => {}
            }
        }
    };
    tokio::select! {
        _ = send => {
            let _ = time::timeout(Duration::from_secs(1), sender.send(Message::Close(Some(CloseFrame {
                code: 1000, reason: "终端已分离".into()
            })))).await;
        }
        _ = receive => {}
    }
}

fn compress_terminal(bytes: &[u8]) -> Message {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    if encoder.write_all(bytes).is_ok()
        && let Ok(compressed) = encoder.finish()
        && compressed.len() + 1 < bytes.len() + 1
    {
        let mut frame = Vec::with_capacity(compressed.len() + 4);
        frame.extend_from_slice(b"SWD\x01");
        frame.extend_from_slice(&compressed);
        Message::Binary(frame.into())
    } else {
        Message::Binary(bytes.to_vec().into())
    }
}

fn assets() -> Router<WebSession> {
    let mut app = Router::new();
    let assets: &[(&str, &str, &[u8])] = &[
        (
            "/app.js",
            "text/javascript",
            include_bytes!("../web/app.js"),
        ),
        ("/app.css", "text/css", include_bytes!("../web/app.css")),
        (
            "/xterm.js",
            "text/javascript",
            include_bytes!("../web/vendor/xterm.js"),
        ),
        (
            "/xterm.css",
            "text/css",
            include_bytes!("../web/vendor/xterm.css"),
        ),
        (
            "/fit.js",
            "text/javascript",
            include_bytes!("../web/vendor/fit.js"),
        ),
        (
            "/daisyui.css",
            "text/css",
            include_bytes!("../web/vendor/daisyui.css"),
        ),
        (
            "/fonts/jetbrains-mono-nerd-regular.woff2",
            "font/woff2",
            include_bytes!("../web/vendor/JetBrainsMonoNerdFontMono-Regular.woff2"),
        ),
        (
            "/fonts/jetbrains-mono-nerd-bold.woff2",
            "font/woff2",
            include_bytes!("../web/vendor/JetBrainsMonoNerdFontMono-Bold.woff2"),
        ),
    ];
    for &(path, content_type, content) in assets {
        app = app.route(
            path,
            get(move || async move { ([(header::CONTENT_TYPE, content_type)], content) }),
        );
    }
    app
}
