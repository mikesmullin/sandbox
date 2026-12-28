# sbox-b — the sandbox backend

The headless half of **sbox**: it owns the sandbox lifecycle, the AJCS
orchestration API, and the two agent planes. It serves no HTML — the wall UI
is [`sbox-a`](../sbox-a), which proxies `/api/*` here.

**📖 User guide:** <https://mikesmullin.github.io/sandbox/> — a self-contained tour of the whole sandbox project.

A **sandbox** is a container: an isolated machine with its own filesystem,
its own ports, and an agent surface on the inside. Which engine actually runs
it is an implementation detail behind one seam — podman and Apple Containers
today, room for others later — and nothing above that seam knows which one it
got.

![The wall](docs/screenshot.png)

Two sandboxes: a `headless` shell box on the left, a `headed` desktop on the
right streaming H.264 over a WebSocket. The right one is **active** — the one
the host MCP tools act on when a client names none.

## Stack

| Component | Inside the sandbox | Outside |
|-----------|--------------------|---------|
| **Display server** | Xvfb (no network listener) | — |
| **Window manager** | Openbox 3.6 (Turquoise-Nights) | — |
| **Terminal** | Terminator | — |
| **Browser** | Chromium | — |
| **JS runtime** | Bun | — |
| **Audio** | PipeWire (null sink `cua_desktop` + virtual mic) | — |
| **Agent daemon** | cua-spacesd :3211 MCP/gRPC + :3212/udp QUIC | — |
| **Guest exec** | execd :3213 (one `bash` tool, pi semantics) | — |
| **Human viewer** | cua-spacesd `/viewer` (H.264+Opus over WS) | sbox-a tiles iframe it |

## Run it

```bash
./desktop/build-spacesd.sh                        # 1. the guest daemon (once)
podman build -t sbox-desktop:latest -f desktop/Containerfile desktop/
blood build sbox.main -o .build/sbox-b && ./.build/sbox-b   # 2. the backend  :3000
cd ../sbox-a && ./dev.sh                          # 3. the wall     :3010
```

Then open <http://127.0.0.1:3010/> and click **+ new box**.

`HOST` and `PORT` override the bind (default `127.0.0.1:3000`).
`SANDBOX_IMAGE` overrides the image the wall filters on and creates from.

## The API

### Wall plane (what sbox-a calls)

```
GET    /api/containers              list sandbox containers + readiness
POST   /api/containers              create + start one
DELETE /api/containers/:id          stop + delete
GET    /api/containers/:id/viewer   mint a fresh viewer ticket → iframe URL
GET    /api/containers/:id/screen   the desktop as a 480px JPEG (ETag / 304)
POST   /api/containers/:id/screen   mint a one-use ticket → WebSocket URL, full size + input
GET    /api/config                  the SPA's slice of config.yaml
GET    /healthz
```

### Orchestration plane (AJCS — `docs/orchestration-contract.md`)

```
POST   /api/orchestration/sandboxes       create + boot (202, then poll)
GET    /api/orchestration/sandboxes       list tracked sandboxes (no tokens)
GET    /api/orchestration/sandboxes/:id   detail (includes the sandbox token)
DELETE /api/orchestration/sandboxes/:id   stop + delete (volumes persist)
GET    /api/orchestration/healthz
```

The lifecycle is a background pipeline: `creating → starting → cloning →
ready`, persisted to `tmp/orchestration-state.json` and reconciled against the
container CLI on every read — the CLI is the source of truth for whether a
sandbox still exists.

### Host MCP plane — `POST /mcp`

One Streamable-HTTP MCP endpoint that manages the pool and puts the three
harness hands inside the active sandbox. This is the surface a `claude` or
`codex` CLI on another machine attaches to.

