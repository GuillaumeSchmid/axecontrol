// Read-only live definition walk of an attached Axe-Fx III (model 0x10).
//
// Runs upstream forgefx-midi's `liveWalk` (the walk the ForgeFX device-cache build ships) over the
// raw ALSA MIDI device, with the tripwires of ForgeFX's walk-probe: every frame byte-logged, stop on
// the first reply timeout, and a firmware "are you alive?" query after every block.
// Only queries are sent (self-describe definition / label / value reads, fn 0x01 subs 0x1c/0x1f/0x00,
// plus fn 0x08): no parameter is written.
//
// Run from upstream/forgefx-midi (after tools/fetch-upstream.sh), with the unit's port free:
//   npx tsx ../../tools/live-walk/walk.ts /dev/snd/midiC1D0 out-dir [firstBlock lastBlock | b1,b2,...]
import { appendFileSync, createReadStream, mkdirSync, openSync, writeFileSync, writeSync } from 'node:fs';
import { liveWalk, type LiveTransport } from '../../upstream/forgefx-midi/src/cache/liveWalk.ts';
import { buildFirmwareVersionQuery, parseFirmwareVersionReply } from '../../upstream/forgefx-midi/src/shared/firmware.ts';

const MODEL = 0x10;
// ForgeFX production envelope (services/deviceCache.ts): 3 ms pace, 150 ms block pause, params 0..127.
const PACE_MS = 3;
const BLOCK_PAUSE_MS = 150;
const MAX_PARAM_ID = 127;
const QUERY_TIMEOUT_MS = 1000;

const [dev, outDir = 'live-walk', first = '0', last = '160'] = process.argv.slice(2);
// Extended tables (ForgeFX extensionWalkLimits): WALK_BOUNDS / WALK_KNOWN as "block=n,block=n".
// bound = hard highest id (min(size - 1 + 32, 255) for a contiguous table, else its low region + 32);
// known = the table's size, walked without the stop run.
const parseMap = (v?: string) => Object.fromEntries((v ?? '').split(',').filter(Boolean).map((kv) => kv.split('=').map(Number)));
const BOUNDS: Record<number, number> = parseMap(process.env.WALK_BOUNDS);
const KNOWN: Record<number, number> = parseMap(process.env.WALK_KNOWN);
if (!dev) throw new Error('usage: walk.ts <raw midi device> [out-dir] [firstBlock lastBlock]');
mkdirSync(outDir, { recursive: true });
const LOG = `${outDir}/frames.jsonl`;
const hex = (b: ArrayLike<number>) => Array.from(b, (x) => x.toString(16).padStart(2, '0')).join(' ');
const log = (o: Record<string, unknown>) => appendFileSync(LOG, JSON.stringify({ ts: Date.now(), ...o }) + '\n');

// --- raw MIDI: whole SysEx frames out of the byte stream ---------------------------------------
// One read/write fd, open before the first query so no reply can arrive unheard.
const wfd = openSync(dev, 'r+');
const inbox: number[][] = [];
let waiter: (() => void) | null = null;
let cur: number[] | null = null;
const rx = createReadStream('', { fd: wfd, autoClose: false, highWaterMark: 4096 });
rx.on('data', (chunk: Buffer) => {
  for (const b of chunk) {
    if (b === 0xf0) cur = [b];
    else if (cur) {
      if (b >= 0xf8) continue; // realtime bytes may interleave
      cur.push(b);
      if (b === 0xf7) {
        inbox.push(cur);
        cur = null;
        waiter?.();
      }
    }
  }
});

async function request(q: ArrayLike<number>, match: (f: number[]) => boolean, timeoutMs: number): Promise<number[] | null> {
  writeSync(wfd, Uint8Array.from(q));
  const end = Date.now() + timeoutMs;
  for (;;) {
    const i = inbox.findIndex(match);
    if (i >= 0) return inbox.splice(i, 1)[0]!;
    const left = end - Date.now();
    if (left <= 0) return null;
    await new Promise<void>((r) => {
      waiter = r;
      setTimeout(r, left);
    });
    waiter = null;
  }
}

async function alive(label: string): Promise<boolean> {
  inbox.length = 0;
  const f = await request(buildFirmwareVersionQuery(MODEL), (x) => x[5] === 0x08, 800);
  const fw = f ? parseFirmwareVersionReply(f) : null;
  log({ kind: 'alive', label, ok: !!fw });
  return !!fw;
}

let queries = 0;
let stop = false;
const transport: LiveTransport = {
  async request(query: Uint8Array): Promise<Uint8Array | null> {
    const q = Array.from(query);
    log({ kind: 'tx', n: queries++, bytes: hex(q) });
    // echo-matched like ForgeFX: same fn, view and param low byte
    const hit = await request(q, (f) => f.length > 10 && f[5] === q[5] && f[6] === q[6] && f[10] === q[10], QUERY_TIMEOUT_MS);
    if (!hit) {
      log({ kind: 'timeout', n: queries - 1 });
      console.log(`!! timeout on query #${queries - 1} — stopping`);
      stop = true;
      return null;
    }
    log({ kind: 'rx', bytes: hex(hit) });
    return Uint8Array.from(hit);
  },
  drain() {
    inbox.length = 0;
  },
};

async function main(): Promise<void> {
  // ALSA starts USB-MIDI input only once the first read is pending: a reply before that is lost.
  await new Promise((r) => setTimeout(r, 300));
  if (!(await alive('pre-flight'))) throw new Error('unit not answering the firmware query');
  const records: unknown[] = [];
  const blocks = first.includes(',')
    ? first.split(',').map(Number)
    : Array.from({ length: Number(last) - Number(first) + 1 }, (_, i) => Number(first) + i);
  for (const block of blocks) {
    if (stop) break;
    const t0 = Date.now();
    const before = queries;
    const recs = await liveWalk(transport, {
      model: MODEL,
      blocks: [block],
      maxParamId: BOUNDS[block] ?? MAX_PARAM_ID,
      ...(BOUNDS[block] !== undefined ? { paramBoundByBlock: { [block]: BOUNDS[block] } } : {}),
      ...(KNOWN[block] !== undefined ? { paramKnownSizeByBlock: { [block]: KNOWN[block] } } : {}),
      interQueryMs: PACE_MS,
      blockPauseMs: BLOCK_PAUSE_MS,
    });
    records.push(...recs.map((r) => ({ block, ...r })));
    const labels = recs.reduce((n, r) => n + (r.kind === 'enum' ? r.values.length : 0), 0);
    if (recs.length) console.log(`block ${block}: ${recs.length} records, ${labels} labels, ${queries - before} queries, ${Date.now() - t0} ms`);
    writeFileSync(`${outDir}/records.json`, JSON.stringify(records));
    if (!(await alive(`after-block-${block}`))) {
      console.log(`!! unit stopped answering after block ${block}; see ${LOG}`);
      break;
    }
  }
  console.log(`done: ${records.length} records, ${queries} queries`);
}

main()
  .catch((e) => console.error('walk failed:', e))
  // a blocking read of the char device pins a libuv thread and stalls a normal exit
  .finally(() => process.kill(process.pid, 'SIGKILL'));
