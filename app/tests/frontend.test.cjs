const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const uiDirectory = path.join(__dirname, "../ui");
const html = fs.readFileSync(path.join(uiDirectory, "index.html"), "utf8");
const source = fs.readFileSync(path.join(uiDirectory, "app.js"), "utf8");

function element() {
  const classes = new Set();
  return {
    value: "", valueAsNumber: 0, textContent: "", disabled: false, style: {}, options: [],
    classList: {
      add: (...names) => names.forEach((name) => classes.add(name)),
      remove: (...names) => names.forEach((name) => classes.delete(name)),
      contains: (name) => classes.has(name),
      toggle(name, force) {
        const enabled = force ?? !classes.has(name);
        if (enabled) classes.add(name); else classes.delete(name);
        return enabled;
      },
    },
    replaceChildren(...children) { this.options = children; },
    append() {},
    querySelector: () => element(),
    setAttribute() {},
    removeAttribute() {},
    remove() {},
  };
}

function loadApp(invoke = async () => {}) {
  const nodes = new Map();
  const context = vm.createContext({
    TextDecoder,
    window: {
      __TAURI__: { core: { invoke } },
      requestAnimationFrame() {}, clearTimeout() {}, setTimeout() {},
    },
    document: {
      querySelector(selector) {
        if (!nodes.has(selector)) nodes.set(selector, element());
        return nodes.get(selector);
      },
      querySelectorAll: () => [],
      createElement: () => element(),
      createDocumentFragment: () => element(),
    },
    Option: function (text, value) { this.textContent = text; this.value = value; },
    requestAnimationFrame() {},
  });
  // Exercise the actual application functions. Desktop startup and canvas paint
  // require a WebView; these tests isolate state/coordinate behavior from those APIs.
  assert.match(source, /\nbootstrap\(\);\s*$/);
  vm.runInContext(source.replace(/\nbootstrap\(\);\s*$/, ""), context);
  return {
    context,
    evaluate: (code) => vm.runInContext(code, context),
    get: (name) => vm.runInContext(name, context),
  };
}

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

function chartAtScale(scale) {
  return {
    width: 420, height: 190,
    canvas: { getBoundingClientRect: () => ({ left: 100, top: 50, width: 420 * scale, height: 190 * scale }) },
    view: { baseRtStart: 0, baseRtEnd: 10, rtStart: 2, rtEnd: 6, baseYMax: 10, yMax: 10 },
  };
}

