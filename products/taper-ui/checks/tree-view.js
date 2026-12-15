// The Rust outline owns hierarchy, HTML and keyboard navigation. This adapter
// attaches its actions to DOM focus and waits for the shared graph worker.
import { prepareOutline } from '/ui/taper/graph-data.js';
import { evaluate } from './core/rustEngine';

export function mountGraph(element, onInspect) {
  let config,
    live = true,
    loaded = false,
    attempt = 0,
    state = { open: [], active: -902 };
  const row = (id) => element.querySelector('[data-tree-id="' + id + '"]');
  function moveFocus(id, scroll) {
    const button = row(id);
    if (!button) return;
    button.focus({ preventScroll: true });
    if (scroll) button.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  }
  function send(event, id) {
    if (!live || !loaded) return false;
    const previous = state.active;
    const old = document.activeElement?.closest('[data-tree-id]');
    const wasFocused = !!old && element.contains(old);
    const result = evaluate('taper.tree_event', { ...state, lang: config.lang, event, id });
    state = { open: result.open, active: result.active };
    if (result.html !== null) {
      element.innerHTML = result.html;
    } else if (previous !== state.active) {
      const other = row(previous);
      if (other) {
        other.tabIndex = -1;
        other.setAttribute('aria-selected', 'false');
      }
      const next = row(state.active);
      if (next) {
        next.tabIndex = 0;
        next.setAttribute('aria-selected', 'true');
      }
    }
    if (result.focus !== null) moveFocus(result.focus, true);
    else if (result.html !== null && wasFocused) moveFocus(Number(old.dataset.treeId), false);
    if (result.inspect !== null) onInspect(result.inspect);
    return result.focus !== null || result.inspect !== null || event === 'Enter';
  }
  function status(error) {
    element.innerHTML = evaluate('taper.tree_status', { lang: config.lang, error });
  }
  function start() {
    const request = ++attempt;
    status(false);
    prepareOutline()
      .then(() => {
        if (!live || request !== attempt) return;
        loaded = true;
        send('render');
      })
      .catch(() => {
        if (live && request === attempt) status(true);
      });
  }
  function onClick(event) {
    const retry = event.target.closest('[data-tree-retry]');
    if (retry) {
      start();
      return;
    }
    const button = event.target.closest('[data-tree-inspect],[data-tree-id]');
    if (!button) return;
    if (button.hasAttribute('data-tree-inspect'))
      send('inspect', Number(button.dataset.treeInspect));
    else send('activate', Number(button.dataset.treeId));
  }
  function onFocus(event) {
    if (event.target.hasAttribute('data-tree-id'))
      send('focus', Number(event.target.dataset.treeId));
  }
  function onKey(event) {
    if (!event.target.hasAttribute('data-tree-id')) return;
    if (
      !['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Home', 'End', 'Enter'].includes(
        event.key,
      )
    )
      return;
    if (send(event.key, Number(event.target.dataset.treeId))) event.preventDefault();
  }
  element.addEventListener('click', onClick);
  element.addEventListener('focusin', onFocus);
  element.addEventListener('keydown', onKey);
  return {
    update(mode, view, next) {
      const first = !config;
      config = next;
      if (first) start();
      else if (loaded) send('render');
    },
    close() {
      live = false;
      element.removeEventListener('click', onClick);
      element.removeEventListener('focusin', onFocus);
      element.removeEventListener('keydown', onKey);
    },
  };
}
