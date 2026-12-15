// Issue Canvas 2D drawing operations for one already-positioned Rust scene.
// Font widths, DPI, CSS tokens, and the actual canvas stay in the browser.
import {
  COURT_THREAD,
  REL_LINES,
  lineHex,
  nodeHex,
  nodeHue,
  nodeShape,
  type LineHue,
} from 'taper-graph-style';
import type { ONode, Built } from './modules/taper/omnitree';
const WORKSPACE_ROOT = 0,
  EU_DOMAIN = -901,
  GERMANY_DOMAIN = -902;
const relationIsDirected = (rel: string) => rel !== 'co_legislation';
type VNode = ONode;
const nodeRadius = (v: ONode, focused = false) => {
  const base =
    v.id === WORKSPACE_ROOT
      ? 0
      : v.id === EU_DOMAIN || v.id === GERMANY_DOMAIN
        ? 15
        : v.virtual
          ? 9.5
          : Math.max(3.6, 6.5 - v.depth * 0.5);
  return focused ? base * 1.5 : base;
};

interface ScreenRect {
  x: number;
  y: number;
  w: number;
  h: number;
}
const overlaps = (a: ScreenRect, b: ScreenRect) =>
  a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y;

interface Paint {
  dark: boolean;
  contrast: boolean;
  surface: string;
  ink: string;
  muted: string;
  link: string;
  font: string;
  scale: number;
}
export const readPaint = (el: HTMLElement): Paint => {
  const cs = getComputedStyle(el);
  const token = (name: string, fallback: string) => cs.getPropertyValue(name).trim() || fallback;
  const root = document.documentElement;
  return {
    dark: root.classList.contains('dark'),
    contrast: document.body.classList.contains('high-contrast'),
    surface: token('--panel-bg', '#ffffff'),
    ink: token('--c-text-main', '#111111'),
    muted: token('--c-text-muted', '#64748b'),
    link: token('--c-link', '#0033a0'),
    font: cs.fontFamily || 'sans-serif',
    // large-text mode enlarges the root font; canvas labels follow it
    scale: (parseFloat(getComputedStyle(root).fontSize) || 16) / 16,
  };
};

const arrowHead = (
  ctx: CanvasRenderingContext2D,
  controlX: number,
  controlY: number,
  targetX: number,
  targetY: number,
  targetRadius: number,
  zoom: number,
  color: string,
) => {
  const angle = Math.atan2(targetY - controlY, targetX - controlX);
  const size = 5.5 / zoom;
  // Stop at the node perimeter. Arrowheads drawn into the centre disappear
  // under the node layer at ordinary zoom levels.
  const tipX = targetX - Math.cos(angle) * (targetRadius + 1.5 / zoom);
  const tipY = targetY - Math.sin(angle) * (targetRadius + 1.5 / zoom);
  ctx.fillStyle = color;
  ctx.beginPath();
  ctx.moveTo(tipX, tipY);
  ctx.lineTo(tipX - Math.cos(angle - 0.55) * size, tipY - Math.sin(angle - 0.55) * size);
  ctx.lineTo(tipX - Math.cos(angle + 0.55) * size, tipY - Math.sin(angle + 0.55) * size);
  ctx.closePath();
  ctx.fill();
};

