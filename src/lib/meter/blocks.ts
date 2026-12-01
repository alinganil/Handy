/** How many of a meter's `total` blocks each value gets.
 *
 * Blocks follow the values' proportions, every non-zero value gets at least
 * one block so nothing present disappears, and the counts always sum to
 * `total` (or to 0 when every value is 0). When there are more non-zero
 * values than blocks, the largest values get one block each. */
export function allocateBlocks(values: number[], total: number): number[] {
  const slots = Math.max(0, Math.floor(total));
  const clean = values.map((v) => (Number.isFinite(v) && v > 0 ? v : 0));
  const out = clean.map(() => 0);
  const sum = clean.reduce((a, b) => a + b, 0);
  const present = clean
    .map((v, i) => ({ v, i }))
    .filter(({ v }) => v > 0)
    .sort((a, b) => b.v - a.v || a.i - b.i);
  if (sum === 0 || slots === 0) return out;

  if (present.length >= slots) {
    for (const { i } of present.slice(0, slots)) out[i] = 1;
    return out;
  }

  const ideal = clean.map((v) => (v / sum) * slots);
  for (const { i } of present) out[i] = Math.max(1, Math.floor(ideal[i]));

  // Settle the rounding: give spare blocks to the most short-changed value,
  // and take extras from the most over-served one that can spare a block.
  let assigned = out.reduce((a, b) => a + b, 0);
  while (assigned < slots) {
    let best = present[0].i;
    for (const { i } of present)
      if (ideal[i] - out[i] > ideal[best] - out[best]) best = i;
    out[best] += 1;
    assigned += 1;
  }
  while (assigned > slots) {
    let best = -1;
    for (const { i } of present) {
      if (out[i] <= 1) continue;
      if (best === -1 || out[i] - ideal[i] > out[best] - ideal[best]) best = i;
    }
    out[best] -= 1;
    assigned -= 1;
  }
  return out;
}

/** A meter's block count for the panel: enough to read proportions, few
 * enough to animate one by one. */
export const METER_BLOCKS = 56;
