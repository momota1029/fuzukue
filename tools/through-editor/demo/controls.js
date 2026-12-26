// A document is an ordered list of splines. Each vertex is [x,y,corner].
// Screen-only state (zoom, hover, guides) never enters an exported file.
const articleHeader = [[ARTICLE]];
let graphActive = false;
// Even 256 curves × 512 points with six-digit coordinates and every
// corner listed need at most 256 × (512 × 25 + 200) + 50 bytes.
const maxDrawingBytes = 4_000_000;
const presets = [
  [
    "波形",
    false,
    [
      [1300, 7900],
      [3800, 3050],
      [6900, 7300],
      [10400, 1800],
      [14100, 7800],
      [18400, 4000],
    ],
  ],
  [
    "円",
    true,
    [
      [10000, 1400],
      [14100, 5500],
      [10000, 9600],
      [5900, 5500],
    ],
  ],
  [
    "楕円",
    true,
    Array.from({ length: 8 }, (_, i) => {
      const a = (2 * Math.PI * (i + 0.25)) / 8;
      return [Math.round(10000 + 8000 * Math.cos(a)), Math.round(5500 + 2000 * Math.sin(a))];
    }),
  ],
  [
    "葉",
    true,
    [
      [2200, 8400, 1],
      [4450, 4620],
      [9400, 2470],
      [17600, 1600, 1],
      [14500, 6260],
      [9150, 8200],
      [5200, 8810],
    ],
  ],
  [
    "短い区間",
    false,
    [
      [1500, 6700],
      [5600, 3150],
      [5800, 4360],
      [14300, 5300],
      [18300, 3400],
    ],
  ],
  [
    "折り返し",
    false,
    [
      [1600, 6800],
      [18000, 2450],
      [4800, 6600],
      [10400, 5750],
      [18200, 8530],
    ],
  ],
  [
    "半円 3点",
    false,
    [
      [2600, 9200],
      [10000, 1800],
      [17400, 9200],
    ],
  ],
  [
    "半円 4点",
    false,
    [
      [2600, 9200],
      [6300, 2791],
      [13700, 2791],
      [17400, 9200],
    ],
  ],
];
const palette = [
  [0x096955, "深緑"],
  [0x246ac0, "青"],
  [0x824cb7, "紫"],
  [0xc34245, "赤"],
  [0xd48220, "橙"],
  [0x203138, "墨"],
];
const add = ([x, y], [a, b]) => [x + a, y + b],
  sub = ([x, y], [a, b]) => [x - a, y - b],
  mul = ([x, y], f) => [x * f, y * f];
const norm = ([x, y]) => Math.hypot(x, y),
  dist = (p, q) => norm(sub(p, q)),
  mix = (p, q, t) => add(p, mul(sub(q, p), t));
const clamp = (v, l, h) => Math.max(l, Math.min(h, v)),
  idx = (n) => Array.from({ length: n }, (_, i) => i);
const hex = (c) => "#" + c.toString(16).padStart(6, "0");
const components = (c) => [(c >> 16) & 255, (c >> 8) & 255, c & 255];
const wash = (c) => components(c).reduce((v, x) => 256 * v + 220 + Math.floor((x * 35) / 255), 0);
const ink = (c) => "ink(" + components(c).join(", ") + ")";
const hot = (e) => e.metaKey || e.ctrlKey;
const clone = (value) => JSON.parse(JSON.stringify(value));
const identity = () => ({ zoom: 1, x: 0, y: 0 });
function preset(i) {
  const [, closed, points] = presets[i];
  return {
    w: 20000,
    h: 11000,
    shapes: [
      {
        points: points.map(([x, y, k = 0]) => [x, y, k]),
        closed,
        tension: 0,
        width: 80,
        color: 0x096955,
        fill: i === 3 ? wash(0x096955) : null,
      },
    ],
    active: 0,
    ids: [i === 3 ? 3 : 1],
    preset: i,
  };
}
let scene = preset(0),
  view = identity(),
  drag = null,
  pending = null,
  scrub = null,
  draft = null;
let transforming = false,
  lastPress = null;
let space = false,
  rawcode = "",
  valid = true,
  warning = "",
  currentPaths = [],
  codeSpans = [];
let undo = [],
  redo = [],
  touches = new Map(),
  pinch = null;
const current = () => scene.shapes[scene.active],
  points = () => current().points,
  active = () => scene.ids.at(-1);
const endpoint = (s, k) => !s.closed && (k === 0 || k === s.points.length - 1);
const inRange = (p) => p[0] >= 0 && p[1] >= 0 && p[0] <= scene.w && p[1] <= scene.h;
const canEdit = () => !pending && !draft && !drag && !pinch;
const snapshot = () => JSON.stringify(scene);
function restore(str) {
  const old = scene;
  scene = JSON.parse(str);
  if (scene.w !== old.w || scene.h !== old.h) view = identity();
  warning = "";
  lastPress = null;
}
function save(old) {
  if (old === snapshot()) return;
  undo.push(old);
  if (undo.length > 120) undo.shift();
  redo = [];
}
function travel(from, to) {
  if (!from.length || !canEdit()) return;
  to.push(snapshot());
  restore(from.pop());
  reveal();
  render();
}
function edit(f) {
  if (!canEdit()) return;
  const old = snapshot();
  warning = "";
  lastPress = null;
  f();
  if (!geometryOK()) {
    restore(old);
    warning = "隣の点との重なりや範囲を確認してください。";
  } else save(old);
  render();
}
function geometryOK() {
  return (
    scene.shapes.length >= 1 &&
    scene.shapes.length <= 256 &&
    scene.shapes.every((s) => {
      const ps = s.points;
      return (
        ps.length >= (s.closed ? 3 : 2) &&
        ps.length <= 512 &&
        ps.every(
          ([x, y], i) =>
            Number.isInteger(x) && Number.isInteger(y) && inRange([x, y]) && (!i || dist(ps[i], ps[i - 1]) > 0),
        ) &&
        (!s.closed || dist(ps[0], ps.at(-1)) > 0)
      );
    })
  );
}

