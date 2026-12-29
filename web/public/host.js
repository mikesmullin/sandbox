const enc = new TextEncoder(), dec = new TextDecoder(), root = document.getElementById('app'), nodes = [root]
const { instance: { exports: w } } = await WebAssembly.instantiateStreaming(fetch('/vein.wasm'))
w.__wasm_call_ctors?.()
const app = w.vein_open(), sheet = document.head.appendChild(document.createElement('style'))
let queued = false, page = ''

function call(name, ...args) {
  const held = [], flat = []
  for (const a of args) {
    if (typeof a !== 'string') { flat.push(a); continue }
    const b = enc.encode(a), p = w.blood_alloc(b.length || 1, 16) >>> 0
    new Uint8Array(w.memory.buffer).set(b, p); held.push([p, b.length || 1]); flat.push(p, b.length)
  }
  try { return w[name](app, ...flat) } finally { for (const [p, n] of held) w.blood_free(p, n) }
}

function read(n) {
  const p = w.blood_alloc(n, 16) >>> 0
  w.vein_read(app, p, n)
  const out = new Uint8Array(w.memory.buffer).slice(p, p + n)
  w.blood_free(p, n)
  return out
}

const draw = () => { if (!queued) { queued = true; requestAnimationFrame(now) } }
function now() { if (!queued) return; queued = false; const n = call('vein_draw', Date.now()); if (n) apply(read(n)) }

function apply(b) {
  const v = new DataView(b.buffer), todo = [], late = []
  let i = 0
  const num = () => { i += 4; return v.getUint32(i - 4, true) }, text = () => { const n = num(); i += n; return dec.decode(b.subarray(i - n, i)) }
  const put = (id, el) => { el.vein = id; nodes[id] = el }
  const holds = anchors()
  while (i < b.length) {
    const op = b[i++]
    if (op === 9) { todo.push(JSON.parse(text())); continue }
    const id = num(), el = nodes[id]
    if (op === 1) { const svg = b[i++], tag = text(); put(id, svg ? document.createElementNS('http://www.w3.org/2000/svg', tag) : document.createElement(tag)) }
    else if (op === 2) put(id, document.createTextNode(text()))
    else if (op === 3) el.data = text()
    else if (op === 4) { const k = text(), x = text(); if (k !== 'autofocus') el.setAttribute(k, x); if (k === 'value' && el.value !== x) el.value = x; if (k === 'checked') el.checked = true; if (k === 'autofocus' || k === 'data-view') late.push([k, el]) }
    else if (op === 5) { const k = text(); el.removeAttribute(k); if (k === 'value') el.value = ''; if (k === 'checked') el.checked = false }
    else if (op === 6) { const kid = nodes[num()], before = num(); el.insertBefore(kid, before ? nodes[before] : null) }
    else if (op === 7) el.remove()
    else if (op === 8) { const k = text(); el?.style.setProperty(k, text()) }
  }
  for (const el of root.querySelectorAll('[data-grow]')) grow(el)
  for (const [el, row, off] of holds) if (row.isConnected && el.isConnected) { const top = row.offsetTop - off; if (Math.abs(top - el.scrollTop) > 1) el.scrollTop = top }
  for (const el of root.querySelectorAll('[data-stick]')) if (!el.away) el.scrollTop = el.scrollHeight
  windows()
  screens()
  for (const [k, el] of late) if (!el.closest('[data-canvas]')) { if (k === 'data-view') el.scrollIntoView({ block: 'nearest' }); else { el.focus({ preventScroll: true }); if (el.dataset.select !== undefined) el.select?.() } }
  for (const t of todo) act[t.do](t)
}
const grows = CSS.supports('field-sizing', 'content')
function grow(el) { if (grows) return; el.style.height = 'auto'; el.style.height = el.scrollHeight + el.offsetHeight - el.clientHeight + 'px' }
root.addEventListener('scroll', e => {
  const el = e.target; if (!el.dataset) return
  if (el.dataset.stick !== undefined) el.away = el.scrollHeight - el.scrollTop - el.clientHeight > 40
  if (el.dataset.rows !== undefined) { windows(); now() }
}, true)
addEventListener('resize', () => { windows(); draw() })