| tool | acts on |
|---|---|
| `sandbox_create` | the pool — builds and boots, **blocks until ready** |
| `sandbox_list` | the pool |
| `sandbox_use` | the pool — moves the active cursor |
| `sandbox_destroy` | the pool |
| `sandbox_screenshot` | a sandbox desktop (headed only) |
| `read` / `write` / `bash` | the **active** sandbox, through execd |

Every call requires `Authorization: Bearer <token>`, including on loopback.
The token is generated once into `.sbox-lan-token` (0600, gitignored) and
printed on creation.

`GET /api/journal?after=<seq>` tails the tool-call log: every call, from every
client, with arguments, outcome and duration. The wall's log pane reads it.

### Agent planes (`docs/mcp-driver-contract.md`, `docs/execd-contract.md`)

```
GET  …/sandboxes/:id/mcp/tools         spacesd tools/list  (~73 desktop tools)
POST …/sandboxes/:id/mcp/tools/:name   spacesd tools/call
POST …/sandboxes/:id/mcp/rpc           JSON-RPC passthrough
GET  …/sandboxes/:id/exec/tools        execd tools/list    (bash, read, write)
POST …/sandboxes/:id/exec/tools/bash   execd tools/call
POST …/sandboxes/:id/exec/rpc          JSON-RPC passthrough
```

One HTTP request = one MCP request. The driver holds no session state: the
initialize handshake runs per request, and the per-sandbox bearer token is
recomputed as `HMAC-SHA256(.cua-secret, containerId)` — never persisted,
never echoed.

## The image matrix

| kind | contents | ready when | size | boot |
|---|---|---|---|---|
| `headed` | Xvfb, Openbox, Chromium, PipeWire, cua-spacesd, execd | spacesd `/health` on 3211 | ~2.0 GB | ~20-30s |
| `headless` | shell + execd. No X, no browser, no audio, no spacesd | execd `/healthz` on 3213 | ~167 MB | ~1s |

`image` on a create names a **kind**, not an image reference — letting a caller
name an arbitrary image is a much larger trust decision than picking a row of
a matrix the host built itself, and this plane faces the LAN.

```bash
podman build -t sbox-desktop:latest -f desktop/Containerfile          desktop/
podman build -t sbox-headless:latest -f desktop/Containerfile.headless desktop/
```

`SANDBOX_IMAGE` and `SANDBOX_IMAGE_HEADLESS` override the two tags.

## The viewer plane on the LAN

The control plane stays loopback (`HOST`, default `127.0.0.1:3000`) and every
sandbox port is published on `127.0.0.1` only. To watch a sandbox desktop from
another device, `config.yaml` names one LAN address for the viewer plane:

```yaml
viewer:
  host: "10.1.10.49"   # what LAN clients are told to dial
  port: 3100           # the viewer listener
  fps: 15              # optional cap (default 15)
```

sbox-b then serves the viewer on **two listeners**:

| client | URL | why |
|---|---|---|
| same machine | `http://127.0.0.1:3100/s/<sandbox>/viewer/…` | loopback is already a secure context |
| LAN | `https://<host>:3100/s/<sandbox>/viewer/…` | HTTPS is a secure context |

The scheme matters: **WebCodecs is secure-context-only**. On a plain
`http://<lan-ip>` page `VideoDecoder` does not exist, the viewer falls back to
PNG frames, and the sandbox offers H.264/BGRA only — the session dies with
`no acceptable codec`. Loopback and HTTPS both keep WebCodecs. The LAN
certificate is self-signed, generated once into `.viewer-tls/` (gitignored);
a browser must accept it once per device.

Which listener a client gets is decided by the caller's **origin**, passed as
`?origin=…` on `GET /api/containers/:id/viewer` (the chat UI sends its own
`window.location.origin`). A loopback origin gets the loopback URL, anything
else the HTTPS one.

The proxy forwards exactly the viewer's own surface to that sandbox's
loopback port:

- `/viewer` and `/viewer/*` (the page and its assets), `/files`, `/media`
  (video and keyboard/mouse ride this WebSocket);