// The WASM parser accepts literal drawing calls only. It has no evaluator.
function readDrawing(text, begin = 0, end = begin) {
  const utf = new TextEncoder().encode(text);
  const at = utf.length <= maxDrawingBytes ? engine.reserve(utf.length) : 0;
  if (!at) throw Error("4 MB までの作図コードを指定してください。");
  new Uint8Array(engine.memory.buffer, at, utf.length).set(utf);
  const utfLength = (i) => new TextEncoder().encode(text.slice(0, i)).length;
  const ptr = engine.parse(utfLength(begin), utfLength(end));
  if (ptr < 0)
    throw Error(-ptr + " 行目付近を読み取れません。点・角の番号・括弧・枠の範囲を確認してください。");
  if (!ptr) throw Error("通過曲線だけで構成された図を指定してください。");
  const n = new Int32Array(engine.memory.buffer, ptr, 1)[0];
  const data = new Int32Array(engine.memory.buffer, ptr, n);
  const shapes = [];
  let j = 5;
  while (j < n) {
    const count = data[j++],
      closed = !!data[j++],
      tension = data[j++],
      width = data[j++],
      color = data[j++],
      fill = data[j++];
    const points = Array.from({ length: count }, () => [data[j++], data[j++], data[j++]]);
    shapes.push({ closed, tension, width, color, fill: fill < 0 ? null : fill, points });
  }
  return {
    w: data[1],
    h: data[2],
    shapes,
    active: Math.max(0, data[3]),
    ids: data[4] < 0 ? [] : [data[4]],
    preset: -1,
  };
}
function solve(s) {
  for (const [x, y, k] of s.points) engine.push(x, y, k);
  const start = engine.draw(s.closed, s.tension),
    memory = engine.memory.buffer;
  const n = new Float64Array(memory, start, 1)[0];
  const a = new Float64Array(memory, start + 8, n * 8);
  return Array.from({ length: n }, (_, i) =>
    Array.from({ length: 4 }, (_, j) => [a[8 * i + 2 * j], a[8 * i + 2 * j + 1]]),
  );
}
function path(segments, closed) {
  return segments.length
    ? "M" +
        segments[0][0] +
        segments.map((c) => "C" + c[1] + " " + c[2] + " " + c[3]).join("") +
        (closed ? "Z" : "")
    : "";
}
function catmull({ points: ps, closed }) {
  const n = ps.length;
  if (n < 2) return [];
  const tangent = (i) => {
    const a = sub(ps[i], ps[(i + n - 1) % n]),
      b = sub(ps[(i + 1) % n], ps[i]);
    const m = Math.sqrt(norm(a)),
      l = Math.sqrt(norm(b));
    if (!closed && i === 0) return mul(b, 1 / l);
    if (!closed && i === n - 1) return mul(a, 1 / m);
    return mul(add(mul(a, l / m), mul(b, m / l)), 1 / (m + l));
  };
  return Array.from({ length: closed ? n : n - 1 }, (_, i) => {
    const j = (i + 1) % n,
      p = ps[i].slice(0, 2),
      q = ps[j].slice(0, 2),
      r = Math.sqrt(dist(p, q)) / 3;
    return [p, add(p, mul(tangent(i), r)), sub(q, mul(tangent(j), r)), q];
  });
}
function at(c, t) {
  const a = mix(c[0], c[1], t),
    b = mix(c[1], c[2], t),
    d = mix(c[2], c[3], t);
  return mix(mix(a, b, t), mix(b, d, t), t);
}
function comb(pieces, scale) {
  const out = [];
  for (const c of pieces) {
    const segments = clamp(Math.round((dist(c[0], c[3]) * scale) / 8), 2, 64);
    for (let j = 0; j < segments; j++) {
      const t = j / segments,
        p = at(c, t);
      const q = mix(sub(c[1], c[0]), sub(c[2], c[1]), t),
        r = mix(sub(c[2], c[1]), sub(c[3], c[2]), t);
      const v = mul(mix(q, r, t), 3),
        a = mul(sub(r, q), 6),
        l = norm(v);
      if (l < 1e-6) continue;
      const k = (v[0] * a[1] - v[1] * a[0]) / (l * l * l);
      const tip = add(p, mul([v[1], -v[0]], clamp(k * 50000, -54, 54) / (l * scale)));
      out.push("M" + p + "L" + tip);
    }
  }
  return out.join("");
}
function nearest(p, which = null, radius = 10) {
  for (let i = scene.shapes.length - 1; i >= 0; i--) {
    if (which !== null && i !== which) continue;
    const ptr = engine.nearest(
      i,
      Math.round(p[0]),
      Math.round(p[1]),
      radius / scale() + scene.shapes[i].width / 2,
    );
    if (ptr) {
      const [k, x, y] = new Int32Array(engine.memory.buffer, ptr, 3);
      return { i, k, point: [x, y, 0] };
    }
  }
  return null;
}
function nearKnot(p, which = scene.active, radius = 10) {
  let k = null,
    d = radius / scale();
  scene.shapes[which].points.forEach((q, j) => {
    const m = dist(p, q);
    if (m < d) {
      d = m;
      k = j;
    }
  });
  return k;
}
function hit(p, radius) {
  if ($("showdots").checked) {
    const k = nearKnot(p, scene.active, radius);
    if (k !== null) return { i: scene.active, k };
  }
  const line = nearest(p, null, radius);
  if (line) {
    const k = $("showdots").checked ? nearKnot(p, line.i, radius) : null;
    return k === null ? { i: line.i, line } : { i: line.i, k };
  }
  for (let i = scene.shapes.length - 1; i >= 0; --i) {
    if (scene.shapes[i].fill !== null && $("curves").children[i]?.isPointInFill(new DOMPoint(...p)))
      return { i };
  }
  return {};
}
function joinCode(original, canonical, part = null) {
  const a = new TextEncoder().encode(original);
  const b = new TextEncoder().encode(canonical);
  const offset = engine.reserve(a.length + b.length);
  if (!offset) {
    if (part) throw Error("4 MB までの作図コードを指定してください。");
    return canonical;
  }
  const bytes = new Uint8Array(engine.memory.buffer, offset, a.length + b.length);
  bytes.set(a);
  bytes.set(b, a.length);
  const result = part ? engine.splice(a.length, part.i, part.k, !!part.series) : engine.rewrite(a.length);
  if (part && result <= 0)
    throw Error(Math.max(1, -result) + " 行目付近を確認。選んだ命令または点を一つだけ書いてください。");
  if (!result) return canonical;
  const [ptr, len] = new Int32Array(engine.memory.buffer, result, 2);
  // Extra digits in a hand-spaced command must not make a saved file unreadable.
  if (len > maxDrawingBytes) {
    if (part) throw Error("4 MB までの作図コードを指定してください。");
    return canonical;
  }
  return new TextDecoder().decode(new Uint8Array(engine.memory.buffer, ptr, len));
}
function formatCode(canonical) {
  return joinCode(scene.template, canonical);
}
function code() {
  let text = "\\drawing(" + scene.w + ", " + scene.h + ", {\n";
  codeSpans = [];
  for (const [i, s] of scene.shapes.entries()) {
    const { closed, tension, width, fill, color, points: ps } = s;
    const corners = ps.flatMap((p, k) => (p[2] ? [k] : []));
    const pen =
      "pen(width=" + width + ", " + (fill === null ? "" : "fill=just " + ink(fill) + ", ") + ink(color) + ")";
    text +=
      "    " + (color === 0 && fill === null && width === 60 ? "draw(" : "paint(" + pen + ", ") + "through(";
    if (closed) text += "closed=true, ";
    if (tension) text += "tension=" + (tension / 100).toFixed(2) + ", ";
    if (corners.length) text += "corners=[" + corners.join(", ") + "], ";
    text += "[";
    ps.forEach(([x, y], k) => {
      if (k) text += ", ";
      const from = text.length;
      text += "pt(" + x + ", " + y + ")";
      codeSpans.push({ i, k, from, to: text.length });
    });
    text += "]))\n";
  }
  const canonical = text + "})";
  if (!scene.template) return canonical;
  text = formatCode(canonical);
  if (canonical === text) return canonical;
  // Only a parsed drawing of literal splines can reach this point. Repeated
  // closing points and adjacent duplicates denote the same vertex.
  let i = -1,
    k = -1,
    last = null;
  codeSpans = [];
  for (const token of text.matchAll(/through\(|pt\(\s*([0-9]+)\s*,\s*([0-9]+)\s*\)/gu)) {
    if (token[1] === undefined) {
      i++;
      k = -1;
      last = null;
      continue;
    }
    const point = [+token[1], +token[2]];
    if (!last || dist(last, point)) k++;
    const from = token.index,
      s = scene.shapes[i];
    codeSpans.push({ i, k: k === s.points.length && s.closed ? 0 : k, from, to: from + token[0].length });
    last = point;
  }
  return text;
}
function paintCode() {
  rawcode = code();
  const highlight = (text) =>
    text
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/(\d+(?:\.\d+)?)/g, "<em>$1</em>")
      .replace(/(through|\\drawing|paint|tension|closed|corners)/g, "<b>$1</b>");
  let start = 0,
    html = "";
  for (const { i, k, from, to } of codeSpans) {
    html += highlight(rawcode.slice(start, from));
    const picked = i === scene.active && scene.ids.includes(k);
    html +=
      '<span class="pt' +
      (picked ? " hit" : "") +
      '" data-i="' +
      i +
      '" data-k="' +
      k +
      '">' +
      highlight(rawcode.slice(from, to)) +
      "</span>";
    start = to;
  }
  $("source").innerHTML = html + highlight(rawcode.slice(start));
}

