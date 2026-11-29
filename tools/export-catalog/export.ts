// Exports Axe-Fx III tables + golden decodes from upstream forgefx-midi.
// Run: cd upstream/forgefx-midi && npx tsx ../../tools/export-catalog/export.ts
import { readFileSync, writeFileSync, copyFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const SRC = join(ROOT, 'upstream', 'forgefx-midi');
const up = (p: string) => import(join(SRC, 'src', p));

async function main() {
const iii = await up('gen3/axe-fx-iii/index.ts');
const { resolveEnumValues } = await up('gen3/axe-fx-iii/enumOverlay.ts');
const { gen3BlockParamModel, readBlockParamsForModel } = await up('devices/gen3/blockParams.ts');
const { parsePresetDump, extractPresetName } = await up('devices/gen3/presetDump.ts');
const { decodeRawPatch } = await up('devices/gen3/presetHuffman.ts');
const { decodeGen3Body } = await up('devices/gen3/presetBody.ts');

const { TYPE_BINARY_IDS } = await up('devices/gen3/gen3BodyTables.ts');

const MODEL = 0x10;

// Recursively sort object keys (and turn byte arrays into hex) for stable diffs.
const norm = (v: any): any =>
  v instanceof Uint8Array ? Buffer.from(v).toString('hex')
  : Array.isArray(v) ? v.map(norm)
  : v && typeof v === 'object' ? Object.fromEntries(Object.keys(v).sort().map((k) => [k, norm(v[k])]))
  : v;
const write = (path: string, v: unknown, pretty: boolean) =>
  writeFileSync(path, JSON.stringify(norm(v), null, pretty ? 2 : undefined) + '\n');

const A = join(ROOT, 'assets', 'axe3');
const F = join(ROOT, 'tests', 'fixtures', 'axe3');

const enumLabels = (name: string): string[] | null => {
  const e = resolveEnumValues(name);
  if (!e) return null;
  const keys = Object.keys(e.values).map(Number).sort((a, b) => a - b);
  keys.forEach((k, i) => { if (k !== i) throw new Error(`${name}: non-contiguous enum ordinals`); });
  return keys.map((k) => e.values[k]);
};

write(join(A, 'catalog.json'), {
  firmware_baseline: iii.AXE3_CATALOG_BASELINE.firmware,
  families: iii.AXE3_EFFECT_ID_TABLE.map((e: any) => ({
    family: e.family, first_id: e.firstId, instances: e.instances, name: e.name, confidence: e.confidence,
  })),
  params: iii.PARAMS.map((p: any) => ({
    family: p.family, param_id: p.paramId, key: p.name, label: p.displayLabel ?? '', unit: p.unit,
    display_min: p.displayMin ?? null, display_max: p.displayMax ?? null,
    enum_labels: p.unit === 'enum' ? enumLabels(p.name) : null,
  })),
}, false);

write(join(A, 'block_param_model.json'), gen3BlockParamModel(MODEL), false);

// Per-block type rosters for body.rs. Amp comes from the DISTORT enum override on the III; DynaCab is Cab-only.
const { Amp: _amp, DynaCab: _dyna, ...rosters } = TYPE_BINARY_IDS;
write(join(A, 'type_rosters.json'), rosters, false);

const fx = join(SRC, 'test/gen3/axe-fx-iii/fixtures/devs-gift-of-tone.syx');
copyFileSync(fx, join(F, 'gift-of-tone.syx'));
const syx = new Uint8Array(readFileSync(fx));
const parsed = parsePresetDump(syx, 0, MODEL);
const decoded = decodeRawPatch(parsed.chunkPayloads);
if (!decoded.crcValid) throw new Error('fixture CRC invalid');
const body = decodeGen3Body(decoded.body, MODEL);
write(join(F, 'gift-of-tone.body.json'), {
  body_hex: decoded.body,
  preset_name: extractPresetName(parsed),
  ...body,
}, true);
const placed = new Set<number>((body.grid ?? []).filter((c: any) => !c.is_shunt && c.effect_id).map((c: any) => c.effect_id));
write(join(F, 'gift-of-tone.params.json'), { blocks: readBlockParamsForModel(decoded.body, placed, MODEL) }, true);
console.log('wrote catalog, block_param_model, type_rosters, 3 fixtures');
}
main();