const NEAR = 1000, stuck = el => el.dataset.stick !== undefined && !el.away, rowsOf = el => el.querySelectorAll(':scope > [data-row]')
function anchors() {
  const out = []
  for (const el of root.querySelectorAll('[data-rows]')) {
    if (stuck(el) || !el.scrollTop) continue
    const top = el.scrollTop + el.offsetTop, own = getComputedStyle(el).position !== 'static', at = own ? el.scrollTop : top
    for (const r of rowsOf(el)) if (r.offsetTop + r.offsetHeight > at) { out.push([el, r, r.offsetTop - el.scrollTop]); break }
  }
  return out
}
function windows() {
  for (const el of root.querySelectorAll('[data-rows]')) {
    const n = +el.dataset.rows, high = el.clientHeight; if (!high) continue
    if (el.wide !== el.clientWidth) { el.wide = el.clientWidth; el.tall = [] }
    const tall = el.tall, rows = rowsOf(el), gap = parseFloat(getComputedStyle(el).rowGap) || 0
    tall.length = Math.min(tall.length, n)
    rows.forEach((r, k) => { tall[+r.dataset.row] = rows[k + 1] ? rows[k + 1].offsetTop - r.offsetTop : r.offsetHeight + gap })
    let sum = 0, seen = 0
    for (const h of tall) if (h !== undefined) { sum += h; seen++ }
    const mean = seen ? sum / seen : 80, all = sum + (n - seen) * mean, top = stuck(el) ? Math.max(all - high, 0) : el.scrollTop
    let y = 0, from = n, to = n, above = 0, below = 0, first = n, last = 0
    for (let i = 0; i < n; i++) {
      const h = tall[i] ?? mean, end = y + h
      if (end > top - NEAR && from === n) { from = i; above = y }
      if (y < top + high + NEAR) { to = i + 1; below = all - end }
      if (end > top - NEAR / 2 && first === n) first = i
      if (y < top + high + NEAR / 2) last = i + 1
      y = end
    }
    const got = rows.length ? [+rows[0].dataset.row, +rows[rows.length - 1].dataset.row + 1] : [0, 0]
    if (got[0] <= first && got[1] >= last && got[1] - got[0] <= (to - from) * 2 + 20) continue
    if (call('vein_event', el.vein, 'window', JSON.stringify({ from, to, above: Math.round(above), below: Math.max(Math.round(below), 0), end: to === n }))) draw()
  }
}

