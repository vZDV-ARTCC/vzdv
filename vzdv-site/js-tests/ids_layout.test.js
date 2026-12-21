const test = require("node:test");
const assert = require("node:assert/strict");
const {
  PANELS, REMOVABLE_PANELS, PANEL_NAMES, LAYOUT_VERSION, GRID_COLUMNS, ARROW_KEYS, MESSAGES, defaultLayout,
  normalizeLayout, parseLayout, storageKey, savedLayout, layoutText, isDefaultLayout, readLayout, writeLayout,
  clearLayout, layoutWith, readingOrder, packLayout, movePanel, neighbour, keyMove, handleLabel, focusMessage,
  moveMessage, putBackMessage,
} = require("../../static/ids_layout.js");

// today's page in grid form (docs/design/ids-layout.md in vzdv-work)
const DEFAULT = {
  v: 1,
  cols: 24,
  panels: {
    kden: { x: 0, y: 0, w: 24, h: 23 },
    airports: { x: 0, y: 23, w: 24, h: 44 },
    plans: { x: 0, y: 67, w: 24, h: 24 },
    charts: { x: 0, y: 91, w: 8, h: 14 },
    weather: { x: 8, y: 91, w: 8, h: 14 },
  },
};

// a layout unlike the default in every panel, all within the limits
function arranged() {
  return {
    v: 1,
    cols: 24,
    panels: {
      kden: { x: 12, y: 0, w: 12, h: 30 },
      airports: { x: 0, y: 0, w: 12, h: 60 },
      plans: { x: 12, y: 30, w: 12, h: 30 },
      charts: { x: 0, y: 60, w: 6, h: 20 },
      weather: { x: 18, y: 60, w: 6, h: 10 },
    },
  };
}

test("the panels, the removable ones, the format version and the grid's columns", () => {
  assert.deepEqual(PANELS, ["kden", "airports", "plans", "charts", "weather"]);
  assert.deepEqual(REMOVABLE_PANELS, ["kden", "plans", "charts", "weather"]);
  assert.ok(!REMOVABLE_PANELS.includes("airports"));
  assert.ok(!PANELS.includes("ntml"));
  assert.equal(LAYOUT_VERSION, 1);
  assert.equal(GRID_COLUMNS, 24);
});

test("the default layout is today's page, a fresh copy each time", () => {
  assert.deepEqual(defaultLayout(), DEFAULT);
  const first = defaultLayout();
  first.panels.kden.x = 5;
  first.panels.charts.removed = true;
  assert.deepEqual(defaultLayout(), DEFAULT);
});

test("a valid layout is kept", () => {
  const layout = arranged();
  assert.deepEqual(normalizeLayout(layout), arranged());
  assert.deepEqual(parseLayout(JSON.stringify(layout)), arranged());
  assert.deepEqual(normalizeLayout(DEFAULT), DEFAULT);
});

test("a layout at the grid's limits is kept", () => {
  const layout = arranged();
  layout.panels.kden = { x: 23, y: 2000, w: 1, h: 500 };
  layout.panels.airports = { x: 0, y: 0, w: 24, h: 1 };
  assert.deepEqual(normalizeLayout(layout), layout);
});

test("an unknown panel is dropped, also ntml, which is no panel", () => {
  const layout = arranged();
  layout.panels.ntml = { x: 0, y: 0, w: 6, h: 20 };
  layout.panels.clock = { x: 0, y: 0, w: 4, h: 4 };
  const result = normalizeLayout(layout);
  assert.deepEqual(Object.keys(result.panels), PANELS);
  assert.deepEqual(result, arranged());
  // in saved text too, "__proto__" among them
  const text = JSON.stringify(layout).replace('"clock"', '"__proto__"');
  assert.ok(text.includes('"__proto__":{'));
  assert.deepEqual(parseLayout(text), arranged());
});

test("a panel missing from a saved layout gets its default place", () => {
  const layout = arranged();
  delete layout.panels.plans;
  delete layout.panels.weather;
  const expected = arranged();
  expected.panels.plans = { x: 0, y: 67, w: 24, h: 24 };
  expected.panels.weather = { x: 8, y: 91, w: 8, h: 14 };
  assert.deepEqual(normalizeLayout(layout), expected);
  // no panels at all: each at its default place
  assert.deepEqual(normalizeLayout({ v: 1, cols: 24, panels: {} }), DEFAULT);
  assert.deepEqual(normalizeLayout({ v: 1, cols: 24 }), DEFAULT);
});