const scale = () => svg.getScreenCTM()?.a || 0.04;
const coords = (e) => {
  const p = new DOMPoint(e.clientX, e.clientY).matrixTransform(svg.getScreenCTM().inverse());
  return [p.x, p.y];
};
function clampView() {
  view.zoom = clamp(view.zoom, 1, 16);
  view.x = clamp(view.x, 0, scene.w * (1 - 1 / view.zoom));
  view.y = clamp(view.y, 0, scene.h * (1 - 1 / view.zoom));
}
function center() {
  return [view.x + scene.w / (2 * view.zoom), view.y + scene.h / (2 * view.zoom)];
}
function reveal() {
  const p = points()[active()];
  if (!p || view.zoom <= 1) return;
  const [dx, dy] = sub(p, center());
  if (Math.abs(dx) * view.zoom > scene.w * 0.44 || Math.abs(dy) * view.zoom > scene.h * 0.44) {
    view.x += dx;
    view.y += dy;
    clampView();
  }
}
function zoomTo(z, p = points()[active()] || center()) {
  const ratio = view.zoom / clamp(z, 1, 16);
  view.x = p[0] - (p[0] - view.x) * ratio;
  view.y = p[1] - (p[1] - view.y) * ratio;
  view.zoom = z;
  clampView();
  render();
}
const attrs = (el, obj) => {
  for (const [name, value] of Object.entries(obj)) el.setAttribute(name, value);
};
const dark = matchMedia("(prefers-color-scheme:dark)");
const invert = (color) => {
  const rgb = components(color);
  return color + (255 - Math.max(...rgb) - Math.min(...rgb)) * 0x010101;
};
const shapeData = (s, i, night = false) =>
  'd="' +
  path(currentPaths[i], s.closed) +
  '" stroke="' +
  hex(night ? invert(s.color) : s.color) +
  '" fill="' +
  (s.fill === null ? "none" : hex(night ? invert(s.fill) : s.fill)) +
  '" stroke-width="' +
  s.width +
  '"';
