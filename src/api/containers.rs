use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::Sha256;

use super::container_cli as cli;
use super::images;
use super::orchestration_store;
use super::spacesd;
use crate::http::client;
use crate::util;

pub const GUEST_MCP_PORT: u16 = 3211;
pub const GUEST_QUIC_PORT: u16 = 3212;
pub const GUEST_EXEC_PORT: u16 = 3213;

const HEALTH_PATH: &str = "/health";
const EXEC_HEALTH_PATH: &str = "/healthz";
const HEALTH_TIMEOUT: Duration = Duration::from_millis(1500);
const KNOWN_GOOD_TTL: Duration = Duration::from_secs(30);

pub fn sandbox_image() -> String {
    images::Kind::Headed.image()
}


pub fn container_token(container_id: &str) -> String {
    let mut mac = <Hmac<Sha256>>::new_from_slice(token_secret().as_bytes())
        .expect("HMAC accepts a key of any length");
    mac.update(container_id.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

fn token_secret() -> String {
    if let Ok(s) = std::env::var("CUA_TOKEN_SECRET") {
        return s;
    }
    let path = util::project_root().join(".cua-secret");
    if let Ok(existing) = std::fs::read_to_string(&path) {
        let trimmed = existing.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    let secret = util::random_hex(32);
    util::write_private(&path, &format!("{secret}\n"));
    secret
}


#[derive(Clone, Debug)]
pub struct Row {
    pub id: String,
    pub image: String,
    pub state: String,
    pub ip: String,
}

pub fn parse_ls(stdout: &str) -> Vec<Row> {
    stdout
        .split('\n')
        .skip(1)
        .filter_map(|line| {
            let parts: Vec<&str> = line.trim().split_whitespace().collect();
            if parts.len() < 9 {
                return None;
            }
            Some(Row {
                id: parts[0].to_string(),
                image: parts[1].to_string(),
                state: parts[4].to_string(),
                ip: parts[5].to_string(),
            })
        })
        .collect()
}

pub async fn list_containers() -> Result<Vec<Row>, String> {
    let out = cli::run_str(&["ls"]).await?;
    if out.failed() {
        return Err(format!("container ls failed: {}", out.message()));
    }
    Ok(parse_ls(&out.stdout))
}

pub async fn inspect_container(id_or_name: &str) -> Result<Value, String> {
    let out = cli::run_str(&["inspect", id_or_name]).await?;
    if out.failed() {
        return Err(format!("container inspect failed: {}", out.message()));
    }
    serde_json::from_str(&out.stdout).map_err(|e| format!("inspect: unparsable output: {e}"))
}

async fn published_port(id: &str, guest_port: u16) -> Option<u16> {
    let inspected = match inspect_container(id).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[containers] inspect {id}: {e}");
            return None;
        }
    };
    let ports = inspected
        .get(0)?
        .pointer("/configuration/publishedPorts")?
        .as_array()?
        .clone();
    ports.iter().find_map(|entry| {
        let container_port = entry.get("containerPort")?.as_u64()?;
        let proto = entry.get("proto")?.as_str()?;
        if container_port == guest_port as u64 && proto == "tcp" {
            entry.get("hostPort")?.as_u64().map(|p| p as u16)
        } else {
            None
        }
    })
}


fn known_good() -> &'static Mutex<HashMap<String, Instant>> {
    static MAP: std::sync::OnceLock<Mutex<HashMap<String, Instant>>> = std::sync::OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

pub async fn probe_serving(host: &str, port: u16, kind: images::Kind) -> bool {
    let path = if kind.has_desktop() {
        HEALTH_PATH
    } else {
        EXEC_HEALTH_PATH
    };
    client::request(host, port, "GET", path, &[], None, HEALTH_TIMEOUT)
        .await
        .map(|r| r.ok())
        .unwrap_or(false)
}

pub async fn is_serving(container_id: &str, host: &str, port: u16, kind: images::Kind) -> bool {
    if let Ok(map) = known_good().lock() {
        if let Some(at) = map.get(container_id) {
            if at.elapsed() < KNOWN_GOOD_TTL {
                return true;
            }
        }
    }
    let serving = probe_serving(host, port, kind).await;
    if let Ok(mut map) = known_good().lock() {
        if serving {
            map.insert(container_id.to_string(), Instant::now());
        } else {
            map.remove(container_id);
        }
    }
    serving
}

pub fn forget_readiness(container_id: &str) {
    if let Ok(mut map) = known_good().lock() {
        map.remove(container_id);
    }
}


pub async fn get_container_list() -> Result<Vec<Value>, String> {
    let images = images::all_images();
    let rows: Vec<Row> = list_containers()
        .await?
        .into_iter()
        .filter(|c| images.iter().any(|i| *i == c.image))
        .collect();

    let active = super::orchestration::active_id();
    let mut out = Vec::with_capacity(rows.len());
    for c in rows {
        let kind = images::Kind::of_image(&c.image);
        let probe_guest_port = if kind.has_desktop() {
            GUEST_MCP_PORT
        } else {
            GUEST_EXEC_PORT
        };
        let mcp_port = published_port(&c.id, probe_guest_port).await;
        let mcp_host = mcp_port.map(|_| "127.0.0.1");
        let running_with_port = c.state == "running" && mcp_port.is_some();
        let ready = match (running_with_port, mcp_host, mcp_port) {
            (true, Some(h), Some(p)) => is_serving(&c.id, h, p, kind).await,
            _ => false,
        };
        let backref = orchestration_store::backref_for(&c.id);
        let short_id: String = c.id.chars().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect();
        let mut entry = json!({
            "id": c.id,
            "shortId": short_id,
            "image": c.image,
            "state": c.state,
            "ip": c.ip,
            "mcpHost": mcp_host,
            "mcpPort": mcp_port,
            "ready": ready,
            "kind": kind.as_str(),
            "active": active.as_deref() == Some(c.id.as_str()),
        });
        if let Some(b) = backref {
            entry["backref"] = b;
        }
        out.push(entry);
    }
    Ok(out)
}


pub struct Created {
    pub id: String,
    pub mcp_port: u16,
    pub quic_port: u16,
}

pub async fn create_container(opts: &Value) -> Result<Created, String> {
    let cpus = opts.get("cpus").and_then(Value::as_u64).unwrap_or(4);
    let memory = opts
        .get("memory")
        .and_then(Value::as_str)
        .unwrap_or("2048M")
        .to_string();
    let image = opts
        .get("image")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(sandbox_image);

    let container_id = format!("sandbox2-desktop-{}", util::random_hex(3));
    let mcp_port = util::allocate_host_port()?;
    let quic_port = util::allocate_host_port()?;

    let argv: Vec<String> = vec![
        "create".into(),
        "--userns".into(),
        "keep-id".into(),
        "--user".into(),
        "0".into(),
        "-p".into(),
        format!("{mcp_port}:{GUEST_MCP_PORT}"),
        "-p".into(),
        format!("{quic_port}:{GUEST_QUIC_PORT}/udp"),
        "-c".into(),
        cpus.to_string(),
        "-m".into(),
        memory,
        "--name".into(),
        container_id.clone(),
        "-e".into(),
        format!("CUA_ENV_TOKEN={}", container_token(&container_id)),
        image,
    ];

    let created = cli::run(&argv).await?;
    if created.failed() {
        return Err(format!("container create failed: {}", created.message()));
    }

    if let Err(e) = start_container(&container_id).await {
        if let Err(cleanup) = delete_container(&container_id).await {
            eprintln!("[containers] cleanup after start failure: {cleanup}");
        }
        return Err(e);
    }

    Ok(Created {
        id: container_id,
        mcp_port,
        quic_port,
    })
}

pub async fn start_container(id_or_name: &str) -> Result<(), String> {
    let out = cli::run_str(&["start", id_or_name]).await?;
    if out.failed() {
        return Err(format!("container start failed: {}", out.message()));
    }
    Ok(())
}

pub async fn stop_container(id_or_name: &str) -> Result<(), String> {
    let out = cli::run_str(&["stop", id_or_name]).await?;
    if out.failed() {
        return Err(format!("container stop failed: {}", out.message()));
    }
    Ok(())
}

pub async fn delete_container(id_or_name: &str) -> Result<(), String> {
    let out = cli::run_str(&["rm", id_or_name]).await?;
    forget_readiness(id_or_name);
    if out.failed() {
        return Err(format!("container delete failed: {}", out.message()));
    }
    Ok(())
}

pub async fn mint_viewer_url(id: &str, origin: &str) -> Result<String, String> {
    let containers = get_container_list().await?;
    let found = containers
        .iter()
        .find(|c| c.get("id").and_then(Value::as_str) == Some(id));
    let container = match found {
        Some(c) if c.get("ready").and_then(Value::as_bool) == Some(true) => c,
        _ => return Err(format!("container unavailable: {id}")),
    };
    let port = container
        .get("mcpPort")
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("container unavailable: {id}"))? as u16;

    let ticket = spacesd::mint_viewer_ticket(port, &container_token(id), None).await?;
    Ok(viewer_url(id, &ticket.viewer_path, origin))
}