test("a panel whose entry is no object, or has a value that is no number, gets its default place", () => {
  const layout = arranged();
  layout.panels.kden = "left";
  layout.panels.airports = null;
  layout.panels.plans = { x: "12", y: 30, w: 12, h: 30 };
  layout.panels.charts = { x: 0, y: 60, w: 6 };
  layout.panels.weather = { x: 18, y: NaN, w: 6, h: 10 };
  assert.deepEqual(normalizeLayout(layout), DEFAULT);
  const list = arranged();
  list.panels.kden = [0, 0, 24, 23];
  assert.deepEqual(normalizeLayout(list).panels.kden, DEFAULT.panels.kden);
});

test("values outside the grid are clamped, fractions rounded", () => {
  const layout = arranged();
  layout.panels.kden = { x: -3, y: -1, w: 0, h: 0 };
  layout.panels.airports = { x: 30, y: 2001, w: 40, h: 501 };
  layout.panels.plans = { x: 20, y: 30, w: 12, h: 30 };
  layout.panels.charts = { x: 1.4, y: 60.5, w: 5.6, h: 19.49 };
  layout.panels.weather = { x: 18, y: 1e9, w: 6, h: -1e9 };
  assert.deepEqual(normalizeLayout(layout).panels, {
    kden: { x: 0, y: 0, w: 1, h: 1 },
    airports: { x: 0, y: 2000, w: 24, h: 500 },
    // x + w <= 24: the panel keeps its width and moves left
    plans: { x: 12, y: 30, w: 12, h: 30 },
    charts: { x: 1, y: 61, w: 6, h: 19 },
    weather: { x: 18, y: 2000, w: 6, h: 1 },
  });
  for (const place of Object.values(normalizeLayout(layout).panels)) {
    for (const value of Object.values(place)) assert.ok(Number.isInteger(value));
    assert.ok(place.w >= 1 && place.x >= 0 && place.x + place.w <= 24);
    assert.ok(place.y >= 0 && place.y <= 2000 && place.h >= 1 && place.h <= 500);
  }
});

test("a layout of another version, of other columns, or no layout gives the default", () => {
  for (const value of [
    { ...arranged(), v: 2 },
    { ...arranged(), v: "1" },
    { ...arranged(), v: undefined },
    { ...arranged(), cols: 12 },
    { ...arranged(), cols: "24" },
    null,
    undefined,
    0,
    "layout",
    [arranged()],
  ]) {
    assert.deepEqual(normalizeLayout(value), DEFAULT);
  }
});

test("damaged text gives the default", () => {
  const text = JSON.stringify(arranged());
  for (const value of [text.slice(0, -1), "", "{", "null", "[]", "42", "\"layout\"", "undefined", null, undefined, 42, arranged()]) {
    assert.deepEqual(parseLayout(value), DEFAULT);
  }
  assert.deepEqual(parseLayout(text), arranged());
});

test("a removable panel's removed mark is kept with its place and size", () => {
  const layout = arranged();
  for (const name of REMOVABLE_PANELS) layout.panels[name].removed = true;
  const result = normalizeLayout(layout);
  for (const name of REMOVABLE_PANELS) {
    assert.deepEqual(result.panels[name], { ...arranged().panels[name], removed: true });
  }
  assert.deepEqual(parseLayout(JSON.stringify(layout)), result);
  // and clamped like any other place
  const clamped = arranged();
  clamped.panels.charts = { x: 30, y: 60, w: 6, h: 20, removed: true };
  assert.deepEqual(normalizeLayout(clamped).panels.charts, { x: 18, y: 60, w: 6, h: 20, removed: true });
});

test("a removed mark on the airport table, which cannot be removed, or of another value, is dropped", () => {
  const layout = arranged();
  layout.panels.airports.removed = true;
  layout.panels.kden.removed = "true";
  layout.panels.plans.removed = 1;
  layout.panels.charts.removed = false;
  layout.panels.weather.removed = null;
  layout.panels.weather.extra = "kept?";
  assert.deepEqual(normalizeLayout(layout), arranged());
});