interface Frame {
  camera: [number, number, number];
  nodes: [number, number, number][];
  open: number[];
  focus: number[];
  hover: number | null;
  allRelations: boolean;
  pending: boolean;
}
export function drawMap(
  canvas: HTMLCanvasElement,
  ctx: CanvasRenderingContext2D,
  pt: Paint,
  dpr: number,
  height: number,
  b: Built | null,
  frame: Frame | null,
  threads: number[][],
) {
  const [x, y, z] = frame?.camera ?? [0, 0, 1];
  const camera = { x, y, z };
  const nodes = new Map<number, VNode>();
  if (b && frame)
    for (const [id, x, y] of frame.nodes) {
      const node = b.byId.get(id);
      if (node) nodes.set(id, { ...node, x, y });
    }
  const list = [...nodes.values()];
  const vis = new Set(nodes.keys());
  const focus = new Set(frame?.focus),
    open = new Set(frame?.open);
  const hover = frame?.hover == null ? null : nodes.get(frame.hover);
  const allRelations = frame?.allRelations ?? false;
  const childIds = (id: number) => b?.childrenOf.get(id) ?? [];
  const w = canvas.clientWidth;
  const hex = (hue: LineHue) => lineHex(hue, pt.dark) ?? pt.ink;
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.globalAlpha = 1;
  ctx.fillStyle = pt.surface;
  ctx.fillRect(0, 0, w, height);
  if (b) {
    const { x, y, z } = camera;
    ctx.save();
    ctx.translate(w / 2, height / 2);
    ctx.scale(z, z);
    ctx.translate(-x, -y);

    // hover branch: the hovered node, its ancestor path and its
    // direct children — everything else recedes
    let branch: Set<number> | null = null;
    if (hover) {
      branch = new Set<number>([hover.id]);
      let cur: number | undefined = hover.id;
      while (cur != null && cur !== WORKSPACE_ROOT) {
        cur = b.upOf.get(cur);
        if (cur != null) branch.add(cur);
      }
      for (const c of childIds(hover.id)) branch.add(c);
      for (const f of focus) branch.add(f);
    }
    const inBranch = (id: number) => !branch || branch.has(id);
    const active = (id: number) => open.has(id) || focus.has(id) || hover?.id === id;

    // tree edges between visible nodes (slightly curved). Recorded
    // structure is plain ink; only a court route carries its hue.
    for (const id of vis) {
      const up = b.upOf.get(id);
      if (up == null) continue;
      // Links to the hidden workspace only group the two domains and do
      // not claim a relationship between them.
      if (up === WORKSPACE_ROOT || id === WORKSPACE_ROOT) continue;
      const a = nodes.get(id),
        p = nodes.get(up);
      if (!a || !p) continue;
      const line = REL_LINES[b.upRelOf.get(id) ?? 'virtual'] ?? REL_LINES.virtual;
      const hot = active(id) || active(up);
      const faded = branch && !(inBranch(id) && inBranch(up));
      ctx.strokeStyle = hex(line.hue);
      ctx.globalAlpha = faded
        ? 0.08
        : line.hue !== 'ink'
          ? 0.9
          : hot
            ? 0.62
            : pt.contrast
              ? 0.5
              : 0.24;
      ctx.lineWidth = (hot ? 1.6 : 1) / z;
      ctx.setLineDash(line.dash.map((n) => n / z));
      ctx.beginPath();
      ctx.moveTo(p.x, p.y);
      const mx = (p.x + a.x) / 2,
        my = (p.y + a.y) / 2;
      ctx.quadraticCurveTo(mx + (p.y - a.y) * 0.08, my + (a.x - p.x) * 0.08, a.x, a.y);
      ctx.stroke();
    }
    // Secondary relations are indexed by visible source node. This is
    // O(visible degree), not O(all graph edges), and arrows preserve the
    // recorded direction. Co-legislation stays deliberately arrowless.
    for (const source of vis) {
      for (const l of b.secondaryFrom.get(source) ?? []) {
        if (!vis.has(l.b)) continue;
        const a = nodes.get(l.a),
          c2 = nodes.get(l.b);
        if (!a || !c2) continue;
        const contextual = branch
          ? inBranch(l.a) && inBranch(l.b)
          : focus.has(l.a) || focus.has(l.b) || hover?.id === l.a || hover?.id === l.b;
        if (!allRelations && !contextual) continue;
        const line = REL_LINES[l.rel] ?? REL_LINES.supervision;
        const color = hex(line.hue);
        ctx.globalAlpha = line.hue === 'ink' ? 0.6 : 0.92;
        ctx.strokeStyle = color;
        ctx.lineWidth = 1.4 / z;
        ctx.setLineDash(line.dash.map((n) => n / z));
        ctx.beginPath();
        ctx.moveTo(a.x, a.y);
        const mx = (a.x + c2.x) / 2,
          my = (a.y + c2.y) / 2;
        const controlX = mx + (a.y - c2.y) * 0.22;
        const controlY = my + (c2.x - a.x) * 0.22;
        ctx.quadraticCurveTo(controlX, controlY, c2.x, c2.y);
        ctx.stroke();
        if (relationIsDirected(l.rel)) {
          arrowHead(
            ctx,
            controlX,
            controlY,
            c2.x,
            c2.y,
            nodeRadius(c2, focus.has(c2.id)),
            z,
            color,
          );
        }
      }
    }
    // thread: place authorities -> their competent court
    if (threads.length) {
      ctx.globalAlpha = 1;
      ctx.setLineDash(COURT_THREAD.dash.map((n) => n / z));
      ctx.strokeStyle = hex(COURT_THREAD.hue);
      ctx.lineWidth = 2 / z;
      for (const [fa, fb] of threads) {
        const a = nodes.get(fa),
          c2 = nodes.get(fb);
        if (!a || !c2 || !vis.has(fa) || !vis.has(fb)) continue;
        ctx.beginPath();
        ctx.moveTo(a.x, a.y);
        const mx = (a.x + c2.x) / 2,
          my = (a.y + c2.y) / 2;
        ctx.quadraticCurveTo(mx + (a.y - c2.y) * 0.3, my + (c2.x - a.x) * 0.3, c2.x, c2.y);
        ctx.stroke();
      }
    }
    ctx.setLineDash([]);
    ctx.globalAlpha = 1;

    // nodes — hue = domain, shape = kind of thing (see graphStyle):
    // dot = authority, diamond = court, ring = view group.
    for (const v of list) {
      if (v.id === WORKSPACE_ROOT) continue;
      const kids = childIds(v.id);
      const isOpen = open.has(v.id);
      const isFocus = focus.has(v.id);
      const isHover = hover === v;
      const domain = v.id === EU_DOMAIN || v.id === GERMANY_DOMAIN;
      // expanded parents recede: the level is done, attention belongs
      // to its children
      const shadowParent = isOpen && !isHover && !isFocus && !domain;
      const dim = branch ? !inBranch(v.id) && !isHover : false;
      const r = nodeRadius(v);
      const rr = isFocus ? r * 1.5 : r;
      const shape = nodeShape(v.kind, v.virtual);
      const col = nodeHex(nodeHue(v.kind, v.virtual), pt.dark) ?? pt.muted;
      const alpha = dim ? 0.16 : shadowParent ? 0.5 : 1;
      ctx.globalAlpha = alpha;
      if ((isHover || isFocus) && !dim) {
        // one crisp ring: brand colour = competent here / picked,
        // ink = under the pointer
        ctx.strokeStyle = isFocus ? pt.link : pt.ink;
        ctx.lineWidth = 2 / z;
        ctx.beginPath();
        ctx.arc(v.x, v.y, (shape === 'diamond' ? rr * 1.2 : rr) + 4 / z, 0, Math.PI * 2);
        ctx.stroke();
      }
      ctx.beginPath();
      if (shape === 'diamond') {
        const d = rr * 1.2;
        ctx.moveTo(v.x, v.y - d);
        ctx.lineTo(v.x + d, v.y);
        ctx.lineTo(v.x, v.y + d);
        ctx.lineTo(v.x - d, v.y);
        ctx.closePath();
      } else {
        ctx.arc(v.x, v.y, rr, 0, Math.PI * 2);
      }
      if (shape === 'ring') {
        ctx.fillStyle = pt.surface;
        ctx.fill();
        ctx.strokeStyle = col;
        ctx.lineWidth = Math.min((domain ? 3 : 2) / z, rr * 0.5);
        ctx.stroke();
      } else {
        ctx.fillStyle = col;
        ctx.fill();
        // a thin surface gap keeps touching marks apart
        ctx.strokeStyle = pt.contrast ? pt.ink : pt.surface;
        ctx.lineWidth = 1.25 / z;
        ctx.stroke();
      }
      if (kids.length > 0 && !isOpen) {
        // "+N hidden below": a small pill of constant size on screen
        // (it used to balloon when zoomed in)
        const k = 1 / z;
        const text = kids.length > 99 ? '99+' : `+${kids.length}`;
        const fpx = 9.5 * pt.scale * k;
        ctx.font = `600 ${fpx}px ${pt.font}`;
        const bh = fpx + 5 * k;
        const bw = Math.max(bh, ctx.measureText(text).width + 7 * k);
        const bx = v.x + r * 0.55;
        const by = v.y - r * 0.9 - bh * 0.75;
        ctx.beginPath();
        ctx.moveTo(bx + bh / 2, by);
        ctx.arcTo(bx + bw, by, bx + bw, by + bh, bh / 2);
        ctx.arcTo(bx + bw, by + bh, bx, by + bh, bh / 2);
        ctx.arcTo(bx, by + bh, bx, by, bh / 2);
        ctx.arcTo(bx, by, bx + bw, by, bh / 2);
        ctx.closePath();
        ctx.fillStyle = pt.surface;
        ctx.fill();
        ctx.strokeStyle = pt.muted;
        ctx.lineWidth = 1 / z;
        ctx.stroke();
        ctx.fillStyle = pt.ink;
        ctx.textAlign = 'center';
        ctx.textBaseline = 'middle';
        ctx.fillText(text, bx + bw / 2, by + bh / 2 + 0.5 * k);
        ctx.textAlign = 'left';
        ctx.textBaseline = 'alphabetic';
      }
      ctx.globalAlpha = 1;
    }
    ctx.restore();

    // Collision-safe labels in screen space. Text stays crisp and the
    // occupied-rectangle pass prevents labels from painting over each
    // other as branches animate or the viewport changes.
    const occupied: ScreenRect[] = [
      // the zoom controls, bottom right
      { x: w - 62, y: height - 200, w: 62, h: 200 },
    ];
    const priority = (v: VNode) =>
      hover === v
        ? 100
        : focus.has(v.id)
          ? 90
          : v.id === EU_DOMAIN || v.id === GERMANY_DOMAIN
            ? 80
            : v.virtual && !open.has(v.id)
              ? 60
              : v.virtual
                ? 50
                : 20;
    const labels = list
      .filter((v) => v.id !== WORKSPACE_ROOT)
      .sort((a, c) => priority(c) - priority(a) || a.id - c.id);
    // The marks themselves are obstacles too: a name is never painted
    // over somebody else's node.
    if (labels.length <= 600) {
      for (const v of labels) {
        const sx = (v.x - x) * z + w / 2;
        const sy = (v.y - y) * z + height / 2;
        if (sx < 0 || sx > w || sy < 0 || sy > height) continue;
        const rpx = nodeRadius(v, focus.has(v.id)) * z + 2;
        occupied.push({ x: sx - rpx, y: sy - rpx, w: rpx * 2, h: rpx * 2 });
      }
    }
    ctx.textBaseline = 'middle';
    for (const v of labels) {
      const key = priority(v) >= 80;
      const isVirtual = Boolean(v.virtual);
      const show = key || isVirtual || (z >= 1.05 && list.length <= 180);
      if (!show) continue;
      if (branch && !inBranch(v.id) && hover !== v) continue;
      const sx = (v.x - x) * z + w / 2;
      const sy = (v.y - y) * z + height / 2;
      if (sx < -40 || sx > w + 40 || sy < -20 || sy > height + 20) {
        continue;
      }
      const domain = v.id === EU_DOMAIN || v.id === GERMANY_DOMAIN;
      const fontSize = (domain ? 14 : 12) * pt.scale;
      ctx.font = `${domain || isVirtual || key ? 600 : 400} ${fontSize}px ${pt.font}`;
      const limit = key ? 56 : 36;
      const label = v.name.length > limit ? `${v.name.slice(0, limit - 1)}…` : v.name;
      const tw = Math.ceil(ctx.measureText(label).width);
      const lh = Math.ceil(fontSize) + 7;
      const nodePx =
        nodeRadius(v, focus.has(v.id)) * z * (nodeShape(v.kind, v.virtual) === 'diamond' ? 1.2 : 1);
      // Candidate slots around the node, best first. The two entry
      // labels face away from the centre; where that side would leave
      // the canvas (a phone) the label moves under its node instead of
      // being clamped on top of it or of the other entry.
      const centred = Math.max(6, Math.min(w - tw - 6, sx - tw / 2));
      const right = { x: sx + nodePx + 8, y: sy - lh / 2 };
      const left = { x: sx - nodePx - 8 - tw, y: sy - lh / 2 };
      const below = { x: centred, y: sy + nodePx + 5 };
      const above = { x: centred, y: sy - nodePx - 5 - lh };
      const slots =
        v.id === EU_DOMAIN
          ? [left, below, above, right]
          : v.id === GERMANY_DOMAIN
            ? [right, below, above, left]
            : [right, left, below, above];
      const rectOf = (s: { x: number; y: number }): ScreenRect => ({
        x: s.x - 4,
        y: s.y,
        w: tw + 8,
        h: lh,
      });
      const inside = (r: ScreenRect) => r.x >= 2 && r.x + r.w <= w - 2;
      const free = (r: ScreenRect) => !occupied.some((o) => overlaps(r, o));
      const candidates = slots.map(rectOf);
      let rect = candidates.find((r) => inside(r) && free(r));
      if (!rect) {
        if (!key) continue;
        // a key label is never dropped: take the slot that covers the
        // least of what is already there, clamped as a last resort
        const covered = (r: ScreenRect) =>
          occupied.reduce(
            (sum, o) =>
              sum +
              Math.max(0, Math.min(r.x + r.w, o.x + o.w) - Math.max(r.x, o.x)) *
                Math.max(0, Math.min(r.y + r.h, o.y + o.h) - Math.max(r.y, o.y)),
            0,
          );
        const fitting = candidates.filter(inside);
        rect = fitting.length
          ? fitting.reduce((best, r) => (covered(r) < covered(best) ? r : best))
          : rectOf(below);
        rect.x = Math.max(2, Math.min(w - rect.w - 2, rect.x));
      }
      occupied.push(rect);
      // A halo in the surface colour instead of a box: the name stays
      // readable where it crosses lines, and nothing looks boxed in.
      ctx.lineJoin = 'round';
      ctx.strokeStyle = pt.surface;
      ctx.lineWidth = 4;
      ctx.strokeText(label, rect.x + 4, rect.y + lh / 2 + 0.5);
      ctx.fillStyle = pt.ink;
      ctx.fillText(label, rect.x + 4, rect.y + lh / 2 + 0.5);
    }
    ctx.textBaseline = 'alphabetic';
  }
}