function preview(s) {
  if (!pending || !pending.tail || s.points.length === 0 || s.points.length >= 512) return s;
  const ps = s.points;
  const p = pending.tail;
  const opposite = pending.front ? ps.at(-1) : ps[0];
  if (ps.length >= 3 && dist(opposite, p) < 10 / scale()) return { ...s, closed: true };
  if (!dist(pending.front ? ps[0] : ps.at(-1), p)) return s;
  return { ...s, points: pending.front ? [p, ...ps] : [...ps, p] };
}
function compatible(s) {
  return (
    !s.closed && s.width === current().width && s.color === current().color && s.tension === current().tension
  );
}
function joinTargets() {
  if (!pending || pending.fresh) return [];
  return scene.shapes.flatMap((s, i) =>
    i === scene.active || !compatible(s) ? [] : [0, s.points.length - 1].map((k) => ({ i, k, p: s.points[k] })),
  );
}
function transformData(ps = points(), action = -1, start = [0, 0], end = [0, 0], flags = 0, radius = 8) {
  const ids = scene.ids.length > 1 ? scene.ids : idx(ps.length);
  for (const i of ids) engine.push(ps[i][0], ps[i][1], 0);
  const ptr = engine.transform(
    action,
    ...start.map(Math.round),
    ...end.map(Math.round),
    flags,
    scene.w,
    scene.h,
    radius / scale(),
  );
  if (!ptr) return null;
  const data = new Int32Array(engine.memory.buffer, ptr, action < 0 ? 8 : 1 + ids.length * 2);
  if (action < 0) return Array.from(data);
  const out = ps.slice();
  ids.forEach((k, j) => (out[k] = [data[j * 2 + 1], data[j * 2 + 2], ps[k][2]]));
  return { points: out, angle: data[0] / 10 };
}
function toggleTransform() {
  if (!canEdit()) return;
  if (!transforming && scene.ids.length === 1) scene.ids = [];
  transforming = !transforming;
  render();
  focusBoard();
}
function drawFrame(pixel) {
  const g = $("frame");
  g.replaceChildren();
  if (!transforming) return false;
  const turning = drag?.type === "transform" && drag.grip === 4;
  const values = turning ? drag.frame : transformData();
  if (!values) return false;
  const [x, y, a, b, c, u, v] = values;
  const mid = [(x + a) / 2, (y + b) / 2];
  const angle = turning ? drag.angle : 0;
  const corners = [
    [x, y],
    [x, b],
    [a, b],
    [a, y],
  ];
  const d = 5 * pixel;
  const nodes = [
    '<rect x="' +
      x +
      '" y="' +
      y +
      '" width="' +
      (a - x) +
      '" height="' +
      (b - y) +
      '" fill="none" stroke-dasharray="' +
      4 * pixel +
      " " +
      3 * pixel +
      '" stroke-width="' +
      pixel +
      '"/>',
    '<path d="M' +
      c +
      " " +
      u +
      "V" +
      v +
      "M" +
      (mid[0] - d) +
      " " +
      mid[1] +
      "h" +
      2 * d +
      "M" +
      mid[0] +
      " " +
      (mid[1] - d) +
      "v" +
      2 * d +
      '" stroke-width="' +
      1.5 * pixel +
      '"/>',
    '<circle cx="' + c + '" cy="' + v + '" r="' + 6 * pixel + '" stroke-width="' + 2 * pixel + '"/>',
  ];
  for (const [h, k] of corners)
    nodes.push(
      '<rect x="' +
        (h - d) +
        '" y="' +
        (k - d) +
        '" width="' +
        2 * d +
        '" height="' +
        2 * d +
        '" stroke-width="' +
        1.5 * pixel +
        '"/>',
    );
  g.innerHTML = nodes.join("");
  attrs(g, {
    transform: "rotate(" + angle + " " + mid[0] + " " + mid[1] + ")",
    stroke: valid ? "#126759" : "#b42318",
  });
  const selected = scene.ids.length > 1 ? scene.ids : idx(points().length);
  $("knots").innerHTML = selected
    .map((i) => {
      const [x, y] = points()[i];
      return (
        '<circle cx="' +
        x +
        '" cy="' +
        y +
        '" r="' +
        pixel * 2.8 +
        '" stroke="white" stroke-width="' +
        pixel +
        '" fill="#126759"/>'
      );
    })
    .join("");
  $("extent").textContent = turning ? angle.toFixed(1) + "°" : a - x + " × " + (b - y);
  return true;
}
function renderKnots(s, pixel) {
  if (drawFrame(pixel)) return;
  const nodes = [];
  if ($("showdots").checked || pending) {
    for (const [k, [x, y, sharp]] of s.points.entries()) {
      const focus = !pending && k === active(),
        chosen = !pending && scene.ids.includes(k);
      const cls = "knob" + (focus ? " active" : "") + (chosen ? " selected" : "");
      const r = pixel * (focus ? 7 : chosen ? 6 : 5.3);
      if (focus) nodes.push('<circle cx="' + x + '" cy="' + y + '" r="' + pixel * 11 + '" fill="#257ae329"/>');
      const label =
        'class="' +
        cls +
        '" data-index="' +
        k +
        '" aria-label="点 ' +
        (k + 1) +
        "、横 " +
        x +
        "、縦 " +
        y +
        (sharp ? "、角" : "") +
        '"';
      if (sharp) {
        nodes.push(
          '<rect x="' +
            (x - r * 0.83) +
            '" y="' +
            (y - r * 0.83) +
            '" width="' +
            r * 1.66 +
            '" height="' +
            r * 1.66 +
            '" transform="rotate(45 ' +
            x +
            " " +
            y +
            ')" ' +
            label +
            "/>",
        );
      } else {
        nodes.push('<circle cx="' + x + '" cy="' + y + '" r="' + r + '" ' + label + "/>");
      }
      if (focus) nodes.push('<circle cx="' + x + '" cy="' + y + '" r="' + pixel * 1.6 + '" fill="#fff"/>');
    }
  }
  for (const {
    p: [x, y],
  } of joinTargets()) {
    nodes.push(
      '<circle cx="' +
        x +
        '" cy="' +
        y +
        '" r="' +
        pixel * 10 +
        '" fill="none" stroke="#128270" stroke-width="' +
        pixel * 2 +
        '"/>',
    );
  }
  $("knots").innerHTML = nodes.join("");
}
function paint() {
  clampView();
  attrs(svg, { viewBox: [view.x, view.y, scene.w / view.zoom, scene.h / view.zoom].join(" ") });
  for (const id of ["paper", "lines", "dot-grid"]) attrs($(id), { width: scene.w, height: scene.h });
  const sc = scale();
  const step = sc * 500 >= 10 ? 500 : sc * 1000 >= 10 ? 1000 : 2000;
  attrs($("grid"), { width: step, height: step });
  attrs($("grid").firstElementChild, { d: "M" + step + " 0H0V" + step, "stroke-width": 0.8 / sc });
  attrs($("dots"), { width: step * 2, height: step * 2 });
  attrs($("grid-dot"), { r: 1.25 / sc });
  const shapes = scene.shapes.map((s, i) => (i === scene.active ? preview(s) : s));
  const s = shapes[scene.active];
  engine.reset_paths();
  currentPaths = shapes.map(solve);
  valid = geometryOK() && shapes.every((o, i) => engine.fits(i, o.width, scene.w, scene.h));
  const night = dark.matches && !$("original").checked;
  svg.classList.toggle("night", night);
  $("curves").innerHTML = shapes.map((o, i) => "<path " + shapeData(o, i, night) + "/>").join("");
  const arc = (scene.preset === 6 || scene.preset === 7) && scene.active === 0;
  attrs($("guide"), { d: arc ? "M2600 9200 A7400 7400 0 0 1 17400 9200" : "" });
  attrs($("reference"), { d: $("compare").checked ? path(catmull(s), s.closed) : "" });
  attrs($("comb"), { d: $("showcomb").checked ? comb(currentPaths[scene.active], sc) : "" });
  attrs($("poly"), {
    d:
      $("showpoly").checked && s.points.length > 1
        ? "M" + s.points.map((p) => p.slice(0, 2)).join("L") + (s.closed ? "Z" : "")
        : "",
  });
  renderKnots(s, 1 / sc);
  $("ghost").setAttribute("display", "none");
  if (drag?.type === "box") {
    const [x, y] = drag.p,
      [a, b] = drag.end;
    attrs($("marquee"), {
      display: "block",
      x: Math.min(x, a),
      y: Math.min(y, b),
      width: Math.abs(a - x),
      height: Math.abs(b - y),
    });
  } else $("marquee").setAttribute("display", "none");
}
function toggle(id, on) {
  $(id).classList.toggle("on", on);
  $(id).setAttribute("aria-pressed", String(on));
}
const setField = (id, s) => {
  if (document.activeElement !== $(id)) $(id).value = s;
};
function render() {
  if (graphActive) return;
  if (pending || draft) transforming = false;
  paint();
  const s = current(),
    ps = s.points,
    n = ps.length,
    k = active(),
    p = ps[k],
    m = scene.ids.length;
  const one = m === 1,
    busy = !!(pending || draft);
  const target = scene.ids.filter((j) => !endpoint(s, j));
  const canJoin = joinTargets().length > 0;
  const controls = document.querySelectorAll(
    "#controls button,#controls input,#controls-line input,#controls-line button,#controls-line select,#presets button",
  );
  for (const el of controls) el.disabled = busy;
  for (const id of ["new", "which", "edit-code", "load", "header-load"]) $(id).disabled = busy;
  if ($("which").options.length !== scene.shapes.length) {
    $("which").replaceChildren(
      ...scene.shapes.map((_, i) => new Option("線 " + (i + 1) + " / " + scene.shapes.length, i)),
    );
  }
  $("transform").disabled = busy;
  $("controls").hidden = transforming;
  $("transform-controls").hidden = !transforming;
  $("transform-title").textContent = m > 1 ? m + " 点を変形" : "線全体を変形";
  toggle("transform", transforming);
  $("which").value = scene.active;
  $("which").disabled = busy || scene.shapes.length < 2;
  $("new").hidden = !!pending;
  $("new").disabled = busy || scene.shapes.length >= 256;
  $("finish").hidden = $("stop").hidden = !pending;
  $("finish").disabled = !pending || n < 2;
  $("zoom").textContent = Math.round(view.zoom * 100) + "%";
  $("minus").disabled = $("fit").disabled = view.zoom <= 1;
  $("plus").disabled = view.zoom >= 16;
  $("status").textContent = n + " 点　" + (s.closed ? "閉じた線" : "開いた線");
  $("point-title").textContent = m > 1 ? m + " 点を選択" : m === 0 ? "線全体" : "通過点";
  $("point").textContent = (k == null ? "−" : k + 1) + " / " + n;
  setField("x", p?.[0] ?? "");
  setField("y", p?.[1] ?? "");
  $("x").disabled = $("y").disabled = busy || !m;
  $("align-x").disabled = $("align-y").disabled = busy || m < 2;
  $("corner").disabled = busy || !target.length;
  toggle("corner", target.length > 0 && target.every((j) => !!ps[j][2]));
  $("reshape").textContent = s.closed ? "ここで開く" : one && endpoint(s, k) ? "描き足す" : "分割";
  $("reshape").disabled = busy || !one;
  $("remove").disabled = busy || !m || n - m < (s.closed ? 3 : 2);
  $("all").textContent = m === n ? "線全体" : "全点を選択";
  $("closed").checked = s.closed;
  $("closed").disabled = busy || n < 3 || (!s.closed && !dist(ps[0], ps.at(-1)));
  $("fill").checked = s.fill !== null;
  $("fill").disabled = busy || !s.closed;
  $("delete-line").disabled = busy || scene.shapes.length <= 1;
  $("stack").hidden = scene.shapes.length <= 1;
  $("lower").disabled = busy || scene.active === 0;
  $("raise").disabled = busy || scene.active === scene.shapes.length - 1;
  $("duplicate").disabled = busy || scene.shapes.length >= 256;
  if (!$("thickness").querySelector('option[value="' + s.width + '"]')) {
    $("thickness").add(new Option("幅 " + s.width, s.width));
  }
  $("thickness").value = s.width;
  palette.forEach(([color], i) => toggle("color-" + i, color === s.color));
  $("tension").value = s.tension;
  setField("percentage", s.tension);
  $("undo").disabled = !!draft || (!pending && !undo.length);
  $("redo").disabled = !!draft || !(pending ? pending.removed.length : redo.length);
  presets.forEach((_, i) => toggle("preset-" + i, scene.preset === i));
  $("reset").disabled = busy || scene.preset < 0;
  $("source").hidden = !!draft;
  $("editor").hidden = $("apply").hidden = $("discard").hidden = !draft;
  $("edit-code").hidden = $("copy").hidden = !!draft;
  $("edit-part").hidden = !!draft;
  $("edit-part").disabled = busy || !valid;
  $("mode-graph").disabled = busy;
  $("edit-part").textContent = m === 1 ? "点の編集" : "部分編集";
  $("code-title").textContent = draft?.part
    ? "曲線 " + (draft.part.i + 1) + (draft.part.k < 0 ? "" : " / 点 " + (draft.part.k + 1))
    : "Yulang";
  $("apply").disabled = !!draft?.error;
  $("diagnostic").hidden = !draft?.error;
  $("diagnostic").textContent = draft?.error || "";
  $("copy").disabled = $("article").disabled = $("svg").disabled = !valid || busy;
  $("drawing").textContent = transforming
    ? "四角で拡大縮小、緑の丸で回転。枠の中をドラッグして移動。Esc で点の編集へ。"
    : draft
      ? draft.part
        ? "選択した部分だけを編集。Ctrl＋Enter で反映、Esc で破棄。"
        : "コードを編集しています。読み取れた図を上に表示します。"
      : pending
        ? "点をクリック。Enter で確定、Esc で中止。" +
          (canJoin ? "緑の輪を Ctrl＋クリックで結合。" : "反対側の端を押すと閉じます。")
        : "点をドラッグして調整。線をダブルクリックで点を追加。余白のドラッグで範囲選択。";
  $("hints").textContent = transforming
    ? "Shift で縦横比を固定、回転は 15° 刻み。寸法は通過点の枠を表します。"
    : pending
      ? "Backspace で直前の点に戻ります。"
      : m > 1
        ? "最後に選んだ点が移動・整列の基準です。Esc で選択を解除します。"
        : $("compare").checked
          ? "橙の破線は同じ点を通る求心性 Catmull–Rom 曲線です。"
          : draft
            ? "プレビューの点をクリックすると、対応する pt の座標を編集できます。"
            : "Ctrl＋クリックで複数選択。矢印で微調整、C で角を切り替えます。";
  $("alert").textContent =
    warning || (!pending && !valid ? "枠を越えています。点を内側へ動かすか、張りを上げてください。" : "");
  if (!draft) {
    if (pending && n < 2) {
      rawcode = "";
      codeSpans = [];
      $("source").textContent = "2 点以上置くと、ここに作図コードが現れます。";
    } else paintCode();
  }
}
function message(text) {
  warning = text;
  $("alert").textContent = text;
}
function focusBoard() {
  svg.focus({ preventScroll: true });
}
function select(i, k) {
  transforming = false;
  scene.active = i;
  scene.ids = k == null ? [] : [k];
  warning = "";
  reveal();
  render();
}
function step(delta) {
  const n = points().length;
  select(scene.active, ((active() ?? (delta > 0 ? -1 : 0)) + delta + n) % n);
}
function cycle(delta) {
  const n = scene.shapes.length;
  if (n < 2) return;
  view = identity();
  select((scene.active + delta + n) % n, null);
}
function restack(delta) {
  const from = scene.active,
    to = from + delta;
  if (!scene.shapes[to]) return;
  edit(() => {
    [scene.shapes[from], scene.shapes[to]] = [scene.shapes[to], scene.shapes[from]];
    scene.active = to;
  });
}
function movePoints(by) {
  const ps = points(),
    ids = scene.ids.length ? scene.ids : idx(ps.length);
  for (const k of ids) ps[k] = [...add(ps[k], by), ps[k][2]];
}
function remove(ids) {
  if (!ids.length) return;
  const n = points().length - ids.length;
  if (n < (current().closed ? 3 : 2)) {
    message("開いた線は 2 点、閉じた線は 3 点以上必要です。");
    return;
  }
  edit(() => {
    current().points = points().filter((_, j) => !ids.includes(j));
    scene.ids = [Math.min(...ids, n - 1)];
  });
}
function setSharp() {
  const ks = scene.ids.filter((k) => !endpoint(current(), k));
  if (!ks.length) return;
  const sharp = ks.every((k) => points()[k][2]) ? 0 : 1;
  edit(() => ks.forEach((k) => (points()[k][2] = sharp)));
}
function changeClosed(closed) {
  const s = current(),
    ps = s.points;
  if (!closed) {
    if (scene.ids.length === 1) {
      const k = active();
      s.points = ps.slice(k).concat(ps.slice(0, k));
      scene.ids = [0];
    }
    if (s.fill !== null) s.lastFill = s.fill;
    s.fill = null;
  } else if (s.lastFill != null) s.fill = s.lastFill;
  s.closed = closed;
}
function reshape() {
  const k = active(),
    s = current();
  if (scene.ids.length !== 1) return;
  if (s.closed) edit(() => changeClosed(false));
  else if (endpoint(s, k)) begin(false, k === 0);
  else if (scene.shapes.length < 256) {
    edit(() => {
      const second = { ...s, points: clone(s.points.slice(k)) };
      s.points.length = k + 1;
      scene.shapes.splice(++scene.active, 0, second);
      scene.ids = [0];
    });
  }
}
function duplicate() {
  if (scene.shapes.length >= 256) return;
  edit(() => {
    scene.shapes.push(clone(current()));
    scene.active = scene.shapes.length - 1;
    scene.ids = [];
    const ps = points(),
      by = [500, 500];
    for (const [x, y] of ps) {
      by[0] = Math.min(by[0], scene.w - x - 100);
      by[1] = Math.min(by[1], scene.h - y - 100);
    }
    movePoints(by);
  });
}
function align(axis) {
  if (scene.ids.length < 2) return;
  edit(() => {
    const n = points()[active()][axis];
    scene.ids.forEach((k) => (points()[k][axis] = n));
  });
}