fn origin_is_local(origin: &str) -> bool {
    let host = origin
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(origin)
        .split('/')
        .next()
        .unwrap_or("");
    let host = match host.rsplit_once(':') {
        Some((h, port)) if port.chars().all(|c| c.is_ascii_digit()) => h,
        _ => host,
    };
    matches!(host, "127.0.0.1" | "localhost" | "[::1]" | "::1")
}

pub fn viewer_base(origin: &str) -> Option<String> {
    match (crate::config::viewer_host(), crate::config::viewer_port()) {
        (Some(host), Some(port)) if !origin_is_local(origin) => Some(format!("https://{host}:{port}")),
        (Some(_), Some(port)) => Some(format!("http://127.0.0.1:{port}")),
        _ => None,
    }
}

fn viewer_url(id: &str, viewer_path: &str, origin: &str) -> String {
    let (path, fragment) = match viewer_path.split_once('#') {
        Some((path, fragment)) => (path, Some(fragment)),
        None => (viewer_path, None),
    };
    let (scheme, host, port) = match (crate::config::viewer_host(), crate::config::viewer_port()) {
        (Some(host), Some(port)) if !origin_is_local(origin) => ("https", host, port),
        (_, Some(port)) => ("http", "127.0.0.1".to_string(), port),
        _ => return format!("http://127.0.0.1:0{viewer_path}"),
    };
    let mut url = format!("{scheme}://{host}:{port}/s/{id}{path}");
    if let Some(fps) = crate::config::viewer_fps() {
        url.push_str(if path.contains('?') { "&" } else { "?" });
        url.push_str(&format!("fps={fps}"));
    }
    if let Some(fragment) = fragment {
        url.push('#');
        url.push_str(fragment);
    }
    url
}

