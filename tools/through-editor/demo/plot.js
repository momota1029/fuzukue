// The graph and spline panes keep separate models and undo histories. The
// parser, renderer, range checks and source mapping all come from the WASM.
const graphEditor = (() => {
  const header = [[PLOT_ARTICLE]];
  const defaults = ["1.5", "1", "0", "-6", "6", "-3", "3"];
  const colors = [0x246ac0, 0xc34245, 0x126759, 0x824cb7, 0xd48220, 0x268b9b];
  const examples = [
    ["波", "y = a sin(b x) + c"],
    ["放物線", "y = a (x - b)^2 + c"],
    ["反比例", "y = a / (x - b) + c"],
    ["円", "(a cos(t) + b, a sin(t) + c)"],
    ["軌跡", "(a cos(3t), 2 sin(2t))"],
    ["螺旋", "(0.12 t cos(t), 0.12 t sin(t)) [0, 6π]"],
  ];
  const board = $("graph-board");
  const editor = $("graph-editor");
  const row = (i, text = "") => ({ text, color: colors[i], width: 80 });
  const ids = ["ga", "gb", "gc", "gx0", "gx1", "gy0", "gy1"];
  const problems = [
    "括弧、座標、線幅、式の書き方を確認してください。",
    "演算子、括弧、右辺を確認してください。",
    "数値の書き方と大きさを確認してください。",
    "使える関数は sin、cos、tan、abs、sqrt、exp、ln、log、pow です。",
    "変数は x、y、t のいずれか一つと係数 a、b、c を使えます。",
    "式が長すぎるか、括弧の入れ子が深すぎます。",
    "下限から上限までの幅を 0.0001 以上にし、値を ±10000 以内にしてください。",
    "式は 6 本まで追加できます。",
    "式を入力してください。",
    "係数は −10000 から 10000 までの数値で入力してください。",
    "グラフを一つ含む作図コードを指定してください。",
  ];
  let model = {
    frame: [20000, 10000, 0, 0, 20000, 10000],
    axes: true,
    grid: true,
    fields: defaults.slice(),
    rows: [row(0, examples[0][1])],
    active: 0,
    template: null,
  };
  let last = null,
    error = null,
    editing = null,
    marks = [],
    palette = -1,
    pan = null,
    dragField = -1,
    inputs = [],
    group = null;
  let past = [],
    future = [];
  const pointers = new Map();
  const pulling = () => !editing && !error && dragField >= 0;
  const fieldName = () => "abc"[dragField];
  function showValue() {
    const tag = $("graph-pull-value");
    tag.hidden = !pulling();
    if (!pulling()) return;
    const short = (v) => +Number(v).toPrecision(7);
    const value = short(last.fields[dragField]);
    const origin = pan?.grip?.origin;
    const change = origin === undefined || short(origin) === value ? "" : short(origin) + " → " + value;
    tag.textContent = fieldName() + (change && change.length <= 14 ? " " + change : " = " + value);
  }
  const prompt = () =>
    pulling()
      ? fieldName() + " を使う線をドラッグ。余白で移動、Shift で 0.1 刻み。"
      : "ドラッグで移動、ホイールで拡大縮小。線を押すと式を選べます。";
  const flash = (text) => {
    $("graph-alert").textContent = text;
  };
  const utf8 = new TextEncoder();
  function transfer(text) {
    const bytes = utf8.encode(text);
    const ptr = bytes.length <= maxDrawingBytes && engine.reserve(bytes.length);
    if (!ptr) throw Error("4 MB までの作図コードを指定してください。");
    new Uint8Array(engine.memory.buffer, ptr, bytes.length).set(bytes);
  }
  const nums = (s) => s.trim().split(" ").map(Number);
  function parse(text, code, preview = false) {
    transfer(text);
    const result = engine.plot(code, preview);
    const [ok, ptr, size, col] = new Int32Array(engine.memory.buffer, result, 4);
    if (!ok) {
      const where = size ? size + " 行" + (col ? " " + col + " 列" : "目付近") + "  " : "";
      throw Object.assign(Error(where + problems[ptr]), { line: size, kind: ptr });
    }
    const response = new TextDecoder().decode(new Uint8Array(engine.memory.buffer, ptr, size));
    const [meta, v, inks, rows, source, paths, notes] = response.split("\0");
    const [w, h, x, y, dw, dh, axes, grid, visible, font, label] = nums(meta),
      styles = nums(inks);
    const strokes = paths
      .trimEnd()
      .split("\n")
      .map((line) => {
        const [color, width] = line.split(" ", 2);
        return { color: +color, width: +width, d: line.slice(color.length + width.length + 2) };
      });
    const labels = notes.trim()
      ? notes
          .trim()
          .split("\n")
          .map((line) => line.split(" "))
      : [];
    return {
      frame: [w, h, x, y, dw, dh],
      axes: !!axes,
      grid: !!grid,
      visible: !!visible,
      fields: v.split(" "),
      font,
      label,
      rows: rows.split("\n").map((text, i) => ({ text, color: styles[2 * i], width: styles[2 * i + 1] })),
      source,
      strokes,
      labels,
    };
  }
  function compile(preview = false) {
    if (editing) {
      const text = editing.part ? joinCode(editing.original, editor.value, editing.part) : editor.value;
      return parse(text, true);
    }
    const blank = model.rows.findIndex((r) => !r.text.trim());
    if (blank >= 0 && !preview)
      throw Object.assign(Error(blank + 1 + " 行目に式を入力してください。"), { line: blank + 1 });
    const styles = colors.flatMap((_, i) => {
      const { color, width } = model.rows[i] || row(i);
      return [color, width];
    });
    const head = [...model.frame, +model.axes, +model.grid, ...styles].join(" ");
    const lines = model.rows.map((r) => (r.text.trim() ? r.text : "?"));
    const result = parse([head, ...model.fields, ...lines].join("\n"), false, preview);
    if (!preview && model.template && (result.visible || model.axes || model.grid))
      result.source = joinCode(model.template, result.source);
    return result;
  }
  function read(g) {
    return {
      frame: g.frame.slice(),
      axes: g.axes,
      grid: g.grid,
      fields: g.fields.slice(),
      rows: clone(g.rows),
      active: Math.min(model.active, g.rows.length - 1),
      template: g.source.trim(),
    };
  }

  function snapshotGraph() {
    return JSON.stringify(model);
  }
  function remember(previous) {
    if (previous === snapshotGraph()) return;
    past.push(previous);
    while (past.length > 100 || (past.length > 1 && past.reduce((n, v) => n + v.length, 0) > 8000000))
      past.shift();
    future = [];
  }
  function edit(f, rebuild = false, merge = null) {
    if (editing) return;
    const old = snapshotGraph();
    f();
    if (!merge || group !== merge) remember(old);
    else if (old !== snapshotGraph()) future = [];
    group = merge;
    if (rebuild) mount();
    refresh();
  }
  function step(from, to) {
    if (editing || pan || !from.length) return;
    group = null;
    to.push(snapshotGraph());
    model = JSON.parse(from.pop());
    mount();
    refresh();
  }
  const closeGroup = () => {
    group = null;
  };

  function paint(g, night = false, interactive = false) {
    const ink = (c) => hex(night ? invert(c) : c);
    const [, , x, y] = g.frame;
    let html = '<g transform="translate(' + x + " " + y + ')">';
    const offset = g.strokes.length - g.rows.length;
    for (const [i, s] of g.strokes.entries()) {
      if (!s.d) continue;
      html +=
        '<path fill="none" d="' + s.d + '" stroke="' + ink(s.color) + '" stroke-width="' + s.width + '"/>';
      if (interactive && i >= offset) {
        html +=
          '<path fill="none" d="' +
          s.d +
          '" stroke="transparent" stroke-width="' +
          Math.max(350, s.width) +
          '" data-index="' +
          (i - offset) +
          '"/>';
      }
    }
    for (const [u, v, label] of g.labels) {
      html +=
        '<text x="' +
        u +
        '" y="' +
        v +
        '" fill="' +
        ink(g.label) +
        '" font-size="' +
        g.font +
        '" text-anchor="middle" dominant-baseline="central" font-family="sans-serif">' +
        label +
        "</text>";
    }
    return html + "</g>";
  }
  function renderPlot() {
    if (!last || !graphActive) return;
    const [w, h] = last.frame;
    const night = dark.matches && !$("graph-original").checked;
    $("graph-tone").hidden = !dark.matches;
    attrs(board, { viewBox: "0 0 " + w + " " + h, "stroke-linejoin": "round", "stroke-linecap": "round" });
    board.classList.toggle("night", night);
    board.classList.toggle("pull", pulling());
    $("graph-stage").classList.toggle("armed", pulling());
    showValue();
    board.innerHTML =
      paint(last, night, true) +
      '<circle id="graph-marker" display="none" stroke="' +
      (night ? "black" : "white") +
      '" />';
    marks = [];
    if ($("graph-crossings").checked) {
      const ptr = engine.plot_crossings();
      const [count] = new Float64Array(engine.memory.buffer, ptr, 1);
      const [, , x, y, w, h] = last.frame;
      const scale = board.getScreenCTM().a;
      for (let i = 0; i < count; i++) {
        const mark = [...new Float64Array(engine.memory.buffer, ptr + (1 + 4 * i) * 8, 4)];
        marks.push(mark);
        const circle = document.createElementNS(board.namespaceURI, "circle");
        attrs(circle, {
          class: "graph-intersection",
          cx: x + w * mark[0],
          cy: y + h * mark[1],
          r: 4.4 / scale,
          stroke: night ? "#d4f3ee" : "#203138",
          fill: night ? "black" : "white",
          "stroke-width": 1.8 / scale,
          "pointer-events": "none",
        });
        board.insertBefore(circle, $("graph-marker"));
      }
    }
    $("graph-readout").textContent = prompt();
  }
  function svgFile() {
    const [w, h] = last.frame;
    return (
      '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ' +
      w +
      " " +
      h +
      '" stroke-linejoin="round" stroke-linecap="round">\n' +
      paint(last) +
      "\n</svg>\n"
    );
  }
  function range(text, i) {
    transfer(text);
    const p = engine.point_range(0, i, true);
    if (!p) throw Error("この式の範囲を取得できません。");
    return new Int32Array(engine.memory.buffer, p, 2).slice();
  }
  function sourceView() {
    const target = $("graph-source");
    target.replaceChildren();
    if (!last) return;
    if (!last.visible && !last.axes && !last.grid) {
      target.textContent = last.source;
      return;
    }
    let at = 0;
    last.rows.forEach((_, index) => {
      const [a, b] = range(last.source, index);
      const span = document.createElement("span");
      target.append(last.source.slice(at, a));
      span.textContent = last.source.slice(a, b);
      span.className = index === model.active ? "on" : "";
      span.addEventListener("click", () => {
        if (!error && getSelection().isCollapsed) select(index, true);
      });
      target.append(span);
      at = b;
    });
    target.append(last.source.slice(at));
  }
  function selected() {
    $("graph-compare").hidden = $("graph-fix").hidden = dragField < 0;
    $("graph-fix").disabled = !pulling() || !engine.plot_uses(model.active, dragField);
    $("graph-compare").disabled = $("graph-fix").disabled || model.rows.length >= colors.length;
    inputs.forEach((input, i) => {
      input.parentElement.classList.toggle("current", model.active === i);
      input.parentElement.classList.toggle("invalid", !editing && error?.line === i + 1);
    });
    Array.from($("graph-source").children).forEach((el, i) => el.classList.toggle("on", i === model.active));
  }
  function select(i, focus = false) {
    if (editing || i >= inputs.length) return;
    model.active = i;
    selected();
    if (focus) {
      inputs[i].focus({ preventScroll: true });
      inputs[i].select();
    }
  }
  function controls() {
    const busy = !!editing,
      invalid = !!error || !last?.visible;
    $("mode-curves").disabled = busy;
    for (const button of $("graph-panel").querySelectorAll(
      ".graph-layout button,.graph-layout input,.graph-layout select,#graph-presets button",
    ))
      button.disabled = busy;
    $("graph-add").disabled = busy || model.rows.length >= 6;
    $("graph-bind").disabled = busy || !!error;
    const tip = $("graph-pull-hint");
    tip.classList.toggle("active", pulling());
    tip.textContent = pulling()
      ? fieldName() + " を調整中。もう一度押すと解除。"
      : "a・b・c を選ぶと線を直接ドラッグできます。";
    $("graph-fit").disabled = $("graph-equal").disabled = busy || !!error;
    $("graph-load").disabled = busy;
    $("graph-svg").disabled = $("graph-article").disabled = $("graph-copy").disabled = busy || invalid;
    $("graph-row-code").disabled = $("graph-edit").disabled = invalid;
    $("graph-undo").disabled = busy || !past.length;
    $("graph-redo").disabled = busy || !future.length;
    $("graph-axes").checked = model.axes;
    $("graph-grid").checked = model.grid;
    $("graph-source").hidden = $("graph-code-actions").hidden = busy;
    $("graph-draft-actions").hidden = editor.hidden = !busy;
    $("graph-apply").disabled = invalid;
    $("graph-code-title").textContent = editing?.part
      ? "式 " + (editing.part.k + 1) + " の Yulang"
      : error && !editing
        ? "Yulang（直前のコード）"
        : "Yulang";
    ids.forEach((id, i) => {
      if ($(id).value !== model.fields[i]) $(id).value = model.fields[i];
      if (i < 3 && last) {
        toggle(id + "-pull", dragField === i);
        toggle(id + "-quick", dragField === i);
        $(id + "-quick").disabled = busy || !!error;
        const slider = $(id + "-slider");
        const v = +last.fields[i],
          r = Math.max(5, Math.ceil(Math.abs(v) / 5) * 5);
        if (document.activeElement !== slider) {
          slider.min = -r;
          slider.max = r;
          slider.value = v;
        }
      }
    });
    flash(error?.message || (!last?.visible ? "表示範囲に線がありません。式か範囲を調整してください。" : ""));
    selected();
  }
  // Replace the literal and initialize its unused control as one undo step.
  function bindNumber() {
    if (editing || pan || error) return;
    const input = inputs[model.active];
    const byte = (i) => utf8.encode(input.value.slice(0, i)).length;
    transfer(input.value);
    const ptr = engine.plot_bind(byte(input.selectionStart), byte(input.selectionEnd));
    if (!ptr) {
      flash(
        engine.plot_unused() < 0
          ? "a、b、c はすべて使用中です。"
          : "式の数値にカーソルを置くか、数値を一つ選択してください。",
      );
      return;
    }
    const [field, value, start, end, left, right] = new Float64Array(engine.memory.buffer, ptr, 6);
    dragField = field;
    const name = fieldName();
    const replacement = (left ? " " : "") + name + (right ? " " : "");
    input.setRangeText(replacement, start, end, "end");
    input.setSelectionRange(start + left, start + left + 1);
    input.focus({ preventScroll: true });
    edit(() => {
      model.rows[model.active].text = input.value;
      model.fields[field] = String(value);
    });
  }
  $("graph-bind").addEventListener("pointerdown", (e) => e.preventDefault());
  on("graph-bind", "click", bindNumber);
  function fixField(compare) {
    if (!pulling() || pan) return;
    const entry = model.rows[model.active];
    transfer(model.fields[dragField] + "\n" + entry.text);
    const result = engine.plot_fix(dragField, model.rows[0].color);
    if (!result) {
      flash("式が長すぎるか、入れ子が深すぎるため固定できません。");
      return;
    }
    const [ptr, len, color] = new Int32Array(engine.memory.buffer, result, 3);
    const text = new TextDecoder().decode(new Uint8Array(engine.memory.buffer, ptr, len));
    if (compare) {
      if (color < 0) {
        flash("同じ比較線がすでにあります。係数を動かしてから追加してください。");
        return;
      }
      edit(() => model.rows.push({ text, color, width: entry.width }), true);
      board.focus({ preventScroll: true });
      $("graph-stage").scrollIntoView({ block: "nearest" });
      return;
    }
    dragField = -1;
    edit(() => {
      entry.text = text;
    }, true);
    select(model.active, true);
  }
  on("graph-fix", "click", () => fixField(false));
  on("graph-compare", "click", () => fixField(true));
  function chooseDrag(i) {
    if (editing || pan) return;
    dragField = i === dragField ? -1 : i;
    closeGroup();
    controls();
    renderPlot();
    board.focus({ preventScroll: true });
    if (dragField >= 0) $("graph-stage").scrollIntoView({ block: "nearest" });
  }
  function refresh() {
    try {
      last = compile();
      error = null;
      renderPlot();
      if (!editing) sourceView();
    } catch (err) {
      error = err;
      if (!editing && last) {
        try {
          const preview = compile(true);
          last = { ...preview, source: last.source };
        } catch {
          // A broken frame or an oversized paste cannot be repaired by row.
        }
        renderPlot();
      }
    }
    controls();
  }

  function button(name, title, handler) {
    const btn = document.createElement("button");
    btn.textContent = name;
    btn.title = title;
    btn.setAttribute("aria-label", title);
    btn.addEventListener("click", handler);
    return btn;
  }
  function addRow(i = model.rows.length) {
    if (model.rows.length >= 6 || editing) return;
    edit(() => {
      model.rows.splice(i, 0, row(model.rows.length));
      model.active = i;
    }, true);
    select(i, true);
  }
  function paletteFor(entry, i) {
    const bar = document.createElement("div");
    bar.className = "eq-palette";
    bar.hidden = palette !== i;
    for (const c of colors) {
      const swatch = button("", hex(c), () => {
        edit(() => {
          entry.color = c;
          model.active = i;
        }, true);
        select(i);
      });
      swatch.style.backgroundColor = hex(c);
      swatch.classList.toggle("on", c === entry.color);
      bar.append(swatch);
    }
    const widths = document.createElement("select");
    widths.setAttribute("aria-label", "式 " + (i + 1) + " の線の太さ");
    for (const [w, label] of [
      [45, "細線"],
      [80, "標準"],
      [160, "太線"],
    ])
      widths.add(new Option(label, w));
    if (![45, 80, 160].includes(entry.width)) widths.add(new Option(String(entry.width), entry.width));
    widths.value = entry.width;
    widths.onchange = () =>
      edit(() => {
        entry.width = +widths.value;
      });
    bar.append(widths);
    return bar;
  }
  function mount() {
    const list = $("graph-rows");
    list.replaceChildren();
    inputs = model.rows.map((entry, i) => {
      const box = document.createElement("div");
      box.className = "graph-equation";
      box.style.setProperty("--line", hex(entry.color));
      const ink = button(String(i + 1), "式 " + (i + 1) + " の色と線幅", () => {
        select(i);
        palette = palette === i ? -1 : i;
        list.querySelectorAll(".eq-palette").forEach((node, j) => (node.hidden = j !== palette));
        list
          .querySelectorAll(".eq-num")
          .forEach((node, j) => node.setAttribute("aria-expanded", String(j === palette)));
      });
      ink.className = "eq-num";
      ink.setAttribute("aria-expanded", String(i === palette));
      const input = document.createElement("input");
      input.id = "eq-" + i;
      input.type = "text";
      input.value = entry.text;
      input.autocomplete = "off";
      input.spellcheck = false;
      input.setAttribute("aria-label", "式 " + (i + 1));
      input.placeholder = "y = x²";
      input.maxLength = 4096;
      input.addEventListener("focus", () => select(i));
      input.addEventListener("input", () =>
        edit(
          () => {
            entry.text = input.value;
            model.active = i;
          },
          false,
          input,
        ),
      );
      input.addEventListener("blur", closeGroup);
      input.addEventListener("keydown", (e) => {
        if (e.isComposing || e.key !== "Enter") return;
        e.preventDefault();
        if (i + 1 < inputs.length) select(i + 1, true);
        else if (!error && inputs.length < 6) addRow();
      });
      input.addEventListener("paste", (e) => {
        if (!e.clipboardData) return;
        const lines = e.clipboardData
          .getData("text/plain")
          .replace(/\r\n?/g, "\n")
          .trim()
          .split("\n")
          .filter((x) => x.trim());
        if (lines.length < 2) return;
        e.preventDefault();
        if (model.rows.length + lines.length - 1 > 6) {
          flash(problems[7]);
          return;
        }
        edit(() => {
          const items = lines.map((text, n) => (n ? row(model.rows.length + n - 1, text) : { ...entry, text }));
          model.rows.splice(i, 1, ...items);
          model.active = i;
        }, true);
        select(i, true);
      });
      const remove = button("×", "式 " + (i + 1) + " を削除", () => {
        palette = -1;
        edit(() => {
          if (model.rows.length > 1) model.rows.splice(i, 1);
          else entry.text = "";
          model.active = Math.min(i, model.rows.length - 1);
        }, true);
        select(model.active, true);
      });
      remove.className = "eq-delete";
      box.append(ink, input, remove, paletteFor(entry, i));
      list.append(box);
      return input;
    });
  }
  for (const [name, eq] of examples) {
    const b = button(name, eq, () => {
      edit(() => {
        model.rows[model.active].text = eq;
      }, true);
      select(model.active, true);
    });
    $("graph-presets").append(b);
  }
  for (const key of ["π", "²", "√", "sin", "cos", "tan", "ln", "log", "exp", "abs"]) {
    const b = button(key, "挿入 " + key, () => {
      const input = inputs[model.active];
      const [start, end] = [input.selectionStart, input.selectionEnd];
      transfer(key + "\n" + input.value.slice(start, end));
      const result = engine.math_key();
      if (!result) return;
      const [ptr, size, caret] = new Int32Array(engine.memory.buffer, result, 3);
      const value = new TextDecoder().decode(new Uint8Array(engine.memory.buffer, ptr, size));
      input.setRangeText(value, start, end, "end");
      input.setSelectionRange(start + caret, start + caret);
      input.focus({ preventScroll: true });
      edit(() => {
        model.rows[model.active].text = input.value;
      });
    });
    b.addEventListener("pointerdown", (e) => e.preventDefault());
    $("math-keys").append(b);
  }
  ids.forEach((id, i) => {
    if (i < 3) {
      const name = id.slice(1);
      const field = document.createElement("div");
      field.className = "graph-coef";
      field.innerHTML =
        '<button id="' +
        id +
        '-pull" title="線をドラッグして係数 ' +
        name +
        ' を調整" aria-label="線をドラッグして係数 ' +
        name +
        ' を調整">' +
        name +
        '</button><input type="range" aria-label="' +
        name +
        ' の調整" min="-5" max="5" step="0.05" id="' +
        id +
        '-slider"><input type="text" id="' +
        id +
        '" aria-label="係数 ' +
        name +
        '" maxlength="128" />';
      $("coefficients").append(field);
      on(id + "-pull", "click", () => chooseDrag(i));
      const quick = button(name, "線をドラッグして係数 " + name + " を調整", () => chooseDrag(i));
      quick.id = id + "-quick";
      $("graph-quick").append(quick);
      const slider = $(id + "-slider");
      slider.addEventListener("input", () =>
        edit(
          () => {
            model.fields[i] = slider.value;
          },
          false,
          slider,
        ),
      );
      slider.addEventListener("change", closeGroup);
    }
    const input = $(id);
    input.maxLength = 128;
    input.spellcheck = false;
    input.addEventListener("input", () =>
      edit(
        () => {
          model.fields[i] = input.value;
        },
        false,
        input,
      ),
    );
    input.addEventListener("focus", () => input.select());
    input.addEventListener("blur", closeGroup);
    input.addEventListener("keydown", (e) => {
      if (e.key === "Enter" && !e.isComposing) {
        input.blur();
        board.focus({ preventScroll: true });
      }
    });
  });
  on("graph-add", "click", () => addRow());
  on("graph-defaults", "click", () => edit(() => model.fields.splice(0, 3, ...defaults.slice(0, 3))));
  for (const field of ["axes", "grid"])
    on("graph-" + field, "change", () =>
      edit(() => {
        model[field] = $("graph-" + field).checked;
      }),
    );
  on("graph-original", "change", renderPlot);
  on("graph-crossings", "change", renderPlot);
  dark.addEventListener("change", renderPlot);
  on("graph-undo", "click", () => step(past, future));
  on("graph-redo", "click", () => step(future, past));
  on("graph-reset", "click", () => edit(() => model.fields.splice(3, 4, ...defaults.slice(3))));
  function navigate(limits, scale, u, v, merge) {
    if (editing || !limits || (error?.kind === 6 && !error.line)) return;
    const ptr = engine.navigate(...limits, scale, u, v);
    const next = [...new Float64Array(engine.memory.buffer, ptr, 4)];
    edit(() => model.fields.splice(3, 4, ...next.map(String)), false, merge);
  }
  const limits = () => last?.fields.slice(3).map(Number);
  on("graph-in", "click", () => navigate(limits(), 0.8, 0.5, 0.5));
  on("graph-out", "click", () => navigate(limits(), 1.25, 0.5, 0.5));
  function uv(e) {
    const [, , x, y, w, h] = last.frame;
    const p = new DOMPoint(e.clientX, e.clientY).matrixTransform(board.getScreenCTM().inverse());
    return [(p.x - x) / w, (p.y - y) / h];
  }
  let wheelTimer;
  board.addEventListener(
    "wheel",
    (e) => {
      if (editing || pan || !last) return;
      e.preventDefault();
      const delta = e.deltaY * (e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? 360 : 1);
      const [u, v] = uv(e);
      navigate(limits(), Math.exp(clamp(delta * 0.0017, -0.7, 0.7)), u, v, "wheel");
      clearTimeout(wheelTimer);
      wheelTimer = setTimeout(closeGroup, 240);
    },
    { passive: false },
  );
  function gesture(press) {
    const entries = [...pointers.values()];
    const first = entries[0],
      second = entries[1];
    pan = first ? { start: first, limits: limits(), press } : null;
    if (second) {
      pan.press = null;
      pan.start = [(first[0] + second[0]) / 2, (first[1] + second[1]) / 2];
      pan.width = Math.hypot(...sub(first, second));
    }
  }
  function hit(e) {
    const [, , , , w, h] = last.frame;
    const scale = board.getScreenCTM().a;
    return engine.plot_hit(...uv(e), w * scale, h * scale, e.pointerType === "touch" ? 14 : 8);
  }
  function gripAt(at, touch = false) {
    if (!pulling()) return null;
    const [, , , , w, h] = last.frame;
    const scale = board.getScreenCTM().a;
    const ptr = engine.plot_grip(dragField, model.active, ...at, w * scale, h * scale, touch ? 16 : 8);
    if (!ptr) return null;
    const [row, u, v, dx, dy, origin, used] = new Float64Array(engine.memory.buffer, ptr, 7);
    return { row, u, v, dx, dy, origin, used, pos: [u, v] };
  }
  function guide(g) {
    $("graph-marker").setAttribute("display", "none");
    $("graph-grip")?.remove();
    const name = fieldName();
    const enabled = !!(g.dx || g.dy);
    const [, , ox, oy, w, h] = last.frame;
    const scale = board.getScreenCTM().a;
    const night = board.classList.contains("night");
    const paper = night ? "#000000" : "#ffffff";
    const ink = enabled ? last.rows[g.row].color : 0x60757a;
    const color = hex(night ? invert(ink) : ink);
    const node = document.createElementNS(board.namespaceURI, "g");
    const pt = (u, v) => [ox + w * u, oy + h * v];
    const [x, y] = pt(...g.pos);
    const [a, b] = pt(g.u, g.v);
    attrs(node, {
      id: "graph-grip",
      "pointer-events": "none",
      "stroke-width": 1.9,
      stroke: color,
      fill: paper,
      transform: "translate(" + x + " " + y + ") scale(" + 1 / scale + ")",
    });
    function add(type, params) {
      const part = document.createElementNS(board.namespaceURI, type);
      attrs(part, params);
      node.append(part);
    }
    if (Math.hypot(x - a, y - b) * scale > 9) {
      const px = (a - x) * scale,
        py = (b - y) * scale;
      add("path", { d: "M0 0L" + px + " " + py, "stroke-dasharray": "3 4", "stroke-width": 1.5 });
      add("circle", { cx: px, cy: py, r: 4 });
    }
    if (enabled) {
      const d = "M-9 0H-21M-16 -5L-21 0L-16 5M9 0H21M16 -5L21 0L16 5";
      const transform = "rotate(" + (Math.atan2(g.dy, g.dx) * 180) / Math.PI + ")";
      add("path", { d, transform, fill: "none", stroke: paper, "stroke-width": 4.5 });
      add("path", { d, transform, fill: "none" });
    }
    add("circle", { r: 7 });
    add("circle", { r: 3, stroke: "none", fill: color });
    board.append(node);
    $("graph-readout").textContent = !g.used
      ? "式 " + (g.row + 1) + " では " + name + " を使っていません。"
      : !enabled
        ? "ここでは " + name + " を調整できません。別の点かスライダーを使ってください。"
        : g.blocked
          ? "これ以上は動かせません。"
          : pan?.grip
            ? "Shift で 0.1 刻み。Esc でこのドラッグを取り消します。"
            : "式 " + (g.row + 1) + " の線を矢印の方向に引くと " + name + " が変わります。";
  }
  function adjust(e) {
    const g = pan.grip;
    if (!g || !(g.dx || g.dy)) return;
    const ptr = engine.plot_pull(...sub(uv(e), pan.start), e.shiftKey);
    g.blocked = !ptr;
    if (ptr) {
      const [n, u, v] = new Float64Array(engine.memory.buffer, ptr, 3);
      const text = n === g.origin ? g.before : String(n);
      g.pos = [u, v];
      if (model.fields[dragField] !== text) {
        model.fields[dragField] = text;
        refresh();
      }
    }
    guide(g);
  }
  function finishPull(save) {
    const g = pan?.grip;
    if (!g) return;
    if (save && !error) remember(g.snapshot);
    else model.fields[dragField] = g.before;
    pan.grip = null;
    closeGroup();
    refresh();
  }
  board.addEventListener("pointerdown", (e) => {
    if (!last || e.button !== 0) return;
    e.preventDefault();
    if (editing) {
      if (error || editing.part) return;
      const index = hit(e);
      if (index >= 0) {
        editor.focus({ preventScroll: true });
        editor.setSelectionRange(...range(editor.value, index));
        editor.scrollIntoView({ block: "nearest" });
      }
      return;
    }
    board.focus({ preventScroll: true });
    board.setPointerCapture(e.pointerId);
    board.classList.add("moving");
    // Two fingers always mean navigation, even if the first touched a curve.
    finishPull(false);
    pointers.set(e.pointerId, uv(e));
    gesture([e.clientX, e.clientY]);
    if (pointers.size === 1) {
      const g = gripAt(pan.start, e.pointerType === "touch");
      if (g) {
        select(g.row);
        g.snapshot = snapshotGraph();
        g.before = model.fields[dragField];
        pan.grip = g;
        guide(g);
      }
    }
  });
  for (const event of ["pointerup", "pointercancel", "lostpointercapture"])
    board.addEventListener(event, (e) => {
      if (!pointers.delete(e.pointerId)) return;
      if (pointers.size) gesture();
      else {
        const g = pan?.grip;
        if (g && event === "pointerup" && !pan.press) adjust(e);
        finishPull(event === "pointerup");
        if (event === "pointerup" && pan?.press && !error) {
          const index = g?.row ?? hit(e);
          if (index >= 0) select(index, e.pointerType === "mouse");
        }
        closeGroup();
        pan = null;
        board.classList.remove("moving");
        if (event === "pointerup") readPoint(uv(e));
      }
    });
  board.addEventListener("pointermove", (e) => {
    if (!last) return;
    const where = uv(e);
    if (pan) {
      if (!pointers.has(e.pointerId)) return;
      pointers.set(e.pointerId, where);
      if (pan.press && Math.hypot(pan.press[0] - e.clientX, pan.press[1] - e.clientY) < 3) return;
      pan.press = null;
      if (pan.grip) adjust(e);
      else if (pan.width) {
        const [p, q] = pointers.values();
        const ratio = clamp(pan.width / Math.max(1e-9, Math.hypot(...sub(p, q))), 0.01, 100);
        const result = engine.navigate(...pan.limits, ratio, ...pan.start);
        navigate(
          [...new Float64Array(engine.memory.buffer, result, 4)],
          0,
          (p[0] + q[0]) / 2 - pan.start[0],
          (p[1] + q[1]) / 2 - pan.start[1],
          "pan",
        );
      } else navigate(pan.limits, 0, where[0] - pan.start[0], where[1] - pan.start[1], "pan");
    } else readPoint(where);
  });
  function readPoint([u, v]) {
    const marker = $("graph-marker");
    if (!marker) return;
    $("graph-grip")?.remove();
    if (pulling()) {
      const g = gripAt([u, v]);
      if (g) guide(g);
      else {
        marker.setAttribute("display", "none");
        $("graph-readout").textContent = prompt();
      }
      return;
    }
    const i = Math.min(model.active, last.rows.length - 1);
    const [, , ox, oy, w, h] = last.frame;
    const scale = board.getScreenCTM().a;
    let best = 12,
      nearest = null;
    for (const mark of marks) {
      const d = Math.hypot((u - mark[0]) * w, (v - mark[1]) * h) * scale;
      if (d <= best) {
        best = d;
        nearest = mark;
      }
    }
    const ptr = nearest ? 0 : engine.trace(i, u, v);
    marker.setAttribute("display", "none");
    if (!nearest && (!ptr || u < 0.1 || u > 0.9 || v < 0.1 || v > 0.9)) {
      $("graph-readout").textContent = "ドラッグで移動、ホイールで拡大縮小。線を押すと式を選べます。";
      return;
    }
    const [x, y, tx, ty] = nearest
      ? [nearest[2], nearest[3], nearest[0], nearest[1]]
      : new Float64Array(engine.memory.buffer, ptr, 4);
    const fmt = (value) => +value.toPrecision(7);
    $("graph-readout").textContent = nearest
      ? "交点    x ≈ " + +x.toFixed(4) + "     y ≈ " + +y.toFixed(4)
      : "式 " + (i + 1) + "    x = " + fmt(x) + "     y = " + fmt(y);
    if (!Number.isFinite(tx)) return;
    const r = 5.5 / scale;
    const color = last.rows[i].color;
    attrs(marker, {
      display: "block",
      r,
      cx: ox + w * tx,
      cy: oy + h * ty,
      "stroke-width": r * 0.4,
      fill: nearest
        ? board.classList.contains("night")
          ? "white"
          : "#203138"
        : hex(board.classList.contains("night") ? invert(color) : color),
    });
  }
  board.addEventListener("pointerleave", () => {
    if (!pan && last) readPoint([-1, -1]);
  });
  function show(active) {
    if (editing || pan || !canEdit()) return;
    graphActive = active;
    $("curve-panel").hidden = $("curve-actions").hidden = active;
    $("graph-panel").hidden = $("graph-actions").hidden = !active;
    toggle("mode-graph", active);
    toggle("mode-curves", !active);
    closeGroup();
    if (active) {
      mount();
      refresh();
      board.focus({ preventScroll: true });
    } else {
      render();
      focusBoard();
    }
  }
  function importGraph(raw) {
    const text = raw.replace(/^\ufeff/, "").replace(/\r\n?/g, "\n");
    const full = text.startsWith(header);
    const source = (full ? text.slice(header.length) : text).trim();
    if (!full && !/^\\drawing\([\s\S]*?\bplot_frame\(/.test(source)) return false;
    if (editing || pan || !canEdit()) throw Error("編集中の操作を終えてから原稿を開いてください。");
    const value = parse(source, true);
    const old = snapshotGraph();
    model = read(value);
    dragField = -1;
    model.active = 0;
    palette = -1;
    remember(old);
    show(true);
    return true;
  }
  function openSource(single) {
    if (editing || pan || !last?.visible || error) return;
    const raw = last.source;
    const n = Math.min(model.active, last.rows.length - 1);
    const [a, b] = range(raw, n);
    editing = { part: single ? { i: 0, k: n, series: true } : null, original: raw };
    editor.value = single ? raw.slice(a, b) : raw;
    editor.rows = single ? 4 : 10;
    refresh();
    editor.focus({ preventScroll: true });
    editor.setSelectionRange(single ? 0 : a, single ? editor.value.length : b);
    if (editor.getBoundingClientRect().bottom > innerHeight) editor.scrollIntoView({ block: "end" });
  }
  function closeSource(save) {
    if (!editing) return;
    if (save) {
      refresh();
      if (error || !last.visible) return;
      if (last.source !== editing.original) {
        const previous = snapshotGraph();
        const next = read(last);
        if (editing.part) {
          const i = editing.part.k;
          model.rows[i] = next.rows[i];
          model.template = next.template;
        } else model = next;
        remember(previous);
      }
    }
    editing = null;
    palette = -1;
    closeGroup();
    mount();
    refresh();
    select(model.active, true);
  }
  on("graph-edit", "click", () => openSource(false));
  for (const mode of ["fit", "equal"]) {
    on("graph-" + mode, "click", () => {
      if (!last || error || editing) return;
      const ptr = engine.plot_fit(last.frame[4], last.frame[5], mode === "equal");
      const next = [...new Float64Array(engine.memory.buffer, ptr, 4)].map(String);
      edit(() => model.fields.splice(3, 4, ...next));
    });
  }
  on("graph-row-code", "click", () => openSource(true));
  on("graph-apply", "click", () => closeSource(true));
  on("graph-discard", "click", () => closeSource(false));
  on("graph-editor", "input", refresh);
  on("mode-graph", "click", () => show(true));
  on("mode-curves", "click", () => show(false));
  on("graph-load", "click", () => $("file").click());
  on("graph-svg", "click", () => saveFile("graph.svg", svgFile(), "image/svg+xml"));
  on("graph-article", "click", () =>
    saveFile("graph.yu", header + last.source + "\n", "text/plain;charset=utf-8"),
  );
  on("graph-copy", "click", async () => {
    try {
      await navigator.clipboard.writeText(last.source);
      $("graph-copy").textContent = "コピーしました";
      setTimeout(() => ($("graph-copy").textContent = "コードをコピー"), 1800);
    } catch {
      const selection = getSelection(),
        range = document.createRange();
      range.selectNodeContents($("graph-source"));
      selection.removeAllRanges();
      selection.addRange(range);
      if (!document.execCommand("copy")) flash("選択中のコードをコピーしてください。");
    }
  });
  board.addEventListener("copy", (e) => {
    if (error || editing || !last?.visible || !e.clipboardData || !getSelection().isCollapsed) return;
    e.clipboardData.setData("text/plain", last.source);
    e.preventDefault();
  });
  board.addEventListener("paste", (e) => {
    if (editing || pan || !e.clipboardData) return;
    e.preventDefault();
    try {
      openDrawing(e.clipboardData.getData("text/plain"));
    } catch (err) {
      flash(err.message);
    }
  });
  document.addEventListener("keydown", (e) => {
    if (!graphActive || e.isComposing) return;
    const key = e.key.toLowerCase(),
      cmd = hot(e);
    if (pan) {
      if (!pan.grip) return;
      if (key === "escape") {
        finishPull(false);
        for (const id of pointers.keys()) if (board.hasPointerCapture(id)) board.releasePointerCapture(id);
        pointers.clear();
        pan = null;
        board.classList.remove("moving");
      }
    } else if (editing) {
      if (key === "escape") closeSource(false);
      else if (key === "enter" && cmd) closeSource(true);
      else return;
    } else if (cmd && key === "e") openSource(!e.shiftKey);
    else if (cmd && key === "z") e.shiftKey ? step(future, past) : step(past, future);
    else if (cmd && key === "y") step(future, past);
    else if (key === "escape" && dragField >= 0) chooseDrag(-1);
    else if (key === "escape") {
      palette = -1;
      mount();
      controls();
      board.focus({ preventScroll: true });
    } else if (e.target === board && ["+", "-", "=", "0"].includes(key)) {
      if (key === "0") $("graph-reset").click();
      else navigate(limits(), key === "-" ? 1.25 : 0.8, 0.5, 0.5);
    } else return;
    e.preventDefault();
  });
  return { show, importGraph, message: flash };
})();
if ((location.hash.slice(1) || document.documentElement.dataset.start) === "graph") graphEditor.show(true);
