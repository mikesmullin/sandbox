use std::collections::{BTreeSet, HashMap};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::protocol::{Message, Role, WebSocketConfig};
use tokio_tungstenite::WebSocketStream;

use super::container_cli as cli;
use super::containers;
use crate::config;
use crate::http::{Request, Response};
use crate::util;

const TICKET_TTL: Duration = Duration::from_secs(30);
const FIRST_FRAME: Duration = Duration::from_secs(5);
const MAX_FRAME: usize = 8 * 1024 * 1024;
const MAX_INPUT: usize = 64 * 1024;
const MAX_TEXT: usize = 10_000;

const CAPTURE: &str = r#"set -a; . /tmp/runtime-desktop/desktop.env; set +a
ffmpeg -nostdin -hide_banner -loglevel error -f x11grab -framerate "$1" -i "$DISPLAY" -vf "$2" -fps_mode passthrough -q:v "$3" -flush_packets 1 -f mpjpeg pipe:1 &
p=$!; cat >/dev/null; kill $p; wait $p"#;
const INPUT: &str = r#"set -a; . /tmp/runtime-desktop/desktop.env; set +a; exec xdotool -"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Size {
    Thumb,
    Full,
}

impl Size {
    fn capture_args(self) -> [String; 3] {
        match self {
            Size::Thumb => [
                "10".into(),
                "select='isnan(prev_selected_t)+gte(t-prev_selected_t,1)',scale=480:-2".into(),
                "7".into(),
            ],
            Size::Full => [
                config::viewer_fps().unwrap_or(15).to_string(),
                "null".into(),
                "5".into(),
            ],
        }
    }

    fn idle(self) -> Duration {
        match self {
            Size::Thumb => Duration::from_secs(10),
            Size::Full => Duration::from_secs(3),
        }
    }
}

#[derive(Debug, Default)]
struct Frame {
    seq: u64,
    jpeg: Vec<u8>,
}

struct Feed {
    frames: watch::Sender<Arc<Frame>>,
    used: Mutex<Instant>,
}

type Key = (String, Size);

fn feeds() -> &'static Mutex<HashMap<Key, Arc<Feed>>> {
    static MAP: OnceLock<Mutex<HashMap<Key, Arc<Feed>>>> = OnceLock::new();
    MAP.get_or_init(Default::default)
}

fn running(key: &Key) -> Option<watch::Receiver<Arc<Frame>>> {
    let map = feeds().lock().ok()?;
    let feed = map.get(key)?;
    if let Ok(mut used) = feed.used.lock() {
        *used = Instant::now();
    }
    Some(feed.frames.subscribe())
}

async fn watch_screen(id: &str, size: Size) -> Result<watch::Receiver<Arc<Frame>>, String> {
    let key = (id.to_string(), size);
    if let Some(rx) = running(&key) {
        return Ok(rx);
    }
    require_desktop(id).await?;
    if let Some(rx) = running(&key) {
        return Ok(rx);
    }
    let mut map = feeds().lock().map_err(|e| e.to_string())?;
    if let Some(feed) = map.get(&key) {
        return Ok(feed.frames.subscribe());
    }
    let args = size.capture_args();
    let child = exec(id, CAPTURE, &args)?;
    let (frames, rx) = watch::channel(Arc::new(Frame::default()));
    let feed = Arc::new(Feed {
        frames,
        used: Mutex::new(Instant::now()),
    });
    map.insert(key.clone(), feed.clone());
    tokio::spawn(pump(key, feed, child));
    Ok(rx)
}

async fn require_desktop(id: &str) -> Result<(), String> {
    let list = containers::get_container_list().await?;
    let found = list
        .iter()
        .find(|c| c.get("id").and_then(Value::as_str) == Some(id))
        .ok_or_else(|| format!("unknown sandbox: {id}"))?;
    if found.get("kind").and_then(Value::as_str) != Some("headed") {
        return Err(format!("sandbox has no desktop: {id}"));
    }
    if found.get("ready").and_then(Value::as_bool) != Some(true) {
        return Err(format!("sandbox is not ready: {id}"));
    }
    Ok(())
}