let asked = 0
const newest = new Map()
const act = {
  async call(t) {
    const mine = ++asked, read = t.method === 'GET'
    let status = 0, body = 'null'
    if (closing && t.method === 'GET') return
    try { const r = await fetch(t.url, { method: t.method, body: t.body, keepalive: closing, headers: { ...t.body ? { 'content-type': 'application/json' } : {}, ...t.heads } }); status = r.status; body = await r.text() || 'null' } catch (e) { body = JSON.stringify({ detail: String(e) }) }
    if (read) { if (mine < (newest.get(t.into) ?? 0)) return; newest.set(t.into, mine) }
    call('vein_answer', t.into, status, body); draw()
  },
  copy(t) { navigator.clipboard?.writeText(t.text).catch(() => old(t.text)) ?? old(t.text) },
  go(t) { history.pushState(null, '', t.to); route() },
  title(t) { document.title = t.text },
  keep(t) {
    const all = kept()
    for (const [k, x] of Object.entries(JSON.parse(t.set) ?? {})) if (x === null) delete all[k]; else all[k] = x
    try { localStorage.setItem('kept', JSON.stringify(all)) } catch { }
    show()
  },
  save(t) {
    const f = JSON.parse(t.file), a = document.createElement('a')
    a.href = URL.createObjectURL(new Blob([f.text], { type: f.type || 'text/plain' })); a.download = f.name; a.click()
    setTimeout(() => URL.revokeObjectURL(a.href), 1000)
  },
  after(t) { const { ms, run } = JSON.parse(t.what); clearTimeout(waiting.get(run)); waiting.set(run, setTimeout(() => { waiting.delete(run); call('vein_tell', run, 'null'); draw() }, ms)) },
  query(t) {
    const q = new URLSearchParams(location.search), was = q.toString()
    for (const [k, x] of Object.entries(JSON.parse(t.set) ?? {})) if (x === null || x === '') q.delete(k); else q.set(k, x)
    if (q.toString() === was) return
    history.replaceState(null, '', location.pathname + (q.toString() && '?' + q) + location.hash); show()
  },
  reveal(t) { fitted = null; look(t.id, 1) },
  fit(t) { const c = canvas(), again = c && fitted?.id === t.id && fitted.k === w.vein_canvas_get(app, c.vein, 2); fitted = null; look(t.id, again ? 1 : 0) },
}
const kept = () => { try { return JSON.parse(localStorage.getItem('kept')) ?? {} } catch { return {} } }
const waiting = new Map()
let closing = false
function hurry() { const all = [...waiting]; waiting.clear(); for (const [run, id] of all) { clearTimeout(id); call('vein_tell', run, 'null') } }
addEventListener('pagehide', () => { closing = true; for (let i = 0; i < 4 && waiting.size; i++) { hurry(); const n = call('vein_draw', Date.now()); if (n) apply(read(n)) } closing = false })
let looking = 0, fitted = null
const seen = new WeakSet(), canvas = () => root.querySelector('[data-canvas]'), frame = () => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))
const framed = e => { const f = e.closest('[data-fit]'), up = e.parentElement.closest('[data-i]'), r = e.getBoundingClientRect(); return f && (!f.contains(up) || !(r.width || r.height)) ? f : e }
async function look(id, scale) {
  const mine = ++looking, c = canvas(), pad = 40; if (!c) return
  await document.fonts.ready
  const fresh = [...c.querySelectorAll('[data-fit]')].filter(e => !seen.has(e))
  if (fresh.length) { c.dataset.measure = ''; await frame(); delete c.dataset.measure; for (const e of fresh) seen.add(e) }
  for (let i = 0, k = scale; i < 2 && mine === looking; i++) {
    const all = [...c.querySelectorAll(id ? `[data-i~="${CSS.escape(id)}"]` : '[data-fit]')].map(e => id ? framed(e) : e).map(e => e.getBoundingClientRect()).filter(r => r.width || r.height)
    if (!all.length) return
    const r = c.getBoundingClientRect(), [x, y, z] = [0, 1, 2].map(k => w.vein_canvas_get(app, c.vein, k))
    const [l, u] = [Math.min(...all.map(e => e.left)), Math.min(...all.map(e => e.top))], W = (Math.max(...all.map(e => e.right)) - l) / z, H = (Math.max(...all.map(e => e.bottom)) - u) / z
    k ||= Math.floor(Math.max(.1, Math.min(4, (r.width - 2 * pad) / W, (r.height - 2 * pad) / H)) * 1000) / 1000
    const at = (room, size, from, off) => (id || size * k <= room - 2 * pad ? (room - size * k) / 2 : pad) - (from - off) / z * k
    const X = at(r.width, W, l - r.left, x), Y = at(r.height, H, u - r.top, y)
    if (k !== z || Math.abs(X - x) > 2 || Math.abs(Y - y) > 2) { w.vein_canvas(app, c.vein, 2, k, 0, X, Y); draw() }
    if (!scale) fitted = { id, k }
    await frame()
  }
  c.dataset.sharp = ''; await frame(); delete c.dataset.sharp
}
function old(s) { const t = document.body.appendChild(document.createElement('textarea')); t.value = s; t.select(); document.execCommand('copy'); t.remove() }

const own = el => { while (el && el.vein === undefined) el = el.parentNode; return el }
const tell = (el, e, kind, more) => call('vein_event', el.vein, kind, JSON.stringify({ value: e.target.value ?? null, checked: !!e.target.checked, key: e.key ?? null, ctrl: e.ctrlKey || e.metaKey, shift: e.shiftKey, alt: e.altKey, inst: e.target.closest?.('[data-i]')?.dataset.i.split(' ').pop() ?? null, ...more }))
for (const kind of ['click', 'dblclick', 'input', 'change', 'keydown', 'submit', 'focusin', 'focusout']) root.addEventListener(kind, e => {
  const el = own(e.target); if (!el) return
  if (kind !== 'input') now()
  if (kind === 'submit') e.preventDefault()
  const stage = kind === 'click' && e.target.closest?.('[data-canvas]')
  if (stage) { if (tell(el, e, 'pick')) draw(); if (e.target.closest('a[href]')) { e.preventDefault(); return } }
  const link = kind === 'click' && !e.ctrlKey && !e.metaKey && !e.shiftKey && e.target.closest?.('a[href^="/"]')
  if (link && !link.target) { e.preventDefault(); act.go({ to: link.getAttribute('href') }); return }
  if (kind === 'keydown' && !e.isComposing && !(e.key === 'Enter' && e.shiftKey) && e.target.closest('[data-keys]')?.dataset.keys.split(' ').includes(e.key)) e.preventDefault()
  const video = kind === 'click' && e.target.closest?.('a[data-mint]')
  if (video) { e.preventDefault(); mint(video.getAttribute('href')); return }
  if (kind === 'click' && e.target.closest?.('a[target]')) return
  if (kind === 'change' && e.target.type === 'file') { chosen(el, e); return }
  const heard = tell(el, e, kind)
  if (heard) { if (kind === 'keydown' && (e.key === 'Enter' || e.key === 's') && (e.ctrlKey || e.metaKey)) e.preventDefault(); draw() }
})