- `StreamService` (`OpenMedia`, `ListTargets`, `SetPreferences`),
  `ComputerService` (`Get`/`SetClipboard`), `PresenceService` (`Join`,
  `Leave`), `SystemService.GetCapabilities` and `FilesystemService`.

Everything else is refused with 403 — in particular `/mcp`, `ProcessService`,
`DriverService`, `SystemService.Init`, the tunnel/hotspot/spawn/volume
sockets — so agent tool calls remain loopback-only even though the desktop is
reachable from the LAN. The page needs a viewer ticket (minted per load) for
every call; without `viewer.host` the URL stays loopback HTTP as before.

The viewer page's CSP allows the configured origin as a frame ancestor
(`desktop/build-spacesd.sh` reads the same `viewer.host`), so the chat UI can
iframe it. Sandboxes created before an image rebuild keep the old CSP and stay
loopback-only until recreated.

### The JPEG screen

A wall of many desktops is too heavy for the viewer above: each one is a video
session. `/screen` is the light way to the same desktop (`src/screen.blood`):

| | read-only | read-write |
|---|---|---|
| ask | `GET /api/containers/:id/screen` | `POST /api/containers/:id/screen?origin=…` → `{"url":"ws…/s/<sandbox>/screen?ticket=…"}` |
| picture | 480px wide, one per second at most | 1:1, `viewer.fps` (default 15) at most |
| connection | none: ask again with `If-None-Match`, 304 when nothing moved | one WebSocket |
| input | none | mouse and keyboard, through `xdotool` |

All viewers of a desktop share one capture per size, which starts with the first
of them and ends a few seconds after the last. A screen that does not change
sends nothing. The ticket works once, within 30 seconds, for its sandbox only.

On the WebSocket each binary message is one JPEG. The next one comes after the
client says `{"t":"ok"}`, so a slow client gets fewer pictures and never old
ones. Input is one JSON object per message, with `x` and `y` in pixels of the
desktop:

```
{"t":"move","x":10,"y":20}            {"t":"down","b":1,"x":10,"y":20}   {"t":"up","b":1,"x":10,"y":20}
{"t":"wheel","dx":0,"dy":1,"x":10,"y":20}
{"t":"keydown","key":"Enter"}         {"t":"keyup","key":"Enter"}        {"t":"text","s":"typed as it is"}
{"t":"release"}                       every key and button comes up, as it does when the client leaves
```

## Exposing it to the network

`sbox-lan` is the gateway: it publishes **exactly `POST /mcp`** and nothing
else, so the backend's unauthenticated `/api/*` surface stays on loopback.

```bash
blood build sbox.lan.main -o .build/sbox-lan
./.build/sbox-lan            # 127.0.0.1:7777 (default)
./.build/sbox-lan --lan      # 0.0.0.0:7777
```

It is a separate binary because it is a separate trust boundary. Binding the
backend wider instead would publish the whole REST API alongside the
authenticated MCP endpoint.

The posture this is built for: the host never dials out and never echoes a
shell. It listens for an ordinary HTTP application protocol — the same
artifact class as any other MCP server — and every side effect lands inside a
container whose reachability into the host is a mount declared at create.

## Layout