fn exec(id: &str, script: &str, args: &[String]) -> Result<Child, String> {
    let rt = cli::runtime()?;
    Command::new(&rt.bin)
        .args(["exec", "-i", id, "desktop-env", "bash", "-c", script, "screen"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("exec in {id}: {e}"))
}

async fn pump(key: Key, feed: Arc<Feed>, mut child: Child) {
    let stdin = child.stdin.take();
    if let Some(stdout) = child.stdout.take() {
        let mut reader = BufReader::with_capacity(256 * 1024, stdout);
        let mut last = Frame::default();
        let mut check = tokio::time::interval(Duration::from_secs(1));
        let (tx, mut parts) = tokio::sync::mpsc::channel::<Vec<u8>>(2);
        let parser = tokio::spawn(async move {
            while let Ok(Some(jpeg)) = read_part(&mut reader).await {
                if tx.send(jpeg).await.is_err() {
                    break;
                }
            }
        });
        loop {
            tokio::select! {
                part = parts.recv() => match part {
                    Some(jpeg) => if jpeg != last.jpeg {
                        last = Frame { seq: last.seq + 1, jpeg };
                        feed.frames.send_replace(Arc::new(Frame { seq: last.seq, jpeg: last.jpeg.clone() }));
                    },
                    None => break,
                },
                _ = check.tick() => if retire(&key, &feed) { break },
            }
        }
        parser.abort();
    }
    if let Ok(mut map) = feeds().lock() {
        if map.get(&key).is_some_and(|f| Arc::ptr_eq(f, &feed)) {
            map.remove(&key);
        }
    }
    drop(stdin);
    let _ = tokio::time::timeout(Duration::from_secs(3), child.wait()).await;
    let _ = child.start_kill();
}

fn retire(key: &Key, feed: &Arc<Feed>) -> bool {
    let Ok(mut map) = feeds().lock() else {
        return true;
    };
    let busy = feed.frames.receiver_count() > 0;
    let Ok(mut used) = feed.used.lock() else {
        return true;
    };
    if busy {
        *used = Instant::now();
        return false;
    }
    if used.elapsed() < key.1.idle() {
        return false;
    }
    map.remove(key);
    true
}

async fn read_part<R: AsyncRead + Unpin>(reader: &mut BufReader<R>) -> std::io::Result<Option<Vec<u8>>> {
    let mut length = 0usize;
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).await? == 0 {
            return Ok(None);
        }
        let text = line.trim();
        if text.is_empty() {
            if length > 0 {
                break;
            }
            continue;
        }
        if let Some((name, value)) = text.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap_or(0);
            }
        }
    }
    if length > MAX_FRAME {
        return Ok(None);
    }
    let mut jpeg = vec![0u8; length];
    reader.read_exact(&mut jpeg).await?;
    Ok(Some(jpeg))
}

async fn first_frame(rx: &mut watch::Receiver<Arc<Frame>>) -> Option<Arc<Frame>> {
    let ready = tokio::time::timeout(FIRST_FRAME, rx.wait_for(|f| f.seq > 0)).await;
    match ready {
        Ok(Ok(frame)) => Some(frame.clone()),
        _ => None,
    }
}

pub async fn thumbnail(id: &str, req: &Request) -> Response {
    let mut rx = match watch_screen(id, Size::Thumb).await {
        Ok(rx) => rx,
        Err(e) => return Response::error(404, e),
    };
    let Some(frame) = first_frame(&mut rx).await else {
        return Response::error(503, format!("no picture from {id}"));
    };
    let tag = format!("\"{:x}-{}\"", crc(&frame.jpeg), frame.jpeg.len());
    let response = if req.header("if-none-match") == Some(tag.as_str()) {
        Response::bytes(304, "image/jpeg", Vec::new())
    } else {
        Response::bytes(200, "image/jpeg", frame.jpeg.clone())
    };
    response
        .with_header("etag", &tag)
        .with_header("cache-control", "no-cache")
}

fn crc(bytes: &[u8]) -> u64 {
    use std::hash::Hasher;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hasher.write(bytes);
    hasher.finish()
}

struct Ticket {
    id: String,
    expires: Instant,
}

fn tickets() -> &'static Mutex<HashMap<String, Ticket>> {
    static MAP: OnceLock<Mutex<HashMap<String, Ticket>>> = OnceLock::new();
    MAP.get_or_init(Default::default)
}