// Placement is committed as a single action, regardless of its point count.
function begin(fresh, front = false, blank = false) {
  if (!canEdit() || (fresh && !blank && scene.shapes.length === 256)) return;
  const old = snapshot(),
    previous = { ...view };
  if (fresh) {
    const { width, color, tension } = current();
    if (blank) {
      scene = { w: 20000, h: 11000, shapes: [], preset: -1 };
      view = identity();
    }
    scene.active = scene.shapes.push({ closed: false, width, color, tension, points: [], fill: null }) - 1;
  }
  pending = { old, previous, fresh, front, tail: null, base: points().length, removed: [] };
  warning = "";
  scene.ids = [];
  lastPress = null;
  render();
  focusBoard();
}
function cancel() {
  if (pending) {
    restore(pending.old);
    view = pending.previous;
    pending = null;
    render();
    focusBoard();
  }
}
function commit(k) {
  const { old } = pending;
  pending = null;
  scene.ids = [k];
  save(old);
  warning = "";
  render();
  focusBoard();
}
function finish(closed = false) {
  if (!pending || points().length < (closed ? 3 : 2)) return;
  if (closed) {
    if (!dist(points()[0], points().at(-1))) {
      message("始点と終点が重なっています。直前の点を戻してください。");
      return;
    }
    changeClosed(true);
  }
  commit(pending.front ? 0 : points().length - 1);
}
function back() {
  if (!pending) return travel(undo, redo);
  const ps = points();
  if (ps.length <= pending.base) return cancel();
  pending.removed.push(pending.front ? ps.shift() : ps.pop());
  pending.tail = null;
  warning = "";
  render();
}
function forward() {
  if (!pending) return travel(redo, undo);
  const p = pending.removed.pop();
  if (!p) return;
  pending.front ? points().unshift(p) : points().push(p);
  pending.tail = null;
  warning = "";
  render();
}
function join({ i, k }) {
  const ps = points().slice(),
    next = scene.shapes[i].points.slice();
  if (pending.front) ps.reverse();
  if (k) next.reverse();
  const same = !dist(ps.at(-1), next[0]);
  let selected = ps.length - Number(same);
  if (ps.length + next.length - Number(same) > 512) return message("結合後の通過点が 512 点を超えます。");
  if (same) ps.at(-1)[2] |= next.shift()[2];
  ps.push(...next);
  if (pending.front) {
    ps.reverse();
    selected = ps.length - 1 - selected;
  }
  current().points = ps;
  scene.shapes.splice(i, 1);
  if (scene.active > i) scene.active--;
  commit(selected);
}
function snap(p, e) {
  const n = $("snap").checked && !e.altKey ? 500 : 1;
  return p.slice(0, 2).map((v, d) => clamp(Math.round(v / n) * n, 0, d ? scene.h : scene.w));
}
function place(p, e) {
  if (!inRange(p)) return;
  const ps = points();
  const tol = (e.pointerType === "touch" ? 17 : 10) / scale();
  if (hot(e)) {
    const q = joinTargets().sort((a, b) => dist(a.p, p) - dist(b.p, p))[0];
    if (q && dist(q.p, p) <= tol) return join(q);
    if (q) return message("緑の輪を押すと別の線とつながります。");
  }
  if (ps.length >= 3 && dist(p, pending.front ? ps.at(-1) : ps[0]) <= tol) return finish(true);
  const q = [...snap(p, e), 0];
  if (ps.length && !dist(q, pending.front ? ps[0] : ps.at(-1))) return;
  if (ps.length === 512) return message("通過点は 512 点までです。Enter で確定できます。");
  pending.front ? ps.unshift(q) : ps.push(q);
  pending.tail = null;
  pending.removed = [];
  warning = "";
  render();
}
function insert(line) {
  const { i, k, point } = line;
  if (scene.shapes[i].points.length >= 512) return message("通過点は 512 点までです。");
  if (nearKnot(point, i, 6) !== null) return;
  edit(() => {
    scene.active = i;
    points().splice(k + 1, 0, point);
    scene.ids = [k + 1];
  });
}
function hover(p, e) {
  if (pending) {
    pending.tail = inRange(p) ? [...snap(p, e), 0] : null;
    paint();
    return;
  }
  $("ghost").setAttribute("display", "none");
  if (space || transforming) {
    svg.dataset.cursor = "point";
    return;
  }
  if (draft) {
    svg.dataset.cursor = "";
    return;
  }
  const { i, k, line } = hit(p);
  svg.dataset.cursor = k != null ? "point" : i != null ? "move" : "";
  if (!line || nearKnot(line.point, i, 7) !== null || scene.shapes[i].points.length === 512) return;
  const r = 3.5 / scale(),
    [x, y] = line.point;
  attrs($("ghost"), { transform: "translate(" + x + " " + y + ")", display: "block" });
  attrs($("ghost").firstElementChild, { r: r * 2 });
  attrs($("ghost").lastElementChild, { d: "M" + -r + " 0H" + r + "M0 " + -r + "V" + r });
}
function dragBegin(p, e) {
  if (draft || pending) {
    if (draft && !draft.error) {
      const { i, k } = hit(p, e.pointerType === "touch" ? 16 : 10);
      if (i != null) {
        const ptr = engine.point_range(i, k ?? -1, false);
        if (ptr) {
          const [a, b] = new Int32Array(engine.memory.buffer, ptr, 2);
          const offset = draft.part?.start || 0;
          if (a < offset || b > offset + $("editor").value.length) return;
          $("editor").focus({ preventScroll: true });
          $("editor").setSelectionRange(a - offset, b - offset);
          refreshCode();
        }
      }
    }
    if (pending) drag = { type: "place", p, id: e.pointerId };
    return;
  }
  const old = snapshot(),
    { i, k, line } = hit(p, e.pointerType === "touch" ? 16 : 10);
  if (transforming) {
    warning = "";
    const frame = transformData(points(), -1, p);
    if (frame && frame[7] >= 0) {
      drag = {
        type: "transform",
        id: e.pointerId,
        p,
        original: clone(points()),
        old,
        frame,
        angle: 0,
        grip: frame[7],
        moved: false,
      };
      return;
    }
    transforming = false;
  }
  const prev = lastPress;
  lastPress = null;
  if (
    line &&
    scene.active === i &&
    !hot(e) &&
    !e.shiftKey &&
    prev &&
    e.timeStamp - prev.time < 400 &&
    prev.line.i === i &&
    norm(sub(prev.where, screen(e))) < 6
  ) {
    if (points().length < 512 && nearKnot(line.point, i, 6) === null) {
      const knot = line.k + 1;
      scene.active = i;
      points().splice(knot, 0, line.point);
      scene.ids = [knot];
      drag = {
        type: "shift",
        p,
        id: e.pointerId,
        old,
        k: knot,
        original: clone(points()),
        moved: false,
        insert: true,
        invalid: false,
      };
      render();
      return;
    }
  }
  warning = "";
  if (i == null) {
    if (!$("showdots").checked) return;
    drag = { type: "box", p, end: p, id: e.pointerId, old, ids: hot(e) ? scene.ids.slice() : [], moved: false };
  } else {
    const selected = i === scene.active && scene.ids.includes(k);
    if (i !== scene.active) {
      scene.active = i;
      scene.ids = [];
    }
    if (k == null) scene.ids = [];
    else if (hot(e) && !selected) scene.ids.push(k);
    else if (!selected) scene.ids = [k];
    else scene.ids = [...scene.ids.filter((n) => n !== k), k];
    drag = {
      type: "shift",
      p,
      id: e.pointerId,
      old,
      k,
      original: clone(points()),
      moved: false,
      deselect: selected && hot(e),
      solo: selected && !hot(e),
      invalid: false,
      line,
    };
  }
  render();
}
function dragMove(p, e) {
  if (!drag || drag.id !== e.pointerId) return;
  if (drag.type === "pan") {
    view.x = drag.origin.x + (drag.x - e.clientX) / scale();
    view.y = drag.origin.y + (drag.y - e.clientY) / scale();
    paint();
    return;
  }
  if (drag.type === "place") {
    hover(p, e);
    return;
  }
  if (!drag.moved && dist(p, drag.p) * scale() < 3) return;
  if (drag.type === "transform" && dist(p, drag.p) * scale() < 3) {
    current().points = drag.original;
    drag.moved = drag.invalid = false;
    drag.angle = 0;
    render();
    return;
  }
  drag.moved = true;
  svg.dataset.cursor = "drag";
  if (drag.type === "transform") {
    const flags = Number($("snap").checked && !e.altKey) + 2 * Number(e.shiftKey);
    const output = transformData(drag.original, drag.grip, drag.p, p, flags);
    if (!output) return;
    current().points = output.points;
    drag.angle = output.angle;
    drag.invalid = !geometryOK();
  } else if (drag.type === "box") {
    const [x, y] = drag.p,
      [a, b] = p;
    const inside = [];
    points().forEach(([u, v], i) => {
      if ((u - x) * (u - a) <= 0 && (v - y) * (v - b) <= 0) inside.push(i);
    });
    scene.ids = Array.from(new Set([...drag.ids, ...inside]));
    drag.end = p;
  } else {
    const ps = drag.original;
    const ids = scene.ids.length ? scene.ids : idx(ps.length);
    const anchor = ps[drag.k ?? 0];
    const offset = sub(p, drag.p);
    const by = sub(snap(add(anchor, offset), e), anchor);
    if (e.shiftKey) by[Math.abs(offset[0]) >= Math.abs(offset[1]) ? 1 : 0] = 0;
    for (const k of ids)
      for (let d = 0; d < 2; d++) {
        by[d] = clamp(by[d], -ps[k][d], (d ? scene.h : scene.w) - ps[k][d]);
      }
    const saved = points();
    current().points = ps.slice();
    movePoints(by);
    drag.invalid = !geometryOK();
    if (drag.invalid) current().points = saved;
  }
  render();
}
function dragEnd(p, e) {
  if (!drag || drag.id !== e.pointerId) return;
  const done = drag;
  drag = null;
  svg.dataset.cursor = "";
  if (done.type === "pan") return;
  if (done.type === "place") {
    place(p, e);
    return;
  }
  if (done.type === "box") {
    if (!done.moved) scene.ids = done.ids;
  } else if (done.moved || done.insert) {
    if (done.invalid) {
      restore(done.old);
      warning = "点が重なるか枠を越えるため、移動を取り消しました。";
    } else save(done.old);
  } else if (done.line) {
    lastPress = { time: e.timeStamp, where: screen(e), line: done.line };
  } else if (done.k != null) {
    if (e.shiftKey) return remove([done.k]);
    if (done.deselect) scene.ids = scene.ids.filter((k) => k !== done.k);
    else if (done.solo) scene.ids = [done.k];
  }
  render();
}
function dragCancel() {
  if (!drag) return;
  if (drag.old) restore(drag.old);
  if (drag.type === "pan") view = drag.origin;
  if (pending) pending.tail = null;
  svg.dataset.cursor = "";
  drag = null;
  render();
}