```
sbox-b/
├── package.blood                 toolchain pin and the `tls` dependency
├── src/
│   ├── main.blood                route table (order matters — see below), wall plane, workers
│   ├── app.blood                 the state every worker shares
│   ├── config.blood              config.yaml (a small YAML subset) and the environment
│   ├── util.blood                ports, randomness, timestamps, JSON helpers
│   ├── http.blood                hand-rolled HTTP/1.1, both directions
│   ├── wire.blood                one non-blocking connection, plain or TLS
│   ├── container_cli.blood       THE RUNTIME PORT — Apple `container` ⇄ podman, image matrix
│   ├── containers.blood          lifecycle, HMAC tokens, readiness, viewer URLs
│   ├── viewer.blood              the viewer plane: allow-list proxy, TLS
│   ├── screen.blood              the desktop as JPEG: small to look at, full size to use
│   ├── orchestration.blood       AJCS lifecycle (with validate.blood and store.blood)
│   ├── driver.blood              the two agent facades
│   ├── spacesd.blood             gRPC-Web + hand-rolled protobuf (viewer tickets)
│   ├── mcp.blood                 THE HOST MCP TOOL SERVER (pool + hands)
│   ├── journal.blood             the tool-call feed the wall tails
│   ├── snapshots.blood           best-effort desktop PNG capture
│   └── lan.blood                 sbox-lan, the LAN gateway (only POST /mcp)
├── desktop/                      the guest image (Containerfile + assets)
├── docs/                         the three API contracts
└── spike/                        upstream reference material — see spike/README.md
```

Routes are matched by prefix **in registration order**, so the two
orchestration entries must precede the `/api/` catch-all; the catch-all would
otherwise 404 them.

## Container runtimes

Sandboxes are the portable concept; the engine under them is swappable.
`src/container_cli.blood` is the one seam that knows the difference — every
other module issues the same calls and never learns which engine answered.

| Engine | Status | Notes |
|---|---|---|
| **podman** | supported | Linux; the development default |
| **docker** | supported | same adapter as podman |
| **Apple Containers** (`container`) | supported | macOS; where the project started |
| others | not yet | the adapter is one `match` arm wide |

`SANDBOX_RUNTIME` forces a choice; otherwise the first of `container`,
`podman`, `docker` on `PATH` wins.

Internally the modules speak one fixed vocabulary — `ls`, `inspect`, `create
-p h:g -c N -m MEM --name ID -e K=V IMAGE`, `start|stop|rm`, `volume create`,
`exec`. It is Apple's argv spelling for historical reasons (that CLI came
first), and is now simply *the* internal dialect: the adapter translates it
outward and translates results back, so adding an engine means teaching this
one file, not auditing the rest.

What the podman/docker arm actually does:

