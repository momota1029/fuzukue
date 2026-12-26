// Compare the actual offline editor with its standalone Yulang library.
// Only the test vectors below are compiled. No user manuscript is evaluated.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const yulang = process.argv[2] || "yulang";
const html = fs.readFileSync(process.argv[3] || path.join(root, "target/through.html"), "utf8");
const payload = Buffer.from(html.match(/atob\("([+/a-zA-Z0-9=]+)"\)/)[1], "base64");
const engine = new WebAssembly.Instance(new WebAssembly.Module(payload)).exports;
const library = fs.readFileSync(path.join(root, "../tex-layout/graph.yu"), "utf8").replace(/\r\n/g, "\n");
const header = JSON.parse(html.match(/const graphEditor = [^\n]*\n\s*const header = (".*");/)[1]);
assert.ok(header.includes(library), "HTML was built with a different graph library");

const cases = [
  ["a sin(b x) + c\nx = y² - 2\n(2 cos(t), 2 sin(t))"],
  ["a sin(2π x / b) + c\n1.5 sin(2π x / b) + c\n(a cos(t) + b, a sin(t) + c)\nx = y/(b+1)"],
  ["1/(x-0.013)\ntan(x)\n3000*(x-0.017)\n√x\n1/0\n0^0"],
  ["log(x)\nln(x)\nexp(-x²)+1e-8\nabs(x)^0.75\n--x + x * -0.5", [-1.972, 2.1, -1.13, 2.43], 0, 0],
  ["(0.12 t cos(t), 0.12 t sin(t)) [0,6π]\n(t, t^3) [-1.25,1.25]", [-3, 3, -3, 3], 1, 0],
  ["y=2x\nx=0.0003", [0.00015, 0.00135, -0.003, 0.003]],
  ["y=sin(4*(x-1890))-2", [1889.5, 1891.25, -3.3, -0.7]],
  ["3*(x-9999.996)", [9999.994, 9999.999, -0.01, 0.01]],
  ["y=100\nx=0.5\nx^-3", [-2, 2, -1, 1], 0, 1],
];

function plot(text, code) {
  const bytes = new TextEncoder().encode(text);
  const ptr = engine.reserve(bytes.length);
  new Uint8Array(engine.memory.buffer, ptr, bytes.length).set(bytes);
  const address = engine.plot(code, false);
  const [ok, p, n, column] = new Int32Array(engine.memory.buffer, address, 4);
  assert.ok(ok, "Parse error " + [p, n, column] + " in " + text);
  return new TextDecoder().decode(new Uint8Array(engine.memory.buffer, p, n)).split("\0");
}

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "graph-paths-"));
const file = path.join(tmp, "curves.yu");
let maxError = 0,
  vertices = 0,
  ticks = 0;
const rgb = (s) => (Number(s[0]) << 16) | (Number(s[1]) << 8) | Number(s[2]);
try {
  for (const [text, limits = [-6, 6, -3, 3], axes = 1, grid = 1] of cases) {
    const pens = "2386624 80 12796485 75 1206105 80 8539319 95 13926944 120 2526107 45";
    const settings = [
      "24000 12000 750 340 22000 11000 " + axes + " " + grid + " " + pens,
      "π/2",
      1,
      0,
      ...limits,
      text,
    ];
    const reply = plot(settings.join("\n"), false);
    const [meta, , , , source, paths, labels] = reply;
    assert.deepEqual(plot(source, true), reply, "Reopen " + text);
    const [, , ox, oy, , , , , , font, ink] = meta.split(" ").map(Number);
    fs.writeFileSync(file, library + "\n" + source.slice(1) + ".contents\n");
    const output = execFileSync(yulang, ["--print-roots", file], { encoding: "utf8", maxBuffer: 5000000 });
    const records = JSON.parse(output.replace(/^run roots /, ""))[0]
      .split("\t")
      .map((r) => r.split(" "));
    const inkPaths = records.filter((s) => s[0] === "P");
    const marks = records.filter((s) => s[0] === "T");
    const strokes = paths
      .trim()
      .split("\n")
      .filter((s) => s.includes("M"));
    const captions = labels.trim().split("\n").filter(Boolean);
    assert.equal(marks.length, captions.length, "Tick count in " + text);
    for (const [i, label] of captions.entries()) {
      const [x, y, value] = label.split(" ");
      const r = marks[i];
      assert.equal(r[8], value, "Tick text in " + text);
      assert.equal(rgb(r.slice(4, 7)), ink);
      assert.ok(Math.abs(+r[3] - font) < 1e-7);
      assert.ok(Math.hypot(r[1] - ox - x, r[2] - oy - y) < 1e-6, "Tick position in " + text);
      ticks++;
    }
    assert.equal(inkPaths.length, strokes.length, "Stroke count in " + text);
    for (const [i, stroke] of strokes.entries()) {
      const [color, width] = stroke.split(" ", 2).map(Number);
      const r = inkPaths[i];
      assert.ok(Math.abs(+r[1] - width) < 1e-7);
      assert.equal(rgb(r.slice(2, 5)), color);
      let at = 10;
      for (const [, op, x, y] of stroke.matchAll(/([ML])(-?[\d.]+) (-?[\d.]+)/g)) {
        assert.equal(r[at++], op, "Pen lift in " + text);
        const error = Math.hypot(r[at++] - ox - x, r[at++] - oy - y);
        // The HTML rounds each coordinate to four places in drawing units.
        assert.ok(error < 0.00008, "Vertex distance " + error + " in " + text);
        maxError = Math.max(maxError, error);
        vertices++;
      }
      assert.equal(at, r.length, "Vertex count in " + text);
    }
  }
} finally {
  fs.rmSync(tmp, { recursive: true, force: true });
}
console.log(cases.length, "graphs,", vertices, "vertices,", ticks, "labels, max coordinate distance", maxError);