const screen = (e) => [e.clientX, e.clientY];
function gesture() {
  const [a, b] = touches.values();
  return { p: mix(a, b, 0.5), d: Math.max(8, dist(a, b)) };
}
function unproject([clientX, clientY]) {
  return coords({ clientX, clientY });
}
on("board", "pointerdown", (e) => {
  if (e.button !== 0 && e.button !== 1) return;
  e.preventDefault();
  if (!draft) focusBoard();
  svg.setPointerCapture(e.pointerId);
  if (e.pointerType === "touch") {
    touches.set(e.pointerId, screen(e));
    if (touches.size === 2) {
      dragCancel();
      const { p, d } = gesture();
      pinch = { d, point: unproject(p), zoom: view.zoom };
      return;
    }
    if (touches.size > 2) return;
  }
  if (pinch || drag) return;
  if (e.button === 1 || space) {
    drag = { id: e.pointerId, type: "pan", x: e.clientX, y: e.clientY, origin: { ...view } };
    svg.dataset.cursor = "drag";
    return;
  }
  dragBegin(coords(e), e);
});
on("board", "pointermove", (e) => {
  if (touches.has(e.pointerId)) touches.set(e.pointerId, screen(e));
  if (pinch) {
    if (touches.size < 2) return;
    const { p, d } = gesture();
    const pt = unproject(p),
      z = clamp((pinch.zoom * d) / pinch.d, 1, 16);
    view.x = pinch.point[0] - ((pt[0] - view.x) * view.zoom) / z;
    view.y = pinch.point[1] - ((pt[1] - view.y) * view.zoom) / z;
    view.zoom = z;
    render();
    return;
  }
  if (drag) dragMove(coords(e), e);
  else if (e.pointerType !== "touch") hover(coords(e), e);
});
function dropTouch(id) {
  touches.delete(id);
  if (!touches.size) pinch = null;
}
on("board", "pointerup", (e) => {
  if (drag && drag.id === e.pointerId) dragEnd(coords(e), e);
  dropTouch(e.pointerId);
});
for (const evt of ["lostpointercapture", "pointercancel"])
  on("board", evt, (e) => {
    dropTouch(e.pointerId);
    if (drag && drag.id === e.pointerId) dragCancel();
  });
