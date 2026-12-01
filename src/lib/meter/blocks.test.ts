import assert from "node:assert/strict";
import { allocateBlocks } from "./blocks";

const sum = (xs: number[]) => xs.reduce((a, b) => a + b, 0);

// Proportions: equal values split evenly, a 3:1 split lands on 3:1.
assert.deepEqual(allocateBlocks([1, 1], 48), [24, 24]);
assert.deepEqual(allocateBlocks([3, 1], 48), [36, 12]);
assert.deepEqual(allocateBlocks([1, 2, 1], 56), [14, 28, 14]);

// Rounding always settles on the total.
for (const values of [
  [1, 1, 1],
  [5, 7, 11, 13],
  [0.3, 0.3, 0.4],
  [1e12, 3e9, 2e9, 1e6],
]) {
  assert.equal(sum(allocateBlocks(values, 56)), 56, `sum for ${values}`);
}

// Minimum one block for anything non-zero, even against a huge value.
assert.deepEqual(allocateBlocks([1, 1_000_000], 48), [1, 47]);
assert.deepEqual(allocateBlocks([1e12, 4e6, 1e3], 48), [46, 1, 1]);

// Zero, negative and non-finite values get nothing.
assert.deepEqual(allocateBlocks([0, 5, -2, Number.NaN], 10), [0, 10, 0, 0]);
assert.deepEqual(allocateBlocks([0, 0], 10), [0, 0]);
assert.deepEqual(allocateBlocks([], 10), []);

// The cap: more non-zero values than blocks gives the largest one each.
const many = Array.from({ length: 70 }, (_, i) => i + 1);
const capped = allocateBlocks(many, 48);
assert.equal(sum(capped), 48);
assert.ok(capped.every((n) => n <= 1));
assert.equal(capped[69], 1);
assert.equal(capped[0], 0);

// Never more than the total, whatever the mix.
assert.equal(sum(allocateBlocks([1, 1, 1, 1, 1e9], 4)), 4);
assert.deepEqual(allocateBlocks([2, 1], 0), [0, 0]);

console.log("allocateBlocks: all assertions passed");
