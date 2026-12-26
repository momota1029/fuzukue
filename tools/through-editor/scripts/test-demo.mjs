// Offline smoke tests for the self-contained HTML. Run with Node 20+ and Chromium.
import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";
import assert from "node:assert/strict";
import { fileURLToPath, pathToFileURL } from "node:url";
import { setTimeout as wait } from "node:timers/promises";

const root = fileURLToPath(new URL("../", import.meta.url));
const browser = process.env.CHROME || "chromium";
const folder = fs.mkdtempSync(path.join(os.tmpdir(), "through-chrome-"));
const html = path.resolve(process.argv[2] || path.join(root, "target/through.html"));
const output = path.resolve(process.argv[3] || folder);
fs.mkdirSync(output, { recursive: true });
const instance = spawn(
  browser,
  [
    "--headless",
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-dev-shm-usage",
    "--disable-gpu",
    "--disable-background-networking",
    "--disable-extensions",
    "--disable-sync",
    "--host-resolver-rules=MAP * ~NOTFOUND",
    "--remote-debugging-pipe",
    "--user-data-dir=" + path.join(folder, "profile"),
    "about:blank",
  ],
  { stdio: ["ignore", "ignore", "pipe", "pipe", "pipe"] },
);
const errors = [],
  requests = new Map();
let seq = 0,
  buffer = "",
  sessionId,
  stderr = "";
