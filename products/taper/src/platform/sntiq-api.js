/* SNTIQ API Client: Theme Toggle, Live Stats, Interactive Explorer & Reference */
(function () {
  'use strict';

  var STORAGE_KEY = 'color-scheme';
  var metaScheme = document.querySelector('meta[name="color-scheme"]');
  var darkQuery = window.matchMedia('(prefers-color-scheme: dark)');

  function currentSystemScheme() {
    return darkQuery.matches ? 'dark' : 'light';
  }

  function readStoredScheme() {
    try {
      var v = localStorage.getItem(STORAGE_KEY);
      return (v === 'light' || v === 'dark') ? v : null;
    } catch (e) {
      return null;
    }
  }

  function applySchemeMeta(stored) {
    if (!metaScheme) return;
    metaScheme.content = (stored === 'light' || stored === 'dark') ? stored : 'light dark';
  }

  // Two-state system-aware toggle (follows modern-web-guidance dark-mode-toggle)
  var themeBtn = document.getElementById('sntiq-theme-toggle');
  if (themeBtn) {
    themeBtn.addEventListener('click', function () {
      var stored = readStoredScheme();
      var rendered = stored || currentSystemScheme();
      var target = rendered === 'dark' ? 'light' : 'dark';
      var nextStored = target === currentSystemScheme() ? null : target;
      try {
        if (nextStored) {
          localStorage.setItem(STORAGE_KEY, nextStored);
        } else {
          localStorage.removeItem(STORAGE_KEY);
        }
      } catch (e) {
        // Still apply to page even if storage is blocked
      }
      applySchemeMeta(nextStored || (target === currentSystemScheme() ? null : target));
      if (!readStoredScheme() && nextStored) {
        metaScheme.content = target;
      }
    });
  }

  window.addEventListener('storage', function (ev) {
    if (ev.key === STORAGE_KEY) {
      applySchemeMeta(readStoredScheme());
    }
  });

  // Copy helper with polite live announcement
  var liveRegion = document.getElementById('sntiq-live');
  function announce(msg) {
    if (!liveRegion) return;
    liveRegion.textContent = '';
    window.setTimeout(function () { liveRegion.textContent = msg; }, 20);
  }

  function copyText(text, btn) {
    if (!navigator.clipboard || !navigator.clipboard.writeText) {
      var ta = document.createElement('textarea');
      ta.value = text;
      ta.style.position = 'fixed';
      ta.style.opacity = '0';
      document.body.appendChild(ta);
      ta.select();
      try { document.execCommand('copy'); } catch (e) {}
      document.body.removeChild(ta);
      flashCopied(btn);
      return;
    }
    navigator.clipboard.writeText(text).then(function () {
      flashCopied(btn);
    }).catch(function () {});
  }

  function flashCopied(btn) {
    announce('Copied to clipboard');
    if (!btn) return;
    var orig = btn.getAttribute('data-orig-label') || btn.textContent;
    btn.setAttribute('data-orig-label', orig);
    btn.textContent = 'Copied';
    window.clearTimeout(btn._copyTimer);
    btn._copyTimer = window.setTimeout(function () {
      btn.textContent = orig;
    }, 1600);
  }

  document.addEventListener('click', function (ev) {
    var btn = ev.target.closest('[data-copy-target], [data-copy-text]');
    if (!btn) return;
    var txt = btn.getAttribute('data-copy-text');
    if (!txt) {
      var sel = btn.getAttribute('data-copy-target');
      var el = sel ? document.getElementById(sel) : null;
      txt = el ? el.textContent : '';
    }
    if (txt) copyText(txt.trim(), btn);
  });

  // Live Kerf stats hydration (progressive enhancement on /kerf/)
  var kerfStatsHost = document.querySelector('[data-kerf-stats-url]');
  if (kerfStatsHost) {
    var statsUrl = kerfStatsHost.getAttribute('data-kerf-stats-url');
    fetch(statsUrl, { headers: { 'Accept': 'application/json' } })
      .then(function (r) { return r.ok ? r.json() : null; })
      .then(function (d) {
        if (!d || typeof d !== 'object') return;
        var acts = (d.acts_fed || 0) + (d.acts_by || 0) + (d.eu_instruments || 0);
        var map = {
          acts: acts ? acts.toLocaleString('en-US') + ' indexed acts' : null,
          gii: d.gii_catalog_total ? d.gii_catalog_total.toLocaleString('en-US') + ' GII catalog' : null,
          eu: d.eu_index_total ? d.eu_index_total.toLocaleString('en-US') + ' EU instruments' : null,
          decisions: typeof d.decisions === 'number' ? d.decisions.toLocaleString('en-US') + ' decisions' : null,
          observations: d.official_federal_observations ? d.official_federal_observations.toLocaleString('en-US') + ' observations' : null,
          built: typeof d.built_at === 'string' ? 'build ' + d.built_at.slice(0, 10) : null
        };
        var nodes = document.querySelectorAll('[data-kerf-stat]');
        for (var i = 0; i < nodes.length; i++) {
          var key = nodes[i].getAttribute('data-kerf-stat');
          if (map[key]) {
            nodes[i].textContent = map[key];
            nodes[i].hidden = false;
          }
        }
        var container = document.getElementById('kerf-live-metrics');
        if (container) container.hidden = false;
      })
      .catch(function () {});
  }

  // Endpoint table search filter (on /kerf/ and /taper/)
  var tableFilter = document.getElementById('endpoint-table-filter');
  if (tableFilter) {
    var tbody = document.getElementById('endpoint-table-body');
    var countEl = document.getElementById('endpoint-table-count');
    var rows = tbody ? Array.prototype.slice.call(tbody.querySelectorAll('tr')) : [];
    tableFilter.addEventListener('input', function () {
      var q = tableFilter.value.trim().toLowerCase();
      var shown = 0;
      for (var i = 0; i < rows.length; i++) {
        var match = !q || rows[i].textContent.toLowerCase().indexOf(q) !== -1;
        rows[i].hidden = !match;
        if (match) shown++;
      }
      if (countEl) {
        countEl.textContent = shown + ' / ' + rows.length + ' endpoints';
      }
    });
  }

  // ── Shared OpenAPI helpers for Explorer (/docs) and Reference (/redoc) ──
  var pageMode = document.body.getAttribute('data-page');
  if (pageMode !== 'explorer' && pageMode !== 'redoc') return;

  var root = document.getElementById('api-app');
  if (!root) return;

  var openapiUrl = root.getAttribute('data-openapi-url');
  var rawBase = root.getAttribute('data-api-base');
  var serviceKey = root.getAttribute('data-service-key') || 'platform';
  var siblingDocs = root.getAttribute('data-docs-url') || 'docs';
  var siblingRedoc = root.getAttribute('data-redoc-url') || 'redoc';

  function resolveApiBase() {
    if (rawBase === '.') {
      return window.location.pathname.replace(/\/(docs|redoc)\/?$/, '');
    }
    return (rawBase || '').replace(/\/$/, '');
  }

  var apiBase = resolveApiBase();

  function el(tag, attrs, children) {
    var node = document.createElement(tag);
    if (attrs) {
      for (var k in attrs) {
        if (!Object.prototype.hasOwnProperty.call(attrs, k) || attrs[k] == null) continue;
        if (k === 'className') node.className = attrs[k];
        else if (k === 'text') node.textContent = attrs[k];
        else if (k === 'hidden') node.hidden = !!attrs[k];
        else node.setAttribute(k, String(attrs[k]));
      }
    }
    if (children != null) {
      if (!Array.isArray(children)) children = [children];
      for (var i = 0; i < children.length; i++) {
        var c = children[i];
        if (c == null || c === false) continue;
        node.appendChild(typeof c === 'string' ? document.createTextNode(c) : c);
      }
    }
    return node;
  }

  function opAnchorId(method, path) {
    return 'op-' + method.toLowerCase() + '-' + path.replace(/[^a-zA-Z0-9]+/g, '-').replace(/^-|-$/g, '').toLowerCase();
  }

  function resolveRef(obj, spec, seen) {
    if (!obj || typeof obj !== 'object') return obj;
    if (!obj.$ref) return obj;
    seen = seen || {};
    if (seen[obj.$ref]) return { type: 'object', description: 'Circular reference' };
    seen[obj.$ref] = true;
    var parts = obj.$ref.replace(/^#\//, '').split('/');
    var cur = spec;
    for (var i = 0; i < parts.length; i++) {
      if (cur && typeof cur === 'object') cur = cur[parts[i]];
      else return obj;
    }
    return resolveRef(cur, spec, seen);
  }

  function unwrapSchema(raw, spec) {
    var s = resolveRef(raw, spec) || {};
    var nullable = false;
    if (Array.isArray(s.anyOf)) {
      var nonNull = [];
      for (var i = 0; i < s.anyOf.length; i++) {
        var b = resolveRef(s.anyOf[i], spec) || {};
        if (b.type === 'null') nullable = true;
        else nonNull.push(b);
      }
      if (nonNull.length === 1) {
        var merged = Object.assign({}, nonNull[0]);
        if (s.default !== undefined && merged.default === undefined) merged.default = s.default;
        if (s.description && !merged.description) merged.description = s.description;
        if (s.title && !merged.title) merged.title = s.title;
        merged._nullable = nullable;
        return merged;
      }
    }
    if (Array.isArray(s.type)) {
      var types = s.type.filter(function (t) { if (t === 'null') { nullable = true; return false; } return true; });
      var copy = Object.assign({}, s, { type: types[0] || 'any', _nullable: nullable });
      return copy;
    }
    return s;
  }

  function formatType(raw, spec) {
    var s = unwrapSchema(raw, spec);
    if (!s) return 'any';
    var t = s.type || (s.properties ? 'object' : (s.enum ? 'enum' : 'any'));
    if (t === 'array') {
      t = 'array<' + formatType(s.items, spec) + '>';
    } else if (s.format) {
      t += ' (' + s.format + ')';
    }
    if (s.enum && s.enum.length <= 6) {
      t = s.enum.map(function (v) { return JSON.stringify(v); }).join(' | ');
    }
    if (s._nullable) t += ' | null';
    return t;
  }

  function sampleFromSchema(raw, spec, depth) {
    depth = depth || 0;
    if (depth > 5) return {};
    var s = unwrapSchema(raw, spec);
    if (!s) return null;
    if (s.example !== undefined) return s.example;
    if (Array.isArray(s.examples) && s.examples.length) return s.examples[0];
    if (s.default !== undefined && s.default !== null) return s.default;
    if (Array.isArray(s.enum) && s.enum.length) return s.enum[0];
    if (s.type === 'object' || s.properties) {
      var out = {};
      var props = s.properties || {};
      var req = Array.isArray(s.required) ? s.required : [];
      var keys = Object.keys(props);
      for (var i = 0; i < keys.length; i++) {
        var k = keys[i];
        var p = unwrapSchema(props[k], spec);
        if (req.indexOf(k) !== -1 || !p._nullable) {
          out[k] = sampleFromSchema(props[k], spec, depth + 1);
        }
      }
      return out;
    }
    if (s.type === 'array') {
      return [sampleFromSchema(s.items, spec, depth + 1)];
    }
    if (s.type === 'integer') return s.minimum !== undefined ? s.minimum : 1;
    if (s.type === 'number') return s.minimum !== undefined ? s.minimum : 1;
    if (s.type === 'boolean') return false;
    if (s.type === 'string') {
      if (s.format === 'date') return '2026-09-28';
      return 'string';
    }
    return '';
  }

  // Domain grouping so untagged OpenAPI specs organize cleanly
  function groupForEndpoint(path, op) {
    if (Array.isArray(op.tags) && op.tags.length > 0 && op.tags[0].toLowerCase() !== 'default') {
      var tag = op.tags[0];
      if (tag === 'chamfer') return 'Chamfer PDF';
      return tag.charAt(0).toUpperCase() + tag.slice(1);
    }
    if (serviceKey === 'taper') {
      if (/^\/(health|version|stats|sources|capabilities|matters)$/.test(path)) return 'Service & metadata';
      if (path.indexOf('/resolve/') === 0 || path === '/places') return 'Resolution & places';
      if (path.indexOf('/courts') === 0) return 'Courts registry';
      if (path.indexOf('/authorities') === 0 || path === '/graph') return 'Authorities & graph';
      return 'Research & other';
    }
    if (serviceKey === 'kerf') {
      if (/^\/(health|version|stats|data-policy|capabilities|feed|digest)$/.test(path)) return 'Core & status';
      if (path.indexOf('/acts') === 0 || path === '/retrospective-history.sqlite') return 'Legislation & acts';
      if (path.indexOf('/norms') === 0) return 'Norms (Git semantics)';
      if (path.indexOf('/changes') === 0 || path.indexOf('/amending-acts') === 0 || path === '/git' || path === '/federal-history' || path === '/official-states' || path === '/verified-reconstructions' || path === '/official-transition-reviews') return 'History & verification';
      if (path.indexOf('/decisions') === 0 || path === '/decision-passages') return 'Court decisions';
      if (path.indexOf('/procedures') === 0 || path === '/amendment-fates' || path.indexOf('/bavaria/') === 0) return 'Procedures & guidance';
      if (path.indexOf('/materials') === 0 || path === '/search' || path === '/citations' || path === '/graph' || path === '/hierarchy' || path === '/eu-index') return 'Materials, graph & search';
      return 'General';
    }
    if (path.indexOf('/chamfer/') !== -1) return 'Chamfer PDF';
    return 'Platform';
  }

  function renderPathNodes(path) {
    var frag = document.createDocumentFragment();
    var parts = path.split(/(\{[^}]+\})/g);
    for (var i = 0; i < parts.length; i++) {
      if (!parts[i]) continue;
      if (parts[i].charAt(0) === '{') {
        frag.appendChild(el('span', { className: 'ep-param-seg', text: parts[i] }));
      } else {
        frag.appendChild(document.createTextNode(parts[i]));
      }
    }
    return frag;
  }

  function renderJsonHighlighted(text) {
    var frag = document.createDocumentFragment();
    var re = /("(?:\\u[a-fA-F0-9]{4}|\\[^u]|[^\\"])*"(?:\s*:)?|\b(?:true|false|null)\b|-?\d+(?:\.\d*)?(?:[eE][+\-]?\d+)?)/g;
    var last = 0;
    var m;
    while ((m = re.exec(text)) !== null) {
      if (m.index > last) {
        frag.appendChild(document.createTextNode(text.slice(last, m.index)));
      }
      var tok = m[0];
      var cls = 'j-n';
      if (tok.charAt(0) === '"') {
        cls = /:$/.test(tok) ? 'j-k' : 'j-s';
      } else if (/true|false|null/.test(tok)) {
        cls = 'j-b';
      }
      frag.appendChild(el('span', { className: cls, text: tok }));
      last = re.lastIndex;
    }
    if (last < text.length) {
      frag.appendChild(document.createTextNode(text.slice(last)));
    }
    return frag;
  }

  function buildCurl(method, fullUrl, bodyStr) {
    var m = method.toUpperCase();
    if (m === 'GET') {
      return 'curl -s "' + fullUrl + '"';
    }
    var safeBody = (bodyStr || '{}').replace(/'/g, "'\\''");
    return "curl -s -X " + m + ' "' + fullUrl + '" \\\n  -H "Content-Type: application/json" \\\n  -d \'' + safeBody + "'";
  }

  function formatBytes(n) {
    if (n < 1024) return n + ' B';
    if (n < 1024 * 1024) return (n / 1024).toFixed(1) + ' KB';
    return (n / (1024 * 1024)).toFixed(2) + ' MB';
  }

  function cleanSummary(op, path) {
    if (op.summary) return op.summary;
    return path;
  }

  function parseSpecOperations(spec) {
    var methodsOrder = ['get', 'post', 'put', 'patch', 'delete'];
    var list = [];
    var paths = spec.paths || {};
    var pathKeys = Object.keys(paths);
    for (var i = 0; i < pathKeys.length; i++) {
      var p = pathKeys[i];
      var item = paths[p] || {};
      var sharedParams = Array.isArray(item.parameters) ? item.parameters : [];
      for (var j = 0; j < methodsOrder.length; j++) {
        var m = methodsOrder[j];
        if (!item[m]) continue;
        var op = item[m];
        var params = sharedParams.concat(Array.isArray(op.parameters) ? op.parameters : []);
        list.push({
          id: opAnchorId(m, p),
          method: m.toUpperCase(),
          path: p,
          summary: cleanSummary(op, p),
          description: op.description || '',
          operationId: op.operationId || '',
          parameters: params,
          requestBody: op.requestBody || null,
          responses: op.responses || {},
          group: groupForEndpoint(p, op)
        });
      }
    }
    return list;
  }

  function groupOperations(ops) {
    var groups = [];
    var byName = {};
    for (var i = 0; i < ops.length; i++) {
      var g = ops[i].group;
      if (!byName[g]) {
        byName[g] = { name: g, items: [] };
        groups.push(byName[g]);
      }
      byName[g].items.push(ops[i]);
    }
    return groups;
  }

  function buildSchemaTable(rawSchema, spec, captionText) {
    var s = unwrapSchema(rawSchema, spec);
    if (!s || !s.properties) return null;
    var req = Array.isArray(s.required) ? s.required : [];
    var tbody = el('tbody');
    var keys = Object.keys(s.properties);
    for (var i = 0; i < keys.length; i++) {
      var name = keys[i];
      var prop = unwrapSchema(s.properties[name], spec);
      var isReq = req.indexOf(name) !== -1;
      var notes = [];
      if (prop.description) notes.push(prop.description);
      if (prop.default !== undefined && prop.default !== null) notes.push('Default: ' + JSON.stringify(prop.default));
      if (prop.minimum !== undefined) notes.push('Min: ' + prop.minimum);
      if (prop.maximum !== undefined) notes.push('Max: ' + prop.maximum);
      if (prop.maxLength !== undefined) notes.push('Max length: ' + prop.maxLength);
      tbody.appendChild(el('tr', null, [
        el('th', { scope: 'row', text: name }),
        el('td', { 'data-label': 'Type', className: 'data', text: formatType(s.properties[name], spec) }),
        el('td', { 'data-label': 'Required', text: isReq ? 'Required' : 'Optional' }),
        el('td', { 'data-label': 'Notes', text: notes.join(' · ') || 'None' })
      ]));
    }
    var capId = 'cap-' + Math.random().toString(36).slice(2, 9);
    return el('div', { tabindex: '0', role: 'region', 'aria-labelledby': capId, className: 'table-wrap' }, [
      el('table', { className: 'sntiq-table' }, [
        el('caption', { id: capId, text: captionText }),
        el('thead', null, [
          el('tr', null, [
            el('th', { scope: 'col', text: 'Field' }),
            el('th', { scope: 'col', text: 'Type' }),
            el('th', { scope: 'col', text: 'Required' }),
            el('th', { scope: 'col', text: 'Description' })
          ])
        ]),
        tbody
      ])
    ]);
  }

  function buildResponsesList(responses, spec) {
    var codes = Object.keys(responses || {});
    if (!codes.length) return null;
    var ul = el('ul', { className: 'resp-codes' });
    for (var i = 0; i < codes.length; i++) {
      var code = codes[i];
      var r = responses[code] || {};
      var ct = r.content ? Object.keys(r.content)[0] : '';
      var schemaRef = ct && r.content[ct] && r.content[ct].schema ? r.content[ct].schema : null;
      var desc = el('div', null, [
        el('span', { text: r.description || 'Response' }),
        ct ? el('span', { className: 'data', text: ' · ' + ct }) : null
      ]);
      if (schemaRef && schemaRef.$ref) {
        var refName = schemaRef.$ref.split('/').pop();
        desc.appendChild(el('span', { className: 'data', text: ' (' + refName + ')' }));
      }
      ul.appendChild(el('li', { className: 'resp-code-row' }, [
        el('span', { className: 'data', text: code }),
        desc
      ]));
    }
    return ul;
  }

  // ── Interactive Explorer (/docs) ──
  function renderExplorer(spec) {
    var ops = parseSpecOperations(spec);
    var groups = groupOperations(ops);
    var methodsSet = {};
    for (var i = 0; i < ops.length; i++) methodsSet[ops[i].method] = true;
    var methods = Object.keys(methodsSet);

    var versionMeta = document.getElementById('spec-meta');
    if (versionMeta && spec.info) {
      versionMeta.textContent = 'OpenAPI ' + (spec.openapi || '3.1') + ' · v' + (spec.info.version || '1.0') + ' · ' + ops.length + ' endpoints';
    }

    root.innerHTML = '';

    // Toolbar
    var searchId = 'api-filter-input';
    var searchInput = el('input', {
      id: searchId,
      type: 'search',
      className: 'sntiq-input',
      placeholder: 'Filter endpoints, parameters, or descriptions...',
      autocomplete: 'off'
    });

    var activeMethod = 'ALL';
    var methodButtons = [];
    var pillRow = el('div', { className: 'filter-pills', role: 'group', 'aria-label': 'Filter by HTTP method' });
    if (methods.length > 1) {
      var allChoices = ['ALL'].concat(methods);
      for (var mIdx = 0; mIdx < allChoices.length; mIdx++) {
        (function (mName) {
          var b = el('button', {
            type: 'button',
            className: 'pill-btn',
            'aria-pressed': mName === 'ALL' ? 'true' : 'false',
            text: mName === 'ALL' ? 'All' : mName
          });
          b.addEventListener('click', function () {
            activeMethod = mName;
            for (var k = 0; k < methodButtons.length; k++) {
              methodButtons[k].setAttribute('aria-pressed', methodButtons[k]._m === activeMethod ? 'true' : 'false');
            }
            applyFilter();
          });
          b._m = mName;
          methodButtons.push(b);
          pillRow.appendChild(b);
        })(allChoices[mIdx]);
      }
    }

    var matchBadge = el('span', { className: 'bound', 'aria-live': 'polite', text: ops.length + ' endpoints' });

    var toggleAllBtn = el('button', {
      type: 'button',
      className: 'sntiq-btn sntiq-btn-sm',
      commandfor: 'explorer-groups',
      command: '--toggle-all',
      'data-toggle-all': 'true',
      'aria-expanded': 'false'
    }, [
      el('span', { className: 'lbl-expand', text: 'Expand all' }),
      el('span', { className: 'lbl-collapse', text: 'Collapse all' })
    ]);

    var toolbar = el('div', { className: 'toolbar' }, [
      el('search', { className: 'search-box' }, [
        el('label', { 'for': searchId, className: 'sr-only', text: 'Filter endpoints' }),
        el('div', { className: 'search-input-wrap' }, [searchInput]),
        methods.length > 1 ? pillRow : null
      ]),
      el('div', { className: 'toolbar-right' }, [
        matchBadge,
        toggleAllBtn
      ])
    ]);

    var groupsHost = el('div', { id: 'explorer-groups' });
    var allDetails = [];
    var groupSections = [];

    for (var gIdx = 0; gIdx < groups.length; gIdx++) {
      var grp = groups[gIdx];
      var secHeadingId = 'grp-' + gIdx;
      var secCount = el('span', { className: 'data', text: grp.items.length + (grp.items.length === 1 ? ' endpoint' : ' endpoints') });
      var sec = el('section', { className: 'ep-group', 'aria-labelledby': secHeadingId }, [
        el('div', { className: 'ep-group-head' }, [
          el('h2', { id: secHeadingId, className: 'ep-group-title', text: grp.name }),
          secCount
        ])
      ]);

      var secItems = [];
      for (var oIdx = 0; oIdx < grp.items.length; oIdx++) {
        var op = grp.items[oIdx];
        var det = buildExplorerItem(op, spec);
        det._op = op;
        det._searchText = (op.method + ' ' + op.path + ' ' + op.summary + ' ' + op.description + ' ' + op.group + ' ' +
          op.parameters.map(function (p) { return (p.name || '') + ' ' + (p.description || ''); }).join(' ')).toLowerCase();
        allDetails.push(det);
        secItems.push(det);
        sec.appendChild(det);
      }

      groupSections.push({ el: sec, items: secItems, countEl: secCount });
      groupsHost.appendChild(sec);
    }

    var emptyMsg = el('p', { className: 'empty-state', hidden: true, text: 'No endpoints match the current filter.' });
    root.appendChild(toolbar);
    root.appendChild(groupsHost);
    root.appendChild(emptyMsg);

    function syncToggleAllState() {
      var visible = allDetails.filter(function (d) { return !d.hidden; });
      var allOpen = visible.length > 0 && visible.every(function (d) { return d.open; });
      toggleAllBtn.setAttribute('aria-expanded', allOpen ? 'true' : 'false');
    }

    function runToggleAll() {
      var expand = toggleAllBtn.getAttribute('aria-expanded') !== 'true';
      for (var i = 0; i < allDetails.length; i++) {
        if (!allDetails[i].hidden) allDetails[i].open = expand;
      }
      syncToggleAllState();
    }

    // Invoker command with baseline fallback (modern-web-guidance: accordion)
    if (Object.hasOwn(HTMLButtonElement.prototype, 'commandForElement')) {
      document.addEventListener('command', function (ev) {
        if (ev.command === '--toggle-all' && ev.target === groupsHost) {
          runToggleAll();
        }
      }, { capture: true });
    } else {
      toggleAllBtn.addEventListener('click', runToggleAll);
    }

    document.addEventListener('toggle', function (ev) {
      if (ev.target && ev.target.classList && ev.target.classList.contains('ep-item')) {
        syncToggleAllState();
      }
    }, { capture: true });

    function applyFilter() {
      var q = searchInput.value.trim().toLowerCase();
      var totalShown = 0;
      for (var s = 0; s < groupSections.length; s++) {
        var gs = groupSections[s];
        var gShown = 0;
        for (var k = 0; k < gs.items.length; k++) {
          var d = gs.items[k];
          var mOk = activeMethod === 'ALL' || d._op.method === activeMethod;
          var qOk = !q || d._searchText.indexOf(q) !== -1;
          d.hidden = !(mOk && qOk);
          if (!d.hidden) gShown++;
        }
        gs.el.hidden = gShown === 0;
        gs.countEl.textContent = gShown + (gShown === 1 ? ' endpoint' : ' endpoints');
        totalShown += gShown;
      }
      emptyMsg.hidden = totalShown > 0;
      matchBadge.textContent = totalShown === ops.length
        ? ops.length + ' endpoints'
        : totalShown + ' / ' + ops.length + ' endpoints';
      syncToggleAllState();
    }

    searchInput.addEventListener('input', applyFilter);

    function openHashTarget() {
      var hash = window.location.hash.replace(/^#/, '');
      if (!hash) return;
      var target = document.getElementById(hash);
      if (target && target.tagName === 'DETAILS') {
        target.open = true;
        target.scrollIntoView({ block: 'start' });
        syncToggleAllState();
      }
    }
    openHashTarget();
    window.addEventListener('hashchange', openHashTarget);
  }

  function buildExplorerItem(op, spec) {
    var det = el('details', { id: op.id, className: 'ep-item' });
    var methCls = 'meth meth-' + op.method.toLowerCase();

    var pathSpan = el('span', { className: 'ep-path' });
    pathSpan.appendChild(renderPathNodes(op.path));

    var sum = el('summary', { className: 'ep-summary' }, [
      el('span', { className: methCls, text: op.method }),
      el('span', { className: 'ep-summary-main' }, [
        pathSpan,
        el('span', { className: 'ep-sum-text', text: op.summary })
      ])
    ]);

    var body = el('div', { className: 'ep-body' });

    var copyPermBtn = el('button', { type: 'button', className: 'sntiq-btn sntiq-btn-sm', text: 'Copy link' });
    copyPermBtn.addEventListener('click', function () {
      var url = window.location.origin + window.location.pathname + '#' + op.id;
      copyText(url, copyPermBtn);
    });

    var refLink = el('a', {
      href: siblingRedoc + '#' + op.id,
      className: 'sntiq-btn sntiq-btn-sm',
      text: 'Reference'
    });

    body.appendChild(el('div', { className: 'ep-meta-bar' }, [
      el('span', { className: 'ep-op-id', text: op.operationId || (op.method + ' ' + op.path) }),
      el('div', { className: 'ep-meta-links' }, [copyPermBtn, refLink])
    ]));

    if (op.description) {
      var docDiv = el('div', { className: 'ep-doc' });
      var paras = op.description.trim().split(/\n\s*\n/);
      for (var p = 0; p < paras.length; p++) {
        docDiv.appendChild(el('p', { text: paras[p].trim() }));
      }
      body.appendChild(docDiv);
    }

    // Interactive Try-it-out form
    var form = el('form', { className: 'try-form' });
    var controls = [];

    if (op.parameters.length > 0) {
      form.appendChild(el('p', { className: 'ep-subhead', text: 'Parameters' }));
      var pGrid = el('div', { className: 'param-grid' });
      for (var i = 0; i < op.parameters.length; i++) {
        var param = resolveRef(op.parameters[i], spec) || {};
        var schema = unwrapSchema(param.schema, spec);
        var inputId = op.id + '-p-' + i;
        var inputEl;
        if (Array.isArray(schema.enum) && schema.enum.length > 0) {
          inputEl = el('select', { id: inputId, className: 'param-input' });
          if (!param.required) inputEl.appendChild(el('option', { value: '', text: '(omit)' }));
          for (var eIdx = 0; eIdx < schema.enum.length; eIdx++) {
            var optVal = String(schema.enum[eIdx]);
            var opt = el('option', { value: optVal, text: optVal });
            if (schema.default !== undefined && String(schema.default) === optVal) opt.selected = true;
            inputEl.appendChild(opt);
          }
        } else {
          var initVal = schema.default !== undefined && schema.default !== null ? String(schema.default) : '';
          inputEl = el('input', {
            id: inputId,
            type: 'text',
            className: 'param-input',
            value: initVal,
            placeholder: param.required ? ('Required (' + formatType(param.schema, spec) + ')') : ('Optional (' + formatType(param.schema, spec) + ')'),
            autocomplete: 'off'
          });
          if (param.required) inputEl.required = true;
        }

        var tags = el('span', { className: 'param-tags' }, [
          el('span', { text: param.in || 'query' }),
          el('span', { text: '· ' + formatType(param.schema, spec) }),
          param.required ? el('span', { className: 'param-req', text: '· required' }) : null
        ]);

        pGrid.appendChild(el('div', { className: 'param-row' }, [
          el('label', { 'for': inputId, className: 'param-label' }, [
            el('span', { className: 'param-name', text: param.name || '' }),
            tags
          ]),
          el('div', { className: 'param-control' }, [
            inputEl,
            param.description ? el('p', { className: 'param-desc', text: param.description }) : null
          ])
        ]));

        controls.push({ param: param, el: inputEl, initVal: inputEl.value });
      }
      form.appendChild(pGrid);
    }

    var bodyEditor = null;
    var initialBodyStr = '';
    if (op.requestBody && op.requestBody.content) {
      var jsonContent = op.requestBody.content['application/json'] || op.requestBody.content[Object.keys(op.requestBody.content)[0]];
      if (jsonContent && jsonContent.schema) {
        var bodyId = op.id + '-body';
        initialBodyStr = JSON.stringify(sampleFromSchema(jsonContent.schema, spec), null, 2);
        form.appendChild(el('label', { 'for': bodyId, className: 'ep-subhead', text: 'Request body (application/json)' }));
        bodyEditor = el('textarea', {
          id: bodyId,
          className: 'body-editor',
          spellcheck: 'false'
        });
        bodyEditor.value = initialBodyStr;
        form.appendChild(bodyEditor);

        var bodySchemaTable = buildSchemaTable(jsonContent.schema, spec, 'Request body fields');
        if (bodySchemaTable) form.appendChild(bodySchemaTable);
      }
    }

    var urlPreview = el('div', { className: 'try-url-preview', tabindex: '0' });

    function computeRequestUrl() {
      var p = op.path;
      var qs = [];
      for (var k = 0; k < controls.length; k++) {
        var c = controls[k];
        var v = c.el.value.trim();
        if (c.param.in === 'path') {
          p = p.replace('{' + c.param.name + '}', encodeURIComponent(v || '{' + c.param.name + '}'));
        } else if (v !== '') {
          qs.push(encodeURIComponent(c.param.name) + '=' + encodeURIComponent(v));
        }
      }
      var rel = apiBase + p + (qs.length ? '?' + qs.join('&') : '');
      return {
        relative: rel,
        absolute: window.location.origin + rel
      };
    }

    function updatePreview() {
      var u = computeRequestUrl();
      urlPreview.textContent = op.method + ' ' + u.absolute;
      if (openRawLink) openRawLink.href = u.relative;
    }

    for (var ci = 0; ci < controls.length; ci++) {
      controls[ci].el.addEventListener('input', updatePreview);
      controls[ci].el.addEventListener('change', updatePreview);
    }

    var sendBtn = el('button', { type: 'submit', className: 'sntiq-btn sntiq-btn-primary sntiq-btn-sm', text: 'Send request' });
    var curlBtn = el('button', { type: 'button', className: 'sntiq-btn sntiq-btn-sm', text: 'Copy curl' });
    var openRawLink = op.method === 'GET' ? el('a', {
      href: apiBase + op.path,
      target: '_blank',
      rel: 'noopener noreferrer',
      className: 'sntiq-btn sntiq-btn-sm',
      text: 'Open URL'
    }) : null;
    var resetBtn = (controls.length || bodyEditor) ? el('button', { type: 'button', className: 'sntiq-btn sntiq-btn-sm', text: 'Reset' }) : null;

    curlBtn.addEventListener('click', function () {
      var u = computeRequestUrl();
      copyText(buildCurl(op.method, u.absolute, bodyEditor ? bodyEditor.value : ''), curlBtn);
    });

    if (resetBtn) {
      resetBtn.addEventListener('click', function () {
        for (var k = 0; k < controls.length; k++) controls[k].el.value = controls[k].initVal;
        if (bodyEditor) bodyEditor.value = initialBodyStr;
        updatePreview();
      });
    }

    var respMount = el('div');

    form.appendChild(urlPreview);
    form.appendChild(el('div', { className: 'try-actions' }, [sendBtn, curlBtn, openRawLink, resetBtn]));
    form.appendChild(respMount);
    updatePreview();

    form.addEventListener('submit', function (ev) {
      ev.preventDefault();
      var u = computeRequestUrl();
      if (/\{[^}]+\}/.test(u.relative)) {
        respMount.innerHTML = '';
        respMount.appendChild(el('div', { className: 'resp-box' }, [
          el('div', { className: 'resp-head' }, [
            el('span', { className: 'resp-status', 'data-tone': 'warn', text: 'Fill in all required path parameters before sending.' })
          ])
        ]));
        return;
      }

      var opts = { method: op.method, headers: { 'Accept': 'application/json, text/plain, */*' } };
      if (bodyEditor && op.method !== 'GET') {
        opts.headers['Content-Type'] = 'application/json';
        opts.body = bodyEditor.value;
      }

      sendBtn.disabled = true;
      sendBtn.textContent = 'Sending...';
      var t0 = performance.now();

      fetch(u.relative, opts)
        .then(function (res) {
          var elapsed = Math.round(performance.now() - t0);
          var ct = res.headers.get('content-type') || '';
          var headersList = [];
          res.headers.forEach(function (val, key) { headersList.push([key, val]); });
          headersList.sort(function (a, b) { return a[0].localeCompare(b[0]); });

          var isBinary = /^audio\/|^application\/pdf|^application\/octet-stream|^application\/x-sqlite3|^image\//.test(ct);
          var reader = isBinary ? res.blob() : res.text();
          return reader.then(function (payload) {
            renderLiveResponse(respMount, res.status, res.statusText, elapsed, ct, headersList, payload, isBinary, u.relative);
          });
        })
        .catch(function (err) {
          respMount.innerHTML = '';
          respMount.appendChild(el('div', { className: 'resp-box' }, [
            el('div', { className: 'resp-head' }, [
              el('span', { className: 'resp-status', 'data-tone': 'bad', text: 'Network error: ' + (err && err.message ? err.message : String(err)) })
            ])
          ]));
        })
        .finally(function () {
          sendBtn.disabled = false;
          sendBtn.textContent = 'Send request';
        });
    });

    body.appendChild(form);

    var respList = buildResponsesList(op.responses, spec);
    if (respList) {
      body.appendChild(el('p', { className: 'ep-subhead', text: 'Documented responses' }));
      body.appendChild(respList);
    }

    det.appendChild(sum);
    det.appendChild(body);
    return det;
  }

  function renderLiveResponse(mount, status, statusText, elapsedMs, ct, headersList, payload, isBinary, relUrl) {
    mount.innerHTML = '';
    var tone = status >= 200 && status < 300 ? 'ok' : (status >= 400 && status < 500 ? 'warn' : 'bad');
    var sizeBytes = isBinary ? payload.size : new Blob([payload]).size;

    var headActions = el('div', { className: 'ep-meta-links' });
    var box = el('div', { className: 'resp-box' });

    var head = el('div', { className: 'resp-head' }, [
      el('div', { className: 'resp-meta' }, [
        el('span', { className: 'resp-status', 'data-tone': tone, text: status + (statusText ? ' ' + statusText : '') }),
        el('span', { text: elapsedMs + ' ms' }),
        el('span', { text: formatBytes(sizeBytes) }),
        ct ? el('span', { text: ct.split(';')[0] }) : null
      ]),
      headActions
    ]);
    box.appendChild(head);

    if (headersList.length > 0) {
      var dl = el('dl', { className: 'resp-hdrs-list' });
      for (var i = 0; i < headersList.length; i++) {
        var hk = headersList[i][0];
        var hv = headersList[i][1];
        dl.appendChild(el('dt', { className: hk.indexOf('x-kerf-') === 0 ? 'is-kerf' : '', text: hk }));
        dl.appendChild(el('dd', { text: hv }));
      }
      box.appendChild(el('details', { className: 'resp-hdrs' }, [
        el('summary', { text: 'Response headers (' + headersList.length + ')' }),
        dl
      ]));
    }

    if (isBinary) {
      var objUrl = URL.createObjectURL(payload);
      var dlLink = el('a', { href: objUrl, download: 'response', className: 'sntiq-btn sntiq-btn-sm', text: 'Download' });
      headActions.appendChild(dlLink);
      var binWrap = el('div', { style: 'padding: 1rem;' });
      if (ct.indexOf('audio/') === 0) {
        var aud = el('audio', { controls: '', src: objUrl });
        binWrap.appendChild(aud);
      } else {
        binWrap.appendChild(el('p', { className: 'param-desc', text: 'Binary response received (' + ct + ', ' + formatBytes(sizeBytes) + '). Use Download above to save.' }));
      }
      box.appendChild(binWrap);
    } else {
      var formatted = payload;
      var isJson = false;
      if (ct.indexOf('json') !== -1 || /^\s*[\[{]/.test(payload)) {
        try {
          formatted = JSON.stringify(JSON.parse(payload), null, 2);
          isJson = true;
        } catch (e) {}
      }

      var copyRespBtn = el('button', { type: 'button', className: 'sntiq-btn sntiq-btn-sm', text: 'Copy response' });
      copyRespBtn.addEventListener('click', function () { copyText(formatted, copyRespBtn); });
      headActions.appendChild(copyRespBtn);

      var CAP = 120000;
      var truncated = formatted.length > CAP;
      var pre = el('pre', { className: 'resp-pre', tabindex: '0', role: 'region', 'aria-label': 'Response payload' });
      var code = el('code');
      var shownText = truncated ? formatted.slice(0, CAP) : formatted;
      if (isJson) {
        code.appendChild(renderJsonHighlighted(shownText));
      } else {
        code.textContent = shownText;
      }
      pre.appendChild(code);
      box.appendChild(pre);

      if (truncated) {
        var expandBtn = el('button', { type: 'button', className: 'sntiq-btn sntiq-btn-sm', text: 'Show full payload' });
        var truncBar = el('div', { className: 'resp-trunc' }, [
          el('span', { text: 'Showing first ' + formatBytes(CAP) + ' of ' + formatBytes(sizeBytes) + ' to keep rendering instant.' }),
          expandBtn
        ]);
        expandBtn.addEventListener('click', function () {
          code.textContent = formatted;
          truncBar.remove();
        });
        box.appendChild(truncBar);
      }
    }

    mount.appendChild(box);
    announce('Response received: HTTP ' + status);
  }

  // ── Editorial Reference (/redoc) ──
  function renderReference(spec) {
    var ops = parseSpecOperations(spec);
    var groups = groupOperations(ops);
    var schemas = (spec.components && spec.components.schemas) ? spec.components.schemas : {};
    var schemaNames = Object.keys(schemas);

    var versionMeta = document.getElementById('spec-meta');
    if (versionMeta && spec.info) {
      versionMeta.textContent = 'OpenAPI ' + (spec.openapi || '3.1') + ' · v' + (spec.info.version || '1.0') + ' · ' + ops.length + ' endpoints';
    }

    root.innerHTML = '';

    var searchId = 'ref-filter-input';
    var searchInput = el('input', {
      id: searchId,
      type: 'search',
      className: 'sntiq-input',
      placeholder: 'Filter reference...',
      autocomplete: 'off'
    });

    var tocNav = el('nav', { className: 'toc', 'aria-label': 'Specification sections' });
    var side = el('aside', { className: 'sntiq-side' }, [
      el('search', null, [
        el('label', { 'for': searchId, className: 'sr-only', text: 'Filter specification' }),
        searchInput
      ]),
      tocNav
    ]);

    var mainCol = el('div', { className: 'sntiq-main' });
    var tocLinks = [];
    var opBlocks = [];
    var groupWraps = [];

    for (var g = 0; g < groups.length; g++) {
      var grp = groups[g];
      var grpSecId = 'sec-' + g;
      var tocUl = el('ul');
      var tocGrp = el('div', { className: 'ref-toc-group' }, [
        el('p', { className: 'ref-toc-label', text: grp.name }),
        tocUl
      ]);

      var sec = el('section', { id: grpSecId, className: 'sec' }, [
        el('div', { className: 'sec-head' }, [
          el('h2', { className: 'h2', text: grp.name }),
          el('span', { className: 'data', text: grp.items.length + (grp.items.length === 1 ? ' endpoint' : ' endpoints') })
        ])
      ]);

      var gItems = [];
      for (var i = 0; i < grp.items.length; i++) {
        var op = grp.items[i];
        var tLink = el('a', { href: '#' + op.id, className: 'toc-link' }, [
          el('span', { className: 'ref-toc-path', text: op.path }),
          el('span', { className: 'toc-count', text: op.method })
        ]);
        var tLi = el('li', null, [tLink]);
        tocUl.appendChild(tLi);
        tocLinks.push(tLink);

        var art = buildReferenceArticle(op, spec);
        sec.appendChild(art);

        var rec = {
          op: op,
          art: art,
          tocLi: tLi,
          searchText: (op.method + ' ' + op.path + ' ' + op.summary + ' ' + op.description + ' ' + op.group).toLowerCase()
        };
        opBlocks.push(rec);
        gItems.push(rec);
      }

      groupWraps.push({ sec: sec, tocGrp: tocGrp, items: gItems });
      tocNav.appendChild(tocGrp);
      mainCol.appendChild(sec);
    }

    if (schemaNames.length > 0) {
      var mUl = el('ul');
      var mSec = el('section', { id: 'sec-schemas', className: 'sec' }, [
        el('div', { className: 'sec-head' }, [
          el('h2', { className: 'h2', text: 'Data models' }),
          el('span', { className: 'data', text: schemaNames.length + ' schemas' })
        ])
      ]);

      for (var si = 0; si < schemaNames.length; si++) {
        var sName = schemaNames[si];
        var sId = 'schema-' + sName.toLowerCase();
        mUl.appendChild(el('li', null, [
          el('a', { href: '#' + sId, className: 'toc-link' }, [
            el('span', { className: 'ref-toc-path', text: sName })
          ])
        ]));
        var card = el('div', { id: sId, className: 'schema-card' }, [
          el('h3', { className: 'schema-name', text: sName })
        ]);
        var st = buildSchemaTable(schemas[sName], spec, sName + ' fields');
        if (st) {
          card.appendChild(st);
        } else {
          var pre = el('pre', { className: 'code-pre', tabindex: '0', role: 'region', 'aria-label': sName + ' schema' });
          pre.appendChild(el('code', { text: JSON.stringify(schemas[sName], null, 2) }));
          card.appendChild(pre);
        }
        mSec.appendChild(card);
      }

      tocNav.appendChild(el('div', { className: 'ref-toc-group' }, [
        el('p', { className: 'ref-toc-label', text: 'Data models' }),
        mUl
      ]));
      mainCol.appendChild(mSec);
    }

    searchInput.addEventListener('input', function () {
      var q = searchInput.value.trim().toLowerCase();
      for (var g = 0; g < groupWraps.length; g++) {
        var gw = groupWraps[g];
        var shown = 0;
        for (var j = 0; j < gw.items.length; j++) {
          var it = gw.items[j];
          var ok = !q || it.searchText.indexOf(q) !== -1;
          it.art.hidden = !ok;
          it.tocLi.hidden = !ok;
          if (ok) shown++;
        }
        gw.sec.hidden = shown === 0;
        gw.tocGrp.hidden = shown === 0;
      }
    });

    root.appendChild(el('div', { className: 'sntiq-grid' }, [side, mainCol]));

    // Scrollspy highlight for TOC
    if ('IntersectionObserver' in window && opBlocks.length) {
      var linkById = {};
      for (var li = 0; li < tocLinks.length; li++) {
        linkById[tocLinks[li].getAttribute('href').slice(1)] = tocLinks[li];
      }
      var io = new IntersectionObserver(function (entries) {
        for (var e = 0; e < entries.length; e++) {
          if (entries[e].isIntersecting) {
            var id = entries[e].target.id;
            for (var k in linkById) linkById[k].classList.remove('is-active');
            if (linkById[id]) linkById[id].classList.add('is-active');
          }
        }
      }, { rootMargin: '-18% 0px -72% 0px' });
      for (var bi = 0; bi < opBlocks.length; bi++) io.observe(opBlocks[bi].art);
    }
  }

  function buildReferenceArticle(op, spec) {
    var art = el('article', { id: op.id, className: 'ref-op' });
    var methCls = 'meth meth-' + op.method.toLowerCase();
    var pathSpan = el('span', { className: 'ep-path' });
    pathSpan.appendChild(renderPathNodes(op.path));

    var tryLink = el('a', {
      href: siblingDocs + '#' + op.id,
      className: 'sntiq-btn sntiq-btn-sm',
      text: 'Try in explorer'
    });

    art.appendChild(el('div', { className: 'ref-op-head' }, [
      el('h3', { className: 'ref-op-title' }, [
        el('span', { className: methCls, text: op.method }),
        pathSpan
      ]),
      tryLink
    ]));

    if (op.summary && op.summary !== op.path) {
      art.appendChild(el('p', { className: 'ref-op-summary', text: op.summary }));
    }

    if (op.description) {
      var docDiv = el('div', { className: 'ep-doc' });
      var paras = op.description.trim().split(/\n\s*\n/);
      for (var p = 0; p < paras.length; p++) {
        docDiv.appendChild(el('p', { text: paras[p].trim() }));
      }
      art.appendChild(docDiv);
    }

    if (op.parameters.length > 0) {
      var capId = op.id + '-params-cap';
      var tbody = el('tbody');
      for (var i = 0; i < op.parameters.length; i++) {
        var param = resolveRef(op.parameters[i], spec) || {};
        var s = unwrapSchema(param.schema, spec);
        var descParts = [];
        if (param.description) descParts.push(param.description);
        if (s.default !== undefined && s.default !== null) descParts.push('Default: ' + JSON.stringify(s.default));
        tbody.appendChild(el('tr', null, [
          el('th', { scope: 'row', text: param.name || '' }),
          el('td', { 'data-label': 'In', className: 'data', text: param.in || 'query' }),
          el('td', { 'data-label': 'Type', className: 'data', text: formatType(param.schema, spec) }),
          el('td', { 'data-label': 'Required', text: param.required ? 'Required' : 'Optional' }),
          el('td', { 'data-label': 'Description', text: descParts.join(' · ') || 'None' })
        ]));
      }
      art.appendChild(el('div', { tabindex: '0', role: 'region', 'aria-labelledby': capId, className: 'table-wrap' }, [
        el('table', { className: 'sntiq-table' }, [
          el('caption', { id: capId, text: 'Parameters' }),
          el('thead', null, [
            el('tr', null, [
              el('th', { scope: 'col', text: 'Parameter' }),
              el('th', { scope: 'col', text: 'In' }),
              el('th', { scope: 'col', text: 'Type' }),
              el('th', { scope: 'col', text: 'Required' }),
              el('th', { scope: 'col', text: 'Description' })
            ])
          ]),
          tbody
        ])
      ]));
    }

    var bodySampleStr = '';
    if (op.requestBody && op.requestBody.content) {
      var jc = op.requestBody.content['application/json'] || op.requestBody.content[Object.keys(op.requestBody.content)[0]];
      if (jc && jc.schema) {
        var st = buildSchemaTable(jc.schema, spec, 'Request body (application/json)');
        if (st) art.appendChild(st);
        bodySampleStr = JSON.stringify(sampleFromSchema(jc.schema, spec), null, 2);
      }
    }

    var curlText = buildCurl(op.method, window.location.origin + apiBase + op.path, bodySampleStr);
    var curlFigCapId = op.id + '-curl-cap';
    var copyBtn = el('button', { type: 'button', className: 'sntiq-btn sntiq-btn-sm', text: 'Copy' });
    copyBtn.addEventListener('click', function () { copyText(curlText, copyBtn); });

    art.appendChild(el('figure', { className: 'code-fig' }, [
      el('div', { className: 'code-head' }, [
        el('figcaption', { id: curlFigCapId, text: 'Example request' }),
        copyBtn
      ]),
      el('pre', { className: 'code-pre', tabindex: '0', role: 'region', 'aria-labelledby': curlFigCapId }, [
        el('code', { text: curlText })
      ])
    ]));

    var respList = buildResponsesList(op.responses, spec);
    if (respList) {
      art.appendChild(el('p', { className: 'ep-subhead', text: 'Responses' }));
      art.appendChild(respList);
    }

    return art;
  }

  // Fetch live OpenAPI JSON and render
  fetch(openapiUrl, { headers: { 'Accept': 'application/json' } })
    .then(function (r) {
      if (!r.ok) throw new Error('HTTP ' + r.status);
      return r.json();
    })
    .then(function (spec) {
      if (pageMode === 'explorer') renderExplorer(spec);
      else renderReference(spec);
    })
    .catch(function (err) {
      root.innerHTML = '';
      root.appendChild(el('p', {
        className: 'empty-state',
        text: 'Could not load OpenAPI specification (' + openapiUrl + '): ' + (err && err.message ? err.message : String(err))
      }));
    });
})();
