// Run with the web checkout's tsx loader and tests/preload-rust.cjs.
// Compares every visible ID, depth, name and expansion state in the full register.
const fs = require('node:fs');
const assert = require('node:assert/strict');
const path = require('node:path');
const vm = require('node:vm');
const requireWeb = require('node:module').createRequire(path.join(process.cwd(), 'package.json'));
const { evaluate } = requireWeb('./core/rustEngine.ts');
const { buildOmnigram } = requireWeb('./modules/taper/omnitree.ts');
const ts = requireWeb('typescript');
const [reference, source, receipt] = process.argv.slice(2);
const original = fs.readFileSync(reference, 'utf8');
const a = original.indexOf('const orderedChildren = '),
  b = original.indexOf('const Row:', a);
assert.ok(a >= 0 && b > a, 'reference no longer contains hierarchy sort');
const referenceSort = vm.runInThisContext(
  ts.transpileModule(
    '(function(){const GERMANY_DOMAIN=-902,EU_DOMAIN=-901,BUND_DOMAIN=-900;' +
      original.slice(a, b) +
      'return orderedChildren;})()',
    {
      compilerOptions: { target: ts.ScriptTarget.ES2022 },
    },
  ).outputText,
);
const raw = JSON.parse(fs.readFileSync(source));
const data = raw.data ?? raw;
const graph = buildOmnigram(data.nodes, data.edges, data.kreise);
const collator = new Intl.Collator('de', { sensitivity: 'base' });
const sorted = [...graph.nodes].sort((a, b) => collator.compare(a.name, b.name));
let rank = 0;
const nodes = sorted.map((node, i) => {
  if (i && collator.compare(sorted[i - 1].name, node.name)) rank++;
  return [node.id, node.kind, node.name, !!node.virtual, rank];
});
const children = [...graph.childrenOf];
assert.equal(evaluate('taper.tree_index', { nodes, children }), nodes.length);
const expected = [];
const roots = referenceSort(graph, 0);
function add(id, depth) {
  const node = graph.byId.get(id),
    kids = referenceSort(graph, id);
  expected.push([id, depth + 1, node.name, !!kids.length]);
  for (const kid of kids) add(kid, depth + 1);
}
for (const root of roots) add(root, 0);
function unescape(input) {
  return input.replace(
    /&(?:amp|quot|lt|gt|#39);/g,
    (s) => ({ '&amp;': '&', '&quot;': '"', '&lt;': '<', '&gt;': '>', '&#39;': "'" })[s],
  );
}
const phases = {};
for (const language of ['en', 'de', 'ru', 'ua']) {
  const start = performance.now();
  const result = evaluate('taper.tree_event', {
    event: 'render',
    lang: language,
    open: children.map(([id]) => id),
  });
  const rx =
    /role="treeitem" data-tree-id="(-?\d+)" aria-level="(\d+)" aria-label="([^"]*)" aria-selected="(?:true|false)" tabindex="-?\d+"( aria-expanded="true")?>/g;
  const observed = Array.from(result.html.matchAll(rx), (m) => [
    Number(m[1]),
    Number(m[2]),
    unescape(m[3]),
    !!m[4],
  ]);
  assert.deepEqual(observed, expected);
  phases[language] = {
    rows: observed.length,
    html_bytes: Buffer.byteLength(result.html),
    elapsed_ms: Math.round(performance.now() - start),
  };
}
const report = {
  nodes_indexed: nodes.length,
  authority_rows: graph.nodes.filter((n) => !n.virtual).length,
  expandable_branches: children.length,
  phases,
};
fs.writeFileSync(receipt, JSON.stringify(report, null, 2) + '\n');
console.log(report);