on("board", "pointerleave", () => {
  $("ghost").setAttribute("display", "none");
  if (pending && pending.tail && !drag) {
    pending.tail = null;
    paint();
  }
});
on("board", "dblclick", (e) => {
  if (pending && !hot(e) && !e.shiftKey && !space && !drag && !pinch) {
    e.preventDefault();
    finish();
    return;
  }
  if (!canEdit() || hot(e) || e.shiftKey || space || transforming) return;
  const h = hit(coords(e));
  if (h.line) insert(h.line);
  e.preventDefault();
});
svg.addEventListener(
  "wheel",
  (e) => {
    if (drag || pinch) return;
    e.preventDefault();
    const delta = e.deltaY * (e.deltaMode === 1 ? 17 : e.deltaMode === 2 ? 300 : 1);
    zoomTo(view.zoom * Math.exp(-clamp(delta, -240, 240) * 0.0025), coords(e));
  },
  { passive: false },
);
for (const [index, id] of ["flip-x", "flip-y", "turn-left", "turn-right"].entries()) {
  on(id, "click", () => {
    edit(() => {
      const out = transformData(points(), 6 + index);
      if (out) current().points = out.points;
    });
    focusBoard();
  });
}
const buttons = {
  transform: toggleTransform,
  "edit-points": toggleTransform,
  lower: () => restack(-1),
  raise: () => restack(1),
  plus: () => zoomTo(view.zoom * 1.25),
  minus: () => zoomTo(view.zoom / 1.25),
  fit: () => zoomTo(1),
  prev: () => step(-1),
  next: () => step(1),
  corner: setSharp,
  reshape,
  remove: () => remove(scene.ids),
  "align-x": () => align(0),
  "align-y": () => align(1),
  all: () => {
    scene.ids = scene.ids.length === points().length ? [] : idx(points().length);
    render();
  },
  reverse: () =>
    edit(() => {
      points().reverse();
      scene.ids = scene.ids.map((k) => points().length - 1 - k);
    }),
  duplicate,
  "delete-line": () =>
    edit(() => {
      if (scene.shapes.length === 1) return;
      scene.shapes.splice(scene.active, 1);
      scene.active = Math.min(scene.active, scene.shapes.length - 1);
      scene.ids = [];
    }),
  undo: back,
  redo: forward,
  blank: () => begin(true, false, true),
  new: () => begin(true),
  finish: () => finish(),
  stop: cancel,
};
for (const [id, f] of Object.entries(buttons))
  on(id, "click", () => {
    if (drag || pinch) return;
    f();
    if (!draft) focusBoard();
  });
function makeButton(group, id, title, f) {
  const el = document.createElement("button");
  el.id = id;
  el.title = title;
  el.setAttribute("aria-label", title);
  el.addEventListener("click", () => {
    if (canEdit()) {
      f();
      focusBoard();
    }
  });
  $(group).append(el);
  return el;
}
function choose(i) {
  edit(() => {
    scene = preset(i);
    view = identity();
    transforming = false;
  });
}
presets.forEach(([name], i) => {
  makeButton("presets", "preset-" + i, name, () => choose(i)).textContent = name;
});
makeButton("presets", "reset", "現在の作例を初期状態に戻す", () => choose(scene.preset)).textContent = "元の形";
palette.forEach(([c, name], i) => {
  makeButton("ink", "color-" + i, name, () =>
    edit(() => {
      const s = current();
      s.color = c;
      if (s.fill !== null) s.fill = wash(c);
      if (s.lastFill != null) s.lastFill = wash(c);
    }),
  ).style.background = hex(c);
});
for (const id of ["showdots", "showcomb", "showpoly", "compare", "snap", "original"]) {
  on(id, "change", () => {
    render();
    if (!draft) focusBoard();
  });
}
on("which", "change", (e) => {
  select(+e.target.value, 0);
  focusBoard();
});
on("closed", "change", (e) => {
  edit(() => changeClosed(e.target.checked));
  focusBoard();
});
on("fill", "change", (e) => {
  edit(() => {
    const s = current();
    if (s.fill != null) s.lastFill = s.fill;
    s.fill = e.target.checked ? (s.lastFill ?? wash(s.color)) : null;
  });
  focusBoard();
});
on("thickness", "change", (e) => {
  edit(() => {
    current().width = +e.target.value;
  });
  focusBoard();
});
function endScrub() {
  if (scrub) {
    save(scrub);
    scrub = null;
    render();
  }
}
on("tension", "input", (e) => {
  if (!canEdit()) return;
  scrub ??= snapshot();
  current().tension = +e.target.value;
  warning = "";
  render();
});
on("tension", "change", endScrub);
on("tension", "blur", endScrub);
for (const id of ["x", "y", "percentage"]) {
  const el = $(id),
    axis = id === "x" ? 0 : 1;
  const value = () => (id === "percentage" ? current().tension : (points()[active()]?.[axis] ?? ""));
  function apply() {
    const raw = el.value.trim().normalize("NFKC"),
      n = Number(raw),
      limit = id === "percentage" ? 100 : axis === 0 ? scene.w : scene.h;
    if (!/^[0-9]+$/.test(raw) || n > limit) {
      message("0 から " + limit + " までの整数を入力してください。");
      el.value = value();
      return;
    }
    if (n !== value()) {
      edit(() => {
        if (id === "percentage") current().tension = n;
        else if (scene.ids.length) movePoints(axis ? [0, n - value()] : [n - value(), 0]);
      });
      reveal();
      render();
    }
    el.value = value();
  }
  on(id, "focus", () => el.select());
  on(id, "change", apply);
  on(id, "keydown", (e) => {
    if (e.isComposing) return;
    if (e.key === "Escape") {
      el.value = value();
      focusBoard();
      e.preventDefault();
    } else if (e.key === "Enter") {
      apply();
      focusBoard();
      e.preventDefault();
    }
  });
}
function shortcut(e) {
  if (graphActive) return;
  if (e.isComposing || draft || pinch || /^(INPUT|TEXTAREA|SELECT|BUTTON)$/.test(e.target.tagName)) return;
  const key = e.key.toLowerCase(),
    cmd = hot(e);
  if (drag) {
    if (key === "escape") {
      dragCancel();
      e.preventDefault();
    }
    return;
  }
  if (key === " " && !cmd && e.target === svg) {
    space = true;
    svg.dataset.cursor = "point";
  } else if (cmd && key === "z") e.shiftKey ? forward() : back();
  else if (cmd && key === "y") forward();
  else if (cmd && key === "e" && !pending) openCode(true, e.shiftKey);
  else if (cmd && e.target === svg && ["0", "=", "+", "-"].includes(key))
    zoomTo(key === "0" ? 1 : view.zoom * (key === "-" ? 0.8 : 1.25));
  else if (pending) {
    if (key === "escape") cancel();
    else if (key === "enter") finish();
    else if (key === "backspace" || key === "delete") back();
    else return;
  } else if (e.target !== svg) return;
  else if (cmd && key === "a") {
    scene.ids = idx(points().length);
    render();
  } else if (cmd && key === "d") duplicate();
  else if (cmd) return;
  else if ((key === "pageup" || key === "pagedown") && scene.shapes.length > 1) {
    const delta = key === "pageup" ? 1 : -1;
    if (e.shiftKey) restack(delta);
    else cycle(delta);
  } else if (key === "t" && !e.repeat) toggleTransform();
  else if (key === "escape" && transforming) toggleTransform();
  else if (key === "escape") {
    scene.ids = [];
    warning = "";
    render();
  } else if (key === "enter" && scene.ids.length === 1 && endpoint(current(), active())) reshape();
  else if (key === "delete" || key === "backspace") remove(scene.ids);
  else if (key === "c" && !e.repeat) setSharp();
  else if (key === "[") step(-1);
  else if (key === "]") step(1);
  else if (["arrowup", "arrowdown", "arrowleft", "arrowright"].includes(key)) {
    const n = e.altKey ? 1 : e.shiftKey ? 500 : 50;
    edit(() =>
      movePoints({ arrowleft: [-n, 0], arrowright: [n, 0], arrowup: [0, -n], arrowdown: [0, n] }[key]),
    );
    reveal();
    paint();
  } else return;
  e.preventDefault();
}
document.addEventListener("keydown", shortcut);
document.addEventListener("keyup", (e) => {
  if (e.key === " ") {
    space = false;
    svg.dataset.cursor = "";
  }
});
window.addEventListener("blur", () => {
  space = false;
  touches.clear();
  pinch = null;
  dragCancel();
  endScrub();
});

