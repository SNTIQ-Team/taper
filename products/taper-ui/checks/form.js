// DOM, networking and focus adapter for the Taper WebAssembly application.
import { prepareEngine, evaluate } from './core/rustEngine';

let config = JSON.parse(document.querySelector('#taper-client-config').textContent);
const el = document.querySelector('#taper-view [data-module=taper]');
const band = el.firstElementChild;
const content = el.querySelector(':scope > .px-4 > .mx-auto');
const examples = band.querySelector('form + p');
const search = band.querySelector('#taper-place');
const form = search.form;
const label = form.querySelector('label'),
  submit = form.querySelector('[type=submit]');
const header = band.querySelector('[class*="moduleBand_head"]'),
  nav = header.querySelector('nav');
const original = { label: label.className, search: search.className, button: submit.className };
const overlay = document.createElement('div');
overlay.style.display = 'contents';
el.append(overlay);
const requests = new Map();
let view = null,
  lastContent = null,
  lastDrawer = '',
  lastStart = true,
  opener = null;
let graphBundles = {},
  graph = null,
  lastGraph = '',
  currentHost = null,
  graphTicket = 0;
let alive = true;
const ready = () => prepareEngine('taper');
const apply = (method, input) => evaluate('taper.' + method, input);

function rememberFocus(container) {
  const active = document.activeElement;
  if (!active || !container.contains(active)) return null;
  return {
    el: active,
    id: active.id,
    placeHeading: active.hasAttribute('data-taper-place-heading'),
    action: active.dataset.taperAction,
    value: active.dataset.value,
    from: typeof active.selectionStart === 'number' ? active.selectionStart : null,
    to: typeof active.selectionEnd === 'number' ? active.selectionEnd : null,
  };
}
function restoreFocus(mark, container) {
  if (!mark) return;
  const next = mark.el.isConnected
    ? mark.el
    : mark.id
      ? document.getElementById(mark.id)
      : mark.placeHeading
        ? container.querySelector('[data-taper-place-heading]')
        : [...container.querySelectorAll('[data-taper-action]')].find(
            (b) => b.dataset.taperAction === mark.action && b.dataset.value === mark.value,
          );
  if (!next) return;
  next.focus({ preventScroll: true });
  if (mark.from !== null && typeof next.setSelectionRange === 'function')
    next.setSelectionRange(mark.from, mark.to);
}
function paintBand() {
  if (search.value !== view.query) search.value = view.query;
  if (lastStart === view.start) return;
  lastStart = view.start;
  for (const part of [band, header]) {
    if (view.start) delete part.dataset.compact;
    else part.dataset.compact = 'true';
  }
  el.className = 'w-full ' + (view.start ? 'pb-16' : 'min-h-screen pb-20');
  nav.inert = !view.start;
  label.className = view.start ? original.label : 'sr-only';
  search.className = view.start
    ? original.search
    : original.search.replace('h-12 sm:text-[1.0625rem]', 'h-11 min-h-11');
  submit.className = view.start
    ? original.button
    : original.button.replace('h-12 px-5 sm:px-6', 'h-11 px-4');
  if (view.start) form.after(examples);
  else examples.remove();
}
function paintGraph() {
  const host = content.querySelector('[data-taper-graph]');
  const mode = host?.dataset.taperGraph;
  const signature =
    mode &&
    JSON.stringify([
      mode,
      config.lang,
      view.graphFocus,
      view.graphLinks,
      view.extraFocus,
      view.localView,
    ]);
  if (host === currentHost && signature === lastGraph) return;
  const ticket = ++graphTicket;
  if (currentHost !== host) {
    graph?.close();
    graph = null;
    currentHost = host;
  }
  lastGraph = signature;
  if (!host) return;
  const bundle = mode === 'tree' ? 'tree-view' : 'graph-view';
  graphBundles[bundle] ??= import('/ui/taper/' + bundle + '.js').catch((error) => {
    delete graphBundles[bundle];
    throw error;
  });
  graphBundles[bundle]
    .then((module) => {
      if (!alive || ticket !== graphTicket || !host.isConnected) return;
      graph ??= module.mountGraph(host, (id) => dispatch({ type: 'inspect', value: id }));
      return graph.update(mode, view, config);
    })
    .catch(() => {
      if (ticket === graphTicket) host.textContent = config.resources.taper.graphError;
    });
}
function paint() {
  paintBand();
  const result = apply('markup', { lang: config.lang, view, classes: config.classes });
  if (lastContent !== result.content) {
    const focus = rememberFocus(content);
    const tree = document.createElement('template');
    tree.innerHTML = result.content;
    const slot = tree.content.querySelector('[data-taper-graph]');
    if (slot && currentHost && slot.dataset.taperGraph === currentHost.dataset.taperGraph)
      slot.replaceWith(currentHost);
    content.replaceChildren(tree.content);
    lastContent = result.content;
    restoreFocus(focus, content);
  }
  paintGraph();
  if (lastDrawer === result.drawer) return;
  const existing = overlay.querySelector('[role=dialog]');
  const wasOpen = !!existing;
  const held = wasOpen ? rememberFocus(overlay) : null;
  if (!wasOpen && result.drawer) opener = rememberFocus(document.body);
  overlay.innerHTML = result.drawer;
  lastDrawer = result.drawer;
  const dialog = overlay.querySelector('[role=dialog]');
  if (dialog) {
    if (!wasOpen || !held || held.el === existing) dialog.focus({ preventScroll: true });
    else restoreFocus(held, overlay);
  } else if (wasOpen) {
    restoreFocus(opener, document.body);
    opener = null;
  }
}
function abort(slot) {
  const req = requests.get(slot);
  if (!req) return;
  clearTimeout(req.timer);
  req.controller.abort();
  requests.delete(slot);
}
function perform(effect) {
  if (effect.cancel) {
    abort(effect.cancel);
    return;
  }
  if (effect.focus) {
    const target =
      effect.focus === 'place'
        ? '[data-taper-place-heading]'
        : effect.focus === 'matches'
          ? '[data-taper-match]'
          : '#taper-place';
    el.querySelector(target)?.focus({ preventScroll: effect.focus === 'place' });
    return;
  }
  abort(effect.request);
  const req = { controller: new AbortController(), timer: undefined };
  requests.set(effect.request, req);
  const fetchData = async () => {
    let status = 0,
      body = null;
    try {
      const res = await fetch('/taper' + effect.url, { signal: req.controller.signal });
      status = res.status;
      body = await res.json();
    } catch {}
    if (!alive || req.controller.signal.aborted) return;
    if (requests.get(effect.request) === req) requests.delete(effect.request);
    dispatch({ type: 'reply', value: { slot: effect.request, id: effect.id, status, body } });
  };
  if (effect.delay) req.timer = setTimeout(fetchData, effect.delay);
  else void fetchData();
}
function transition(event) {
  if (!alive) return;
  const result = apply('workspace_event', { view, event });
  view = result.view;
  paint();
  result.effects.forEach(perform);
}
function dispatch(event) {
  if (view) {
    transition(event);
    return;
  }
  ready()
    .then(() => {
      if (!alive) return;
      view ??= apply('workspace_init', {}).view;
      transition(event);
    })
    .catch(() => {
      content.textContent = config.resources.taper.searchError;
    });
}
form.addEventListener('submit', (e) => {
  e.preventDefault();
  dispatch({ type: 'submit' });
});
el.addEventListener('input', (e) => {
  if (e.target === search) dispatch({ type: 'query', value: search.value });
  if (e.target.id === 'taper-plz') dispatch({ type: 'postcode', value: e.target.value });
});
el.addEventListener('change', (e) => {
  if (e.target.id === 'taper-matter') dispatch({ type: 'matter', value: e.target.value });
});
el.addEventListener('click', (event) => {
  const b = event.target.closest('button');
  if (event.target.hasAttribute('data-taper-scrim')) {
    dispatch({ type: 'close' });
    return;
  }
  if (!b) return;
  if (examples.contains(b)) {
    dispatch({ type: 'query', value: b.textContent.trim() });
    return;
  }
  let type = b.dataset.taperAction,
    value = b.dataset.value;
  if (!type && !view && content.contains(b)) {
    type = 'germany';
    value = 'true';
  }
  if (!type) return;
  if (type === 'choose') value = view.matches[Number(value)];
  if (type === 'inspect' || type === 'show_in_graph') value = Number(value);
  if (type === 'germany') value = value === 'true';
  if (type === 'local') value = value === 'local';
  dispatch(value === undefined ? { type } : { type, value });
});
document.addEventListener('keydown', (event) => {
  if (event.key === 'Escape' && view?.drawerOpen) {
    event.preventDefault();
    dispatch({ type: 'close' });
    return;
  }
  if (
    event.key === 'Escape' &&
    (event.target === search || event.target.hasAttribute('data-taper-match')) &&
    search.value
  ) {
    event.preventDefault();
    dispatch({ type: 'query', value: '' });
    search.focus();
    return;
  }
  if (event.target === search && event.key === 'ArrowDown') {
    const first = content.querySelector('[data-taper-match]');
    if (first) {
      event.preventDefault();
      first.focus();
    }
  }
});
document.addEventListener('sntiq:product-language', (event) => {
  event.preventDefault();
  event.detail.apply = async (doc) => {
    config = JSON.parse(doc.querySelector('#taper-client-config').textContent);
    const fresh = doc.querySelector('#taper-view [data-module=taper]');
    const ref = fresh.firstElementChild;
    const oldHeading = header.querySelector('p');
    if (oldHeading)
      oldHeading.textContent = ref.querySelector('[class*="moduleBand_line"]').textContent;
    nav.setAttribute('aria-label', ref.querySelector('nav').getAttribute('aria-label'));
    label.textContent = ref.querySelector('label').textContent;
    search.placeholder = ref.querySelector('input').placeholder;
    submit.textContent = ref.querySelector('[type=submit]').textContent;
    examples.firstElementChild.textContent = ref.querySelector('form + p > span').textContent;
    await ready();
    view ??= apply('workspace_init', {}).view;
    paint();
  };
});
window.addEventListener('pagehide', (event) => {
  if (event.persisted) return;
  alive = false;
  for (const k of requests.keys()) abort(k);
  graph?.close();
});
ready()
  .then(() => {
    if (!alive || view) return;
    view = apply('workspace_init', {}).view;
    paint();
  })
  .catch(() => {});