test("the input is never changed", () => {
  const layout = arranged();
  layout.panels.ntml = { x: 0, y: 0, w: 6, h: 20 };
  layout.panels.kden = { x: -3, y: 1.5, w: 40, h: 0, removed: true };
  layout.panels.airports.removed = true;
  delete layout.panels.plans;
  const copy = JSON.parse(JSON.stringify(layout));
  const result = normalizeLayout(layout);
  assert.deepEqual(layout, copy);
  // nor does the result share an object with it
  result.panels.airports.x = 7;
  assert.equal(layout.panels.airports.x, 0);
  assert.notEqual(result.panels, layout.panels);
});

// ---- vzdv-work#77: the browser's copy, packing and the keyboard ----

// localStorage as the page uses it; `blocked` throws on every call, as a browser that keeps nothing
function fakeStorage(entries = {}, { blocked = false } = {}) {
  const data = new Map(Object.entries(entries));
  const check = () => {
    if (blocked) throw new Error("SecurityError");
  };
  return {
    data,
    getItem: (key) => (check(), data.has(key) ? data.get(key) : null),
    setItem: (key, value) => (check(), data.set(key, String(value))),
    removeItem: (key) => (check(), data.delete(key)),
  };
}

// No two panels share a cell, each is within the 24 columns, and each sits at the top or on a panel above it
// (packed upward, the design's Q1).
function assertTidy(layout, names = PANELS) {
  const places = names.map((name) => [name, layout.panels[name]]);
  for (const [name, p] of places) {
    assert.ok(p.x >= 0 && p.x + p.w <= GRID_COLUMNS && p.y >= 0, `${name} inside the grid`);
    for (const [other, q] of places) {
      if (other === name) continue;
      const overlap = p.x < q.x + q.w && q.x < p.x + p.w && p.y < q.y + q.h && q.y < p.y + p.h;
      assert.ok(!overlap, `${name} and ${other} overlap`);
    }
    const resting = p.y === 0 || places.some(([other, q]) => other !== name && p.x < q.x + q.w && q.x < p.x + p.w && q.y + q.h === p.y);
    assert.ok(resting, `${name} settled upward`);
  }
}

const place = (layout, name) => {
  const { x, y, w, h } = layout.panels[name];
  return [x, y, w, h];
};

test("the key of a controller's layout holds the format's version and the CID", () => {
  assert.equal(storageKey("1234567"), "vzdv.ids.layout.v1.1234567");
  assert.notEqual(storageKey("1234567"), storageKey("7654321"));
  assert.ok(storageKey("1234567").includes(`v${LAYOUT_VERSION}`));
  // signed out (the page needs a session, so only in theory)
  assert.equal(storageKey(""), "vzdv.ids.layout.v1");
  assert.equal(storageKey(undefined), "vzdv.ids.layout.v1");
});

test("save and restore: a layout kept in the browser comes back the same, as the same text", () => {
  const storage = fakeStorage();
  assert.equal(readLayout(storage, "1234567"), null);
  assert.equal(writeLayout(storage, "1234567", arranged()), true);
  assert.deepEqual(readLayout(storage, "1234567"), arranged());
  const text = storage.data.get("vzdv.ids.layout.v1.1234567");
  assert.equal(text, JSON.stringify(arranged()));
  // the same layout with its keys in another order is the same text
  const shuffled = { panels: {}, cols: 24, v: 1 };
  for (const name of [...PANELS].reverse()) {
    const { x, y, w, h } = arranged().panels[name];
    shuffled.panels[name] = { h, w, y, x };
  }
  assert.equal(layoutText(shuffled), text);
  // saving it again writes the same text
  writeLayout(storage, "1234567", readLayout(storage, "1234567"));
  assert.equal(storage.data.get("vzdv.ids.layout.v1.1234567"), text);
  // a removed mark (#82) is kept
  const removed = arranged();
  removed.panels.charts.removed = true;
  writeLayout(storage, "1234567", removed);
  assert.deepEqual(readLayout(storage, "1234567"), removed);
});

