// The "rendering" section of rendrix.json. The runtime's side is crates/rendrix-runtime/src/rendering.rs.

export const MAX_WORKERS = 16;

const KEYS = {
  threading: { ok: v => v === 'auto' || v === 'single', want: '"auto" or "single"' },
  workerThreads: { ok: v => v === 'auto' || (Number.isInteger(v) && v >= 0 && v <= MAX_WORKERS), want: `"auto" or an integer from 0 to ${MAX_WORKERS}` },
  frameRate: { ok: v => v === 'display' || (Number.isFinite(v) && v >= 1 && v <= 1000), want: '"display" or a number from 1 to 1000' },
  powerMode: { ok: v => ['performance', 'balanced', 'efficiency'].includes(v), want: '"performance", "balanced" or "efficiency"' },
};

/** What is wrong with a "rendering" value, one message per mistake. Absent is fine. */
export function renderingErrors(raw) {
  if (raw === undefined) return [];
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return ['"rendering" must be an object'];
  const errors = [];
  for (const [k, v] of Object.entries(raw)) {
    if (!Object.hasOwn(KEYS, k)) errors.push(`unknown key "rendering.${k}" (known: ${Object.keys(KEYS).join(', ')})`);
    else if (!KEYS[k].ok(v)) errors.push(`"rendering.${k}" must be ${KEYS[k].want} (got ${JSON.stringify(v)})`);
  }
  return errors;
}
