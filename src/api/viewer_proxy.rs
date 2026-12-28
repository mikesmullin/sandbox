use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::containers;
use super::screen;

const MAX_HEAD: usize = 32 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

const ALLOW_PREFIXES: &[&str] = &["/viewer", "/media", "/files"];

const ALLOW_RPC: &[(&str, &str)] = &[
    ("POST", "/cua.env.v1.StreamService/OpenMedia"),
    ("POST", "/cua.env.v1.StreamService/ListTargets"),
    ("POST", "/cua.env.v1.StreamService/SetPreferences"),
    ("POST", "/cua.env.v1.ComputerService/GetClipboard"),
    ("POST", "/cua.env.v1.ComputerService/SetClipboard"),
    ("POST", "/cua.env.v1.PresenceService/Join"),
    ("POST", "/cua.env.v1.PresenceService/Leave"),
    ("POST", "/cua.env.v1.SystemService/GetCapabilities"),
];

fn rpc_allowed(method: &str, path: &str) -> bool {
    ALLOW_RPC
        .iter()
        .any(|(m, p)| *m == method && path == *p)
        || (method == "POST" && path.starts_with("/cua.env.v1.FilesystemService/"))
}

fn allowed(method: &str, path: &str) -> bool {
    ALLOW_PREFIXES
        .iter()
        .any(|p| path == *p || path.starts_with(&format!("{p}/")) || path.starts_with(&format!("{p}?")))
        || rpc_allowed(method, path)
}

struct Head {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    leftover: Vec<u8>,
}