async function mint(from) {
  const tab = open('', '_blank'); if (!tab) return
  tab.opener = null
  const r = await fetch(from + '?origin=' + encodeURIComponent(location.origin)).catch(() => null), d = await r?.json().catch(() => null)
  if (r?.ok) tab.location.replace(d.url); else { tab.document.body.textContent = d?.error ?? 'The server does not answer.' }
}

async function chosen(el, e) {
  const input = e.target, f = input.files[0]; if (!f) return
  const text = f.size > 16e6 ? '' : await f.text()
  let data = ''
  if (f.type.startsWith('image/') && f.size <= 16e6) data = await new Promise(r => { const fr = new FileReader(); fr.onload = () => r(fr.result); fr.onerror = () => r(''); fr.readAsDataURL(f) })
  if (tell(el, { target: input }, 'change', { name: f.name, size: f.size, text, data })) draw()
  input.value = ''
}

addEventListener('keydown', e => {
  if (e.defaultPrevented || e.isComposing || e.repeat || e.target.closest?.('input,textarea,select,[contenteditable]')) return
  call('vein_tell', 'key', JSON.stringify({ key: e.key, code: e.code, ctrl: e.ctrlKey || e.metaKey, shift: e.shiftKey, alt: e.altKey })); draw()
})

const asks = (e, kind) => e.target.closest?.(`[data-on~="${kind}"]`)
const spot = (el, e) => { const r = el.getBoundingClientRect(), k = el.offsetWidth ? r.width / el.offsetWidth || 1 : 1; return { x: (e.clientX - r.left) / k, y: (e.clientY - r.top) / k, w: r.width / k, h: r.height / k } }
const point = (el, e, kind, more) => { if (el.isConnected && tell(el, e, kind, { ...spot(el, e), ...more })) draw() }
const under = e => { const at = document.elementFromPoint(e.clientX, e.clientY)?.closest('[data-drop]'), r = at?.getBoundingClientRect(); return { over: at?.dataset.drop ?? null, part: r ? (e.clientY - r.top) / (r.height || 1) : 0, px: e.clientX, py: e.clientY } }
let over = [], held = null
root.addEventListener('pointerover', e => {
  const now = []
  for (let el = e.target; el && el !== root; el = el.parentElement) if (/enter|leave/.test(el.dataset?.on)) now.push(el)
  const was = over; over = now
  for (const el of was) if (!now.includes(el) && el.dataset.on.includes('leave')) point(el, e, 'leave')
  for (const el of now) if (!was.includes(el) && el.dataset.on.includes('enter')) point(el, e, 'enter')
})
root.addEventListener('pointerleave', e => { for (const el of over) if (el.dataset.on.includes('leave')) point(el, e, 'leave'); over = [] })
root.addEventListener('pointerdown', e => { const el = e.button === 0 && !e.altKey && asks(e, 'drag'); if (el) { held = { el, x: e.clientX, y: e.clientY, id: e.pointerId }; point(el, e, 'drag', { phase: 'start', dx: 0, dy: 0, ...under(e) }) } })
addEventListener('pointermove', e => {
  if (held?.id === e.pointerId) { e.preventDefault(); point(held.el, e, 'drag', { phase: 'move', dx: e.clientX - held.x, dy: e.clientY - held.y, ...under(e) }); return }
  const el = asks(e, 'move'); if (el) point(el, e, 'move')
})
for (const k of ['pointerup', 'pointercancel']) addEventListener(k, e => { if (held?.id === e.pointerId) { point(held.el, e, 'drag', { phase: 'end', dx: e.clientX - held.x, dy: e.clientY - held.y, ...under(e), ...(k === 'pointercancel' && { over: null }) }); held = null } })