const exited = new Promise((done) => {
  function quit(msg) {
    if (msg) console.error(msg);
    for (const { reject } of requests.values()) reject(Error(stderr || msg || "Browser exited"));
    requests.clear();
    done();
  }
  instance.once("error", (err) => quit(err.message));
  instance.once("exit", (code, signal) => quit(code === 0 ? "" : "Browser exited with " + (signal || code)));
});
instance.stderr.setEncoding("utf8").on("data", (data) => (stderr = (stderr + data).slice(-1800)));
instance.stdio[4].setEncoding("utf8").on("data", (data) => {
  buffer += data;
  for (let at; (at = buffer.indexOf("\0")) >= 0; ) {
    const msg = JSON.parse(buffer.slice(0, at));
    buffer = buffer.slice(at + 1);
    const req = requests.get(msg.id);
    if (process.env.CDP_DEBUG && msg.error) console.error(msg.error);
    if (req) {
      requests.delete(msg.id);
      if (msg.error) req.reject(Error(JSON.stringify(msg.error)));
      else req.resolve(msg.result);
    } else if (msg.method === "Runtime.exceptionThrown") {
      const err = msg.params.exceptionDetails;
      errors.push(err.exception?.description || err.text);
      console.error(errors.at(-1));
    } else if (msg.method === "Network.requestWillBeSent" && /^https?:/.test(msg.params.request.url)) {
      errors.push("Unexpected remote request");
    }
  }
});
function send(method, params = {}, sid = sessionId) {
  return new Promise((resolve, reject) => {
    if (instance.exitCode != null || instance.signalCode) return reject(Error(stderr || "Browser exited"));
    const id = ++seq;
    if (process.env.CDP_DEBUG) console.error("request", id, method);
    requests.set(id, { resolve, reject });
    instance.stdio[3].write(JSON.stringify({ id, method, params, sessionId: sid || undefined }) + "\0");
  });
}
async function run(expression) {
  const out = await send("Runtime.evaluate", {
    expression,
    returnByValue: true,
    userGesture: true,
    awaitPromise: true,
  });
  if (out.exceptionDetails)
    throw Error(out.exceptionDetails.exception?.description || out.exceptionDetails.text);
  return out.result.value;
}
async function check(expression) {
  assert.equal(await run("Boolean(" + expression + ")"), true, expression);
}
async function eventually(fn, label) {
  for (let n = 0; n < 60; n++) {
    if (await fn()) return;
    await wait(50);
  }
  throw Error("Timed out waiting for " + label);
}
async function size(width, height, dark = false) {
  await send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
  await send("Emulation.setEmulatedMedia", {
    features: [{ name: "prefers-color-scheme", value: dark ? "dark" : "light" }],
  });
  await wait(60);
}
async function screenshot(name) {
  await run("document.fonts.ready.then(()=>true)");
  await wait(70);
  const { data } = await send("Page.captureScreenshot", { format: "png", fromSurface: true });
  fs.writeFileSync(path.join(output, name + ".png"), Buffer.from(data, "base64"));
}
async function mouse(type, [x, y], options = {}) {
  const move = type === "mouseMoved";
  await send("Input.dispatchMouseEvent", {
    type,
    x,
    y,
    button: move ? "none" : "left",
    buttons: type === "mousePressed" ? 1 : 0,
    clickCount: move ? 0 : 1,
    ...options,
  });
}
async function click(p, modifiers = 0, clickCount = 1) {
  await mouse("mouseMoved", p, { modifiers });
  await mouse("mousePressed", p, { modifiers, clickCount });
  await mouse("mouseReleased", p, { modifiers, clickCount });
}
async function drag(a, b, modifiers = 0, button = "left") {
  const buttons = button === "middle" ? 4 : 1;
  await mouse("mouseMoved", a);
  await mouse("mousePressed", a, { modifiers, button, buttons });
  for (let i = 1; i <= 6; i++)
    await mouse(
      "mouseMoved",
      a.map((v, d) => v + ((b[d] - v) * i) / 6),
      { modifiers, button, buttons },
    );
  await mouse("mouseReleased", b, { modifiers, button });
}
async function key(key, modifiers = 0, code = key) {
  await send("Input.dispatchKeyEvent", { type: "rawKeyDown", key, code, modifiers });
  await send("Input.dispatchKeyEvent", { type: "keyUp", key, code, modifiers });
}
async function contact(type, ...ps) {
  await send("Input.dispatchTouchEvent", {
    type,
    touchPoints: ps.map(([x, y], id) => ({ x, y, id, radiusX: 4, radiusY: 4 })),
  });
}
async function element(id) {
  return run(
    "(()=>{ const el=$(" +
      JSON.stringify(id) +
      ');el.scrollIntoView({block:"nearest"});const r=el.getBoundingClientRect();return [r.left+r.width/2,r.top+r.height/2] })()',
  );
}
async function press(id) {
  await check('!$("' + id + '").disabled&&!$("' + id + '").hidden');
  await click(await element(id));
}
async function xy(x, y) {
  return run(
    "(()=>{ const p=new DOMPoint(" +
      x +
      "," +
      y +
      ").matrixTransform(svg.getScreenCTM());return [p.x,p.y] })()",
  );
}
async function knot(k, i) {
  const p = await run("scene.shapes[" + (i ?? "scene.active") + "].points[" + k + "]");
  return xy(p[0], p[1]);
}
async function plotPoint(x, y) {
  const u = 10000 + (x * 4000) / 3,
    v = 5000 - (y * 4000) / 3;
  return run(
    "(()=>{const p=new DOMPoint(" +
      u +
      "," +
      v +
      ').matrixTransform($("graph-board").getScreenCTM());return [p.x,p.y]})()',
  );
}
async function savePlot(name, code, colors) {
  await press("graph-article");
  await press("graph-svg");
  for (const ext of ["yu", "svg"]) {
    const file = path.join(folder, "graph." + ext);
    await eventually(() => fs.existsSync(file), name + " download");
    const text = fs.readFileSync(file, "utf8");
    if (ext === "yu") {
      assert(text.endsWith(code + "\n"));
      await run("openDrawing(" + JSON.stringify(text) + ")");
      assert.equal(await run('$("graph-source").textContent'), code);
    } else {
      assert(colors.every((color) => text.includes(color)));
      assert(!/graph-grip|graph-marker|graph-pull|stroke-dasharray/.test(text));
    }
    if (output !== folder) fs.copyFileSync(file, path.join(output, "browser-" + name + "." + ext));
    fs.unlinkSync(file);
  }
}
async function directManipulation(change) {
  const source = () => run('$("graph-source").textContent');
  const first = await source();
  const crest = await plotPoint(Math.PI / 2, 1.5);
  const higher = await plotPoint(Math.PI / 2, 2.5);
  await press("ga-pull");
  await mouse("mouseMoved", crest);
  await check('$("graph-grip") && $("graph-pull-value").textContent==="a = 1.5"');
  await mouse("mousePressed", crest);
  await mouse("mouseMoved", higher, { button: "left", buttons: 1, modifiers: 8 });
  await check('+$("ga").value===2.5 && +$("gx0").value===-6 && $("eq-0").value==="y = a sin(b x) + c"');
  await check('$("graph-pull-value").textContent==="a 1.5 → 2.5"');
  await screenshot("browser-pull-wave");
  await mouse("mouseReleased", higher, { modifiers: 8 });
  assert.equal(await source(), first.replace("my a = 1.5", "my a = 2.5"));
  await press("graph-undo");
  assert.equal(await source(), first);
  await mouse("mousePressed", crest);
  await mouse("mouseMoved", higher, { button: "left", buttons: 1 });
  await key("Escape");
  await mouse("mouseReleased", higher);
  assert.equal(await source(), first);
  await check('!$("graph-redo").disabled && $("ga-pull").classList.contains("on")');
  // A return to the original point must restore the exact text, including
  // spaces, and must not add an undo operation for the intermediate value.
  await change("ga", "π / 2");
  const exact = await plotPoint(Math.PI / 2, Math.PI / 2);
  await mouse("mousePressed", exact);
  await mouse("mouseMoved", higher, { button: "left", buttons: 1 });
  await check('$("ga").value!=="π / 2"');
  await mouse("mouseMoved", exact, { button: "left", buttons: 1 });
  await mouse("mouseReleased", exact);
  await check('$("ga").value==="π / 2"');
  await press("graph-compare");
  await check('$("eq-1").value==="y = (π / 2) sin(b x) + c"');
  await press("graph-undo");
  await press("graph-undo");
  assert.equal(await source(), first);
  await press("gb-pull");
  await drag(crest, await plotPoint(Math.PI, 1.5), 8);
  assert.equal(await source(), first.replace("my b = 1.0", "my b = 0.5"));
  await press("graph-undo");
  await key("Escape");
  await check('!$("gb-pull").classList.contains("on")');
  await change("eq-0", "y = ２x + 1");
  const initial = await source();
  const painted = await run('$("graph-board").firstElementChild.outerHTML');
  await run('$("eq-0").setSelectionRange(4,5)');
  await press("graph-bind");
  await check(
    '$("eq-0").value==="y = a x + 1" && $("ga").value==="2" && $("ga-pull").getAttribute("aria-pressed")==="true"',
  );
  assert.equal(await run('$("graph-board").firstElementChild.outerHTML'), painted);
  await screenshot("browser-pull-bound");
  await drag(await plotPoint(-1, -1), await plotPoint(-1, -2), 8);
  await check('$("ga").value==="3"');
  const fixed = await run('$("graph-board").firstElementChild.outerHTML');
  await press("graph-fix");
  await check('$("eq-0").value==="y = 3 x + 1" && $("graph-fix").hidden');
  assert.equal(await run('$("graph-board").firstElementChild.outerHTML'), fixed);
  await press("graph-undo");
  await check('$("eq-0").value==="y = a x + 1" && $("ga").value==="3"');
  await press("graph-undo");
  await check('$("ga").value==="2"');
  await press("graph-undo");
  assert.equal(await source(), initial);
  await check('$("eq-0").value==="y = ２x + 1"');
  await press("graph-undo");
  assert.equal(await source(), first);
  await check('!$("ga-pull").classList.contains("on")');
  await change("eq-0", "y = x − ２.５");
  await run('$("eq-0").setSelectionRange(6,11)');
  await press("graph-bind");
  await check('$("eq-0").value==="y = x − a" && $("ga").value==="2.5"');
  await press("graph-undo");
  await press("graph-undo");
  assert.equal(await source(), first);
  await change("eq-0", "y = a sin(2π x/b) + c");
  await change("gb", "4");
  await press("gb-pull");
  await drag(await plotPoint(1, 1.5), await plotPoint(2, 1.5), 8);
  await check('Math.abs(+$("gb").value-8) < 0.11');
  await press("graph-undo");
  await press("graph-undo");
  await press("graph-undo");
  assert.equal(await source(), first);
  console.log("direct drag, period, Shift, cancellation, binding and fixing a constant OK");
  // Add a fixed reference, then pull the selected wave even though
  // it initially lies under the other stroke.
  await press("ga-pull");
  await press("graph-compare");
  await check('$("eq-0").value==="y = a sin(b x) + c" && $("eq-1").value==="y = 1.5 sin(b x) + c"');
  await check('$("eq-0").parentElement.classList.contains("current") && $("ga-pull").classList.contains("on")');
  await press("graph-compare");
  await check('!$("eq-2") && $("graph-alert").textContent.includes("同じ比較線")');
  await press("graph-undo");
  assert.equal(await source(), first);
  await press("graph-redo");
  await check('!$("eq-2") && $("eq-1").value==="y = 1.5 sin(b x) + c"');
  await drag(crest, higher, 8);
  const comparison = await source();
  await check('+$("ga").value===2.5 && $("eq-0").parentElement.classList.contains("current")');
  assert(comparison.includes("my a = 2.5") && comparison.includes("1.5 * plot_sin"));
  await mouse("mouseMoved", higher);
  await screenshot("browser-pull-compare");
  await savePlot("compare", comparison, ["#246ac0", "#c34245"]);
  console.log("coincident waves, fixed reference curve, save and reopen OK");

  // Move the center first, then pull a point along a diagonal radius.
  await run("openDrawing(" + JSON.stringify(first) + ")");
  await run('document.querySelectorAll("#graph-presets button")[3].click()');
  await press("gb-pull");
  await drag(await plotPoint(1, 1.5), await plotPoint(0, 1.5), 8);
  await check('+$("gb").value===0');
  await press("ga-pull");
  const u = 1.5 * Math.SQRT1_2;
  const v = Math.SQRT2;
  await drag(await plotPoint(u, u), await plotPoint(v, v), 8);
  await check('+$("ga").value===2 && +$("gb").value===0 && +$("gc").value===0');
  await mouse("mouseMoved", await plotPoint(v, v));
  await screenshot("browser-pull-circle");
  await press("gc-pull");
  await drag(await plotPoint(2, 0), await plotPoint(2, -0.5), 8);
  await check('+$("gc").value===-0.5');
  await press("graph-undo");
  await check('+$("ga").value===2 && +$("gb").value===0 && +$("gc").value===0');
  await savePlot("circle", await source(), ["#246ac0"]);
  console.log("parametric circle, diagonal radius and center, save and reopen OK");
  // Restore the first graph without assuming how many whole-file
  // reloads the editor coalesces.
  await run("openDrawing(" + JSON.stringify(first) + ")");
  await check('$("eq-0").value==="y = a*sin(b*x) + c"');
  await change("eq-0", "y = a sin(b x) + c");
  assert.equal(await source(), first);
  await run('$("graph-board").focus()');
}
async function touchGraph() {
  await size(390, 844, true);
  await run("scrollTo(0,0);true");
  await send("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 2 });
  await check('$("ga-quick").getBoundingClientRect().height>=36');
  const before = await plotPoint(Math.PI / 2, 1.5);
  for (const id of ["gc", "gb", "ga"]) {
    await contact("touchStart", await element(id + "-quick"));
    await contact("touchEnd");
    await eventually(() => run('$("' + id + '-pull").getAttribute("aria-pressed")==="true"'), "tap " + id);
  }
  await check('$("ga-pull").getAttribute("aria-pressed")==="true" && !$("gb-quick").classList.contains("on")');
  await element("graph-board");
  const a = await plotPoint(Math.PI / 2, 1.5),
    b = await plotPoint(Math.PI / 2, 2.55);
  assert.deepEqual(a, before);
  await contact("touchStart", a);
  await contact("touchMove", b);
  await check('Math.abs(+$("ga").value-2.55)<0.06 && +$("gx0").value===-6');
  await check('$("graph-pull-value").textContent.startsWith("a 1.5 → ")');
  await check(
    '$("graph-pull-value").getBoundingClientRect().bottom <= $("graph-board").getBoundingClientRect().top',
  );
  assert.deepEqual(await plotPoint(Math.PI / 2, 1.5), a);
  await screenshot("browser-pull-touch");
  // The compositor can acknowledge a touch dispatch before the main
  // thread delivers pointercancel to the captured board.
  await contact("touchCancel");
  await eventually(() => run('!$("graph-board").classList.contains("moving")'), "touch cancellation");
  await check('$("ga").value==="1.5" && !$("graph-grip")');
  await contact("touchStart", a);
  await contact("touchMove", b);
  await contact("touchEnd");
  await eventually(() => run('!$("graph-board").classList.contains("moving")'), "touch release");
  await check('Math.abs(+$("ga").value-2.55)<0.06 && +$("gx0").value===-6');
  await press("graph-undo");
  await check('$("ga").value==="1.5"');
  await element("graph-board");
  assert.deepEqual(await plotPoint(Math.PI / 2, 1.5), a);
  await contact("touchStart", a);
  await contact("touchMove", b);
  const left = await plotPoint(-2, 0);
  await contact("touchStart", b, left);
  await contact("touchMove", [b[0] + 28, b[1]], [left[0] - 28, left[1]]);
  await contact("touchEnd");
  await eventually(() => run('!$("graph-board").classList.contains("moving")'), "pinch release");
  await check('$("ga").value==="1.5" && +$("gx1").value - +$("gx0").value <11');
  await send("Emulation.setTouchEmulationEnabled", { enabled: false });
  await press("graph-undo");
  await press("ga-quick");
  await check('!$("ga-pull").classList.contains("on") && $("graph-pull-value").hidden');
  await size(1440, 1000);
  await check('$("ga-quick").getBoundingClientRect().height===0');
  await run('scrollTo(0,0);$("graph-board").focus();true');
  await check('+$("gx0").value===-6 && +$("gx1").value===6');
  console.log("direct touch, cancellation and transition from a pull to a pinch OK");
}
const watchdog = setTimeout(() => instance.kill("SIGKILL"), 180000);
try {
  const { targetId } = await send("Target.createTarget", { url: "about:blank" });
  ({ sessionId } = await send("Target.attachToTarget", { targetId, flatten: true }));
  for (const feature of ["Page", "Runtime", "Network"]) await send(feature + ".enable");
  await send("Browser.setDownloadBehavior", { behavior: "allow", downloadPath: folder }, null);
  await size(1440, 1000);
  const url = pathToFileURL(html).href;
  await send("Page.navigate", { url });
  await eventually(() => run("document.readyState==='complete'&&location.protocol==='file:'"), "HTML");
  await check('graphActive === (document.documentElement.dataset.start === "graph")');
  if (await run("graphActive")) {
    await check('!$("graph-panel").hidden && $("graph-source").textContent.includes("plot_sin")');
    await screenshot("browser-open");
    await press("mode-curves");
  }
  await check("typeof scene==='object'&&typeof engine==='object'&&valid&&currentPaths[0].length===15");
  await screenshot("browser-start");
  const startCode = await run("rawcode");
  const change = async (id, text) => {
    await run('$("' + id + '").focus();$("' + id + '").select()');
    await send("Input.insertText", { text });
  };
  await press("mode-graph");
  await check('graphActive&&!$("graph-panel").hidden&&$("graph-source").textContent.includes("plot_sin")');
  await screenshot("browser-graph-start");
  await directManipulation(change);
  await touchGraph();
  await change("eq-0", "y = 100");
  await check('$("graph-svg").disabled && !$("graph-fit").disabled');
  await press("graph-fit");
  await check('+$("gy0").value === 99 && +$("gy1").value === 101 && !$("graph-svg").disabled');
  await press("graph-equal");
  await check('+$("gy0").value === 97 && +$("gy1").value === 103');
  for (let i = 0; i < 3; i++) await press("graph-undo");
  await check('$("eq-0").value==="y = a sin(b x) + c" && $("gy0").value==="-3"');
  await change("ga", "π / 2");
  await press("graph-add");
  await send("Input.insertText", { text: "x = y² - 2" });
  await press("graph-add");
  await send("Input.insertText", { text: "(2 cos(t), 2 sin(t))" });
  const graph = await run('$("graph-source").textContent');
  assert(
    graph.includes("my a = 1.5707963267948966") &&
      graph.includes("plot_xy(") &&
      graph.includes("plot_pow(y, 2.0)"),
    graph,
  );
  const center = await element("graph-board");
  await mouse("mouseMoved", [center[0] + 116, center[1] + 12]);
  await check(
    '$("graph-marker").getAttribute("display")==="block" && $("graph-readout").textContent.includes("式 3")',
  );
  await screenshot("browser-graph");
  await press("graph-crossings");
  await mouse("mouseMoved", center);
  await check(
    'document.querySelectorAll(".graph-intersection").length >= 6 && $("graph-readout").textContent.startsWith("交点")',
  );
  await screenshot("browser-graph-crossings");
  await press("graph-crossings");
  assert.equal(await run('$("graph-source").textContent'), graph);
  await click(center);
  await check('document.activeElement.id==="eq-0" && $("eq-0").selectionStart===0');
  await run('document.querySelectorAll("#math-keys button")[1].click()');
  await check('$("eq-0").value==="y = (a sin(b x) + c)²" && !$("graph-svg").disabled');
  await press("graph-undo");
  assert.equal(await run('$("graph-source").textContent'), graph);
  const paint = await run('$("graph-board").firstElementChild.outerHTML');
  await change("eq-2", "(x,1");
  await check(
    '$("graph-svg").disabled&&$("graph-article").disabled&&$("graph-alert").textContent.startsWith("3 行")',
  );
  assert.equal(await run('$("graph-board").firstElementChild.outerHTML'), paint);
  await check('$("graph-row-code").disabled && $("graph-edit").disabled');
  await key("e", 2);
  await check('$("graph-editor").hidden && $("eq-2").value==="(x,1"');
  await screenshot("browser-graph-repair");
  await change("ga", "2.5");
  assert.notEqual(await run('$("graph-board").firstElementChild.outerHTML'), paint);
  await check('$("graph-svg").disabled && $("eq-2").value==="(x,1" && $("graph-copy").disabled');
  assert.equal(await run('$("graph-source").textContent'), graph);
  await change("ga", "π / 2");
  assert.equal(await run('$("graph-board").firstElementChild.outerHTML'), paint);
  await change("eq-2", "(2 cos(t), 2 sin(t))");
  await change("gx1", "-7");
  await check('$("graph-svg").disabled && $("graph-alert").textContent.length>0');
  await drag(center, [center[0] + 70, center[1] + 20]);
  await check('$("gx1").value==="-7"');
  await change("gx1", "6");
  await check('!$("graph-svg").disabled');
  await drag(center, [center[0] + 59, center[1] - 31]);
  await check('+$("gx0").value < -6 && +$("gy0").value < -3');
  await press("graph-undo");
  assert.equal(await run('$("graph-source").textContent'), graph);
  await mouse("mouseWheel", center, { deltaY: -120, deltaX: 0 });
  await eventually(() => run('+$("gx0").value > -6'), "plot zoom");
  await press("graph-reset");
  assert.equal(await run('$("graph-source").textContent'), graph);
  await press("eq-1");
  await press("graph-row-code");
  const line = await run('$("graph-editor").value');
  assert(line.startsWith("plot_x(") && !line.includes("plot_y("), line);
  await screenshot("browser-graph-code");
  await change("graph-editor", line + "\n" + line);
  await check('$("graph-apply").disabled && $("mode-curves").disabled');
  await change("graph-editor", line.replace(" - 2.0", "  - 1.25"));
  await key("Enter", 2);
  await check('$("eq-1").value==="x = y^2 - 1.25" && $("eq-2").value==="(2 cos(t), 2 sin(t))"');
  const revised = graph.replace(" - 2.0", "  - 1.25");
  assert.equal(await run('$("graph-source").textContent'), revised);
  await change("gc", "1");
  assert.equal(await run('$("graph-source").textContent'), revised.replace("my c = 0.0", "my c = 1.0"));
  await press("graph-undo");
  await press("graph-edit");
  await click(await element("graph-board"));
  await check(
    '(()=>{const e=$("graph-editor");return e.value.slice(e.selectionStart,e.selectionEnd).startsWith("plot_y(")})()',
  );
  await change("graph-editor", revised.replace("plot_sin(", "unknown("));
  await check('$("graph-apply").disabled');
  await key("Escape");
  assert.equal(await run('$("graph-source").textContent'), revised);
  await press("graph-article");
  await press("graph-svg");
  const article = path.join(folder, "graph.yu"),
    graphSvg = path.join(folder, "graph.svg");
  await eventually(() => fs.existsSync(article) && fs.existsSync(graphSvg), "graph downloads");
  assert(fs.readFileSync(article, "utf8").endsWith(revised + "\n"));
  const drawing = fs.readFileSync(graphSvg, "utf8");
  assert(
    drawing.includes("<text ") &&
      drawing.includes("#246ac0") &&
      !/NaN|Infinity|transparent|graph-marker|graph-intersection/.test(drawing),
  );
  if (output !== folder) {
    fs.copyFileSync(article, path.join(output, "browser-graph.yu"));
    fs.copyFileSync(graphSvg, path.join(output, "browser-graph.svg"));
  }
  await press("mode-curves");
  assert.equal(await run("rawcode"), startCode);
  await press("mode-graph");
  assert.equal(await run('$("graph-source").textContent'), revised);
  await change("eq-0", "1/(x - 0.013)");
  await check('($("graph-board").querySelector("[data-index]").getAttribute("d").match(/M/g)||[]).length===2');
  await run("openDrawing(" + JSON.stringify(fs.readFileSync(article, "utf8")) + ")");
  assert.equal(await run('$("graph-source").textContent'), revised);
  for (const width of [320, 390, 560, 800, 850, 1000, 1120]) {
    await size(width, 880, true);
    await run("scrollTo(0,0);true");
    await check(
      'document.documentElement.scrollWidth<=innerWidth && $("graph-board").classList.contains("night")',
    );
    if (width === 390) await screenshot("browser-graph-mobile");
  }
  await size(1440, 1000, true);
  await run("scrollTo(0,0);true");
  await screenshot("browser-graph-dark");
  await press("mode-curves");
  await size(1440, 1000);
  await run("scrollTo(0,0);true");
  assert.equal(await run("rawcode"), startCode);
  console.log(
    "equations, local code, parameters, pan, zoom, recovery, reload, SVG, accessibility and phone widths OK",
  );
  await press("preset-3");
  await check("current().closed&&current().points[3][2]&&valid");
  await screenshot("browser-leaf");
  await size(390, 844, true);
  await screenshot("browser-mobile");
  await check(
    'svg.classList.contains("night")&&$("curves").firstElementChild.getAttribute("stroke")===hex(invert(0x096955))',
  );
  const day = await run("svgDocument()");
  await press("original");
  await check(
    '!svg.classList.contains("night")&&$("curves").firstElementChild.getAttribute("stroke")==="#096955"',
  );
  assert.equal(await run("svgDocument()"), day);
  await press("original");
  await size(1440, 1000);
  await check("document.body.scrollWidth<=innerWidth");
  await check("readDrawing(rawcode).shapes[0].points[3][2]===1");
  const initial = await run("rawcode");
  await press("article");
  await press("svg");
  const saved = path.join(folder, "through.yu"),
    vector = path.join(folder, "through.svg");
  await eventually(() => fs.existsSync(saved) && fs.existsSync(vector), "downloads");
  assert.equal(fs.readFileSync(saved, "utf8"), await run('articleHeader+rawcode+"\\n"'));
  assert.equal(fs.readFileSync(vector, "utf8"), await run("svgDocument()"));
  if (process.argv[3]) {
    fs.copyFileSync(saved, path.join(output, "browser-leaf.yu"));
    fs.copyFileSync(vector, path.join(output, "browser-leaf.svg"));
  }
  await check('!svgDocument().includes("knob")&&!svgDocument().includes("grid")');
  await press("corner");
  await check("!points()[3][2]&&rawcode.includes('corners=[0]')");
  await key("z", 2, "KeyZ");
  await check("points()[3][2]");
  await key("y", 2, "KeyY");
  await check("!points()[3][2]");
  await key("c", 0, "KeyC");
  await check("points()[3][2]");
  await press("reverse");
  await check("active()===3&&points()[3][2]&&points()[6][2]");
  await press("reshape");
  await check("!current().closed&&active()===0&&points()[0][0]===17600&&current().fill==null");
  await press("undo");
  await press("undo");
  assert.equal(await run("rawcode"), initial);
  await press("edit-part");
  await check('$("editor").value==="pt(17600, 1600)" && draft.part.i===0 && draft.part.k===3');
  await send("Input.insertText", { text: "pt(16400,2200), pt(16300,2200)" });
  await check("draft.error&&$('apply').disabled&&points()[3][0]===17600");
  await run('$("editor").select()');
  await send("Input.insertText", { text: "pt(16400, 2200)" });
  await check("!draft.error&&points()[3][0]===16400");
  await screenshot("browser-edit-point");
  await key("Enter", 2);
  assert.equal(await run("rawcode"), initial.replace("pt(17600, 1600)", "pt(16400, 2200)"));
  await press("undo");
  await run("openCode(true,true)");
  await check(
    'draft.part.k===-1 && $("editor").value.includes("through(") && !$("editor").value.includes("drawing(")',
  );
  await run('$("editor").select()');
  await send("Input.insertText", { text: "draw(through([pt(400,400),pt(1500,800)]))" });
  await check("!draft.error&&points().length===2");
  await key("Escape");
  assert.equal(await run("rawcode"), initial);
  await press("edit-code");
  await check(
    '$("editor").value.substring($("editor").selectionStart,$("editor").selectionEnd)==="pt(17600, 1600)"',
  );
  await send("Input.insertText", { text: "pt(16400, 2200)" });
  await check("!draft.error&&points()[3][0]===16400&&active()===3");
  await send("Input.insertText", { text: ")" });
  await check("draft.error&&$('apply').disabled&&points()[3][0]===16400&&!$('diagnostic').hidden");
  await screenshot("browser-repair");
  await run('$("editor").setSelectionRange($("editor").selectionStart-1,$("editor").selectionStart)');
  await send("Input.insertText", { text: " " });
  await check("!draft.error&&points()[3][0]===16400");
  await run(
    '(()=>{const el=$("editor"),n=el.value.indexOf("9400");el.setSelectionRange(n,n+4);el.dispatchEvent(new Event("select"))})()',
  );
  await check("active()===2");
  await press("apply");
  await check("!draft&&active()===2&&points()[3][0]===16400");
  await press("undo");
  assert.equal(await run("rawcode"), initial);
  await press("edit-code");
  await send("Input.insertText", { text: "pointOf(2)" });
  await check("draft.error");
  await press("discard");
  assert.equal(await run("rawcode"), initial);
  await press("preset-0");
  let {
    root: { nodeId },
  } = await send("DOM.getDocument");
  const input = await send("DOM.querySelector", { nodeId, selector: "#file" });
  await send("DOM.setFileInputFiles", { nodeId: input.nodeId, files: [saved] });
  await eventually(() => run("scene.preset===-1"), "file load");
  assert.equal(await run("rawcode"), initial);
  const legacy =
    fs.readFileSync(path.join(root, "demo/legacy-prefix.txt"), "utf8").replace(/\r\n/g, "\n").trimEnd() +
    "\n\n";
  await press("preset-0");
  await check("decodeFile(" + JSON.stringify(legacy) + "+rawcode).shapes[0].points.length===6");
  await check(
    'decodeFile("\\ufeff"+(articleHeader+rawcode).replaceAll("\\n","\\r\\n")).shapes[0].points.length===6',
  );
  await check(
    '["hello",rawcode+"\\nunknown()",rawcode.replace("3050","bad"),rawcode.replace("through([","through(corners=[99], [")].every(s=>{try{decodeFile(s);return false}catch{return true}})',
  );
  console.log("files, corners, point-to-code mapping and recovery OK");
  for (let i = 0; i < 8; i++) {
    await press("preset-" + i);
    await check("valid&&JSON.stringify(readDrawing(rawcode).shapes[0].points)===JSON.stringify(points())");
  }
  await press("preset-0");
  await click(await knot(1));
  await click(await knot(3), 2);
  await check("scene.ids.join()==='1,3'");
  await key("ArrowRight", 1);
  await check("points()[1][0]===3801&&points()[3][0]===10401");
  await press("align-y");
  await check("points()[1][1]===1800");
  await press("undo");
  await press("undo");
  await press("x");
  await send("Input.insertText", { text: "１０５００" });
  await key("Enter");
  await check("points()[1][0]===3900&&points()[3][0]===10500");
  await press("undo");
  await drag(await knot(1), await xy(4900, 3350), 8);
  await check("points()[1][1]===3050&&points()[1][0]>4850&&points()[3][0]-points()[1][0]===6600");
  await press("undo");
  await drag(await xy(2500, 800), await xy(11200, 4250));
  await check("scene.ids.join()==='1,3'");
  await press("showcomb");
  await check('$("comb").getAttribute("d").length>100');
  await screenshot("browser-group");
  await press("showcomb");
  await press("remove");
  await check("points().length===4");
  await press("undo");
  await key("a", 2, "KeyA");
  await key("Delete");
  await check("points().length===6&&warning.length>0");
  await key("Escape");
  await check("!scene.ids.length");
  await press("snap");
  await drag(await knot(3), await xy(11100, 2400));
  await check("points()[3][0]===11000&&points()[3][1]===2500");
  await drag(await knot(3), await xy(11330, 2270), 1);
  await check("Math.abs(points()[3][0]-11330)<30&&Math.abs(points()[3][1]-2270)<30");
  await press("snap");
  await press("reset");
  const p = await run("at(currentPaths[0][7],.5)");
  const near = await xy(...p);
  await click(near);
  await click(near, 0, 2);
  await check("points().length===7&&active()===3");
  assert.ok((await run("dist(points()[3]," + JSON.stringify(p) + ")")) < 40);
  await click(await knot(3), 8);
  await check("points().length===6");
  console.log("drag, snap, selection, insert/delete, alignment, numeric fields OK");
  await press("preset-0");
  const original = await run("rawcode");
  await click(await knot(2));
  await press("corner");
  await press("reshape");
  await check("scene.shapes.length===2&&points()[0][2]&&scene.shapes[0].points.at(-1)[2]");
  await press("reshape");
  await check("pending.front&&joinTargets().length===2");
  await click(await knot(2, 0), 2);
  await check("!pending&&scene.shapes.length===1&&points().length===6&&active()===2&&points()[2][2]");
  await press("undo");
  await check("scene.shapes.length===2");
  await press("redo");
  await check("scene.shapes.length===1");
  await press("corner");
  assert.equal(await run("rawcode"), original);
  await click(await knot(0));
  await key("Enter");
  await click(await xy(730, 9200));
  await key("Backspace");
  await check("pending&&points().length===6");
  await key("y", 2, "KeyY");
  await check("points().length===7");
  await key("Escape");
  assert.equal(await run("rawcode"), original);
  await press("new");
  await press("snap");
  for (const p of [
    [2200, 2200],
    [3500, 7300],
    [8300, 5500],
  ])
    await click(await xy(...p));
  await check("pending&&points().length===3");
  await click(await knot(0));
  await check("!pending&&scene.active===1&&current().closed&&valid");
  await press("fill");
  await press("color-2");
  await check("current().fill!==null&&current().color===0x824cb7");
  await press("undo");
  await press("undo");
  await press("undo");
  assert.equal(await run("rawcode"), original);
  await press("snap");
  const handle = await element("tension");
  const n = await run("undo.length");
  await drag([handle[0] - 110, handle[1]], [handle[0] + 35, handle[1]]);
  await check("current().tension>=50&&current().tension<90");
  assert.equal(await run("undo.length"), n + 1);
  await press("undo");
  assert.equal(await run("rawcode"), original);
  await press("duplicate");
  await check("scene.shapes.length===2");
  await press("delete-line");
  assert.equal(await run("rawcode"), original);
  const [x, y] = await xy(9200, 4000);
  await send("Input.dispatchMouseEvent", { type: "mouseWheel", x, y, deltaY: -220, deltaX: 0 });
  await eventually(() => run("view.zoom>1.4"), "wheel zoom");
  const pos = await xy(9200, 4000);
  assert.ok(Math.hypot(pos[0] - x, pos[1] - y) < 1);
  const origin = await run("view.x");
  await drag(pos, [pos[0] - 65, pos[1] + 60], 0, "middle");
  assert.ok((await run("view.x")) > origin);
  await press("fit");
  await check("view.zoom===1");
  assert.equal(await run("rawcode"), original);
  console.log("split, join, placement, history, slider, anchored zoom and pan OK");
  await press("preset-3");
  await size(390, 844, true);
  await run("scrollTo(0,0);true");
  await check("document.documentElement.scrollWidth<=innerWidth");
  await send("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 2 });
  const start = await knot(3),
    end = await xy(16000, 2200);
  await contact("touchStart", start);
  await contact("touchMove", end);
  await contact("touchEnd");
  await check("Math.abs(points()[3][0]-16000)<100&&active()===3");
  await press("undo");
  const left = await xy(7500, 5500),
    right = await xy(12500, 5500);
  await contact("touchStart", left, right);
  await contact("touchMove", [left[0] - 30, left[1]], [right[0] + 30, right[1]]);
  await contact("touchEnd");
  await check("view.zoom>1.4&&!pinch&&!drag&&!touches.size");
  assert.equal(await run("rawcode"), initial);
  await press("fit");
  await send("Emulation.setTouchEmulationEnabled", { enabled: false });
  for (const width of [320, 390, 600, 895, 950, 1140, 1440]) {
    await size(width, 960);
    await check("document.documentElement.scrollWidth<=innerWidth");
    await check(
      'Array.from(document.querySelectorAll("main button,main input,main select")).every(el=>el.getBoundingClientRect().right<=innerWidth)',
    );
  }
  console.log("touch drag, pinch and responsive layout OK");
  await size(1440, 1060);
  await run("scrollTo(0,0);true");
  await press("preset-0");
  const beforePull = await run("rawcode");
  const between = await run("at(currentPaths[0][7],.5)");
  const pos2 = await xy(...between);
  await click(pos2);
  await drag(pos2, [pos2[0], pos2[1] + 68]);
  await check("points().length===7&&active()===3&&points()[3][1]>5700");
  await press("undo");
  assert.equal(await run("rawcode"), beforePull);
  await press("edit-code");
  await click(await knot(4));
  await check(
    'active()===4&&$("editor").value.slice($("editor").selectionStart,$("editor").selectionEnd)==="pt(14100, 7800)"',
  );
  const hand = beforePull.replaceAll(", pt(", ",\n       pt(");
  await run(
    '(()=>{const t=$("editor");t.value=' + JSON.stringify(hand) + ';t.dispatchEvent(new Event("input"))})()',
  );
  await press("apply");
  assert.equal(await run("rawcode"), hand);
  await click(await knot(4));
  await key("ArrowRight", 1);
  assert.equal(await run("rawcode"), hand.replace("14100", "14101"));
  await press("undo");
  await press("undo");
  assert.equal(await run("rawcode"), beforePull);
  await click(await knot(2));
  await click(await knot(3), 2);
  await press("transform");
  await check("transforming&&scene.ids.join()==='2,3'&&!$('transform-controls').hidden");
  const group = await run("points()");
  await press("flip-x");
  await check("points()[2][0]===10400&&points()[3][0]===6900");
  await press("flip-x");
  await press("turn-right");
  await check("points()[2][0]===5900&&points()[2][1]===2800&&!warning");
  for (let i = 1; i < 4; i++) await press("turn-right");
  assert.deepEqual(await run("points()"), group);
  const [a, b, h, j, cx, cy, tip] = await run("transformData()");
  const centerPx = await xy((a + h) / 2, (b + j) / 2);
  const turn = await xy(cx, tip);
  assert.ok(cy > tip);
  await mouse("mouseMoved", turn);
  await mouse("mousePressed", turn);
  await mouse("mouseMoved", [centerPx[0] + 70, centerPx[1] - 70], { modifiers: 8, button: "left", buttons: 1 });
  await check('drag.type==="transform"&&drag.angle===45');
  await screenshot("browser-transform");
  await mouse("mouseReleased", [centerPx[0] + 70, centerPx[1] - 70], { modifiers: 8 });
  await check("points()[2][0]!==6900&&points()[3][0]!==10400");
  await press("undo");
  assert.deepEqual(await run("points()"), group);
  await drag(await xy(a, b), await xy(a + 1280, b + 480));
  await check("Math.abs(points()[2][0]-8180)<35&&Math.abs(points()[3][1]-2280)<35&&points()[1][1]===3050");
  await key("Escape");
  await check("!transforming");
  await press("undo");
  assert.deepEqual(await run("points()"), group);
  console.log("pull, code preview, whitespace, transform, quarter turns and resize OK");
  await press("edit-code");
  await press("apply");
  await check("scene.ids.join()==='2,3'");
  await press("plus");
  const zoomed = await run("JSON.stringify(view)");
  await press("blank");
  await check("!valid&&pending&&points().length===0&&scene.shapes.length===1&&view.zoom===1");
  await click(await xy(3300, 6700));
  await key("Escape");
  assert.equal(await run("JSON.stringify(view)"), zoomed);
  assert.equal(await run("rawcode"), beforePull);
  await press("fit");
  await press("blank");
  await click(await xy(2500, 7200));
  await click(await xy(6500, 2300));
  await check("pending&&rawcode.includes('through([')&&$('copy').disabled");
  const endPt = await xy(16400, 7000);
  await click(endPt);
  await click(endPt, 0, 2);
  await check("!pending&&points().length===3&&valid");
  const drawn = await run("rawcode");
  await press("undo");
  assert.equal(await run("rawcode"), beforePull);
  await press("redo");
  assert.equal(await run("rawcode"), drawn);
  const clipboard = (type, text = "") =>
    run(
      '(()=>{const c=new DataTransfer();c.setData("text/plain",' +
        JSON.stringify(text) +
        ");const e=new ClipboardEvent(" +
        JSON.stringify(type) +
        ',{bubbles:true,cancelable:true,clipboardData:c});document.activeElement.dispatchEvent(e);return [e.defaultPrevented,c.getData("text/plain")]})()',
    );
  assert.deepEqual(await clipboard("copy"), [true, drawn]);
  await clipboard("paste", initial.replace(/\n/g, "\r\n"));
  assert.equal(await run("rawcode"), initial);
  await check("current().closed&&points()[3][2]===1&&current().fill!==null");
  await clipboard("paste", drawn + "\nfoo()");
  await check("warning&&valid");
  assert.equal(await run("rawcode"), initial);
  await press("undo");
  assert.equal(await run("rawcode"), drawn);
  await press("x");
  assert.equal((await clipboard("paste", initial))[0], false);
  await key("Escape");
  await press("edit-code");
  assert.equal((await clipboard("copy"))[0], false);
  assert.equal((await clipboard("paste", initial))[0], false);
  await press("discard");
  console.log("blank page, cancellation, group selection, double-click and clipboard events OK");
  await press("duplicate");
  const pair = await run("rawcode");
  await press("color-2");
  await click(await knot(1));
  await press("lower");
  await check("scene.active===0&&active()===1&&current().color===0x824cb7&&$('lower').disabled");
  await check("rawcode.indexOf('ink(130, 76, 183)')<rawcode.indexOf('ink(9, 105, 85)')");
  await key("PageDown");
  await check("scene.active===1&&current().color===0x096955");
  await key("PageDown", 8);
  await check("scene.active===0&&current().color===0x096955");
  await press("undo");
  await press("undo");
  await press("undo");
  assert.equal(await run("rawcode"), pair);
  console.log("cycling and stacking curves with undo OK");
  // All four points fit on the page, but the smooth version would run
  // past the edges. The board and the Yulang reader must agree.
  const square = String.raw`\drawing(8000, 8000, {
    draw(through(closed=true, tension=1.00, [pt(500, 500), pt(4500, 500), pt(4500, 4500), pt(500, 4500)]))
})`;
  await clipboard("paste", square);
  await check("valid&&scene.w===8000&&current().tension===100");
  await run(
    '(()=>{const t=$("tension");t.value=0;for(const e of ["input","change"])t.dispatchEvent(new Event(e))})()',
  );
  await check("!valid&&$('copy').disabled&&$('article').disabled&&$('svg').disabled");
  await check("(()=>{try{readDrawing(rawcode);return false}catch{return true}})()");
  await press("undo");
  assert.equal(await run("rawcode"), square);
  await check("valid&&!$('article').disabled");
  console.log("stroke extrema, export guard and recovery OK");
  // The last supported knot must survive parsing, selection and editing.
  // A larger drawing should leave the document and undo history intact.
  const longPath = (count) => {
    const pts = Array.from(
      { length: count },
      (_, i) => "pt(" + (1000 + 35 * i) + ", " + (5000 + Math.round(700 * Math.sin(i / 22))) + ")",
    );
    return "\\drawing(20000, 11000, { draw(through(corners=[256, 511], [" + pts.join(", ") + "])) })";
  };
  const large = longPath(512);
  await clipboard("paste", large);
  await check("valid&&points().length===512&&currentPaths[0].length===1533&&points()[511][2]");
  assert.equal(await run("rawcode"), large);
  await clipboard("paste", longPath(513));
  await check("warning&&valid");
  assert.equal(await run("rawcode"), large);
  await key("a", 2, "KeyA");
  await key("ArrowRight", 1);
  await check("points()[0][0]===1001&&points()[256][2]&&points()[511][0]===18886&&valid");
  await press("undo");
  assert.equal(await run("rawcode"), large);
  await press("undo");
  assert.equal(await run("rawcode"), square);
  console.log("512 knots, failed paste, group nudge and history OK");
  // Exercise the actual writer and reader without painting 131,072 markers.
  function largeArticle() {
    const original = scene,
      spans = codeSpans;
    try {
      const line = {
        ...current(),
        closed: true,
        tension: 100,
        points: idx(512).map((k) => [60000 + 35 * k, 50000 + (k % 2) * 300, 1]),
      };
      scene = { w: 100000, h: 100000, shapes: Array(256).fill(line) };
      const body = code();
      const loaded = decodeFile(articleHeader + body + "\n");
      if (body.length <= 2_000_000 || loaded.shapes.length !== 256) return false;
      if (JSON.stringify(loaded.shapes[255].points) !== JSON.stringify(line.points)) return false;

      // An extra digit pushes an otherwise valid template over the limit.
      const full = rawcode.replace("pt(", " ".repeat(maxDrawingBytes - rawcode.length) + "pt(");
      scene = decodeFile(articleHeader + full + "\n");
      if (code() !== full) return false;
      points()[0][0] = 1500;
      const compact = code();
      const result = decodeFile(articleHeader + compact + "\n");
      return compact.length < 500 && result.shapes[0].points[0][0] === 1500;
    } finally {
      scene = original;
      codeSpans = spans;
    }
  }
  await check("(" + largeArticle.toString() + ")()");
  assert.equal(await run("rawcode"), square);
  console.log("reopen 256 curves with 512 knots each and a 4 MB template OK");
  await send("Page.navigate", { url: "about:blank" });
  await eventually(
    () => run('location.href==="about:blank" && document.readyState==="complete"'),
    "close demo",
  );
  await send("Page.navigate", { url: url + "#graph" });
  await eventually(
    () => run('location.hash==="#graph" && document.readyState==="complete"'),
    "open graph directly",
  );
  await check('graphActive && $("eq-0").value==="y = a sin(b x) + c" && !$("graph-svg").disabled');
  assert.deepEqual(errors, []);
  console.log("OK");
} finally {
  if (instance.exitCode === null && instance.pid) await send("Browser.close", {}, null).catch(() => {});
  await exited;
  clearTimeout(watchdog);
  fs.rmSync(folder, { recursive: true, force: true, maxRetries: 3 });
}