| internal call | becomes |
|---|---|
| `ls` (table) | `ps --format json`, re-emitted as that table |
| `inspect` | `inspect`, reshaped to `[{status.state, configuration.publishedPorts}]` |
| `-c <n>` | `--cpus <n>` (podman's `-c` is cpu-shares, a different knob) |
| `-p h:g` | `-p 127.0.0.1:h:g` |
| image `foo:bar` | `localhost/foo:bar`, normalized back |

`create`, `start`, `stop`, `rm`, `exec` and `volume create` are already
compatible and pass through untouched.

Sandboxes are created with `--userns=keep-id --user 0`: the host user is mapped
to guest uid 1000 (`desktop`), so a bind-mounted checkout — and the shared
`.git` it points at — belongs to the guest user and plain `git` inside the
container writes files the host user still owns. The container process itself
stays uid 0 (a subordinate id) so the entrypoint can still prepare `/run`,
dbus and the like; `sudo` inside a sandbox therefore runs as *that* subordinate
id, not as the host user, and must not be used for repo work.

### One portability rule worth knowing

**A sandbox is reachable only on its published loopback ports.** Container
addresses are not routable from the host on any engine — Apple Containers
publishes to `127.0.0.1` only, and rootless podman gives the container no
host-visible address at all (the wall shows `-`). Everything — the viewer,
the agent planes, the readiness probe — goes through a published port on
loopback. Code that reaches for a container IP is code that will not survive
the next engine. Cross-device viewing does not change that: sbox-b's viewer
plane proxies to loopback rather than publishing anything wider.

## Gotchas

### A musl build of cua-spacesd is headless unless patched
Upstream treats **any musl build as the static headless guest daemon**:
`crates/cua-spacesd/build.rs` sets a `cua_headless` cfg when the target env is
musl, and the manifest then drops `cua-spacesd-desktop`, `cua-spacesd-doctor`
and `platform-linux`. An unpatched Alpine build stubs Computer, Windows,
Accessibility, Stream and Presence: the viewer reports *"this cua-spacesd build
has no desktop provider"* and `/mcp tools/list` answers 501.

This bites on every host that builds an Alpine image, Mac included.
`desktop/build-spacesd.sh` un-gates it, and separately restores the viewer CSP
relaxation (upstream hardcodes `frame-ancestors 'none'`, which blanks every
wall tile while a standalone viewer tab renders fine). Both patches fail the
build loudly if upstream moves an anchor, rather than silently shipping a
headless or un-embeddable binary again.

Because the desktop build links libX11/Xi/Xtst/xkbcommon/opus and Alpine ships
no static archives for them, the binary is **dynamically linked** against musl
(`RUSTFLAGS=-C target-feature=-crt-static`) rather than the stock `-static-pie`.
The image installs exactly those libraries.

### Audio is load-bearing for viewer sessions
The browser viewer requests an audio track by default; without PipeWire,
`OpenMedia` fails wholesale and the viewer never attaches (silent black canvas
+ retry loop). The image ships headless PipeWire (`start-audio.sh`); don't
remove it. `&audio=none` in the viewer hash is the escape hatch — `audio=off`
only mutes, it still requests the track.

### Viewer tickets are minted fresh per tile load
They are short-lived, single-flow credentials. Reusing one across rapid
reloads is unreliable, so the SPA re-mints on READY transitions and tile
(re)mounts. The browser never sees the env token.

### The APK cache is opt-in
`--build-arg APK_CACHE=<base-url>` points the image build at a local Alpine
mirror. It is off by default because a mirror address is host-specific: the
usual value, `http://192.168.64.1:3142`, is the host side of the Apple VM
bridge and on any other host routes out the default gateway, stalling every
apk index fetch until it times out.

### Named volumes mount root-owned
A fresh named volume is owned by root while the guest session runs as
`desktop`, so a sandbox cannot write to its own mount until something chowns
it. True on every engine.

### machine-id is baked into the image
spacesd's machine identity comes from `/etc/machine-id`, generated once at
image build, so every container from an image reports the same id. Cosmetic
for single-user loopback; regenerate per container in the entrypoint if it
ever matters.

## Related

- [`sbox-a`](../sbox-a) — the wall UI (Rust → wasm) that drives this backend.
- [github.com/mikesmullin/sandbox](https://github.com/mikesmullin/sandbox) —
  the predecessor: a feature-dense multi-pod K8s sandbox with tiled desktop
  streaming, GitLab, GPU passthrough and an MCP host-coordinator. sbox trades
  that density for one container runtime and a viewer that looks right.

### `network: false` is refused, not honoured

The field is accepted and the value is rejected. Disabling the container
network also disables **published ports** (verified: `--network none` with
`-p` yields no listener), and the agent plane is reached through a published
port — so the sandbox would boot fine and then time out at readiness.
Unreachable is not isolated.

The real implementation is execd's stdio transport (`docs/execd-contract.md`):
drive the guest over `container exec` instead of TCP and the network becomes
genuinely optional. Until the driver speaks that transport, refusing beats
shipping an option that silently breaks.

### spacesd has no tool called `screenshot`

The capture primitive is `get_desktop_state` — *"Capture the full display in
the desktop action coordinate frame … use the returned PNG directly as the
coordinate source for actions"*. `sandbox_screenshot` calls that, so the frame
it returns is the one a click would be aimed against.

## References

- [chat / harness](https://github.com/mikesmullin/chat) — the conversation app that drives sandboxed sessions.
- [factory](https://github.com/mikesmullin/factory) — the factory app whose runs use the sandbox.
- [angela](https://github.com/mikesmullin/angela) — the conversation engine.
- [agl](https://github.com/mikesmullin/agl) — the agent/model config layer.
- [aigw](https://github.com/mikesmullin/aigw) — inference routing, model+runtime swapping, and GPU allocations.
