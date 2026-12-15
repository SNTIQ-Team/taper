/** Package the existing DOM and Canvas views with the native product engine. Run
 * from apps/web using its pinned tsx loader and developer dependencies. */
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

const web = process.cwd();
const require = createRequire(path.join(web, 'package.json'));
const esbuild = require('esbuild');
const output = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  '../../site-ui/assets/taper',
);

const manifest = JSON.parse(fs.readFileSync(path.join(web, 'core/rustAsset.json')));
const wasm = fs.readFileSync(path.join(web, 'public', manifest.taper.url));
if (crypto.createHash('sha256').update(wasm).digest('hex') !== manifest.taper.sha256)
  throw Error('Taper WebAssembly checksum mismatch');
fs.writeFileSync(path.join(output, 'engine.wasm'), wasm);
fs.writeFileSync(path.join(output, 'asset-url.txt'), manifest.taper.url);
const plugin = {
  name: 'native-site',
  setup(build) {
    build.onResolve({ filter: /^taper-canvas-paint$/ }, () => ({
      path: path.resolve(path.dirname(fileURLToPath(import.meta.url)), 'canvas-paint.ts'),
    }));
    build.onResolve({ filter: /^taper-graph-style$/ }, () => ({
      path: 'graph-style',
      namespace: 'tokens',
    }));
    build.onLoad({ filter: /.*/, namespace: 'tokens' }, () => {
      const filename = path.join(web, 'modules/taper/graphStyle.tsx');
      const original = fs.readFileSync(filename, 'utf8');
      const at = original.indexOf('export const NodeMark');
      if (at < 0) throw Error('Missing canonical graph styles');
      return {
        contents: original.slice(0, at).replace("import React from 'react';", ''),
        loader: 'ts',
        resolveDir: web,
      };
    });
    build.onResolve({ filter: /^\.\/omnitree\.client$/ }, () => ({
      path: '/ui/taper/graph-data.js',
      external: true,
    }));
    build.onResolve({ filter: /core\/config$/ }, () => ({
      path: 'service-urls',
      namespace: 'platform',
    }));
    build.onResolve({ filter: /rustAsset\.json$/ }, () => ({
      path: 'wasm',
      namespace: 'platform',
    }));
    build.onLoad({ filter: /.*/, namespace: 'platform' }, (args) => {
      const source = {
        'service-urls':
          "export const taperUrl=path=>'/taper'+(path.startsWith('/')?path:'/'+path);",
        wasm: 'export default ' + JSON.stringify({ taper: manifest.taper }),
      };
      return { contents: source[args.path], resolveDir: web };
    });
    build.onLoad({ filter: /omnitree\.client\.ts$/ }, (args) => {
      const original = fs.readFileSync(args.path, 'utf8');
      const expression = "new URL('./omnitree.worker.ts', import.meta.url)";
      if (!original.includes(expression)) throw Error('Taper worker URL changed');
      return {
        contents: original.replace(expression, "'/ui/taper/graph-worker.js'"),
        loader: 'ts',
        resolveDir: path.dirname(args.path),
      };
    });
  },
};
const common = {
  absWorkingDir: web,
  bundle: true,
  minify: true,
  metafile: true,
  format: 'esm',
  target: 'es2022',
  legalComments: 'eof',
  tsconfig: path.join(web, 'tsconfig.json'),
  plugins: [plugin],
  external: ['/ui/taper/*'],
  define: {
    'process.env.NODE_ENV': '"production"',
    'process.env.NEXT_PUBLIC_TAPER_API_BASE_URL': '"/taper"',
    'process.env.NEXT_PUBLIC_KERF_API_BASE_URL': '"/kerf"',
    'process.env.NEXT_PUBLIC_CHAMFER_API_BASE_URL': '"/chamfer"',
  },
};
async function browserBundle(options) {
  const result = await esbuild.build(options);
  for (const file of Object.keys(result.metafile.inputs)) {
    if (
      /(?:^|\/)node_modules\/(?:react|react-dom|react-i18next|i18next)\//.test(file) ||
      /(?:^|\/)modules\/taper\/(?:GermanyGraph|TaperModule|TreeOutline)\.tsx$/.test(file)
    ) {
      throw Error('Unexpected legacy browser dependency: ' + file);
    }
  }
}
await browserBundle({
  ...common,
  entryPoints: ['modules/taper/omnitree.worker.ts'],
  outfile: path.join(output, 'graph-worker.js'),
});
for (const [source, filename] of [
  ['canvas-view.js', 'graph-view.js'],
  ['form.js', 'form.js'],
  ['tree-view.js', 'tree-view.js'],
  ['graph-data.js', 'graph-data.js'],
]) {
  const entry = fs.readFileSync(
    path.join(path.dirname(fileURLToPath(import.meta.url)), source),
    'utf8',
  );
  await browserBundle({
    ...common,
    stdin: { contents: entry, resolveDir: web, loader: 'jsx' },
    outfile: path.join(output, filename),
  });
}
for (const file of [
  'form.js',
  'graph-view.js',
  'graph-worker.js',
  'tree-view.js',
  'graph-data.js',
]) {
  const bytes = fs.readFileSync(path.join(output, file));
  if (
    bytes.includes(Buffer.from(process.env.HOME + '/')) ||
    bytes.includes(Buffer.from('127.0.0.1:'))
  )
    throw Error('Private build path in ' + file);
}
