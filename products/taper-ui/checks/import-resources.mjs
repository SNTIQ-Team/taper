// Use the same contact directory and translations as the original product.
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath, pathToFileURL } from 'node:url';
const source = await import(pathToFileURL(path.resolve('modules/taper/euContacts.ts')));
const contacts = source.EU_CONTACTS ?? source.default.EU_CONTACTS;
const dest = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../assets/contacts.json');
fs.writeFileSync(dest, JSON.stringify(contacts, null, 2) + '\n');

const translationModule = await import(pathToFileURL(path.resolve('modules/taper/i18n/index.ts')));
const translations = translationModule.taperResources ?? translationModule.default.taperResources;
const locales = Object.keys(translations).sort().join(',');
if (locales !== 'de,en,ru,ua') throw Error('Incomplete Taper translation table: ' + locales);
fs.writeFileSync(path.join(path.dirname(dest), 'i18n.json'), JSON.stringify(translations) + '\n');

// The native outline uses exactly the same accessible SVG marks as the Canvas legend.
const require = createRequire(path.resolve('package.json'));
const React = require('react');
const { renderToStaticMarkup } = require('react-dom/server');
const graphStyle = await import(pathToFileURL(path.resolve('modules/taper/graphStyle.tsx')));
const style = graphStyle.NodeMark ? graphStyle : graphStyle.default;
const { NodeMark, LineMark, COURT_THREAD } = style;
const thread = renderToStaticMarkup(
  React.createElement(LineMark, { ...COURT_THREAD, arrow: false, bold: true }),
);
fs.writeFileSync(path.join(path.dirname(dest), 'court-thread.svg'), thread + '\n');

const markers = {};
for (const [type, kind, virtual] of [
  ['eu-ring', 'eu_hub', true],
  ['de-ring', 'de_hub', true],
  ['court-ring', 'justiz', true],
  ['neutral-ring', 'land', true],
  ['eu-dot', 'eu_agency', false],
  ['de-dot', 'amt', false],
  ['court-diamond', 'amtsgericht', false],
  ['eu-diamond', 'eu_court', false],
]) {
  markers[type] = renderToStaticMarkup(React.createElement(NodeMark, { kind, virtual }));
}
fs.writeFileSync(
  path.join(path.dirname(dest), 'node-marks.json'),
  JSON.stringify(markers, null, 2) + '\n',
);
