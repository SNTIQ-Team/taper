// Native map event adapter. Rust produces controls, search matches, branch
// coordinates and animation frames. This module owns the browser's Canvas,
// requestAnimationFrame, pointer capture and one cancellable locality lookup.
import { prepareMap } from '/ui/taper/graph-data.js';
import { evaluate } from './core/rustEngine';
import { drawMap, readPaint } from 'taper-canvas-paint';

const apply = (method, input) => evaluate('taper.' + method, input);
function fitHeight() {
  const viewport = Math.max(320, Math.round(window.innerHeight * 0.68));
  const width = window.innerWidth < 640 ? Math.max(340, Math.round(window.innerWidth * 1.05)) : 560;
  return Math.min(560, viewport, width);
}
export function mountGraph(host, onInspect) {
  let config,
    mode,
    graph,
    canvas,
    ctx,
    field,
    options,
    status = 'loading',
    relations = false,
    hover = null;
  let query = '',
    places = [],
    authorities = [],
    lastFocus = '',
    paint,
    ticket = 0,
    alive = true,
    raf = 0,
    height = fitHeight();
  let searchRequest = null,
    searchTimer = null,
    frame = null,
    resizeObserver = null,
    previousWidth = window.innerWidth;
  const slots = new Map();
  const events = new AbortController();
  const markup = (payload) => apply('canvas_markup', { lang: config.lang, ...payload });
  const scene = (message) => apply('scene', message);
  const focusIds = () =>
    mode === 'local' ? (options.graphFocus ?? []) : (options.extraFocus ?? []);
  const threads = () => (mode === 'local' ? (options.graphLinks ?? []) : []);
  const dpr = () => Math.min(window.devicePixelRatio || 1, 2);
  function draw() {
    raf = 0;
    if (!alive || !ctx) return;
    frame = graph ? scene({ type: 'frame' }) : null;
    paint ??= readPaint(canvas);
    drawMap(canvas, ctx, paint, dpr(), height, graph, frame, threads());
    if (frame?.pending) schedule();
  }
  function schedule() {
    if (!raf && alive) raf = requestAnimationFrame(draw);
  }
  function sync() {
    const rendered = markup({
      places,
      authorities,
      hover: hover == null ? null : graph?.byId.get(hover),
      thread: threads().length > 0,
      status,
      allRelations: relations,
    });
    for (const part of ['results', 'notice', 'hover']) {
      const slot = slots.get(part);
      if (slot.value === rendered[part]) continue;
      slot.el.innerHTML = rendered[part];
      slot.value = rendered[part];
    }
    const line = slots.get('thread');
    if (line.value !== rendered.thread) {
      line.el.parentElement.querySelector('[data-map-thread]')?.remove();
      line.el.insertAdjacentHTML('beforebegin', rendered.thread);
      line.value = rendered.thread;
    }
    const toggle = host.querySelector('[data-map-action=relations]');
    toggle.className = rendered.relationsClass;
    toggle.setAttribute('aria-pressed', String(relations));
    toggle.textContent = rendered.relations;
  }
  function change(message) {
    if (!graph) return;
    const result = scene(message);
    if (result.hover !== hover || result.allRelations !== relations) {
      hover = result.hover;
      relations = result.allRelations;
      sync();
    }
    if (result.inspect !== null) onInspect(result.inspect);
    schedule();
  }
  function resize() {
    if (!canvas) return;
    const w = canvas.clientWidth;
    const ratio = dpr();
    canvas.style.height = height + 'px';
    const physicalWidth = Math.max(1, Math.round(w * ratio));
    const physicalHeight = Math.max(1, Math.round(height * ratio));
    if (canvas.width !== physicalWidth || canvas.height !== physicalHeight) {
      canvas.width = physicalWidth;
      canvas.height = physicalHeight;
      if (graph) change({ type: 'resize', width: Math.max(1, w), height });
      schedule();
    }
  }
  function shell() {
    const tree = document.createElement('template');
    tree.innerHTML = markup({ shell: true });
    const next = tree.content.querySelector('canvas');
    if (canvas) next.replaceWith(canvas);
    const active = field === document.activeElement;
    host.replaceChildren(tree.content);
    if (!canvas) {
      // A detached template document has no active browsing context.
      canvas = next;
      ctx = canvas.getContext('2d', { alpha: false, desynchronized: true });
      resizeObserver = new ResizeObserver(resize);
      resizeObserver.observe(canvas);
    }
    field = host.querySelector('[data-map-query]');
    field.value = query;
    if (active) field.focus({ preventScroll: true });
    slots.clear();
    for (const el of host.querySelectorAll('[data-map-slot]'))
      slots.set(el.dataset.mapSlot, { el, value: null });
    sync();
    resize();
    schedule();
  }
  async function load() {
    const request = ++ticket;
    status = 'loading';
    sync();
    schedule();
    try {
      const built = await prepareMap();
      if (!alive || request !== ticket) return;
      graph = built;
      scene({ type: 'start', width: Math.max(1, canvas.clientWidth), height, focus: focusIds() });
      status = 'ready';
      if (query.trim().length >= 2) search(query);
      else sync();
      schedule();
    } catch {
      if (!alive || request !== ticket) return;
      status = 'error';
      sync();
      schedule();
    }
  }
  function stopSearch() {
    clearTimeout(searchTimer);
    searchRequest?.abort();
    searchRequest = null;
  }
  function search(value) {
    query = value;
    stopSearch();
    const q = value.trim();
    if (q.length < 2) {
      places = [];
      authorities = [];
      sync();
      return;
    }
    if (graph)
      authorities = apply('authority_search', q)
        .map((id) => graph.byId.get(id))
        .filter(Boolean);
    sync();
    const ctl = (searchRequest = new AbortController());
    searchTimer = setTimeout(async () => {
      try {
        const response = await fetch('/taper/places?q=' + encodeURIComponent(q) + '&limit=4', {
          signal: ctl.signal,
        });
        if (!response.ok) return;
        const body = await response.json();
        if (alive && ctl === searchRequest) {
          places = body.matches ?? [];
          sync();
        }
      } catch {}
    }, 250);
  }
  function point(event) {
    const r = canvas.getBoundingClientRect();
    return [event.clientX - r.left, event.clientY - r.top];
  }
  const listen = (where, type, handler, opts = {}) =>
    where.addEventListener(type, handler, { ...opts, signal: events.signal });
  listen(host, 'input', (e) => {
    if (e.target === field) search(field.value);
  });
  listen(host, 'click', (e) => {
    const b = e.target.closest('button');
    if (!b) return;
    if (b.hasAttribute('data-map-place') || b.hasAttribute('data-map-authority')) {
      if (!graph) return;
      if (b.hasAttribute('data-map-place')) {
        const picked = places[Number(b.dataset.mapPlace)];
        if (picked) change({ type: 'pick_place', ags: picked.ags });
      } else change({ type: 'pick_authority', id: Number(b.dataset.mapAuthority) });
      field.value = '';
      search('');
      return;
    }
    switch (b.dataset.mapAction) {
      case 'retry':
        load();
        break;
      case 'zoomIn':
        change({ type: 'zoom', factor: 1.35 });
        break;
      case 'zoomOut':
        change({ type: 'zoom', factor: 0.74 });
        break;
      case 'resetView':
        change({ type: 'reset' });
        break;
      case 'collapse':
        change({ type: 'collapse' });
        break;
      case 'relations':
        change({ type: 'relations' });
        break;
    }
  });
  for (const [name, kind] of [
    ['pointerdown', 'down'],
    ['pointermove', 'move'],
    ['pointerup', 'up'],
    ['pointercancel', 'cancel'],
  ]) {
    listen(host, name, (event) => {
      if (event.target !== canvas || !graph) return;
      if (kind === 'down') canvas.setPointerCapture(event.pointerId);
      change({ type: kind, id: event.pointerId, point: point(event) });
    });
  }
  listen(host, 'pointerout', (e) => {
    if (e.target === canvas && e.relatedTarget !== canvas) change({ type: 'leave' });
  });
  listen(host, 'dblclick', (e) => {
    if (e.target === canvas) change({ type: 'double', point: point(e) });
  });
  listen(
    host,
    'wheel',
    (e) => {
      if (e.target !== canvas || !(e.ctrlKey || e.metaKey)) return;
      e.preventDefault();
      change({ type: 'zoom', factor: e.deltaY < 0 ? 1.13 : 0.88 });
    },
    { passive: false },
  );
  listen(window, 'resize', () => {
    if (previousWidth === window.innerWidth) return;
    previousWidth = window.innerWidth;
    height = fitHeight();
    resize();
  });
  const repaint = () => {
    paint = null;
    schedule();
  };
  const observer = new MutationObserver(repaint);
  observer.observe(document.documentElement, { attributes: true, attributeFilter: ['class'] });
  observer.observe(document.body, { attributes: true, attributeFilter: ['class'] });
  document.fonts?.ready.then(repaint).catch(() => {});
  return {
    update(nextMode, view, next) {
      const first = !config;
      const lang = next.lang !== config?.lang;
      mode = nextMode;
      options = view;
      config = next;
      const focused = JSON.stringify([focusIds(), view.localView]);
      if (lang) shell();
      if (first) {
        lastFocus = focused;
        load();
        return;
      }
      if (graph && focused !== lastFocus) change({ type: 'focus', ids: focusIds() });
      lastFocus = focused;
      sync();
      schedule();
    },
    close() {
      alive = false;
      ticket++;
      stopSearch();
      observer.disconnect();
      resizeObserver?.disconnect();
      events.abort();
      if (raf) cancelAnimationFrame(raf);
    },
  };
}
