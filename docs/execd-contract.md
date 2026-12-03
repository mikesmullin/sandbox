# execd — guest exec MCP server (machine contract, v0.2)

A small MCP server **inside the sandbox image** exposing THREE tools — `bash`,
`read`, `write` — with **pi-harness semantics** (pi-coding-agent
`dist/core/tools/{bash,read,write}.js`), plus — when the guest is booted with
`CUA_BROWSER_TOOLS=1` — a **gated table of 15 browser tools** (below) that
wrap spacesd's raw GUI tools with t3code-shaped names/params. The gate is
**OFF by default** (tools/list stays exactly `[bash, read, write]`).
It is the agent's real hands; spacesd `/mcp` (GUI tools) remains the
observation surface it can't drive. Motivation: the smoke live-fire proved
agents CANNOT
use the GUI terminal efficiently (no exec tool; AT-SPI exposes no terminal
text; background keyboard delivery unavailable) — see
`../psicom/MASTER_PLAN.md` journal 2026-10-11.

Implemented in `desktop/execd/index.mjs` (Bun, ~shipped in the image at
`/opt/execd/index.mjs`), started by `desktop/entrypoint.sh` **as the
`desktop` user, after `desktop.env` is written** — children inherit the
session env (DISPLAY, DBUS_SESSION_BUS_ADDRESS, XDG_RUNTIME_DIR) naturally.
Guest port **3213** (3211 = spacesd, 3212 = QUIC).

0.2 adds a second transport, **stdio** (see *Transport: stdio (0.2)* below):
the SAME three-tool server over stdin/stdout, so the HOST (AJCS HOST agent
stages) can spawn it as its own child — no ports, no bearer token, no
host-daemon lifecycle to own. serverInfo stays **0.2.0** (a transport, not a
new tool set).

## Tool: `bash` — pi parity (unchanged in 0.2)

```
name: "bash"
inputSchema: {
  command: string            (required — shell command to execute)
  timeout?: number           (SECONDS, optional, NO default timeout; max 2^31/1000-1)
  cwd?: string               (optional working directory; default /home/desktop)
}
result.content[0].text  — bounded output view (see truncation) or error text
result.structuredContent: {
  output: string             (combined stdout+stderr, bounded 1 MiB for programmatic callers)
  truncated: boolean
  full_output_path?: string  (guest path of the FULL output file, present only when truncated)
  exit_code: number          (128+sig convention on signal death)
  wall_time_seconds: number
}
result.isError: true        — when exit_code !== 0, timeout, or spawn failure (mirrors pi: an
                              error result for the model; the CALL still succeeded at transport level)
```

Execution semantics (copied from pi):

- **One-shot** `spawn(bash, ['-c', command])` — stdin `'ignore'`; no persistent
  session; each call is independent (pi parity).