test("reset: the controller's layout is gone, the IDS's other choices and other controllers' layouts stay", () => {
  const storage = fakeStorage({
    "vzdv.ids.columns.1234567": "[\"wind\"]",
    "vzdv.ids.filter.1234567": "{\"traffic\":true}",
    "vzdv.ids.ntmlSidebar.1234567": "folded",
    "vzdv.ids.layout.v1.7654321": JSON.stringify(arranged()),
  });
  writeLayout(storage, "1234567", arranged());
  clearLayout(storage, "1234567");
  assert.equal(readLayout(storage, "1234567"), null);
  assert.equal(storage.data.has("vzdv.ids.layout.v1.1234567"), false);
  assert.deepEqual([...storage.data.keys()].sort(), [
    "vzdv.ids.columns.1234567", "vzdv.ids.filter.1234567", "vzdv.ids.layout.v1.7654321", "vzdv.ids.ntmlSidebar.1234567",
  ]);
  // nothing to clear, or storage blocked: no error
  clearLayout(storage, "1234567");
  clearLayout(fakeStorage({}, { blocked: true }), "1234567");
  clearLayout(null, "1234567");
});

test("each controller signed in on one browser has their own layout", () => {
  const storage = fakeStorage();
  writeLayout(storage, "1234567", arranged());
  assert.equal(readLayout(storage, "7654321"), null);
  const other = defaultLayout();
  other.panels.weather = { x: 16, y: 0, w: 8, h: 14 };
  writeLayout(storage, "7654321", other);
  assert.deepEqual(readLayout(storage, "1234567"), arranged());
  assert.deepEqual(readLayout(storage, "7654321"), normalizeLayout(other));
  clearLayout(storage, "7654321");
  assert.deepEqual(readLayout(storage, "1234567"), arranged());
});

test("a damaged layout, or one of an older or newer version, is none: the page is today's", () => {
  const text = JSON.stringify(arranged());
  for (const damaged of [
    null, undefined, "", "{", text.slice(0, -1), "null", "[]", "42", "\"layout\"", "undefined", "{}",
    JSON.stringify({ ...arranged(), v: 0 }),
    JSON.stringify({ ...arranged(), v: 2 }),
    JSON.stringify({ ...arranged(), v: "1" }),
    JSON.stringify({ ...arranged(), cols: 12 }),
    JSON.stringify({ v: 1, cols: 24 }),
    JSON.stringify({ v: 1, cols: 24, panels: [] }),
    JSON.stringify({ v: 1, cols: 24, panels: "kden" }),
    JSON.stringify([arranged()]),
  ]) {
    assert.equal(savedLayout(damaged), null, String(damaged));
    assert.equal(readLayout(fakeStorage(damaged == null ? {} : { "vzdv.ids.layout.v1.1234567": damaged }), "1234567"), null);
  }
  assert.deepEqual(savedLayout(text), arranged());
  // an entry the page cannot use is checked panel by panel, as normalizeLayout does
  const partly = arranged();
  partly.panels.kden = "left";
  partly.panels.ntml = { x: 0, y: 0, w: 6, h: 20 };
  assert.deepEqual(savedLayout(JSON.stringify(partly)).panels, { ...arranged().panels, kden: { x: 0, y: 0, w: 24, h: 23 } });
  // the prototype's key, without the version, is never read
  assert.equal(readLayout(fakeStorage({ "vzdv.ids.layout.1234567": text }), "1234567"), null);
  // a browser that keeps nothing: no layout, nothing kept, no error
  const blocked = fakeStorage({}, { blocked: true });
  assert.equal(readLayout(blocked, "1234567"), null);
  assert.equal(writeLayout(blocked, "1234567", arranged()), false);
  assert.equal(readLayout(null, "1234567"), null);
});

test("the default layout is recognised, whatever its text's order", () => {
  assert.equal(isDefaultLayout(defaultLayout()), true);
  assert.equal(isDefaultLayout(normalizeLayout(JSON.parse(JSON.stringify(DEFAULT)))), true);
  assert.equal(isDefaultLayout(arranged()), false);
  const moved = defaultLayout();
  moved.panels.weather.x = 9;
  assert.equal(isDefaultLayout(moved), false);
});

test("a layout with the grid's places keeps the entries of panels the page does not show, and removed marks", () => {
  const base = arranged();
  base.panels.charts.removed = true;
  const result = layoutWith(base, { airports: { x: 0, y: 5, w: 24, h: 44 }, charts: { x: 2, y: 3, w: 6, h: 20 } });
  assert.deepEqual(result.panels.airports, { x: 0, y: 5, w: 24, h: 44 });
  assert.deepEqual(result.panels.charts, { x: 2, y: 3, w: 6, h: 20, removed: true });
  assert.deepEqual(result.panels.kden, arranged().panels.kden);
  assert.deepEqual(base.panels.airports, arranged().panels.airports);
  // a name the layout does not know is not added
  assert.deepEqual(Object.keys(layoutWith(base, { ntml: { x: 0, y: 0, w: 1, h: 1 } }).panels), PANELS);
});

