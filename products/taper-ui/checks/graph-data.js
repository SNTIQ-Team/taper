// Shared ES module. Switching between Canvas and the outline reuses the same
// network response, layout worker, and authority-search index.
import { loadOmnigram } from './modules/taper/omnitree.client';
import { prepareEngine, evaluate } from './core/rustEngine';
export { loadOmnigram };

let indexed;
export function prepareOutline() {
  if (!indexed) {
    indexed = Promise.all([loadOmnigram(), prepareEngine('taper')])
      .then(([graph]) => {
        const collator = new Intl.Collator('de', { sensitivity: 'base' });
        const rows = [...graph.nodes].sort((a, b) => collator.compare(a.name, b.name));
        let rank = 0;
        const nodes = rows.map((n, i) => {
          if (i && collator.compare(rows[i - 1].name, n.name)) rank++;
          return [n.id, n.kind, n.name, Boolean(n.virtual), rank];
        });
        return evaluate('taper.tree_index', { nodes, children: [...graph.childrenOf] });
      })
      .catch((error) => {
        indexed = null;
        throw error;
      });
  }
  return indexed;
}

let scene;
export function prepareMap() {
  if (!scene)
    scene = loadOmnigram()
      .then((graph) => {
        const collator = new Intl.Collator();
        const category = (id) => {
          const n = graph.byId.get(id);
          return n?.virtual ? '0v' : (n?.kind ?? 'zz');
        };
        const branches = Array.from(graph.childrenOf, ([id, kids]) => {
          const ordered =
            id === 0 || id === -902
              ? kids
              : [...kids].sort(
                  (a, b) =>
                    collator.compare(category(a), category(b)) ||
                    collator.compare(graph.byId.get(a)?.name ?? '', graph.byId.get(b)?.name ?? ''),
                );
          return [id, kids, ordered];
        });
        evaluate('taper.scene_index', {
          virtuals: graph.nodes.filter((n) => n.virtual).map((n) => n.id),
          branches,
        });
        return graph;
      })
      .catch((error) => {
        scene = null;
        throw error;
      });
  return scene;
}