async fn read_head<S: AsyncRead + Unpin>(stream: &mut S) -> std::io::Result<Option<Head>> {
    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let split = loop {
        if let Some(i) = find(&buf, b"\r\n\r\n") {
            break i;
        }
        if buf.len() > MAX_HEAD {
            return Ok(None);
        }
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let leftover = buf[split + 4..].to_vec();
    let text = String::from_utf8_lossy(&buf[..split]).to_string();
    let mut lines = text.split("\r\n");
    let mut request = lines.next().unwrap_or("").split_whitespace();
    let method = request.next().unwrap_or("").to_string();
    let target = request.next().unwrap_or("").to_string();
    if method.is_empty() || target.is_empty() {
        return Ok(None);
    }
    let mut headers = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    Ok(Some(Head {
        method,
        target,
        headers,
        leftover,
    }))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

async fn reply<S: AsyncWrite + Unpin>(stream: &mut S, status: &str, body: &str) -> std::io::Result<()> {
    let response = format!(
        "HTTP/1.1 {status}\r\ncontent-type: text/plain; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).await?;
    stream.flush().await
}

async fn upstream_port(id: &str) -> Option<u16> {
    let containers = containers::get_container_list().await.ok()?;
    containers.iter().find_map(|c| {
        let cid = c.get("id").and_then(serde_json::Value::as_str)?;
        let short = c.get("shortId").and_then(serde_json::Value::as_str).unwrap_or_default();
        if cid != id && short != id {
            return None;
        }
        if c.get("ready").and_then(serde_json::Value::as_bool) != Some(true) {
            return None;
        }
        c.get("mcpPort").and_then(serde_json::Value::as_u64).map(|p| p as u16)
    })
}

fn origin_of(value: &str) -> Option<String> {
    let trimmed = value.trim();
    let (scheme, rest) = trimmed.split_once("://")?;
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    let authority = rest.split('/').next()?;
    if authority.is_empty() {
        return None;
    }
    Some(format!("{scheme}://{authority}"))
}

fn rewrite_csp(existing: &str, ancestors: &[String]) -> String {
    let mut sources: Vec<String> = vec!["'self'".to_string()];
    for a in ancestors {
        if !sources.contains(a) {
            sources.push(a.clone());
        }
    }
    let directive = format!("frame-ancestors {}", sources.join(" "));
    let mut parts: Vec<String> = Vec::new();
    let mut replaced = false;
    for part in existing.split(';') {
        let trimmed = part.trim();
        if trimmed.starts_with("frame-ancestors") {
            if !replaced {
                parts.push(directive.clone());
                replaced = true;
            }
            continue;
        }
        if !trimmed.is_empty() {
            parts.push(trimmed.to_string());
        }
    }
    if !replaced {
        parts.push(directive);
    }
    parts.join("; ")
}

async fn read_response(
    up: &mut TcpStream,
) -> std::io::Result<Option<(String, Vec<(String, String)>, Vec<u8>)>> {
    let mut buf: Vec<u8> = Vec::with_capacity(8192);
    let mut chunk = [0u8; 4096];
    let split = loop {
        if let Some(i) = find(&buf, b"\r\n\r\n") {
            break i;
        }
        if buf.len() > MAX_HEAD {
            return Ok(None);
        }
        let n = up.read(&mut chunk).await?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let text = String::from_utf8_lossy(&buf[..split]).to_string();
    let mut lines = text.split("\r\n");
    let status = lines.next().unwrap_or("").to_string();
    let mut headers: Vec<(String, String)> = Vec::new();
    let mut length: Option<usize> = None;
    let mut chunked = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let value = v.trim().to_string();
            if key == "content-length" {
                length = value.parse().ok();
            }
            if key == "transfer-encoding" && value.to_ascii_lowercase().contains("chunked") {
                chunked = true;
            }
            headers.push((key, value));
        }
    }
    if chunked || length.is_none() {
        return Ok(None);
    }
    let want = length.unwrap_or(0);
    let mut body = buf[split + 4..].to_vec();
    while body.len() < want {
        let n = up.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(want);
    Ok(Some((status, headers, body)))
}

async fn handle<S: AsyncRead + AsyncWrite + Unpin + Send>(mut client: S) {
    let head = match read_head(&mut client).await {
        Ok(Some(h)) => h,
        Ok(None) => {
            let _ = reply(&mut client, "400 Bad Request", "malformed request\n").await;
            return;
        }
        Err(_) => return,
    };

    let (path, query) = match head.target.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (head.target.as_str(), None),
    };
    let Some(rest) = path.strip_prefix("/s/") else {
        let _ = reply(&mut client, "404 Not Found", "use /s/<sandbox>/viewer/\n").await;
        return;
    };
    let (id, tail) = match rest.split_once('/') {
        Some((id, tail)) => (id, format!("/{tail}")),
        None => (rest, String::new()),
    };
    if id.is_empty() {
        let _ = reply(&mut client, "404 Not Found", "use /s/<sandbox>/viewer/\n").await;
        return;
    }
    if head.method == "GET" && tail == "/open" {
        match containers::viewer_path(id).await {
            Ok(viewer_path) => {
                let (path, fragment) = match viewer_path.split_once('#') {
                    Some((path, fragment)) => (path, Some(fragment)),
                    None => (viewer_path.as_str(), None),
                };
                let mut location = format!("/s/{id}{path}");
                if let Some(fps) = crate::config::viewer_fps() {
                    location.push_str(if path.contains('?') { "&" } else { "?" });
                    location.push_str(&format!("fps={fps}"));
                }
                if let Some(fragment) = fragment {
                    location.push('#');
                    location.push_str(fragment);
                }
                let response = format!(
                    "HTTP/1.1 302 Found\r\nlocation: {location}\r\ncache-control: no-store\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                );
                let _ = client.write_all(response.as_bytes()).await;
                let _ = client.flush().await;
            }
            Err(e) => {
                eprintln!("[viewer] open {id}: {e}");
                let _ = reply(&mut client, "502 Bad Gateway", &format!("{e}\n")).await;
            }
        }
        return;
    }

    if head.method == "GET" && tail == "/screen" {
        let id = crate::http::server::percent_decode(id);
        let key = head
            .headers
            .iter()
            .find(|(k, _)| k == "sec-websocket-key")
            .map(|(_, v)| v.clone());
        let Some(key) = key else {
            let _ = reply(&mut client, "426 Upgrade Required", "this is a WebSocket\n").await;
            return;
        };
        if !screen::redeem(&id, query) {
            let _ = reply(&mut client, "403 Forbidden", "the ticket is used, old or missing\n").await;
            return;
        }
        let accept = tokio_tungstenite::tungstenite::handshake::derive_accept_key(key.as_bytes());
        let response = format!(
            "HTTP/1.1 101 Switching Protocols\r\nupgrade: websocket\r\nconnection: Upgrade\r\nsec-websocket-accept: {accept}\r\n\r\n"
        );
        if client.write_all(response.as_bytes()).await.is_ok() {
            screen::serve(client, head.leftover, &id).await;
        }
        return;
    }

    let forward_path = match (head.method.as_str(), tail.as_str()) {
        ("GET", "") | ("GET", "/") => {
            let _ = reply(&mut client, "404 Not Found", "use /s/<sandbox>/viewer/\n").await;
            return;
        }
        ("GET", "/viewer") => {
            let location = format!("/s/{id}/viewer/");
            let response = format!(
                "HTTP/1.1 302 Found\r\nlocation: {location}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            );
            let _ = client.write_all(response.as_bytes()).await;
            return;
        }
        _ => tail.clone(),
    };

    if !allowed(&head.method, &forward_path) {
        eprintln!(
            "[viewer] denied {} {} (sandbox {id})",
            head.method, forward_path
        );
        let _ = reply(&mut client, "403 Forbidden", "not part of the viewer plane\n").await;
        return;
    }

    let port = match upstream_port(id).await {
        Some(p) => p,
        None => {
            let _ = reply(&mut client, "404 Not Found", "unknown or unavailable sandbox\n").await;
            return;
        }
    };

    let upstream = tokio::time::timeout(
        CONNECT_TIMEOUT,
        TcpStream::connect(("127.0.0.1", port)),
    )
    .await;
    let mut upstream = match upstream {
        Ok(Ok(s)) => s,
        _ => {
            let _ = reply(&mut client, "502 Bad Gateway", "sandbox viewer is unreachable\n").await;
            return;
        }
    };
    let _ = upstream.set_nodelay(true);

    let upgrade = head.headers.iter().any(|(k, v)| {
        (k == "connection" && v.to_ascii_lowercase().contains("upgrade"))
            || (k == "upgrade" && v.eq_ignore_ascii_case("websocket"))
    });

    let mut out = format!("{} {forward_path}", head.method);
    if let Some(q) = query {
        out.push('?');
        out.push_str(q);
    }
    out.push_str(" HTTP/1.1\r\n");
    out.push_str(&format!("host: 127.0.0.1:{port}\r\n"));
    for (name, value) in &head.headers {
        if name == "host" {
            continue;
        }
        if !upgrade && (name == "connection" || name == "keep-alive") {
            continue;
        }
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    if !upgrade {
        out.push_str("connection: close\r\n");
    }
    out.push_str("\r\n");

    if upstream.write_all(out.as_bytes()).await.is_err() {
        return;
    }
    if !head.leftover.is_empty() && upstream.write_all(&head.leftover).await.is_err() {
        return;
    }
    let _ = upstream.flush().await;

    let document = head.method == "GET"
        && !upgrade
        && matches!(forward_path.as_str(), "/viewer" | "/viewer/" | "/viewer/index.html");
    if document {
        if let Ok(Some((status, headers, body))) = read_response(&mut upstream).await {
            let mut ancestors = crate::config::viewer_ancestors();
            for key in ["origin", "referer"] {
                if let Some((_, value)) = head.headers.iter().find(|(k, _)| k == key) {
                    if let Some(origin) = origin_of(value) {
                        ancestors.push(origin);
                    }
                }
            }
            let mut out = format!("{status}\r\n");
            for (name, value) in &headers {
                if name == "connection" || name == "keep-alive" {
                    continue;
                }
                if name == "content-security-policy" {
                    out.push_str(&format!(
                        "content-security-policy: {}\r\n",
                        rewrite_csp(value, &ancestors)
                    ));
                    continue;
                }
                out.push_str(&format!("{name}: {value}\r\n"));
            }
            out.push_str("connection: close\r\n\r\n");
            let _ = client.write_all(out.as_bytes()).await;
            let _ = client.write_all(&body).await;
            let _ = client.flush().await;
            return;
        }
    }

    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
}

fn cert_paths() -> (PathBuf, PathBuf) {
    let dir = crate::util::project_root().join(".viewer-tls");
    (dir.join("cert.der"), dir.join("key.der"))
}

fn write_der(path: &PathBuf, bytes: &[u8]) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::write(path, bytes).is_err() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
}

fn server_config(host: &str) -> Option<Arc<rustls::ServerConfig>> {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

    let (cert_path, key_path) = cert_paths();
    let loaded = match (std::fs::read(&cert_path), std::fs::read(&key_path)) {
        (Ok(cert), Ok(key)) if cert.len() > 32 && key.len() > 32 => Some((cert, key)),
        _ => None,
    };
    let (cert_der, key_der) = match loaded {
        Some(pair) => pair,
        None => {
            let names = vec![host.to_string(), "127.0.0.1".into(), "localhost".into()];
            let generated = match rcgen::generate_simple_self_signed(names) {
                Ok(g) => g,
                Err(e) => {
                    eprintln!("[viewer] cannot generate a TLS certificate: {e}");
                    return None;
                }
            };
            let cert = generated.cert.der().to_vec();
            let key = generated.key_pair.serialize_der();
            write_der(&cert_path, &cert);
            write_der(&key_path, &key);
            println!(
                "[viewer] generated a self-signed certificate for {host} at {}",
                cert_path.display()
            );
            (cert, key)
        }
    };

    let certs = vec![CertificateDer::from(cert_der)];
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_der));
    let config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| eprintln!("[viewer] TLS config: {e}"))
        .ok()?;
    Some(Arc::new(config))
}

pub async fn spawn(host: &str, port: u16) -> Option<std::net::SocketAddr> {
    use tokio_rustls::TlsAcceptor;

    let _ = rustls::crypto::ring::default_provider().install_default();

    let lan_bind = format!("{host}:{port}");
    let mut bound = None;

    if let Some(config) = server_config(host) {
        let acceptor = TlsAcceptor::from(config);
        match TcpListener::bind(&lan_bind).await {
            Ok(listener) => {
                let addr = listener.local_addr().ok();
                bound = addr;
                println!("[viewer] LAN viewer plane on  https://{lan_bind}  (TLS: a secure context, so the page keeps WebCodecs/H.264)");
                tokio::spawn(async move {
                    loop {
                        match listener.accept().await {
                            Ok((stream, _)) => {
                                let acceptor = acceptor.clone();
                                tokio::spawn(async move {
                                    match acceptor.accept(stream).await {
                                        Ok(tls) => handle(tls).await,
                                        Err(e) => eprintln!("[viewer] TLS handshake: {e}"),
                                    }
                                });
                            }
                            Err(e) => {
                                eprintln!("[viewer] accept: {e}");
                                tokio::time::sleep(Duration::from_millis(50)).await;
                            }
                        }
                    }
                });
            }
            Err(e) => eprintln!("[viewer] cannot bind {lan_bind}: {e}"),
        }
    }

    let local_bind = format!("127.0.0.1:{port}");
    match TcpListener::bind(&local_bind).await {
        Ok(listener) => {
            if bound.is_none() {
                bound = listener.local_addr().ok();
            }
            println!("[viewer] local viewer plane on http://{local_bind}  (loopback is already a secure context)");
            tokio::spawn(async move {
                loop {
                    match listener.accept().await {
                        Ok((stream, _)) => {
                            tokio::spawn(handle(stream));
                        }
                        Err(e) => {
                            eprintln!("[viewer] accept: {e}");
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                    }
                }
            });
        }
        Err(e) => eprintln!("[viewer] cannot bind {local_bind}: {e}"),
    }

    bound
}