test("panels settle upward in reading order", () => {
  const loose = defaultLayout();
  loose.panels.kden.y = 10;
  loose.panels.airports.y = 40;
  loose.panels.charts = { x: 0, y: 200, w: 8, h: 14 };
  loose.panels.weather = { x: 16, y: 300, w: 8, h: 14 };
  const packed = packLayout(loose);
  assert.deepEqual(place(packed, "kden"), [0, 0, 24, 23]);
  assert.deepEqual(place(packed, "airports"), [0, 23, 24, 44]);
  assert.deepEqual(place(packed, "plans"), [0, 67, 24, 24]);
  assert.deepEqual(place(packed, "charts"), [0, 91, 8, 14]);
  assert.deepEqual(place(packed, "weather"), [16, 91, 8, 14]);
  assertTidy(packed);
  // the default is packed already; the input is not changed
  assert.deepEqual(packLayout(defaultLayout()), DEFAULT);
  assert.equal(loose.panels.kden.y, 10);
  // reading order: top to bottom, then left to right
  assert.deepEqual(readingOrder(packed), ["kden", "airports", "plans", "charts", "weather"]);
  // a panel the page does not show takes no room and is not moved
  const withoutKden = packLayout(loose, ["airports", "plans", "charts", "weather"]);
  assert.deepEqual(place(withoutKden, "airports"), [0, 0, 24, 44]);
  assert.deepEqual(place(withoutKden, "kden"), [0, 10, 24, 23]);
});

test("a panel put on others pushes them down, then all settle", () => {
  const result = movePanel(defaultLayout(), "weather", { x: 8, y: 0 });
  assert.deepEqual(place(result, "weather"), [8, 0, 8, 14]);
  assert.deepEqual(place(result, "kden"), [0, 14, 24, 23]);
  assertTidy(result);
});

test("the panel over and under another", () => {
  const layout = defaultLayout();
  assert.equal(neighbour(layout, "kden", "up"), null);
  assert.equal(neighbour(layout, "kden", "down"), "airports");
  assert.equal(neighbour(layout, "plans", "up"), "airports");
  assert.equal(neighbour(layout, "plans", "down"), "charts");
  assert.equal(neighbour(layout, "weather", "up"), "plans");
  assert.equal(neighbour(layout, "weather", "down"), null);
});

test("the keyboard: Left and Right move a panel one column, and stop at the edges", () => {
  const start = defaultLayout();
  const right = keyMove(start, "charts", "ArrowRight");
  assert.deepEqual(place(right.layout, "charts"), [1, 91, 8, 14]);
  // weather beside it made room: below it
  assert.deepEqual(place(right.layout, "weather"), [8, 105, 8, 14]);
  assert.equal(right.edge, null);
  assertTidy(right.layout);
  assert.equal(moveMessage("charts", "ArrowRight", right, right.layout.panels.charts), "Charts lookup: column 2, row 92.");
  const back = keyMove(right.layout, "charts", "ArrowLeft");
  assert.deepEqual(place(back.layout, "charts"), [0, 91, 8, 14]);
  // at the left edge nothing moves, and it says so
  const edge = keyMove(start, "charts", "ArrowLeft");
  assert.equal(edge.layout, start);
  assert.equal(edge.edge, "left");
  assert.equal(moveMessage("charts", "ArrowLeft", edge, start.panels.charts), "Charts lookup is at the left edge.");
  // a panel 24 columns wide is at both edges
  assert.equal(keyMove(start, "airports", "ArrowRight").edge, "right");
  assert.equal(keyMove(start, "airports", "ArrowLeft").edge, "left");
  assert.equal(moveMessage("airports", "ArrowRight", { edge: "right", past: null }, start.panels.airports), "Airport table is at the right edge.");
  // weather steps right to the last column and no further
  let layout = start;
  for (let i = 0; i < 8; i++) layout = keyMove(layout, "weather", "ArrowRight").layout;
  assert.deepEqual(place(layout, "weather"), [16, 91, 8, 14]);
  const last = keyMove(layout, "weather", "ArrowRight");
  assert.equal(last.edge, "right");
  assert.equal(last.layout, layout);
});