test("all static frontend ID bindings and local assets exist", () => {
  for (const [, id] of source.matchAll(/document\.querySelector\("#([\w-]+)"\)/g)) {
    assert.ok(html.includes(`id="${id}"`), `Missing UI control: ${id}`);
  }
  for (const [, asset] of html.matchAll(/(?:src|href)="([^"?#]+)(?:\?[^"#]*)?"/g)) {
    if (/^(?:[a-z]+:|#)/i.test(asset)) continue;
    assert.ok(fs.existsSync(path.join(uiDirectory, asset)), `Missing UI asset: ${asset}`);
  }
});

test("pointer RT and hit testing respect every supported GUI scale", () => {
  const app = loadApp();
  const getRt = app.get("chartRtAtClientX");
  const inside = app.get("chartPointerInsidePlot");
  for (const scale of [0.9, 1, 1.1, 1.25, 1.5, 1.75, 2]) {
    const chart = chartAtScale(scale);
    // Midpoint of the drawable plot, excluding its 54px left and 10px right margins.
    const clientX = 100 + (54 + (420 - 54 - 10) / 2) * scale;
    assert.ok(Math.abs(getRt(chart, clientX) - 4) < 1e-10, `Wrong RT at ${scale * 100}%`);
    assert.equal(inside(chart, { clientX: 100 + 409 * scale, clientY: 50 + 153 * scale }), true);
    assert.equal(inside(chart, { clientX: 100 + 53 * scale, clientY: 50 + 40 * scale }), false);
    assert.equal(inside(chart, { clientX, clientY: 50 + 155 * scale }), false);
  }
});

test("resizing charts preserves unsaved bounds, references and pending save", () => {
  const app = loadApp();
  app.evaluate(`
    drawChart = () => {};
    visualizer.data = { transition: "A", samples: [], globalIntensityMax: 10 };
    visualizer.pendingSave = { kind: "reference" };
    visualizer.charts = [{
      width: 420, height: 190, frame: { style: {} }, shell: { style: {} },
      integration: { rtStart: 2, rtEnd: 4 }, originalIntegration: { rtStart: 1, rtEnd: 5 },
      hasEdit: true, isReference: true, view: { rtStart: 0, rtEnd: 6, yMax: 10 },
    }];
    elements.visualizerWidth.valueAsNumber = 600;
    elements.visualizerHeight.valueAsNumber = 250;
  `);
  const chart = app.get("visualizer.charts[0]");
  const pendingSave = app.get("visualizer.pendingSave");
  app.get("redrawVisualizerCharts")();
  assert.equal(app.get("visualizer.charts[0]"), chart);
  assert.equal(chart.hasEdit, true);
  assert.equal(chart.isReference, true);
  assert.equal(chart.integration.rtStart, 2);
  assert.equal(chart.originalIntegration.rtStart, 1);
  assert.equal(chart.width, 600);
  assert.equal(chart.height, 250);
  assert.equal(chart.frame.style.width, "600px");
  assert.equal(app.get("visualizer.pendingSave"), pendingSave);
});

test("changing the displayed RT window preserves unsaved integration bounds", () => {
  const app = loadApp();
  app.evaluate(`
    drawChart = () => {};
    visualizer.data = { globalIntensityMax: 10 };
    visualizer.rangeManuallySet = true;
    visualizer.charts = [{
      width: 420, height: 190, frame: { style: {} }, shell: { style: {} },
      sample: { points: [{ rt: 0, intensity: 1 }, { rt: 5, intensity: 8 }, { rt: 10, intensity: 1 }] },
      well: { rtStart: 1, rtEnd: 6, startIndex: 0, endIndex: 2, height: 8 },
      integration: { rtStart: 2, rtEnd: 4 }, originalIntegration: { rtStart: 1, rtEnd: 6 },
      hasEdit: true, isReference: true, view: { rtStart: 0, rtEnd: 10, yMax: 10 },
    }];
    elements.visualizerRtStart.valueAsNumber = 3;
    elements.visualizerRtEnd.valueAsNumber = 7;
    redrawVisualizerCharts({ resetView: true });
  `);
  const chart = app.get("visualizer.charts[0]");
  assert.equal(chart.view.rtStart, 3);
  assert.equal(chart.view.rtEnd, 7);
  assert.equal(chart.integration.rtStart, 2);
  assert.equal(chart.integration.rtEnd, 4);
  assert.equal(chart.hasEdit, true);
  assert.equal(chart.isReference, true);
});

test("horizontal zoom keeps a left-edge cursor anchored to the current RT", () => {
  const app = loadApp();
  app.evaluate("drawChart = () => {};");
  for (const scale of [1, 1.5, 2]) {
    const chart = chartAtScale(scale);
    app.get("zoomChartHorizontal")(chart, 2, 100 + 54 * scale);
    assert.equal(chart.view.rtStart, 2);
    assert.equal(chart.view.rtEnd, 4);
  }
});

test("reset during chart rendering restores transition controls", () => {
  const app = loadApp();
  app.evaluate(`
    visualizer.rendering = true;
    elements.visualizerTransition.disabled = true;
    elements.visualizerRefresh.disabled = true;
    resetVisualizer();
  `);
  assert.equal(app.get("visualizer.rendering"), false);
  assert.equal(app.get("elements.visualizerTransition.disabled"), false);
  assert.equal(app.get("elements.visualizerRefresh.disabled"), false);
});

test("a slow previous transition cannot replace the newest selection", async () => {
  const pending = [deferred(), deferred()];
  let next = 0;
  const app = loadApp(() => pending[next++].promise);
  app.evaluate(`
    project = { path: "/dataset", outputs: { miscData: true } };
    renderVisualizerCharts = (data) => { visualizer.data = data; };
    elements.visualizerTransition.value = "slow";
  `);
  const first = app.get("renderSelectedTransition")();
  app.evaluate('elements.visualizerTransition.value = "new";');
  const second = app.get("renderSelectedTransition")();
  pending[1].resolve({ transition: "new" });
  await second;
  pending[0].resolve({ transition: "slow" });
  await first;
  assert.equal(app.get("visualizer.data.transition"), "new");
});

test("a project reset invalidates an in-flight transition and its errors", async () => {
  for (const fail of [false, true]) {
    const pending = deferred();
    const app = loadApp(() => pending.promise);
    app.evaluate(`
      project = { path: "/old-dataset", outputs: { miscData: true } };
      renderVisualizerCharts = (data) => { visualizer.data = data; };
      elements.visualizerTransition.value = "old";
    `);
    const request = app.get("renderSelectedTransition")();
    app.evaluate('project = { path: "/new-dataset" }; resetVisualizer();');
    if (fail) pending.reject(new Error("Old project missing"));
    else pending.resolve({ transition: "old" });
    await request;
    assert.equal(app.get("visualizer.data"), null);
    assert.equal(app.get("elements.visualizerStatus.textContent"), "Ready");
  }
});

function processingApp() {
  const run = deferred();
  const calls = [];
  const ready = {
    path: "/run", canRun: true, issues: [], setup: [],
    outputs: { miscData: true, acqTime: true, resultsCsv: true },
  };
  const app = loadApp(async (cmd) => {
    calls.push(cmd);
    if (cmd === "run_all") return run.promise;
    if (cmd === "refresh_project") return ready;
    if (cmd === "visualizer_list_transitions") return ["A", "B"];
    if (cmd === "visualizer_list_bounds_backups") return { backups: [] };
    throw new Error(cmd);
  });
  app.evaluate('renderProject({ ...mockProject, path: "/run" }); showRunView();');
  return { app, run, ready, calls };
}

test("opening Visualizer mid-run loads fresh transitions on completion without a retry", async () => {
  for (const rerun of [false, true]) {
    const { app, run, ready, calls } = processingApp();
    if (rerun) app.get("renderProject")(ready);
    const pending = app.get("runAll")();
    app.get("showVisualizerView")();
    await app.get("refreshVisualizer")();
    assert.match(app.get("elements.visualizerStatus.textContent"), /Processing/);
    assert.deepEqual(calls, ["run_all"]);
    run.resolve(ready);
    await pending;
    assert.equal(app.get("visualizer.transitions.join()"), "A,B");
    assert.equal(app.get("elements.visualizerStatus.textContent"), "2 transitions ready");
    assert.deepEqual(calls, ["run_all", "visualizer_list_transitions", "visualizer_list_bounds_backups"]);
  }
});

test("leaving Visualizer or switching projects during a run skips the old index", async () => {
  for (const switchProject of [false, true]) {
    const { app, run, ready, calls } = processingApp();
    const pending = app.get("runAll")();
    app.get("showVisualizerView")();
    if (switchProject) app.get("renderProject")({ ...ready, path: "/other" });
    else app.get("showRunView")();
    run.resolve(ready);
    await pending;
    assert.deepEqual(calls, ["run_all"]);
    assert.equal(app.get("project.path"), switchProject ? "/other" : "/run");
    assert.equal(app.get("running"), false);
  }
});

test("a failed run leaves a useful status and does not load older plots", async () => {
  const { app, run, calls } = processingApp();
  const pending = app.get("runAll")();
  app.get("showVisualizerView")();
  run.reject(new Error("worker failed"));
  await pending;
  assert.match(app.get("elements.visualizerStatus.textContent"), /failed/);
  assert.deepEqual(calls, ["run_all", "refresh_project"]);
});

test("refresh discovers new plots when the transition list is empty", async () => {
  const { app, calls } = processingApp();
  app.get("showVisualizerView")();
  await app.get("refreshVisualizer")();
  assert.equal(app.get("visualizer.transitions.join()"), "A,B");
  assert.deepEqual(calls, ["refresh_project", "visualizer_list_transitions", "visualizer_list_bounds_backups"]);
});

test("a slow previous project index and its errors cannot overwrite the current project", async () => {
  for (const fail of [false, true]) {
    const pending = [deferred(), deferred()];
    let next = 0;
    const app = loadApp((command) => command === "visualizer_list_transitions"
      ? pending[next++].promise
      : Promise.resolve({ backups: [], labels: {} }));
    app.evaluate('project = { path: "/old", outputs: { miscData: true } };');
    const first = app.get("initializeVisualizer")();
    app.evaluate('project = { path: "/new", outputs: { miscData: true } };');
    const second = app.get("initializeVisualizer")();
    pending[1].resolve(["Current transition"]);
    await second;
    if (fail) pending[0].reject(new Error("Old project missing"));
    else pending[0].resolve(["Obsolete transition"]);
    await first;
    assert.equal(app.get("visualizer.projectPath"), "/new");
    assert.equal(app.get("visualizer.transitions[0]"), "Current transition");
    assert.equal(app.get("elements.visualizerStatus.textContent"), "1 transitions ready");
  }
});

test("a project reset invalidates in-flight backup lists and their errors", async () => {
  for (const fail of [false, true]) {
    const pending = deferred();
    const app = loadApp(() => pending.promise);
    app.evaluate('project = { path: "/old" };');
    const request = app.get("refreshBoundsBackups")();
    app.evaluate(`
      project = { path: "/new" };
      resetVisualizer();
      visualizer.backupLabels = { current: "Current project backup" };
    `);
    if (fail) pending.reject(new Error("Old project missing"));
    else pending.resolve({ backups: ["old"], labels: { old: "Obsolete backup" } });
    await request;
    assert.equal(app.get("visualizer.backupLabels.current"), "Current project backup");
    assert.equal(app.get("visualizer.backupLabels.old"), undefined);
  }
});

test("rendering preserves blank wells, repeated wells and zero-area scans", () => {
  const app = loadApp();
  app.evaluate(`
    performance = { now: () => 0 };
    requestAnimationFrame = (callback) => callback();
    createChart = (sample, well) => ({ sample, well });
    const zeros = { height: 0, area: 0, startIndex: 0, endIndex: 1, rtStart: 0, rtEnd: 1 };
    const blank = { ...zeros, label: "1 L1" };
    const single = { ...zeros, label: "2 L1", height: 42, endIndex: 0, rtEnd: 0 };
    const peak = { ...zeros, label: "3 L2", height: 5, area: 150 };
    renderVisualizerCharts({ transition: "A", samples: [
      { wells: [blank, single, peak] }, { wells: [blank] }
    ] });
  `);
  assert.equal(app.get("visualizer.charts.map(c => c.well.label).join()"), "1 L1,2 L1,3 L2,1 L1");
  assert.equal(app.get("elements.visualizerStatus.textContent"), "4 well plots rendered");
  app.evaluate(`
    renderVisualizerCharts({ transition: "B", samples: [{ wells: [blank] }] });
    visualizer.charts[0].sample.points = [{ rt: 0, intensity: 0 }, { rt: 1, intensity: 0 }];
  `);
  assert.equal(app.get("visualizer.charts.length"), 1);
  assert.ok(app.get("initialChartView(visualizer.charts[0].sample, blank).yMax") > 0);
});

test("worklist names update in place without changing acquisition keys or edits", async () => {
  const app = loadApp(async (cmd, input) => {
    assert.equal(cmd, "visualizer_sample_names");
    assert.equal(input.projectPath, "/run");
    assert.deepEqual(JSON.parse(JSON.stringify(input.windows)), [
      ["plate.wiff", "1 L4"], ["plate.wiff", "2 L4:Marker"],
    ]);
    return ["A", "B"];
  });
  app.evaluate(`
    project = {path: "/run"};
    refreshProject = async () => {};
    const sample = { sampleId: "plate.wiff", displayName: "plate", wells: [
      {label: "1 L4"}, {label: "2 L4:Marker"},
    ]};
    visualizer.data = { samples: [sample] };
    visualizer.pendingSave = { kind: "reference" };
    visualizer.charts = sample.wells.map(well => ({
      sample, well, integration: {rtStart: 2.1}, hasEdit: true,
      heading: {}, nameLabel: document.createElement("strong"),
      canvas: document.createElement("canvas"), referenceToggle: document.createElement("button"),
      ySlider: document.createElement("input"), panSlider: document.createElement("input"),
    }));
  `);
  await app.get("refreshEditedData")("sampleList");
  assert.equal(app.get("visualizer.charts[0].nameLabel.textContent"), "A");
  assert.equal(app.get("visualizer.charts[1].heading.title"), "2 L4:Marker · B · plate");
  assert.equal(app.get("chartReferenceId(sample, sample.wells[1])"), "plate.wiff::2 L4:Marker");
  assert.equal(app.get("visualizer.charts[1].integration.rtStart"), 2.1);
  assert.equal(app.get("visualizer.charts[1].hasEdit"), true);
  assert.equal(app.get("visualizer.pendingSave.kind"), "reference");
});

test("column drags respect zoom, remember each table separately and leave edits alone", () => {
  const app = loadApp();
  const widths = new Map();
  app.context.localStorage = {
    getItem: key => widths.get(key),
    setItem: (key, value) => widths.set(key, value),
  };
  function column(kind, index) {
    app.get("dataEditor").current = { kind };
    const events = {};
    app.context.document.createElement = () => ({
      ...element(),
      addEventListener(name, fn) { events[name] = fn; },
      setPointerCapture() {},
    });
    const cell = { ...element(), cellIndex: index, getBoundingClientRect: () => ({ width: 231 }) };
    app.get("addColumnResizeHandle")(cell);
    return { events, style: cell.style };
  }
  const { events, style } = column("sampleList", 2);
  const pointer = { button: 0, pointerId: 7, clientX: 300, preventDefault() {} };
  events.pointerdown(pointer);
  events.pointermove({ ...pointer, clientX: 450 });
  assert.equal(style.width, "254px");
  assert.equal(widths.size, 0);
  events.lostpointercapture(pointer);
  assert.equal(app.get("dataEditor.dirty"), false);
  assert.equal(column("transition", 2).style.width, "154px");
  assert.equal(column("sampleList", 1).style.width, "154px");
  const reopened = column("sampleList", 2);
  assert.equal(reopened.style.width, "254px");
  app.get("dataEditor").dirty = true;
  reopened.events.pointerdown(pointer);
  reopened.events.pointermove({ ...pointer, clientX: 0 });
  assert.equal(reopened.style.width, "56px");
  reopened.events.pointercancel(pointer);
  reopened.events.lostpointercapture(pointer);
  assert.equal(reopened.style.width, "254px");
  assert.equal(app.get("dataEditor.dirty"), true);
});

test("drift tracking stages a parameter edit and ignores stale parses and backups", async () => {
  const pending = deferred();
  const app = loadApp(async (command, { text }) => {
    assert.equal(command, "data_editor_drift");
    if (text === "older") return pending.promise;
    if (text === "invalid") throw new Error("invalid parameter");
    return { enabled: false, toggledText: "track_mz_drift = true\n" + text };
  });
  app.context.Event = class { constructor(type) { this.type = type; } };
  const sync = app.get("syncDriftControl");
  const toggle = app.get("elements.trackMzDrift");
  const editor = app.get("dataEditor");
  editor.current = { kind: "param" };
  const textarea = {
    isConnected: true, value: "older", disabled: false,
    dispatchEvent(event) {
      assert.equal(event.type, "input");
      app.get("markDataEditorDirty")();
    },
  };
  const old = sync(textarea);
  textarea.value = "sample_duration = 15 # edited";
  await sync(textarea);
  pending.resolve({ enabled: true, toggledText: "stale" });
  await old;
  assert.equal(toggle.checked, false);
  assert.equal(toggle.disabled, false);
  assert.equal(editor.dirty, false);
  toggle.onchange();
  assert.equal(textarea.value, "track_mz_drift = true\nsample_duration = 15 # edited");
  assert.equal(editor.dirty, true);

  textarea.value = "invalid";
  await sync(textarea);
  assert.equal(toggle.indeterminate, true);
  assert.equal(toggle.disabled, true);
  assert.equal(toggle.onchange, null);
  textarea.value = "backup";
  textarea.disabled = true;
  await sync(textarea);
  assert.equal(toggle.indeterminate, false);
  assert.equal(toggle.disabled, true);
  toggle.onchange();
  assert.equal(textarea.value, "backup");
});

test("a late worklist preview cannot replace another editor file", async () => {
  const pending = deferred();
  const app = loadApp(() => pending.promise);
  app.evaluate(`
    project = {path: "/run"};
    tauri.dialog = {open: async () => "/chosen.xlsx"};
    dataEditor.current = {kind: "sampleList"};
    dataEditor.content = {file: dataEditor.current};
  `);
  const request = app.get("importWorklist")();
  app.evaluate('dataEditor.content = {file: {kind: "transition"}};');
  pending.resolve({file: { kind: "sampleList" }});
  await request;
  assert.equal(app.get("dataEditor.content.file.kind"), "transition");
  assert.equal(app.get("dataEditor.dirty"), false);
  assert.equal(app.get("elements.dataEditorImportWorklist.disabled"), false);
});

test("large points include the baseline before hover and resize without moving scans", () => {
  const app = loadApp();
  const draw = app.get("drawDataPoints");
  const points = [0, 4, 5, 0].map((intensity, rt) => ({ rt, intensity }));
  const arcs = [];
  const ctx = {
    beginPath() {}, moveTo() {}, fill() {}, stroke() {},
    arc(x, y, r) { arcs.push([x, y, r]); },
  };
  const paint = () => draw(ctx, points, 0, points.length, rt => 10 + rt * 5, i => 20 - i, "black", "white");
  paint();
  assert.deepEqual(arcs.map(([x, y]) => [x, y]), [[10, 20], [15, 16], [20, 15], [25, 20]]);
  const large = arcs.splice(0);
  app.evaluate('elements.visualizerPointSize.value = "small";');
  paint();
  assert.ok(arcs.every(([x, y, r], i) => x === large[i][0] && y === large[i][1] && 2 * r < large[i][2]));
});

test("point size is a display preference and preserves pending edits mid-render", () => {
  const app = loadApp();
  app.evaluate(`
    let preference;
    let paints = 0;
    localStorage = {setItem: (k,v) => { preference = k + "=" + v; }};
    elements.visualizerPointSize.value = "small";
    visualizer.charts = [{hasEdit:true, integration:{area:7}, view:{yMax:12}}];
    visualizer.pendingSave = {kind:"reference"};
    visualizer.rendering = true;
    drawChart = () => paints++;
    changePointSize();
  `);
  assert.equal(app.get("preference"), "echomskit-point-size=small");
  assert.equal(app.get("paints"), 1);
  assert.equal(app.get("visualizer.charts[0].integration.area"), 7);
  assert.equal(app.get("visualizer.charts[0].view.yMax"), 12);
  assert.equal(app.get("visualizer.charts[0].hasEdit"), true);
  assert.equal(app.get("visualizer.pendingSave.kind"), "reference");
});

test("scan searches include both edges and keep the first equal apex", () => {
  const app = loadApp();
  const points = [[0, 50], [1, 2], [1, 4], [2, 4], [3, 1], [4, 50]]
    .map(([rt, intensity]) => ({ rt, intensity }));
  const peak = app.get("peakInWindow");
  const maximum = app.get("maximumInRange");
  assert.equal(peak(points, 1, 2), points[2]);
  assert.equal(peak(points, 1, 1), points[2]);
  assert.equal(peak(points, 1.1, 1.9), null);
  assert.equal(maximum(points, 1, 3), 4);
  assert.equal(maximum(points, 1.1, 1.9), 0);
  assert.equal(maximum([], 0, 1), 0);
  assert.deepEqual(Array.from(app.get("localPeakCandidates")(points, 1, 3)), [points[2], points[3]]);
});

test("resampling from a moving scan index matches independent interpolation exactly", () => {
  const app = loadApp();
  const points = [[0, 0], [0.2, 1], [0.2, 4], [0.55, 80], [1, 9], [1, 10]]
    .map(([rt, intensity]) => ({ rt, intensity }));
  const profile = app.get("normalizedProfile");
  const interpolate = app.get("interpolatedIntensity");
  const scratch = new Float64Array(64);
  const reference = profile(points, 0, 1);
  const saved = Array.from(reference.values);
  for (const [start, end] of [[0, 1], [0.1, 0.95], [0.2, 0.9], [0.3, 1]]) {
    const raw = Array.from({ length: 64 }, (_, i) => interpolate(points, start + (end - start) * (i / 63)));
    const shifted = raw.map(y => Math.max(0, y - Math.min(...raw)));
    const norm = Math.sqrt(shifted.reduce((sum, v) => sum + v * v, 0));
    const result = profile(points, start, end, 64, scratch);
    assert.equal(result.values, scratch);
    assert.equal(result.edgeMax, Math.max(interpolate(points, start), interpolate(points, end)));
    assert.deepEqual(Array.from(result.values), shifted.map(v => v / norm));
  }
  assert.deepEqual(Array.from(reference.values), saved);
  assert.equal(profile(points, 0.1, 0.1), null);
  assert.equal(profile(points, 0.8, 1.1), null);
});

test("auto-shift reuses spacing only for the same trace and ignores blank wells", () => {
  const app = loadApp();
  const spacing = app.get("medianPointSpacing");
  const first = [0, 2, 2, 3, 6].map(rt => ({ rt, intensity: 0 }));
  assert.equal(spacing(first), 2);
  assert.equal(spacing(first.map(p => ({ ...p, rt: p.rt * 2 }))), 4);
  const blank = { sample: { points: first }, integration: { area: 0 } };
  assert.equal(app.get("bestAutoShift")(blank, { width: 1, values: [1, 0] }), null);
});

test("offscreen wells keep their areas and edits while the canvas is released", () => {
  const app = loadApp();
  app.evaluate(`
    let notify, painted = [], disconnected = false;
    IntersectionObserver = class {
      constructor(callback) { notify = (target, visible) =>
        callback([{ target, isIntersecting: visible }], this); }
      observe() {}
      disconnect() { disconnected = true; }
    };
    const chart = {
      shell: {}, canvas: {}, areaLabel: {}, integration: { area: 0 },
      hoverIndex: 12, hasEdit: true, isReference: true
    };
    visualizer.charts = [chart];
    observeChart(chart);
    drawChart(chart);
    chart.integration.area = 0.12345;
    drawChart(chart);
    drawChart = (target, hover) => {
      target.canvas.width = 840;
      target.canvas.height = 380;
      painted.push(hover);
    };
  `);
  assert.equal(app.get("chart.canvas.width"), 0);
  assert.equal(app.get("chart.areaLabel.textContent"), "area 0.123");
  app.evaluate("notify(chart.shell, true); notify(chart.shell, false);");
  assert.equal(app.get("chart.canvas.width + chart.canvas.height"), 0);
  app.evaluate("notify(chart.shell, true);");
  assert.equal(app.get("chart.canvas.width"), 840);
  assert.equal(app.get("painted.join()"), "12,12");
  assert.equal(app.get("chart.hasEdit && chart.isReference"), true);
  app.evaluate("clearChartGrid(); notify(chart.shell, false); notify(chart.shell, true);");
  assert.equal(app.get("disconnected"), true);
  assert.equal(app.get("painted.length"), 2);
  assert.equal(app.get("chart.canvas.width"), 0);
});

test("late project setup and refresh cannot replace a newer folder", async () => {
  const first = deferred();
  const refreshed = deferred();
  const app = loadApp((cmd, { path }) => {
    if (cmd === "refresh_project") return refreshed.promise;
    if (path === "/first") return first.promise;
    return Promise.resolve({ path, setup: [], name: "second", canRun: true });
  });
  app.evaluate(`
    project = { path: "/initial" };
    const paths = ["/first", "/second"];
    tauri.dialog = { open: async () => paths.shift() };
    renderProject = (summary) => { project = summary; };
    addActivity = () => {};
    showToast = (error) => { throw new Error(error); };
  `);
  const pending = app.get("refreshProject")();
  const old = app.get("chooseProject")();
  await app.get("chooseProject")();
  first.resolve({ path: "/first", setup: [], canRun: true });
  refreshed.resolve({ path: "/initial", setup: [] });
  await Promise.all([old, pending]);
  assert.equal(app.get("project.path"), "/second");
});

test("binary and fallback transports preserve f64 points across multiple samples", () => {
  const decode = loadApp().get("decodeTransition");
  const data = {
    transition: "α + β",
    samples: [
      { sampleId: "é.wiff", points: [{ rt: 100.123456789, intensity: 0.000017654321 }] },
      { sampleId: "b.wiff", points: [{ rt: 0, intensity: 0 }, { rt: 2, intensity: Number.MIN_VALUE }] },
    ],
  };
  const header = new TextEncoder().encode(JSON.stringify({
    ...data, samples: data.samples.map((s) => ({ ...s, points: [] })),
  }));
  const bytes = new Uint8Array(4 + header.length + 8 + 3 * 16);
  const view = new DataView(bytes.buffer);
  view.setUint32(0, header.length, true);
  bytes.set(header, 4);
  let offset = 4 + header.length;
  for (const sample of data.samples) {
    view.setUint32(offset, sample.points.length, true);
    offset += 4;
    for (const point of sample.points) {
      view.setFloat64(offset, point.rt, true);
      view.setFloat64(offset + 8, point.intensity, true);
      offset += 16;
    }
  }
  for (const payload of [bytes.buffer, Array.from(bytes), data]) {
    assert.deepEqual(JSON.parse(JSON.stringify(decode(payload))), data);
  }
  assert.throws(() => decode([...bytes, 0]), /Unexpected plot data/);
  for (let i = 0; i < bytes.length; i++) assert.throws(() => decode(bytes.slice(0, i)));
  view.setUint32(4 + header.length, 0xffffffff, true);
  assert.throws(() => decode(bytes.buffer), /Incomplete plot data/);
});