on("source", "click", (e) => {
  if (!canEdit() || !getSelection().isCollapsed) return;
  const el = e.target.closest(".pt");
  if (!el) return;
  const i = +el.dataset.i,
    k = +el.dataset.k;
  if (hot(e) && i === scene.active) {
    scene.ids = scene.ids.includes(k) ? scene.ids.filter((j) => j !== k) : [...scene.ids, k];
    reveal();
    render();
  } else select(i, k);
  focusBoard();
});
on("edit-code", "click", () => openCode(false));
on("edit-part", "click", (e) => openCode(true, e.shiftKey));
function openCode(local, whole = false) {
  if (!canEdit()) return;
  const t = $("editor");
  const span = scene.ids.length === 1 ? codeSpans.find((s) => s.i === scene.active && s.k === active()) : null;
  let part = null,
    visible = rawcode;
  if (local) {
    const i = scene.active,
      k = whole || !span ? -1 : span.k;
    try {
      readDrawing(rawcode);
      const ptr = engine.point_range(i, k, false);
      if (!ptr) return;
      const [start, end] = new Int32Array(engine.memory.buffer, ptr, 2);
      part = { i, k, start };
      visible = rawcode.slice(start, end);
    } catch (err) {
      message(err.message);
      return;
    }
  }
  draft = { old: snapshot(), original: rawcode, view: { ...view }, error: null, part };
  t.value = visible;
  warning = "";
  render();
  t.focus({ preventScroll: true });
  const offset = part?.start || 0;
  t.setSelectionRange(span ? span.from - offset : 0, span ? span.to - offset : part ? visible.length : 0);
  refreshCode();
}
function refreshCode() {
  if (!draft) return;
  const t = $("editor");
  if (draft.text === t.value && draft.start === t.selectionStart && draft.end === t.selectionEnd) return;
  Object.assign(draft, { text: t.value, start: t.selectionStart, end: t.selectionEnd });
  try {
    const full = draft.part ? joinCode(draft.original, t.value, draft.part) : t.value;
    const offset = draft.part?.start || 0;
    const next = readDrawing(full, offset + t.selectionStart, offset + t.selectionEnd);
    if (scene.w !== next.w || scene.h !== next.h) view = identity();
    next.preset = full === draft.original ? JSON.parse(draft.old).preset : -1;
    if (!next.ids.length && scene.active < next.shapes.length) {
      next.active = scene.active;
      next.ids = scene.ids.filter((k) => k < next.shapes[next.active].points.length);
    }
    if (full !== draft.original) next.template = full.trim();
    else next.template = JSON.parse(draft.old).template;
    scene = next;
    reveal();
    draft.error = null;
  } catch (err) {
    draft.error = err.message;
  }
  render();
}
for (const event of ["input", "select", "keyup", "click", "selectionchange"]) on("editor", event, refreshCode);
function closeCode(ok) {
  if (!draft) return;
  if (ok) {
    refreshCode();
    if (draft.error) return;
  }
  const { old, view: previous, original } = draft;
  draft = null;
  if (!ok) {
    restore(old);
    view = previous;
  } else if (original !== code()) save(old);
  render();
  focusBoard();
}
on("editor", "keydown", (e) => {
  if (e.isComposing) return;
  if (e.key === "Escape" || (hot(e) && e.key === "Enter")) {
    e.preventDefault();
    closeCode(e.key === "Enter");
  }
});
on("apply", "click", () => closeCode(true));
on("discard", "click", () => closeCode(false));
for (const id of ["header-load", "load"])
  on(id, "click", () => {
    if (canEdit()) $("file").click();
  });
function decodeFile(text) {
  text = text.replace(/^\ufeff/, "").replace(/\r\n?/g, "\n");
  for (const prefix of [articleHeader, [[LEGACY]]]) {
    if (text.startsWith(prefix)) {
      text = text.slice(prefix.length);
      break;
    }
  }
  text = text.trim();
  if (!text.startsWith("\\drawing(")) throw Error("保存した原稿または直接の \\drawing(...) を選んでください。");
  const imported = readDrawing(text);
  imported.ids = [0];
  imported.template = text;
  return imported;
}
function openDrawing(text) {
  if (!canEdit()) return;
  if (graphEditor.importGraph(text)) return;
  const imported = decodeFile(text);
  graphEditor.show(false);
  edit(() => {
    scene = imported;
    view = identity();
    transforming = false;
  });
  focusBoard();
}
// Use the browser's own clipboard events. Do not take over copying text
// from the code view or pasting into the coordinate and source editors.
document.addEventListener("copy", (e) => {
  if (document.activeElement !== svg || !canEdit() || !valid || !e.clipboardData || !getSelection().isCollapsed)
    return;
  e.clipboardData.setData("text/plain", rawcode);
  e.preventDefault();
});
document.addEventListener("paste", (e) => {
  if (document.activeElement !== svg || !canEdit() || !e.clipboardData) return;
  e.preventDefault();
  try {
    openDrawing(e.clipboardData.getData("text/plain"));
  } catch (err) {
    message(err.message);
  }
});
on("file", "change", async (e) => {
  const file = e.target.files[0];
  e.target.value = "";
  if (!file) return;
  try {
    // Allow space for the embedded library in addition to the drawing.
    if (file.size > maxDrawingBytes + 100_000) throw Error("作図コードが 4 MB 以内の原稿を指定してください。");
    openDrawing(await file.text());
  } catch (err) {
    if (graphActive) graphEditor.message(err.message);
    else message(err.message);
  }
});
on("copy", "click", async () => {
  let ok = false;
  try {
    await navigator.clipboard.writeText(rawcode);
    ok = true;
  } catch {
    const t = document.createElement("textarea");
    t.value = rawcode;
    t.style.cssText = "position:fixed;left:-10000px";
    document.body.append(t);
    t.select();
    try {
      ok = document.execCommand("copy");
    } finally {
      t.remove();
    }
  }
  $("copy").textContent = ok ? "コピーしました" : "手動でコピー";
  if (!ok) {
    const r = document.createRange();
    r.selectNodeContents($("source"));
    const s = getSelection();
    s.removeAllRanges();
    s.addRange(r);
  }
  setTimeout(() => ($("copy").textContent = "コードをコピー"), 1800);
});
function saveFile(name, data, mime) {
  if (!graphActive && (!canEdit() || !valid)) return;
  const a = document.createElement("a"),
    url = URL.createObjectURL(new Blob([data], { type: mime }));
  a.download = name;
  a.href = url;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 3000);
}
on("article", "click", () =>
  saveFile("through.yu", articleHeader + rawcode + "\n", "text/plain;charset=utf-8"),
);
function svgDocument() {
  return (
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ' +
    scene.w +
    " " +
    scene.h +
    '" stroke-linejoin="round" stroke-linecap="round">\n' +
    scene.shapes.map((s, i) => "  <path " + shapeData(s, i) + "/>").join("\n") +
    "\n</svg>\n"
  );
}
on("svg", "click", () => saveFile("through.svg", svgDocument(), "image/svg+xml"));
render();
window.addEventListener("resize", render);
dark.addEventListener("change", render);