pub async fn viewer_path(id: &str) -> Result<String, String> {
    let containers = get_container_list().await?;
    let found = containers
        .iter()
        .find(|c| c.get("id").and_then(Value::as_str) == Some(id));
    let container = match found {
        Some(c) if c.get("ready").and_then(Value::as_bool) == Some(true) => c,
        _ => return Err(format!("container unavailable: {id}")),
    };
    let port = container
        .get("mcpPort")
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("container unavailable: {id}"))? as u16;
    let ticket = spacesd::mint_viewer_ticket(port, &container_token(id), None).await?;
    Ok(ticket.viewer_path)
}

pub async fn capture_screen(record: &crate::api::orchestration_store::Record) -> Result<String, String> {
    let reply = super::mcp_driver::call_gui_tool(
        record,
        "get_desktop_state",
        serde_json::json!({ "max_image_dimension": 1600 }),
    )
    .await?;
    let blocks = reply
        .get("content")
        .and_then(Value::as_array)
        .ok_or_else(|| "spacesd screenshot returned no content".to_string())?;
    for block in blocks {
        if block.get("type").and_then(Value::as_str) == Some("image") {
            if let Some(data) = block.get("data").and_then(Value::as_str) {
                return Ok(data.to_string());
            }
        }
    }
    Err("spacesd screenshot returned no image block".into())
}