test("the keyboard: Down puts a panel below the panel under it, Up above the panel over it", () => {
  const start = defaultLayout();
  const down = keyMove(start, "kden", "ArrowDown");
  assert.equal(down.past, "airports");
  assert.deepEqual(place(down.layout, "airports"), [0, 0, 24, 44]);
  assert.deepEqual(place(down.layout, "kden"), [0, 44, 24, 23]);
  assert.deepEqual(place(down.layout, "plans"), [0, 67, 24, 24]);
  assertTidy(down.layout);
  assert.equal(moveMessage("kden", "ArrowDown", down, down.layout.panels.kden), "KDEN corridors and gates: column 1, row 45, below Airport table.");
  // and back up
  const up = keyMove(down.layout, "kden", "ArrowUp");
  assert.equal(up.past, "airports");
  assert.deepEqual(up.layout, start);
  assert.equal(moveMessage("kden", "ArrowUp", up, up.layout.panels.kden), "KDEN corridors and gates: column 1, row 1, above Airport table.");
  // nothing above the top panel, nothing below the last
  const top = keyMove(start, "kden", "ArrowUp");
  assert.equal(top.layout, start);
  assert.equal(top.past, null);
  assert.equal(moveMessage("kden", "ArrowUp", top, start.panels.kden), "Nothing above KDEN corridors and gates.");
  const bottom = keyMove(start, "weather", "ArrowDown");
  assert.equal(bottom.layout, start);
  assert.equal(moveMessage("weather", "ArrowDown", bottom, start.panels.weather), "Nothing below Weather lookup.");
  // a narrow panel goes above the wide one over it; its neighbour stays below
  const weatherUp = keyMove(start, "weather", "ArrowUp");
  assert.equal(weatherUp.past, "plans");
  assert.deepEqual(place(weatherUp.layout, "weather"), [8, 67, 8, 14]);
  assert.deepEqual(place(weatherUp.layout, "plans"), [0, 81, 24, 24]);
  assert.deepEqual(place(weatherUp.layout, "charts"), [0, 105, 8, 14]);
  assertTidy(weatherUp.layout);
  // the input is never changed
  assert.deepEqual(start, DEFAULT);
});

test("the keyboard: any run of arrow keys keeps the panels inside the grid, apart and settled", () => {
  // a fixed sequence (a linear congruential generator), so a failure can be replayed
  let seed = 77;
  const next = (n) => {
    seed = (seed * 1103515245 + 12345) % 2147483648;
    return seed % n;
  };
  for (const names of [PANELS, ["airports", "plans", "charts", "weather"]]) {
    let layout = packLayout(defaultLayout(), names);
    for (let i = 0; i < 400; i++) {
      const name = names[next(names.length)];
      const key = ARROW_KEYS[next(ARROW_KEYS.length)];
      const before = layoutText(layout);
      const result = keyMove(layout, name, key, names);
      assertTidy(result.layout, names);
      // sizes never change (resizing is #78), and a move that moves nothing gives the same object
      for (const other of names) {
        assert.equal(result.layout.panels[other].w, layout.panels[other].w);
        assert.equal(result.layout.panels[other].h, layout.panels[other].h);
      }
      if (result.layout === layout) assert.equal(layoutText(layout), before);
      // the result is packed already: packing it again changes nothing (what the library is given, it keeps)
      assert.equal(layoutText(packLayout(result.layout, names)), layoutText(result.layout));
      layout = result.layout;
    }
  }
});

test("the handle's spoken name holds the panel's name and size; the messages its place", () => {
  const start = defaultLayout();
  for (const name of PANELS) {
    assert.ok(handleLabel(name, start.panels[name]).startsWith(PANEL_NAMES[name]));
  }
  assert.equal(handleLabel("kden", start.panels.kden), "KDEN corridors and gates, 24 wide, 23 tall");
  assert.equal(focusMessage("kden", start.panels.kden), "KDEN corridors and gates: column 1, row 1, 24 wide, 23 tall.");
  assert.equal(putBackMessage("weather", start.panels.weather), "Weather lookup put back: column 9, row 92, 8 wide, 14 tall.");
  assert.deepEqual(PANEL_NAMES, {
    kden: "KDEN corridors and gates", airports: "Airport table", plans: "Flight plans", charts: "Charts lookup", weather: "Weather lookup",
  });
  assert.equal(MESSAGES.saved, "Layout saved");
});
