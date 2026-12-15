// Load the frozen TypeScript baseline and current WASM adapter in a process
// started with the web checkout's tsx loader and preload-rust.cjs.
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');

const [baselineModule, currentModule, compactGraph, receipt] = process.argv.slice(2);
if (!receipt) throw Error('Usage: compare_graph.cjs baseline.ts current.ts graph.json receipt.json');
const baseline = require(path.resolve(baselineModule)).buildOmnigram;
const native = require(path.resolve(currentModule)).buildOmnigram;
const source = JSON.parse(fs.readFileSync(compactGraph));
const {nodes, edges, kreise} = source.data ?? source;

const start = performance.now();
const reference = baseline(nodes, edges, kreise);
const mid = performance.now();
const actual = native(nodes, edges, kreise);
const end = performance.now();
assert.equal(actual.nodes.length, reference.nodes.length);

let maxCoordinateError = 0;
for (const node of reference.nodes) {
  const next = actual.byId.get(node.id);
  assert.ok(next, String(node.id));
  const {x, y, ...attributes} = node;
  const {x: nx, y: ny, ...nativeAttributes} = next;
  assert.deepEqual(nativeAttributes, attributes);
  maxCoordinateError = Math.max(maxCoordinateError, Math.abs(x - nx), Math.abs(y - ny));
}
for (const field of ['links', 'childrenOf', 'upOf', 'upRelOf', 'secondaryFrom']) {
  assert.deepEqual(actual[field], reference[field], field);
}
assert.ok(maxCoordinateError < 1e-7, String(maxCoordinateError));
fs.writeFileSync(receipt, JSON.stringify({
  source_count: nodes.length,
  rendered_nodes: actual.nodes.length,
  edges: actual.links.length,
  max_coordinate_error: maxCoordinateError,
  reference_ms: mid - start,
  native_wasm_ms: end - mid,
}, null, 2) + '\n');