- **`detached: true`** — the child is its own process-group leader; on timeout
  or shutdown the **whole group** is SIGKILLed (`process.kill(-pid, 'SIGKILL')`
  — pi's `killProcessTree`). A timed-out command kills its descendants; nothing
  outlives the call except explicitly-daemonized survivors.
- **Timeout**: optional per-call SECONDS; **no default** (composes with AJCS
  per-step budgets — no enforced defaults, per no-retry doctrine §4). On
  timeout: group-killed, `isError: true`, text appends
  `Command timed out after N seconds`, partial output included.
- **Output accumulation**: stdout+stderr interleaved in arrival order
  (same as pi: both piped to one accumulator). Bounded view =
  **last 2000 lines / 50 KB** (pi `DEFAULT_MAX_LINES`/`DEFAULT_MAX_BYTES`):
  head+tail with a `…N chars truncated…` elision marker; when truncated the
  FULL output streams to a guest temp file (`/tmp/execd-output-*.txt`) and
  `full_output_path` is returned. The agent can `head/tail/grep` it with a
  follow-up `bash` call.
- **Exit codes**: child exit code verbatim; killed-by-signal → `128 + signal`.
  Non-zero → `isError: true` + text appends `Command exited with code N`.
- **cwd**: optional; the default resolves via the chain **`args.cwd` →
  `EXECD_DEFAULT_CWD` → `os.homedir()` → `/home/desktop`** (0.2: the homedir
  rung is new for host-spawned stdio — in-guest the desktop user's homedir IS
  `/home/desktop`, so guest behavior is unchanged; AJCS sets
  `EXECD_DEFAULT_CWD`; a bare host-spawned stdio process falls back to the
  spawning user's home); a nonexistent cwd is a clean
  tool error (`Working directory does not exist: <path>` — pi parity).
- **env**: the execd process env (session env, inherited from the entrypoint)
  + per-call nothing (v0 keeps the surface minimal).

## Tools: `read` + `write` — pi parity (0.2)

Server version bumps to **0.2.0**; `tools/list` → exactly
`[bash, read, write]` (bash keeps index 0). Path resolution for both tools
uses the SAME default-cwd chain as bash (`args.cwd` does not exist on these
tools → `EXECD_DEFAULT_CWD` → `os.homedir()` → `/home/desktop`) with pi
`resolveToCwd`
semantics: unicode-space normalization (`\u00A0`, `\u2000–\u200A`, `\u202F`,
`\u205F`, `\u3000` → space), `@` prefix strip, `~` / `~/…` expansion
(`os.homedir()` of the execd process — the `desktop` user in-guest),
`file://` URL conversion, then `path.resolve` against the default cwd (NO
realpath — resolved ≠ physical). Extra/unknown arguments are ignored (pi
parity — schemas validate declared params only).

### `read`

```
name: "read"
inputSchema: {
  path: string              (required — "Path to the file to read (relative or absolute)")
  offset?: number           ("Line number to start reading from (1-indexed)")
  limit?: number            ("Maximum number of lines to read")
}
result.content[0].text  — file text (bounded, see below) or the raw error message
result.structuredContent (success only): {
  path: string               (resolved ABSOLUTE path — pi resolveToCwd output, not realpathed)
  total_lines: number        (text.split('\n').length — a trailing newline contributes a
                              phantom final element; pi arithmetic, kept EXACTLY)
  truncated: boolean         (truncateHead fired: >2000 lines or >50KB in the selected window)
  size_bytes: number         (file size in bytes)
}
result.isError: true + NO structuredContent — access/read failures carry the RAW error
  message (e.g. "ENOENT: no such file or directory, access '/x'", "EACCES: …",
  "EISDIR: illegal operation on a directory, read")
```

Semantics (copied from pi read.js):

- **Read variants** (`resolveReadPathAsync` parity): when the resolved path
does not exist, try pi's macOS fallbacks IN ORDER — AM/PM
narrow-no-break-space (`\u202F` before ` AM.`/` PM.`), NFD normalization,
curly quote (`'` → `\u2019`), NFD+curly — and use the first that exists;
else keep the resolved path (the error then names it).
- **Access check**: `access(path, R_OK)` first; failure → isError + raw
message. Read/decode failures surface the same way (directories pass the
access check and fail the read with EISDIR).
- **Line arithmetic (pi EXACT)**: `allLines = text.split('\n')`;
`offset` is 1-indexed (`startLine = offset ? max(0, offset-1) : 0`).
`offset` beyond EOF → isError, text EXACTLY
`Offset <offset> is beyond end of file (<allLines.length> lines total)` —
a trailing newline counts ("a\nb\n" → 3 lines).
- **limit honored first** (window slice), then `truncateHead`
(2000 lines / 50 KB, keep HEAD, never partial lines).
- **Continuation notices (pi EXACT formats)**:
  - lines-truncated: `\n\n[Showing lines S-E of T. Use offset=N to continue.]`
  - bytes-truncated: `\n\n[Showing lines S-E of T (50.0KB limit). Use offset=N to continue.]`
  - first selected line alone exceeds 50 KB:
    `[Line N is <size>, exceeds 50.0KB limit. Use bash: sed -n 'Np' <original path arg> | head -c 51200]`
  - user `limit` stopped early with more content:
    `\n\n[<remaining> more lines in file. Use offset=N to continue.]`
- **Images**: magic-byte detection — png
`\x89PNG`, jpeg `\xFF\xD8\xFF`, gif `GIF87a`/`GIF89a`, webp
`RIFF....WEBP`, bmp `BM` prefix (pi's fuller BMP/IHDR validation is
v0-skipped; a TEXT file beginning "BM" is misdetected — documented cost).
The file goes back as an MCP image content block the model can see:

```
result.content: [ { type: "image", data: <base64>, mimeType },
                 { type: "text",  text: "<w>×<h> <MIME> image, <size>: <path>" } ]
result.structuredContent: { path, total_lines: 0, truncated: false, size_bytes,
                            mime_type, image: true, width, height, attached }
```

Dimensions are parsed from the header (png IHDR, jpeg SOF, gif, webp VP8/VP8L/VP8X,
bmp). When the file exceeds **4 MiB** or twice **1568px** on a side, it is
re-encoded with `ffmpeg` to fit 1568px (the text then reads
`… — downscaled for the model (original <w>×<h>, <size>)`). If shrinking is
impossible (no `ffmpeg`, undecodable) and the bytes are over the limit, the
block is omitted, `attached: false`, and the text says how to shrink it. `offset`
and `limit` do not apply to images.

### `write`

```
name: "write"
inputSchema: {
  path: string              (required — "Path to the file to write (relative or absolute)")
  content: string           (required — "Content to write to the file")
}
result.content[0].text  — `Successfully wrote to <ORIGINAL path arg>` (pi wording)
result.structuredContent (success only): {
  path: string               (resolved ABSOLUTE path)
  bytes_written: number      (utf-8 byte length of content)
  created_dirs: boolean      (recursive mkdir created anything: true, else false)
}
result.isError: true + NO structuredContent — raw error message (e.g.
  parent path exists as a file → "ENOTDIR: not a directory, mkdir '…'" on
  linux; Bun-on-macOS reports "EEXIST: file already exists, mkdir '…'" for
  the same situation — the invariant is isError + RAW message)
```

Semantics (copied from pi write.js):

- **resolveToCwd** (NO read variants); `mkdir -p` parent (recursive,
`created_dirs` = mkdir returned a path); overwrite always (`writeFile`).
- **Per-path mutation queue** (`withFileMutationQueue` parity): writes to the
SAME resolved path (realpath key when it exists, resolved path when missing)
serialize — each chains on the previous promise; DIFFERENT paths run in
parallel. A failing write releases the queue (`finally`).

## Browser tools — gated (`CUA_BROWSER_TOOLS=1`)

The gated table is a **t3code-shaped** wrapper over spacesd's raw GUI tools.
It is OFF by default: with the gate unset, `tools/list` is exactly
`[bash, read, write]` (byte-identical to the 3-tool surface — same JSON
descriptions, same instructions string). With `CUA_BROWSER_TOOLS=1` (accepts
`1|true|yes|on`, case-insensitive), `tools/list` returns **18 tools** — the
three shell tools plus **15 browser tools** (below), in this order:

`browser_status`, `browser_open`, `browser_navigate`, `browser_dialog`,
`browser_resize`, `browser_snapshot`, `browser_act`, `browser_evaluate`,
`browser_wait_for`, `browser_recording_start`, `browser_recording_stop`,
`browser_list`, `browser_close`, `browser_fullscreen`, `browser_narrate`.

### Contract invariants (all gated tools)

- Same dispatch/transport as the other tools: JSON-RPC `tools/call`, pi-style
  `-32602` validation (missing/malformed params), `-32601` unknown tool,
  result or error — every request answers.
- All browser tools run through **ONE promise-queue mutex** — the harness can
  call tools in parallel while spacesd state is shared.
- Every spacesd call that accepts a `session` param passes `session:"agent"`:
  execd keeps **ONE persistent spacesd lease** (initialize once, keep the
  `mcp-session-id` response header on every later request — connections may
  drop/reconnect, the header is what matters) and a **named lifecycle session
  `agent`** created lazily on the first browser call. If a tool call answers a
  refusal with `structuredContent.refusal.code == "session_ended"`, execd
  re-issues `start_session` and **retries the call ONCE**.
- Tools that need a bound browser auto-bind if a browser process is alive
  (re-run of the browser_open steps 2-4); otherwise they error `no browser —
  call browser_open`. A dead bound browser errors honestly: `browser is gone —
  call browser_open again`.
- All `target_id`/`tab_id` defaults come from execd module state (set by
  `browser_open`/auto-bind); tools accept explicit `tabId` override.
- **Input tools always pass `delivery_mode:"foreground"`** — on Linux the
  background route refuses trusted input (clicks, keys, drags, scrolls,
  dialog accept/dismiss).
- spacesd is reached at `CUA_SPACESD_URL` (default
  `http://127.0.0.1:3211/mcp`) with the SAME `CUA_ENV_TOKEN` execd auths with.

### The 15 tools

#### `browser_status` {}

```
result.structuredContent: { ready: true, browserPid, windowId, targetId, tabId,
  viewport: { width, height, scaleFactor },
  tabs: [{ tabId, url, title, active }] }
error: "no browser — call browser_open" / "browser is gone — call browser_open again"
```

Bind-if-needed (steps 2-4) + `get_screen_size` + tab list.

#### `browser_open` { url? }

Browser flow: (1) `browser_prepare {allow_launch:true, profile:{mode:"isolated_new"}}`
→ `prepared_pid`; (2) poll `list_windows` (~250ms, ≤15s) for a window whose
title/app matches `chromium` → `window_id`, `pid`; (3)
`browser_prepare {pid, window_id, strategy:{kind:"existing_profile"}}` → attach;
(4) `get_browser_state {pid, window_id}` → `target_id` + `tabs[0].tab_id`;
(5) if `url` was given: `browser_navigate {target_id, tab_id, url}`.

```
result.structuredContent: { targetId, tabId, url?, windowId, pid }
```

State (targetId/tabId/pid/windowId/url) is recorded module-wide for later
tools. On launch failure the error is honest; a live launched browser's pid
is still recorded so `browser_close` can kill it.

#### `browser_navigate` { url, tabId? }

`browser_navigate {target_id, tab_id, url}` on the bound browser (`tabId`
overrides the bound tab). Result: `{ url, tabId, targetId }`. Refs are
invalidated by navigation.

#### `browser_dialog` { action: "inspect"|"accept"|"dismiss", dialogId?, promptText? }

`browser_dialog {target_id, tab_id, action, dialog_id?, prompt_text?, delivery_mode:"foreground"}`.
`action=inspect` returns the opaque `dialog_id`; accept/dismiss need that exact id.

#### `browser_resize` { mode: "freeform"|"preset"|"reset", width?, height?, preset? }

Guest bash `xrandr --fb WxH` — **the whole desktop** (the viewer and the
recording follow). Freeform takes width/height (bounds 320..7680 / 200..4320);
presets: `default`=1280x800 (also `reset`), `hd`=1280x720, `1080p`=1920x1080,
`1440p`=2560x1440, `2160p`=3840x2160. Result: `{ mode, width, height, preset?, screen: {width, height, scaleFactor} }`.

#### `browser_snapshot` { maxImageDimension? }

`get_browser_state {target_id, tab_id, include_screenshot:true}`. The image
block(s) pass **through verbatim** (`{type:"image", data:<base64>, mimeType:"image/png"}`),
followed by the text summary; `structuredContent` carries the refs, viewport
screenshot metadata, snapshot id and status. `maxImageDimension` skips the image
block (no resizing is done) when either viewport dimension exceeds it and sets
`imageSkipped` — the text summary and refs are always returned.

#### `browser_act` { action, ref?, x?, y?, text?, replace?, mode?, label?, value?, key?, files?, deltaX?, deltaY?, destinationRef?, toX?, toY? }

Fan-out over the typed browser tools:

| action | spacesd tool | extra rules |
|---|---|---|
| `click` | `browser_click` | ref or both x and y (also moves the blue agent-cursor overlay) |
| `double_click` | `browser_pointer {action:"double_click"}` | ref or both x and y |
| `right_click` | `browser_pointer {action:"right_click"}` | ref or both x and y |
| `type` | `browser_type` | ref + text (+ replace bool, + mode `insert_text`(default)|`keystrokes`) |
| `select` | `browser_select` | ref + exactly one of label/value |
| `hover` | `browser_pointer {action:"hover"}` | ref or both x and y |
| `drag` | `browser_pointer {action:"drag"}` | origin ref or x/y AND destination ref or toX/toY |
| `scroll` | `browser_pointer {action:"scroll"}` | deltaX or deltaY (+ origin ref or x/y, optional) |
| `press_key` | `press_key` (desktop-level XSendEvent) | key; targets the bound browser window |
| `set_input_files` | `browser_set_input_files` | ref + 1..32 absolute file paths |

Validation errors are pi-style `-32602` messages. Result: `{ action, status:"ok" }`.

#### `browser_evaluate` { expression, awaitPromise? }

`page {action:"execute_javascript", javascript: expression, pid}` — requires
the daemon operator to set `CUA_DRIVER_ENABLE_LEGACY_PAGE_MUTATIONS=1` at
startup (the entrypoint does this). `awaitPromise` is accepted for contract
parity but has no spacesd-side effect in v1 — keep the expression
self-contained. Result: the text summary + `{ expression, ...structuredContent }`.

#### `browser_wait_for` { expect: array(1..8) }

`verify_state {pid, window_id, expect: args.expect, session}` — the expect
array is passed verbatim (predicate grammar is spacesd's — window/element
predicates, 1..8 items, logical AND). Result: the raw `verify_state`
text/structuredContent.

#### `browser_recording_start` { path? }

`path` is where the **finished** mp4 will land — the final name is given up
front and there is no copy step afterwards. It must be absolute and under
`/work` (the mounted checkout is the only place a recording survives the
sandbox); default `/work/demo-<timestamp>.mp4`. An existing file is never
overwritten — `demo.mp4` becomes `demo-1.mp4`. Flow: show the agent cursor
(`set_agent_cursor_enabled {enabled:true}`) → spacesd
`start_recording {record_video:true, output_dir:<scratch>, include_accessibility_tree:false}`
→ spawn `ffmpeg -y -hide_banner -loglevel error -f pulse -i cua_desktop.monitor
-c:a aac <scratch>/narration.m4a` (child_process, detached=false, pid
recorded). Returns `{ id, path, tabId, createdAt }`.

**Re-entrant**: if a recording is already in progress, the previous one is
finalized first (stopped + saved to its reserved path, through the same
finalize path as `browser_recording_stop`) and the new recording starts
immediately. The result carries the outcome of that prior stop —
`stoppedPrevious: { id, ok, path, note }` in the structured content (omitted
when nothing was in progress) and a ` — previous recording <id> stopped at
<path>` / ` — previous recording <id> could NOT be finalized (<note>)`
suffix in the text — whether the start succeeds or fails. A `path`/argument
error aborts BEFORE the prior recording is touched.

#### `browser_recording_stop` {}

spacesd `stop_recording` → `structuredContent.last_video_path`; SIGINT the
ffmpeg capture, wait for exit (≤5s, then SIGKILL); if `narration.m4a` exists
with a real audio stream (ffprobe), mux
`ffmpeg -y -i <video> -i <narration.m4a> -map 0:v -map 1:a -c:v copy -c:a aac -shortest <path>`
straight to the reserved path (copy without audio otherwise). If spacesd's
stop fails, the audio is still killed and the failure is reported honestly.
Result: `{ id, tabId, path, mimeType:"video/mp4", sizeBytes, createdAt,
muxed }` — `path` is the finished artifact, ready where it was asked for.

#### `browser_list` {}

`{ tabs: [{ tabId, url, title, active }] }` from the bind-mode state.

#### `browser_close` {}

`kill_app {pid}` on the driver-owned browser + clear module browser state.
**Tab state does not survive** — the process is gone; open a new browser with
`browser_open`. (Only the driver-owned browser is killed; it is the one
`browser_open` launched. A recording in progress is not stopped by this —
stop it explicitly first if you care.)

#### `browser_fullscreen` {}

Guest bash `xdotool windowactivate --sync <windowId> && xdotool key F11`; on
failure fall back to `xdotool windowmaximize <windowId>` (and report the
fallback). Whole-window state, not tab state. Returns the window bounds after
(`list_windows` filtered to the id) + `{ method:"f11"|"windowmaximize", windowId, bounds }`.

#### `browser_narrate` { text, voice?, blocking? }

Spawns the in-image thin client `/usr/local/bin/voice say [--voice <voice>] [--async] <text>`
(env `VOICE_TTS_URL` is its endpoint).

- `blocking` (default `false`) — non-blocking (default): the audio plays in
  the background; the call returns as soon as the client hands the wav to
  `paplay`, never waiting on playback, and the response includes the total
  duration of the returned audio — `duration_seconds` in the structured
  content, `(audio Ns)` in the text — so the caller can sequence the next
  step past the end of the narration. `blocking:true` waits for playback to
  finish first (text in, sound in, done).
- Returns `{ spoken:true, voice, text }` plus `duration_seconds` (the total
  duration of the returned audio) whenever the client reports one — i.e. the
  fetched wav parsed; on client failure (missing binary, fetch/playback
  error) returns `isError` with the client's stderr.
- In non-blocking mode a `paplay` failure (missing client, playback error)
  is not reported — the caller sees the duration and a success result;
  only the blocking mode surfaces playback errors.
- When recording, narration is captured through the sandbox pulse monitor
  into the mp4 (see `browser_recording_start`) — non-blocking narration is
  just as capturable, just unsequenced; use the returned duration (or
  `blocking:true`) before the recording stop.

### Guest-path semantics

- **Voice / narration**: `browser_narrate` uses the fixed guest path
  `/usr/local/bin/voice` (see `desktop/voice/voice.c` — thin TTS client,
  `VOICE_TTS_URL` is the endpoint). The mp4 capture path is:
  `ffmpeg -f pulse -i cua_desktop.monitor` → `narration.m4a` → muxed into the
  final mp4 by `browser_recording_stop`. Narration is played through the sandbox
  speaker (`paplay`), never the host.
- **Recording**: the transient video lives in spacesd's `last_video_path`
  (a scratch dir under `/tmp/browser-recording/`); the ffmpeg audio capture
  is a plain file beside it (`narration.m4a`); the finished narrated mp4 is
  written directly to the `path` reserved at `browser_recording_start`.
  `browser_recording_stop` is idempotent-safe (a second stop reports
  `no recording in progress`).
- **Fullscreen/resize** run through guest bash with execd's session env
  (DISPLAY inherited from the entrypoint), so they operate on the guest's
  X server, not the host's.

### Session-lease note

Named lifecycle sessions are lease-scoped: the named session `agent` is bound
to the ONE spacesd lease this execd process initialized at first browser call.
If a tool call answers a session refusal (`refusal.code == "session_ended"`),
execd re-issues `start_session` **once** and retries. Note that the named
session can therefore only be re-created as long as the lease survives — the
lease is owned by this process's first browser call.

## Transport & auth

- **Streamable-HTTP JSON-RPC at `POST /mcp`** — the same minimal subset our
  mcp-driver already speaks: `initialize` (protocolVersion `2025-03-26`),
  `notifications/initialized` (202, empty), `tools/list`, `tools/call`.
  Plain-JSON responses (`Accept: application/json` suffices); SSE never
  required. **Stateless** — no session ids, no cookies (per-request
  handshake, identical to the mcp-driver contract).
- **Auth: `Authorization: Bearer <CUA_ENV_TOKEN>`** — the same per-sandbox
  token spacesd uses (HMAC-SHA256(web/.cua-secret, containerId), injected at
  create). 401 `missing or invalid bearer token` otherwise. Trust model
  unchanged: the token already grants full GUI control; arbitrary guest shell
  is no escalation. Bind **0.0.0.0:3213** in-guest (required for the Apple
  publish mapping to reach it; loopback exposure is enforced host-side by
  `-p` publishing).
- Errors follow the sandbox2 envelope style at the JSON-RPC layer: unknown
  tool → `-32601`; missing/malformed params → `-32602`; internal spawn crash →
  `isError: true` result (never a hung request; every request answers).

## Transport: stdio (0.2)

The same tool set (serverInfo **0.2.0**, same dispatch semantics,
same tool registry — zero tool-semantics drift; the gated browser tools are
present iff `CUA_BROWSER_TOOLS=1` at boot) also speaks
**newline-delimited JSON-RPC 2.0 over stdin/stdout** so the HOST can spawn it
as its own child for HOST agent stages.

- **Activation**: CLI flag `--stdio` OR env `EXECD_TRANSPORT=stdio`. Absent
  both → the streamable-HTTP server EXACTLY as before (byte-identical boot
  line, auth, behavior). `PORT`/hostname args are ignored in stdio mode —
  **no HTTP listener is bound at all**.
- **Framing**: read stdin line by line; each COMPLETE line (terminated `\n`)
  is one JSON-RPC 2.0 message; responses go to stdout as ONE line each —
  `JSON.stringify(body)` (never embedded newlines) + `\n`.
  **One-line-response invariant**: every response contains exactly one `\n`
  and it is terminal. Blank (whitespace-only) lines are skipped silently; a
  partial trailing line waits for the rest of the line and at EOF is
  discarded — incomplete input never emits.
- **Dispatch**: the SAME dispatchRpc semantics as HTTP — initialize
  (stateless handshake answer, protocolVersion `2025-03-26`, serverInfo
  0.2.0, same instructions string), `notifications/initialized` →
  **NO output at all** (notification-silence invariant — true for every
  notification), `tools/list` → `[bash, read, write]`, `tools/call` → result
  or JSON-RPC error with the SAME codes: unknown tool `-32601`, bad params
  `-32602`, malformed JSON `-32700` / bad envelope `-32600`, crashing
  handler `-32603` INTERNAL_ERROR (the pipe must never hang).
- **Concurrency**: lines may arrive while an earlier tools/call is still
  running (pi can issue parallel tool calls) — dispatch is asynchronous;
  each response is written when its own result settles (interleaved
  completion order is legal; the JSON-RPC `id` pairs each response). A
  strictly-serial loop is a BUG (one slow bash call would wedge the session).
  In flight is capped at **8**; lines beyond the cap queue FIFO.
- **Auth: NONE** in stdio mode — the pipe is the trust boundary (parent and
  child share a process tree; there is no reachable network surface).
- **Lifecycle**: stdin EOF → `stop()` (group-kill any tracked children) →
  exit 0. SIGTERM/SIGINT → the same stop + exit 0 (same shutdown as HTTP).
  Responses for calls still in flight at EOF are discarded (the reader is
  gone).
- **Logs: stderr ONLY** — boot line
  `[execd] stdio mode — newline-delimited JSON-RPC on stdin/stdout`;
  stdout carries NOTHING but response lines.

`startExecdStdio()` in `index.mjs` (next to `startExecd`) returns
`{ handleLine, run, stop }`: `handleLine(text) → Promise<string|null>` is the
per-line dispatcher the loop uses (in-process-testable: returns the response
line — `JSON.stringify(body)` + `\n` — or null for silence); `run()` is the
real stdin loop (framing, ≤8-in-flight FIFO pump, EOF → stop → exit 0);
`stop()` group-kills tracked children. Options `{ token, tmpdir }` are
accepted for call-site symmetry and ignored (no auth; temp files honor
`EXECD_TMPDIR` as before).

## initialize (0.2)

`serverInfo: { name: 'execd', version: '0.2.0' }`; `instructions`:
"Three tools: bash, read, write — one-shot shell execution and file
primitives in the sandbox (pi-harness semantics). Stateless server: perform
the initialize handshake per request." (gate off) /
"Eighteen tools: bash, read, write + 15 gated browser tools (CUA_BROWSER_TOOLS=1) — one-shot shell execution, file primitives and browser automation (pi-harness semantics). Stateless server: perform the initialize handshake per request." (gate on)

## Orchestration API integration (batch 2.1 surface changes)

- `POST /api/orchestration/sandboxes` and GET list/detail responses gain
  **`execPort`** (+ `execUrl` = `http://127.0.0.1:<execPort>/mcp`) — published
  at create alongside mcpPort (`-p <execPort>:3213`, same bind-:0-and-close
  host-port allocation). Records created before this change have
  `execPort: null` — consumers must tolerate absence (see AJCS note).
- **Clone semantics CHANGED (fixes the desktop-user invisibility bug):**
  repos clone as the **`desktop` user** (`container exec -u desktop`) into
  **`/home/desktop/repos/<name>`** (was `/root/repos/<name>` — 0700 root,
  invisible to the session user; the smoke agent only survived via
  discovered NOPASSWD sudo). `repos[].path` carries the new guest path.
  The entrypoint pre-creates `/home/desktop/repos` (desktop-owned).
- Git identity pre-provisioned: the entrypoint writes
  `/home/desktop/.gitconfig` — `user.name = psicom-<containerId-prefix>`,
  `user.email = psicom@localhost`, `init.defaultBranch = main` — so agents
  never juggle `-c user.name/email` flags (they may still override per-command).
- DELETE/stop/reconcile behavior unchanged (execd dies with the container).

## mcp-driver facade (batch 2.2 surface addition)

Sibling endpoints proxy the exec surface (same minting/gating as the GUI
facade — unknown id 404, not-ready 409, token minted internally, never
returned):

```
GET  /api/orchestration/sandboxes/:id/exec/tools       → proxy of execd tools/list
POST /api/orchestration/sandboxes/:id/exec/tools/bash  → proxy of tools/call {arguments:{command,...}}
POST /api/orchestration/sandboxes/:id/exec/rpc         → arbitrary JSON-RPC passthrough (escape hatch)
```

`MCP_DRIVER_TIMEOUT_MS` applies unchanged; 504 = outcome unknown
(a timed-out exec may still have executed — non-idempotent, no blind retry).

## AJCS integration (batch 3.3 surface changes)

- sandbox2 client: create/detail plumbing carries `execPort`/`execUrl` →
  `sandboxRef` gains `execUrl` (null when the sandbox predates execd).
- `runShellStep`: when `sandboxRef.execUrl` is present, call execd's `bash`
  DIRECTLY via the exec facade (no discovery — it is our own server with a
  known tool). Fallback when absent: the existing GUI-surface discovery
  (`EXEC_TOOL_EXACT`/regex over spacesd tools) unchanged — images without
  execd keep their honest-failure path.
- pi launcher (`runPiAgent`): new optional `execUrl` param; when present the
  child's `mcp.json` gains a second server entry —

  ```jsonc
  "exec": { "url": "<execUrl>",
            "headers": { "Authorization": "Bearer ${PI_MCP_BEARER_TOKEN}" },
            "exposure": "direct",
            "description": "sandbox2 execd — the agent's shell (pi bash semantics)" }
  ```

  pi names MCP tools `mcp__<server>__<tool>` → the agent sees
  **`mcp__exec__bash`** (the GUI tools remain `mcp__cua-driver__*`).
- Agentfile render context (§17) gains the **`sandbox`** branch — the
  normalized Agentfile sandbox at registration time, with clone paths
  precomputed by the loader using the SAME convention as the orchestration
  API (`/home/desktop/repos/<basename-sanitized>`, `-2` collision suffix):

  ```yaml
  system_prompt: |
    Your repo clone is at <%= sandbox.repos.0.path %>.
  ```

  Array numeric-index access works with the existing dotted-path grammar
  (`'0' in [...]` → true); key names with dashes are NOT path-addressable —
  single-repo stages (the dominant case) use `repos.0.path`.

## Jobfile `shell:` steps

Unchanged shape (`shell: <command string>`); they now EXECUTE for real
against execd's bash via the driver (output journaled, truncated 2000 chars;
non-zero exit fails the stage per the spine rule).

## Testing

- execd unit tests (bun test): happy path, timeout group-kill, truncation +
  temp file, exit codes (0/1/signal), cwd default/missing, auth 401, MCP
  handshake subset (initialize/list/call, unknown tool -32601, bad params
  -32602).
- stdio tests (bun test, two layers):
  - **In-process** (`startExecdStdio().handleLine` — no child): initialize
    answer shape; `notifications/initialized` → null (no output);
    `tools/list` = [bash, read, write]; tools/call bash (`echo hi` → exit 0),
    read (a tmp file), write (a tmp file); unknown tool → -32601; bad params
    → -32602; malformed JSON line → -32700; blank lines silent; concurrent
    dispatch (a `sleep 0.3` bash and an `echo fast` issued together — the
    fast response settles FIRST, proving non-serial dispatch; ids pair);
    one-line-response invariant asserted on every response (exactly one
    `\n`, terminal).
  - **Child-spawn integration (REAL pipe)**: `bun <repo>/desktop/execd/index.mjs
    --stdio` — initialize → tools/list → a write → a read-back of what write
    created → bash `rm` of it → stdin end → exit code 0 within a bounded
    window; stderr carried the boot line; stdout carried ONLY JSON lines
    (every line parses; no partial tail, no stray lines); no HTTP listener
    (`PORT` set + ignored → connect refused). `EXECD_TRANSPORT=stdio` env
    equivalent (initialize only). Bounded-concurrency probe: 8 slow + 2 fast
    concurrent calls all answered, ids paired. HTTP regression: no flag/env
    → the HTTP server boots, `/healthz` answers, SIGTERM exits 0.
  - **resolveCwd chain**: `EXECD_DEFAULT_CWD` unset → bash `pwd` = homedir;
    set → wins (in-process, both transports share the chain).
- read tests: full file, offset+limit windows, all three truncation-notice
  formats (>2000-line file and >50KB file), offset-beyond-EOF exact message,
  missing file isError, image-magic detection note, relative path + default
  cwd, `~` expansion, AM/PM + curly-quote read variants.
- write tests: new file with auto parents, overwrite, same-path concurrent
  serialization (5 concurrent writes, no corruption), relative path, ENOTDIR
  error.
- wiring tests: tools/list order + schemas, -32601 unknown tool, -32602
  malformed params for read and write.
- orchestration tests: execPort allocated/published/recorded; facade proxy
  (tools + call + rpc); clone path/user.
- AJCS tests: sandboxRef.execUrl plumbing; runShellStep via exec facade
  (hermetic seam); fallback discovery preserved; render context sandbox
  injection (`<%= sandbox.repos.0.path %>` renders the precomputed path).
- Live smoke (opt-in, NOT in bun test — see the mcp-driver busy-wait open
  issue): image rebuild + real sandbox + bash date → file → commit → push.

## Limitations (v0)

- Foreground one-shot only; no persistent sessions, no streaming updates
  (deferred: `bash_bg`/`bash_wait`, pi interactive-shell lineage — add when a
  job needs a long-lived server).
- No per-call env injection (v0).
- `read` v0 does NOT process images (no photon in execd): images are detected
  and reported as text notes; no resize, no image blocks, no vision payloads.
- execd availability is best-effort like spacesd: if the process dies, exec
  calls fail (`upstream_error` at the facade) — recreate the stage sandbox.
