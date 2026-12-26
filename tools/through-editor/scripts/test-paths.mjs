// Compare the actual WebAssembly payload with the Yulang library included
// in saved manuscripts. This test needs no renderer, fonts or browser.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const yulang = process.argv[2] || "yulang";
const html = fs.readFileSync(process.argv[3] || path.join(root, "target/through.html"), "utf8");
const library = fs.readFileSync(path.join(root, "../tex-layout/through.yu"), "utf8").replace(/\r\n/g, "\n");
const header = JSON.parse(html.match(/const articleHeader = (".*");/)[1]);
assert.ok(header.includes(library), "HTML was built with a different drawing library");
const bytes = Buffer.from(html.match(/atob\("([+/a-zA-Z0-9=]+)"\)/)[1], "base64");
const engine = new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports;

function* cases() {
  // Include single cuts across the seam, neighbouring corners, no corners
  // and a ring made entirely of straight segments.
  const ring = [
    [2700, 2600],
    [14500, 2910],
    [18500, 8000],
    [13500, 16300],
    [3900, 13910],
    [1800, 6200],
  ];
  for (let mask = 0; mask < 1 << ring.length; mask++) {
    const corners = ring.flatMap((_, k) => (mask & (1 << k) ? [k] : []));
    for (const tension of [0, 17, 99]) yield { points: ring, closed: true, tension, corners };
  }

  // Reproducible irregular input, including exact retracing and tiny spans.
  let seed = 37574;
  function pick(n) {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    return Math.floor((seed * n) / 2 ** 32);
  }
  for (let i = 0; i < 128; i++) {
    const points = Array.from({ length: 3 + pick(8) }, () => [700 + pick(18000), 700 + pick(18000)]);
    if (points.length > 5 && i % 3 === 0) points[3] = points[1];
    if (i % 7 === 0) points[1] = [points[0][0] + 1, points[0][1]];
    const corners = points.flatMap((_, k) => (pick(8) < 2 ? [k] : []));
    yield { points, closed: !!(i % 2), tension: pick(100), corners };
  }
}

function command({ points, closed, tension, corners }) {
  const options = "closed=" + closed + ",tension=" + (tension / 100).toFixed(2) + ",corners=[" + corners + "],";
  return "    draw(through(" + options + "[" + points.map((p) => "pt(" + p + ")") + "]))\n";
}

let maxDistance = 0,
  segments = 0;
function compare(sample, record) {
  const { points, closed, tension, corners } = sample;
  for (const [k, p] of points.entries()) engine.push(...p, corners.includes(k));
  const address = engine.draw(closed, tension);
  const memory = engine.memory.buffer;
  const count = new Float64Array(memory, address, 1)[0];
  assert.equal(count, (points.length + (closed ? 0 : -1)) * 3);
  const cubics = new Float64Array(memory, address + 8, count * 8);
  const words = record.trim().split(/\s+/);
  assert.equal(words[0], "P");
  let j = 10; // pen attributes
  assert.equal(words[j++], "M");
  let first = [Number(words[j++]), Number(words[j++])];
  for (let i = 0; i < count; i++) {
    assert.equal(words[j++], "C");
    const actual = [...first, ...words.slice(j, j + 6).map(Number)];
    j += 6;
    for (let k = 0; k < 8; k += 2) {
      const distance = Math.hypot(cubics[i * 8 + k] - actual[k], cubics[i * 8 + k + 1] - actual[k + 1]);
      maxDistance = Math.max(distance, maxDistance);
      assert.ok(distance < 1e-7, JSON.stringify({ sample, cubic: i, point: k / 2, distance }));
    }
    first = actual.slice(-2);
    segments++;
  }
  if (closed) assert.equal(words[j++], "Z");
  assert.equal(j, words.length);
}

const samples = Array.from(cases());
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "through-paths-"));
try {
  const input = path.join(tmp, "paths.yu");
  const batchSize = 40;
  for (let start = 0; start < samples.length; start += batchSize) {
    const batch = samples.slice(start, start + batchSize);
    const code = library + "\ndrawing(20000,20000,{\n" + batch.map(command).join("") + "}).contents\n";
    fs.writeFileSync(input, code);
    const output = execFileSync(yulang, ["--print-roots", input], { encoding: "utf8", maxBuffer: 8_000_000 });
    const records = JSON.parse(output.replace(/^run roots /, ""))[0].split("\t");
    assert.equal(records.length, batch.length);
    engine.reset_paths();
    batch.forEach((sample, i) => compare(sample, records[i]));
  }
} finally {
  fs.rmSync(tmp, { recursive: true, force: true });
}
console.log(samples.length, "paths,", segments, "cubics, max control-point distance", maxDistance);