const touch = new Map(), field = e => e.target.closest?.('[data-canvas]'), move = (c, ...a) => { looking++; w.vein_canvas(app, c.vein, ...a); draw() }
root.addEventListener('wheel', e => {
  const el = asks(e, 'wheel'); if (el && !(e.ctrlKey && field(e))) { e.preventDefault(); point(el, e, 'wheel', { dy: e.deltaY * (e.deltaMode ? 16 : 1) }); return }
  const c = field(e); if (!c) return
  e.preventDefault()
  const r = c.getBoundingClientRect(), k = e.deltaMode ? 16 : 1
  if (e.ctrlKey || e.metaKey) move(c, 1, Math.exp(-e.deltaY * k * .0022), 0, e.clientX - r.left, e.clientY - r.top)
  else move(c, 0, -(e.shiftKey ? e.deltaY : e.deltaX) * k, -(e.shiftKey ? 0 : e.deltaY) * k, 0, 0)
}, { passive: false })
root.addEventListener('pointerdown', e => {
  const c = field(e); if (!c || (e.button !== 1 && e.pointerType === 'mouse' && e.target.closest('[data-c]')?.closest('[data-canvas]') === c && !e.altKey) || e.target.closest('input,textarea,select')) return
  touch.set(e.pointerId, { c, x: e.clientX, y: e.clientY })
})
addEventListener('pointermove', e => {
  const p = touch.get(e.pointerId); if (!p) return
  const r = p.c.getBoundingClientRect(), all = [...touch.values()]
  if (all.length === 2) {
    const o = all[0] === p ? all[1] : all[0], far = (a, b) => Math.hypot(a.x - b.x, a.y - b.y) || 1
    move(p.c, 1, far({ x: e.clientX, y: e.clientY }, o) / far(p, o), 0, (e.clientX + o.x) / 2 - r.left, (e.clientY + o.y) / 2 - r.top)
  } else move(p.c, 0, e.clientX - p.x, e.clientY - p.y, 0, 0)
  p.x = e.clientX; p.y = e.clientY
})
for (const k of ['pointerup', 'pointercancel']) addEventListener(k, e => touch.delete(e.pointerId))

const LIVE_MS = 2000
async function peek(el) {
  const from = el.dataset.live, box = el.getBoundingClientRect()
  if (el.busy || !box.width || box.bottom < 0 || box.top > innerHeight || el.closest('[data-canvas]')) return
  if (el.from !== from) { el.from = from; el.tag = ''; el.removeAttribute('src') }
  el.busy = true
  try {
    const r = await fetch(from, { cache: 'no-store', headers: el.tag ? { 'if-none-match': el.tag } : {} })
    if (r.status === 200 && el.from === el.dataset.live) {
      const old = el.src, blob = await r.blob()
      el.tag = r.headers.get('etag') ?? ''; el.src = URL.createObjectURL(blob)
      if (old) URL.revokeObjectURL(old)
    }
    el.dataset.state = r.ok || r.status === 304 ? 'live' : 'lost'
  } catch { el.dataset.state = 'lost' }
  el.busy = false
  if (!el.isConnected && el.src) URL.revokeObjectURL(el.src)
}
const peeks = () => { if (!document.hidden) for (const el of root.querySelectorAll('img[data-live]')) peek(el) }
setInterval(peeks, LIVE_MS)
document.addEventListener('visibilitychange', peeks)
const sight = new IntersectionObserver(all => { for (const e of all) if (e.isIntersecting) setTimeout(peek, 150, e.target) })

