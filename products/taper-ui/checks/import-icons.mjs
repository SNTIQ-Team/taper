import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
const require = createRequire(path.resolve('package.json'));
const icons = require('lucide-react');
const react = require('react');
const server = require('react-dom/server');
const result = {};
for (const name of [
  'AlertTriangle',
  'ArrowLeft',
  'ArrowRight',
  'ChevronRight',
  'ExternalLink',
  'Info',
  'Loader2',
  'OctagonAlert',
  'PanelRightOpen',
  'Search',
  'X',
]) {
  result[name] = server.renderToStaticMarkup(
    react.createElement(icons[name], { 'aria-hidden': 'true', className: 'ICON_STYLE' }),
  );
}
fs.writeFileSync(
  path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../assets/icons.json'),
  JSON.stringify(result, null, 2) + '\n',
);