pub async fn open(id: &str, origin: &str) -> Response {
    let Some(base) = containers::viewer_base(origin) else {
        return Response::error(503, "config.yaml has no viewer.host and viewer.port");
    };
    if let Err(e) = require_desktop(id).await {
        return Response::error(404, e);
    }
    let ticket = util::random_hex(24);
    if let Ok(mut map) = tickets().lock() {
        map.retain(|_, t| t.expires > Instant::now());
        map.insert(
            ticket.clone(),
            Ticket {
                id: id.to_string(),
                expires: Instant::now() + TICKET_TTL,
            },
        );
    }
    let base = base.replacen("http", "ws", 1);
    let id = crate::http::server::percent_encode(id);
    Response::json(201, json!({ "url": format!("{base}/s/{id}/screen?ticket={ticket}") }))
}

pub fn redeem(id: &str, query: Option<&str>) -> bool {
    let given = query
        .unwrap_or("")
        .split('&')
        .find_map(|pair| pair.strip_prefix("ticket="))
        .unwrap_or("");
    let Ok(mut map) = tickets().lock() else {
        return false;
    };
    map.remove(given)
        .is_some_and(|t| t.id == id && t.expires > Instant::now())
}

pub async fn serve<S: AsyncRead + AsyncWrite + Unpin + Send>(stream: S, leftover: Vec<u8>, id: &str) {
    let mut limits = WebSocketConfig::default();
    limits.max_message_size = Some(MAX_INPUT);
    limits.max_frame_size = Some(MAX_INPUT);
    let mut socket = WebSocketStream::from_partially_read(stream, leftover, Role::Server, Some(limits)).await;
    let mut rx = match watch_screen(id, Size::Full).await {
        Ok(rx) => rx,
        Err(e) => {
            let _ = socket.send(Message::text(json!({ "error": e }).to_string())).await;
            let _ = socket.close(None).await;
            return;
        }
    };
    rx.mark_changed();
    let mut hands = Hands::new(id);
    let mut sent = 0u64;
    let mut free = true;
    loop {
        tokio::select! {
            changed = rx.changed(), if free => {
                if changed.is_err() {
                    break;
                }
                let frame = rx.borrow_and_update().clone();
                if frame.seq == sent || frame.jpeg.is_empty() {
                    continue;
                }
                sent = frame.seq;
                free = false;
                if socket.send(Message::binary(frame.jpeg.clone())).await.is_err() {
                    break;
                }
            }
            message = socket.next() => match message {
                Some(Ok(Message::Text(text))) => {
                    let Ok(event) = serde_json::from_str::<Value>(text.as_str()) else { continue };
                    if event.get("t").and_then(Value::as_str) == Some("ok") {
                        free = true;
                    } else if let Err(e) = hands.act(&event).await {
                        eprintln!("[screen] input {id}: {e}");
                    }
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
        }
    }
    hands.release().await;
    let _ = socket.close(None).await;
}

struct Hands {
    id: String,
    tool: Option<(Child, ChildStdin)>,
    keys: BTreeSet<String>,
    buttons: BTreeSet<u64>,
}

impl Hands {
    fn new(id: &str) -> Hands {
        Hands {
            id: id.to_string(),
            tool: None,
            keys: BTreeSet::new(),
            buttons: BTreeSet::new(),
        }
    }

    async fn act(&mut self, event: &Value) -> Result<(), String> {
        let kind = event.get("t").and_then(Value::as_str).unwrap_or("");
        let mut lines: Vec<String> = Vec::new();
        if matches!(kind, "move" | "down" | "up" | "wheel") {
            if let (Some(x), Some(y)) = (spot(event, "x"), spot(event, "y")) {
                lines.push(format!("mousemove {x} {y}"));
            }
        }
        match kind {
            "move" => {}
            "down" | "up" => {
                let button = event.get("b").and_then(Value::as_u64).unwrap_or(1);
                if !(1..=3).contains(&button) {
                    return Ok(());
                }
                if kind == "down" {
                    self.buttons.insert(button);
                    lines.push(format!("mousedown {button}"));
                } else {
                    self.buttons.remove(&button);
                    lines.push(format!("mouseup {button}"));
                }
            }
            "wheel" => {
                for (axis, less, more) in [("dy", 4, 5), ("dx", 6, 7)] {
                    let steps = event.get(axis).and_then(Value::as_i64).unwrap_or(0).clamp(-20, 20);
                    if steps != 0 {
                        let button = if steps < 0 { less } else { more };
                        lines.push(format!("click --repeat {} --delay 0 {button}", steps.abs()));
                    }
                }
            }
            "keydown" | "keyup" => {
                let Some(key) = event.get("key").and_then(Value::as_str).and_then(keysym) else {
                    return Ok(());
                };
                if kind == "keydown" {
                    self.keys.insert(key.clone());
                } else {
                    self.keys.remove(&key);
                }
                lines.push(format!("{kind} {key}"));
            }
            "text" => {
                let text = event.get("s").and_then(Value::as_str).unwrap_or("");
                let keys: Vec<String> = text.chars().take(MAX_TEXT).filter_map(sym_of).collect();
                for some in keys.chunks(50) {
                    lines.push(format!("key --delay 0 {}", some.join(" ")));
                }
            }
            "release" => {
                self.release().await;
                return Ok(());
            }
            _ => return Ok(()),
        }
        self.write(&lines).await
    }

    async fn write(&mut self, lines: &[String]) -> Result<(), String> {
        if lines.is_empty() {
            return Ok(());
        }
        let text = format!("{}\n", lines.join("\n"));
        for _ in 0..2 {
            if self.tool.is_none() {
                let mut child = exec(&self.id, INPUT, &[])?;
                child.stdout.take();
                let stdin = child.stdin.take().ok_or("no stdin")?;
                self.tool = Some((child, stdin));
            }
            if let Some((child, stdin)) = self.tool.as_mut() {
                let alive = matches!(child.try_wait(), Ok(None));
                if alive && stdin.write_all(text.as_bytes()).await.is_ok() && stdin.flush().await.is_ok() {
                    return Ok(());
                }
            }
            self.tool = None;
        }
        Err("xdotool does not stay up".into())
    }

    async fn release(&mut self) {
        let mut lines: Vec<String> = std::mem::take(&mut self.keys)
            .into_iter()
            .map(|k| format!("keyup {k}"))
            .collect();
        lines.extend(std::mem::take(&mut self.buttons).into_iter().map(|b| format!("mouseup {b}")));
        if self.write(&lines).await.is_err() {
            return;
        }
    }
}

impl Drop for Hands {
    fn drop(&mut self) {
        if let Some((mut child, stdin)) = self.tool.take() {
            drop(stdin);
            tokio::spawn(async move {
                let _ = tokio::time::timeout(Duration::from_secs(3), child.wait()).await;
                let _ = child.start_kill();
            });
        }
    }
}

fn spot(event: &Value, name: &str) -> Option<i64> {
    event
        .get(name)
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
        .map(|v| v.round().clamp(0.0, 16_384.0) as i64)
}

fn sym_of(c: char) -> Option<String> {
    match c {
        '\n' => Some("Return".into()),
        '\t' => Some("Tab".into()),
        ' ' => Some("space".into()),
        c if c.is_control() => None,
        c if c.is_ascii_alphanumeric() => Some(c.to_string()),
        c => Some(format!("U{:04X}", c as u32)),
    }
}

fn keysym(key: &str) -> Option<String> {
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return sym_of(c);
    }
    let name = match key {
        "Enter" => "Return",
        "Backspace" => "BackSpace",
        "Tab" => "Tab",
        "Escape" => "Escape",
        "Delete" => "Delete",
        "Insert" => "Insert",
        "Home" => "Home",
        "End" => "End",
        "PageUp" => "Prior",
        "PageDown" => "Next",
        "ArrowLeft" => "Left",
        "ArrowRight" => "Right",
        "ArrowUp" => "Up",
        "ArrowDown" => "Down",
        "Shift" => "Shift_L",
        "Control" => "Control_L",
        "Alt" => "Alt_L",
        "Meta" => "Super_L",
        "ContextMenu" => "Menu",
        "F1" | "F2" | "F3" | "F4" | "F5" | "F6" | "F7" | "F8" | "F9" | "F10" | "F11" | "F12" => key,
        _ => return None,
    };
    Some(name.to_string())
}