const wires = new Set()
function screens() {
  for (const x of wires) if (!x.el.isConnected || x.el.dataset.screen !== x.to) { wires.delete(x); clearTimeout(x.again); x.socket?.close(); if (x.el.wire === x) x.el.wire = null }
  for (const el of root.querySelectorAll('canvas[data-screen]')) if (!el.wire && !el.closest('[data-canvas]')) { const x = { el, to: el.dataset.screen }; el.wire = x; wires.add(x); hands(el); connect(x) }
  for (const el of root.querySelectorAll('img[data-live]')) if (el.from !== el.dataset.live) { sight.observe(el); peek(el) }
}
async function connect(x) {
  const retry = () => { if (!wires.has(x)) return; x.el.dataset.state = 'lost'; x.again = setTimeout(connect, 2000, x) }
  let url
  try { const r = await fetch(x.to + '?origin=' + encodeURIComponent(location.origin), { method: 'POST' }); if (r.ok) url = (await r.json()).url } catch { }
  if (!url) return retry()
  if (!wires.has(x)) return
  const s = x.socket = new WebSocket(url), pen = x.el.getContext('2d')
  const more = () => { if (document.hidden) document.addEventListener('visibilitychange', more, { once: true }); else if (s.readyState === 1) s.send('{"t":"ok"}') }
  s.onmessage = async e => {
    if (typeof e.data === 'string') return
    try {
      const p = await createImageBitmap(e.data)
      if (x.el.width !== p.width || x.el.height !== p.height) { x.el.width = p.width; x.el.height = p.height }
      pen.drawImage(p, 0, 0); p.close(); x.el.dataset.state = 'live'
    } catch { }
    more()
  }
  s.onclose = retry
}
function hands(el) {
  if (el.hands) return
  el.hands = true
  const say = m => { const s = el.wire?.socket; if (s?.readyState === 1) s.send(JSON.stringify(m)) }, down = new Map(), mine = () => document.activeElement === el
  const at = e => { const r = el.getBoundingClientRect(); return { x: Math.round((e.clientX - r.left) * el.width / r.width), y: Math.round((e.clientY - r.top) * el.height / r.height) } }
  let last = null, dx = 0, dy = 0
  const on = (kind, f) => el.addEventListener(kind, e => { e.stopPropagation(); f(e) }, { passive: false })
  on('pointerdown', e => { e.preventDefault(); el.focus({ preventScroll: true }); el.setPointerCapture(e.pointerId); say({ t: 'down', b: e.button + 1, ...at(e) }) })
  on('pointermove', e => { if (!mine()) return; if (!last) requestAnimationFrame(() => { say({ t: 'move', ...last }); last = null }); last = at(e) })
  for (const kind of ['pointerup', 'pointercancel']) on(kind, e => say({ t: 'up', b: Math.max(e.button, 0) + 1, ...at(e) }))
  on('contextmenu', e => e.preventDefault())
  on('wheel', e => {
    if (!mine()) return
    e.preventDefault()
    const k = e.deltaMode ? 1 / 3 : 1 / 100; dx += e.deltaX * k; dy += e.deltaY * k
    const [a, b] = [Math.trunc(dx), Math.trunc(dy)]; dx -= a; dy -= b
    if (a || b) say({ t: 'wheel', dx: a, dy: b, ...at(e) })
  })
  on('keydown', e => {
    if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === 'v') return
    e.preventDefault(); if (e.isComposing) return
    down.set(e.code, down.get(e.code) ?? e.key); say({ t: 'keydown', key: down.get(e.code) })
  })
  on('keyup', e => { const key = down.get(e.code); if (key === undefined) return; e.preventDefault(); down.delete(e.code); say({ t: 'keyup', key }) })
  on('paste', e => { e.preventDefault(); down.clear(); say({ t: 'release' }); say({ t: 'text', s: e.clipboardData.getData('text/plain') }) })
  el.addEventListener('blur', () => { down.clear(); say({ t: 'release' }) })
}

function route() {
  const first = location.pathname.split('/')[1], next = first && call('vein_has', first) ? first : document.documentElement.dataset.home
  if (next !== page) hurry()
  page = next
  show(); call('vein_tell', 'route', 'null')
}
function show() { call('vein_page', page, JSON.stringify({ path: location.pathname, query: Object.fromEntries(new URLSearchParams(location.search)), kept: kept(), zone: -new Date().getTimezoneOffset() })); draw() }
async function load() {
  if (!call('vein_load', await (await fetch('/_vein/bundle')).text())) return
  const n = w.vein_css(app); if (n) sheet.textContent = dec.decode(read(n))
  draw()
}
addEventListener('popstate', route)
let up = false
while (!up) { try { await load(); up = true } catch { await new Promise(r => setTimeout(r, 300)) } }
route()

let met = false
const live = new EventSource('/_vein/live')
live.addEventListener('hello', () => { if (met) load().then(() => { call('vein_tell', 'live', '{"topic":"all"}'); draw() }); met = true })
live.addEventListener('units', load)
live.addEventListener('page', () => location.reload())
live.addEventListener('data', e => { call('vein_tell', 'live', e.data); draw() })
setInterval(() => { if (w.vein_tick(app)) draw() }, 1000)
