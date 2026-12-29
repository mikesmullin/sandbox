import { readFileSync } from 'fs'
const [,, wasm, bundle, query = '{}', seed = '1', steps = '200'] = process.argv
const enc = new TextEncoder(), dec = new TextDecoder(), json = readFileSync(bundle)
const { instance: { exports: w } } = await WebAssembly.instantiate(readFileSync(wasm), {})
w.__wasm_call_ctors?.()
const app = w.vein_open()
const call = (name, ...args) => { const held = [], flat = []; for (const a of args) { if (typeof a === 'number') { flat.push(a); continue } const b = typeof a === 'string' ? enc.encode(a) : a, p = w.blood_alloc(b.length || 1, 16) >>> 0; new Uint8Array(w.memory.buffer).set(b, p); held.push([p, b.length || 1]); flat.push(p, b.length) } const r = w[name](app, ...flat); for (const [p, n] of held) w.blood_free(p, n); return r }
const read = n => { const p = w.blood_alloc(n || 1, 16) >>> 0; w.vein_read(app, p, n); const out = new Uint8Array(w.memory.buffer).slice(p, p + n); w.blood_free(p, n || 1); return out }
const root = { id: 0, tag: 'root', kids: [], at: {} }, nodes = [root]
const apply = b => { const v = new DataView(b.buffer); let i = 0; const num = () => { i += 4; return v.getUint32(i - 4, true) }, text = () => { const n = num(); i += n; return dec.decode(b.subarray(i - n, i)) }
  const cut = k => { if (k.up) { k.up.kids.splice(k.up.kids.indexOf(k), 1); k.up = null } }
  while (i < b.length) { const op = b[i++]; if (op === 9) { text(); continue } const id = num(), el = nodes[id]
    if (op === 1) { i++; nodes[id] = { id, tag: text(), kids: [], at: {} } } else if (op === 2) nodes[id] = { id, text: text() }; else if (op === 3) el.text = text();
    else if (op === 4) { const k = text(); el.at[k] = text() } else if (op === 5) delete el.at[text()];
    else if (op === 6) { const kid = nodes[num()], before = num(); if (!el || !kid) throw new Error('patch names a node that is not there'); cut(kid); kid.up = el; const at = before ? el.kids.indexOf(nodes[before]) : el.kids.length; if (at < 0) throw new Error('patch: before is no child'); el.kids.splice(at, 0, kid) }
    else if (op === 7) cut(el); else if (op === 8) { text(); text() } } }
let now = 1798350000000
const draw = () => apply(read(call('vein_draw', now)))
call('vein_load', json); read(w.vein_css(app)); call('vein_page', 'storybook', JSON.stringify({ path: '/storybook', query: JSON.parse(query) })); draw()
let s = +seed; const rnd = n => { s = (Math.imul(s, 1103515245) + 12345) >>> 0; return (s >>> 8) % n }
const trail = []
const all = (n, out = [], canvas = false) => { canvas ||= 'data-canvas' in (n.at ?? {}); for (const k of n.kids ?? []) if (k.tag) { if (canvas || rnd(12) === 0) out.push([k, canvas]); all(k, out, canvas) } return out }
const inst = n => { while (n && !n.at?.['data-i']) n = n.up; return n ? n.at['data-i'].split(' ').pop() : null }
const name = n => { const p = []; for (let x = n; x && p.length < 6; x = x.up) if (x.at?.class) p.unshift(x.at.class.split(' ')[0]); return p.join('>') }
const fire = (n, kind, canvas, more = {}) => { const e = JSON.stringify({ value: n.at.value ?? null, checked: false, key: null, ctrl: false, shift: false, inst: inst(n), ...more }); if (canvas && kind === 'click') call('vein_event', n.id, 'pick', e); call('vein_event', n.id, kind, e); draw() }
try {
  for (let i = 0; i < +steps; i++) {
    const c = all(root).filter(([n]) => ['button', 'input', 'textarea', 'select', 'a'].includes(n.tag) || n.at['data-on'] || rnd(20) === 0); if (!root.kids.length) throw new Error('the page is empty'); if (!c.length) continue; const [n, canvas] = c[rnd(c.length)]
    const field = ['input', 'textarea', 'select'].includes(n.tag), kind = field && rnd(2) ? 'input' : 'click'
    trail.push(kind + ' ' + name(n)); if (trail.length > 6) trail.shift()
    fire(n, kind, canvas, field ? { value: ['', 'a', '12', 'über x'][rnd(4)] } : {})
    if (rnd(5) === 0) { now += 1000; if (w.vein_tick(app)) draw() }
  }
  console.log('fine', seed, steps, all(root).length)
} catch (e) { process.exitCode = 1; console.log('CRASH seed', seed, String(e).slice(0, 80), '\n' + trail.join('\n'), '\n' + String(e.stack).split('\n').slice(1, 9).map(l => l.trim().replace(/\(wasm.*/, '')).join('\n')) }
