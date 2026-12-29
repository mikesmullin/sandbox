# sbox — a pool of sandboxes

One binary, `sbox`, with two roles:

```mermaid
graph LR
  client -->|uses| hub
  provider -->|registers with| hub
```

| start it as | what it does |
|---|---|
| `sbox --hub --provider` | a hub that also runs sandboxes on its own machine. The local setup |
| `sbox --hub` | a hub only: the API and the pages. It runs no sandbox, and passes each request to the right provider |
| `sbox --provider` | a provider only: it lends its machine to a hub elsewhere. It opens no port |

See [The pool](#the-pool) for more than one machine.

It owns the sandbox lifecycle, the AJCS orchestration API, and the two agent
planes. It is a Blood web app on the **vein**
engine: every route, table, page and component is one YAML file in `units/`,
and Blood does the work that a statement cannot. It has its own pages, and
[`sbox-a`](../sbox-a) can still proxy `/api/*` here.

| page | what is there |
|---|---|
| `/` | every sandbox with a small live picture; an open one takes the mouse and the keyboard |
| `/providers` | the machines of the pool, and how to add one |
| `/journal` | every MCP tool call, live |
| `/storybook` | the components, each in every state |
| `/db` | the tables, their rows, and SQL that only reads |
| `/api` | the routes, and a form to try each one (`/openapi.json` has the same) |

**📖 User guide:** <https://mikesmullin.github.io/sandbox/> — a self-contained tour of the whole sandbox project.

A **sandbox** is an isolated machine with its own filesystem, its own ports, and
an agent surface on the inside. There are two types:

- a **container** shares the kernel of its machine and starts from podman, docker
  or Apple Containers. Which one is a setting, and nothing above that seam knows
  which one it got.
- a **VM** has a kernel of its own, in [Firecracker](https://firecracker-microvm.github.io/).
  It can start again with other CPUs and memory, and go back to a snapshot. See
  [VMs](#vms).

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
| **Human viewer** | cua-spacesd `/viewer` (H.264+Opus over WS) | *Video viewer* on the page of a sandbox; sbox-a tiles iframe it |

## Run it

```bash
./desktop/build-spacesd.sh                        # 1. the guest daemon (once)
podman build -t sbox-desktop:latest -f desktop/Containerfile desktop/
./scripts/dev.sh                                  # 2. build, run, and build again on a change  :3000
```

Then open <http://127.0.0.1:3000/> and click **New sandbox**.

`dev.sh` takes the roles as arguments, and without any it is a hub with a local
provider. It needs `wasm-ld` for the browser half. A build without it running:

```bash
. scripts/tools.sh && mkdir -p .build && wasm --release && server --release && gateway --release
./.build/sbox --hub --provider                    # in this folder it reads units/ and web/public/ from here
```

The binary carries `units/` and `web/public/` with it, so one file is enough on
another machine. Outside of this folder it unpacks them into `~/.cache/sbox/`.

`sbox-b.service` runs that build as a user unit:
`systemctl --user enable --now $PWD/sbox-b.service`. Its paths name the folder
it was written for.

`PORT` overrides the port (default 3000). `HOST` is `127.0.0.1` (default) or
`0.0.0.0`. On `127.0.0.1` nobody has to say who they are. On `0.0.0.0`, or with
`SBOX_AUTH=1`, everything but `/healthz` and `/openapi.json` needs the token in
`.sbox-lan-token`: a program sends `Authorization: Bearer <token>`, and a
person types it once in the browser.
`SBOX_ROOT` is the folder with `config.yaml`, the secrets and `data/`. The
default is this folder for a hub that starts in it, and otherwise
`~/.local/share/sbox/hub` or `~/.local/share/sbox/provider`. `SBOX_DB` names
another database file.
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

### The pool

```
GET    /api/orchestration/providers       every machine: online, CPUs, memory, sandboxes
DELETE /api/orchestration/providers/:id   forget an offline one and its sandboxes
```

### Orchestration plane (AJCS — `docs/orchestration-contract.md`)

```
POST   /api/orchestration/sandboxes       create + boot (202, then poll)
GET    /api/orchestration/sandboxes       list tracked sandboxes (no tokens)
GET    /api/orchestration/sandboxes/:id   detail (includes the sandbox token)
DELETE /api/orchestration/sandboxes/:id   stop + delete (volumes persist)
POST   /api/orchestration/sandboxes/:id/start   start a stopped one (202); a VM takes {resources}
POST   /api/orchestration/sandboxes/:id/stop    stop it and keep its disk
GET    /api/orchestration/sandboxes/:id/snapshots                  the snapshots of a VM
POST   /api/orchestration/sandboxes/:id/snapshots                  take one: {name}
POST   /api/orchestration/sandboxes/:id/snapshots/:sid/rollback    go back to it
DELETE /api/orchestration/sandboxes/:id/snapshots/:sid             delete it
GET    /api/orchestration/healthz
```

The lifecycle is a background pipeline: `creating → starting → cloning →
ready`, persisted to SQLite (`data/sbox.db`, tables `sandboxes`, `repos`,
`volumes`, `snapshots` and `transitions`). The CLI is the source of truth for whether a
sandbox still exists. The two lists do not wait for it: they answer from SQLite
(`sandboxes`, and `containers` for what runs), and a check in the background
compares that with the CLI. The detail of one sandbox is checked on every read.

A new database takes over the records of `tmp/orchestration-state.json`, the
file of older versions, once. The file stays as it is.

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
client, with arguments, outcome and duration. The last 2000 are in the table
`journal`, so they survive a restart. Long arguments and answers are cut.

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

## The pool

### Add a machine

On the hub, let others in, and read the key:

```yaml
# config.yaml, or ~/.config/sbox/config.yaml
hub_listen: 0.0.0.0        # port 3200. The default is 127.0.0.1
```

```bash
cat .sbox-provider-key     # in SBOX_ROOT of the hub
```

On the other machine, with the binary, podman or docker, and the sandbox images:

```yaml
# ~/.config/sbox/config.yaml
hub: hub.example.com       # an address or a name, with :port when it is not 3200
hub_key: 6f1c….MIIB…
provider:
  name: laptop             # default: the host name
  binds: /home/me/projects # folders that a sandbox may mount, with commas. Default: none
```

```bash
sbox --provider
```

| setting | environment |
|---|---|
| `hub_listen` | `SBOX_HUB_LISTEN` |
| `hub`, `hub_key` | `SBOX_HUB`, `SBOX_HUB_KEY` |
| `provider.name`, `provider.binds` | `SBOX_PROVIDER_NAME`, `SBOX_PROVIDER_BINDS` |
| `auth` | `SBOX_AUTH` |
| `viewer.bind` | `SBOX_VIEWER_BIND` |

The environment wins over `~/.config/sbox/config.yaml`, and that wins over
`config.yaml` in `SBOX_ROOT`. `SANDBOX2_CONFIG_FILE` replaces both files.

### How it works

The **provider calls the hub**, so it can be behind a router or a firewall. It
keeps one control line, which says every few seconds how it is, and 64 free
lines. The hub takes a free line for each request, and for each viewer or screen
connection. All of them are TLS on the port of `hub_listen`.

The provider owns its sandboxes: their records, tokens and volumes stay there,
and they keep running when the hub or the provider stops. The hub remembers
which provider has which sandbox. While a provider is away its sandboxes are in
the lists with the state `offline`, and a request for one is a 503
`provider_offline`. The provider tries again by itself until the hub is back.

### Where a sandbox goes

`"provider": "laptop"` in a create request names the machine, by its name or
its id. Without it the hub takes the one with the fewest running sandboxes per
CPU. A request with `volumes` or `devices` belongs to one machine: it stays on
the hub when the hub is a provider too, and otherwise it has to name one if
several are online.

The images are not copied. A provider without the image tries to pull it, and
the sandbox gets the state `error` when it cannot.

### Who trusts whom

- The key is a password. Whoever has it can join the pool, and then sees the
  work that it gets. It holds the certificate of the hub too, so a provider
  never talks to anybody else.
- A provider lends containers, and not the machine: it refuses devices, and
  every folder that is not in `provider.binds`. The hub's own machine shares
  every folder with its clients, as before.
- To take a machine out for good, delete `.sbox-provider-key` on the hub,
  restart it, and give the new key to the others.

### A hub on a server

```bash
HOST=0.0.0.0 SBOX_HUB_LISTEN=0.0.0.0 sbox --hub
```

Port 3000 is plain HTTP, so the token is readable on the way. Put a proxy with
TLS before it, leave `HOST` as it is, and set `SBOX_AUTH=1`: the hub cannot see
that a proxy makes it public.

`viewer.host` is the name or address that browsers get for the desktops, and
`viewer.bind` the address of the machine to listen on, when that is another one.
Its certificate is self-signed.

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

## VMs

```bash
scripts/vm.sh all                                 # once: Firecracker, a kernel, and both images
curl -X POST localhost:3000/api/orchestration/sandboxes -H 'content-type: application/json' \
  -d '{"type": "vm", "image": "sbox-desktop:latest", "resources": {"cpus": 4, "memory": "4G"}}'
```

`type` is `container` (the default) or `vm`. The names of the images are the same
for both: `scripts/vm.sh image sbox-desktop:latest` makes the VM image from that
container image, with the same programs in it. Run it again after a build of the
container image. VMs that exist keep the image they started with.

The machine needs Linux on x86-64 and the right to use `/dev/kvm`, with `pasta`,
`ip` and `mkfs.ext4`. No root. The kernel build needs a C compiler, `make`,
`flex`, `bison`, `bc` and the headers of libelf.

| | |
|---|---|
| resources | 1 to 32 CPUs, 256M to 64G. Give others with `start`, after a stop |
| disk | the image is read-only and shared. Each VM writes to a sparse disk of its own, 20G at most (`vm.disk`) |
| network | each VM is alone in a network namespace. It reaches the internet, and its ports are on 127.0.0.1 of the machine |
| files | `data/vm/<id>/`, and `~/.local/share/sbox/vm` for what all VMs share (`vm.home` or `SBOX_VM_HOME`) |
| restart of sbox | the VMs go on, as containers do |
| not possible | `volumes`. Use `repos`, or the tools `read` and `write` |

### Snapshots

A snapshot has the memory, the disk and the running programs of one moment. The
VM stands still while it is taken: under a second with 512M of memory, about 3
seconds with 3G. Going back takes about a quarter of a second, also for a
stopped VM, and loses what came after. The VM has the CPUs and the memory of the
snapshot then. Open network connections are gone, and the clock is set right.

A snapshot takes up to the memory of the VM plus what its disk holds. It belongs
to its VM, and is deleted with it.

### A graphics card, or another PCI device

`"devices": ["0000:01:00.0"]` gives a VM that device alone, through VFIO. In
Firecracker 1.19 this is a developer preview. The host cannot use the device
meanwhile, so do not take the card that drives your screen. An administrator
prepares it once per boot, with all devices of its IOMMU group:

```bash
dev=0000:01:00.0
ls /sys/bus/pci/devices/$dev/iommu_group/devices             # repeat the next lines for each one
modprobe vfio-pci
echo $dev > /sys/bus/pci/devices/$dev/driver/unbind
echo vfio-pci > /sys/bus/pci/devices/$dev/driver_override
echo $dev > /sys/bus/pci/drivers_probe
chown YOU /dev/vfio/$(basename $(readlink /sys/bus/pci/devices/$dev/iommu_group))
```

All memory of such a VM stays locked, so the service needs a higher limit. Put
this in `/etc/systemd/system/user@.service.d/memlock.conf`, and
`LimitMEMLOCK=infinity` in `sbox-b.service` too, then log in again:

```ini
[Service]
LimitMEMLOCK=infinity
```

- A VM with a device has no snapshots: Firecracker cannot save its state.
- The device must have MSI-X.
- The images have no driver for graphics cards. Add it to the container image,
  built for the kernel in `scripts/vm.sh`.
- A provider on another machine never lends devices.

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

The hub then serves the viewer on **two listeners**:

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
session. `/screen` is the light way to the same desktop (`server/box/screen.blood`):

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
. scripts/tools.sh && gateway --release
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
├── workspace.blood               the three packages and what their dependencies may do
├── vein/                         the engine: units, templates, styles, expressions (no I/O)
├── web/                          vein for the browser (wasm), and public/ with host.js
├── server/
│   ├── main.blood                the roles, start, routes, live updates, restart
│   ├── door.blood                the token, when the hub is public
│   ├── pack.blood                the units and pages inside the binary
│   ├── routes.blood, errors.blood, world.blood, schema.blood, data.blood
│   │                             API units to HTTP and OpenAPI, table units to SQLite
│   └── box/                      the sandboxes
│       ├── answers.blood         what the routes with `run: box.…` call
│       ├── app.blood             the state every worker shares
│       ├── config.blood          config.yaml (a small YAML subset) and the environment
│       ├── container_cli.blood   THE RUNTIME PORT — Apple `container` ⇄ podman, image matrix
│       ├── containers.blood      lifecycle, HMAC tokens, readiness, viewer URLs
│       ├── orchestration.blood   AJCS lifecycle (with validate.blood and store.blood)
│       ├── vm.blood              THE VMs — Firecracker, disks, network, snapshots
│       ├── power.blood           start, stop, snapshots and rollback over HTTP
│       ├── call.blood            `sbox --call`, which runs a command in a VM
│       ├── legacy.blood          takes over the state file of older versions
│       ├── hub.blood             THE POOL — providers, who has what, where a new one goes
│       ├── provider.blood        the other end: calls the hub, and does what it asks
│       ├── machine.blood         what this machine is and has
│       ├── plane.blood           the threads and listeners
│       ├── viewer.blood          the viewer plane: allow-list proxy, TLS
│       ├── screen.blood          the desktop as JPEG: small to look at, full size to use
│       ├── driver.blood          the two agent facades
│       ├── spacesd.blood         gRPC-Web + hand-rolled protobuf (viewer tickets)
│       ├── mcp.blood             THE HOST MCP TOOL SERVER (pool + hands)
│       ├── journal.blood         the tool-call feed
│       ├── snapshots.blood       best-effort desktop PNG capture
│       ├── http.blood, wire.blood, util.blood
│       └── lan.blood             sbox-lan, the LAN gateway (only POST /mcp)
├── units/                        api, tables, pages, components, collections — see docs/units.md
├── scripts/                      dev.sh, tools.sh, vm.sh, units.sh (the contract of all units), shot.sh, clicks.mjs
├── desktop/                      the guest image (Containerfile + assets)
├── vm/                           what a VM has on top of it: init, and the kernel options
├── docs/                         the three API contracts, and units.md
└── spike/                        upstream reference material — see spike/README.md
```

A change of a component or a page is on the screen at once. A change of a table
or an API restarts the server by itself, after the work that runs is done.

## Container runtimes

Sandboxes are the portable concept; the engine under them is swappable.
`server/box/container_cli.blood` is the one seam that knows the difference — every
other module issues the same calls and never learns which engine answered.

| Engine | Status | Notes |
|---|---|---|
| **podman** | supported | Linux; the development default |
| **docker** | supported | same adapter as podman |
| **Apple Containers** (`container`) | supported | macOS; where the project started |
| others | not yet | the adapter is one `match` arm wide |

This is about sandboxes of the type `container`. `runtime` picks the engine, in
`config.yaml` or `~/.config/sbox/config.yaml`, and `SANDBOX_RUNTIME` goes before
it. Without either the first of `container`, `podman`, `docker` on `PATH` wins.
`nix` is a known name without an engine yet: a create says so.

```yaml
container:
  runtime: podman
vm:
  home: ~/.local/share/sbox/vm
  disk: 20G
```

Internally the modules speak one fixed vocabulary — `ls`, `inspect`, `create
-p h:g -c N -m MEM --name ID -e K=V IMAGE`, `start|stop|rm`, `volume create`,
`exec`. It is Apple's argv spelling for historical reasons (that CLI came
first), and is now simply *the* internal dialect: the adapter translates it
outward and translates results back, so adding an engine means teaching this
one file, not auditing the rest.

What the podman/docker arm actually does:

| internal call | becomes |
|---|---|
| `ls`, `ls -a` (table) | `ps --format json`, with `-a` or without, re-emitted as that table with the ports |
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
the next engine. Cross-device viewing does not change that: the viewer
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
