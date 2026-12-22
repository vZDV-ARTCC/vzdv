const test = require("node:test");
const assert = require("node:assert/strict");
const {
  PANELS, REMOVABLE_PANELS, PANEL_NAMES, SMALLEST, LAYOUT_VERSION, GRID_COLUMNS, ARROW_KEYS, MESSAGES, defaultLayout,
  normalizeLayout, parseLayout, storageKey, savedLayout, layoutText, isDefaultLayout, readLayout, writeLayout,
  clearLayout, layoutWith, readingOrder, packLayout, movePanel, neighbour, keyMove, handleLabel, focusMessage,
  moveMessage, putBackMessage, keyResize, resizeMessage, contentRows, listHeight, fitLayout, plansHeightKey,
  readPlansHeight, forgetPlansHeight, plansRows, startLayout, ROW_HEIGHT, PANEL_MARGIN, syncKey, readSync, writeSync,
  accountCopy, pickLayout, isRemoved, shownPanels, removePanel, bringBack, removedMessage, backMessage,
  MAX_OWN, MAX_NAME, NAME_MESSAGES, nameProblem, normalizeOwn, normalizeDocument, splitDocument, joinDocument, ownLayout,
  saveOwn, renameOwn, deleteOwn, shownLayout, shownKey, readShown, writeShown, ownSavedMessage, renamedMessage,
  deletedMessage, chosenMessage, useFloors, resizeFloor, facilityLayouts, isOwnArrangement, replaceQuestion,
  DOCKS, DOCK_SIZES, isDocked, gridPanels, dockPanels, dockSize, withDockSize, flatWidths, pinPanel, unpinPanel, dockKey,
  dockResize, dockSizeKey, drawDocks, foldKey, readFolded, writeFolded, pinnedMessage, inGridMessage, dockedFocusMessage,
  dockMoveMessage, dockResizeMessage, pinnedArrowMessage, noRoomMessage, foldMessage, autoFoldMessage, dockSizeMessage,
} = require("../../static/ids_layout.js");

// NTML's default (vzdv-work#105): pinned on the right edge, first, where #83 put the sidebar
const NTML = Object.freeze({ x: 16, y: 0, w: 8, h: 30, dock: "right", i: 0 });

// today's page in grid form (docs/design/ids-layout.md in vzdv-work)
const DEFAULT = {
  v: 1,
  cols: 24,
  panels: {
    warnings: { x: 0, y: 0, w: 24, h: 12 },
    kden: { x: 0, y: 12, w: 24, h: 23 },
    airports: { x: 0, y: 35, w: 24, h: 44 },
    plans: { x: 0, y: 79, w: 24, h: 24 },
    charts: { x: 0, y: 103, w: 8, h: 14 },
    weather: { x: 8, y: 103, w: 8, h: 14 },
    ntml: { ...NTML },
  },
};

// the weather warnings (vzdv-work#108) pinned away, for the layouts here whose numbers are the other panels'
const WARNINGS = Object.freeze({ x: 0, y: 0, w: 24, h: 12, dock: "bottom", i: 0 });

// a layout unlike the default in every panel, all within the limits and no smaller than the smallest sizes
function arranged() {
  return {
    v: 1,
    cols: 24,
    panels: {
      warnings: { ...WARNINGS },
      kden: { x: 12, y: 0, w: 12, h: 30 },
      airports: { x: 0, y: 0, w: 12, h: 60 },
      plans: { x: 10, y: 60, w: 14, h: 30 },
      charts: { x: 0, y: 60, w: 6, h: 20 },
      weather: { x: 12, y: 30, w: 6, h: 10 },
      ntml: { ...NTML },
    },
  };
}

test("the panels, the removable ones, the format version and the grid's columns", () => {
  // NTML is a panel since #105, and can be removed like the others
  // and the weather warnings are one since #108 (`weather` is the weather lookup)
  assert.deepEqual(PANELS, ["warnings", "kden", "airports", "plans", "charts", "weather", "ntml"]);
  assert.deepEqual(REMOVABLE_PANELS, ["warnings", "kden", "plans", "charts", "weather", "ntml"]);
  assert.equal(PANEL_NAMES.ntml, "NTML");
  assert.equal(PANEL_NAMES.warnings, "Weather warnings");
  assert.ok(!REMOVABLE_PANELS.includes("airports"));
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
  layout.panels.kden = { x: 12, y: 2000, w: 12, h: 500 };
  layout.panels.airports = { x: 0, y: 0, w: 24, h: 18 };
  layout.panels.charts = { x: 18, y: 0, w: 6, h: 10 };
  assert.deepEqual(normalizeLayout(layout), layout);
});

test("each panel's smallest size is the design's; a saved layout is never smaller (vzdv-work#78)", () => {
  assert.deepEqual(SMALLEST, {
    kden: { w: 12, h: 12 }, airports: { w: 12, h: 18 }, plans: { w: 14, h: 12 }, charts: { w: 6, h: 10 }, weather: { w: 6, h: 10 },
    ntml: { w: 6, h: 12 }, warnings: { w: 6, h: 6 },
  });
  const layout = arranged();
  for (const name of PANELS) layout.panels[name] = { x: 23, y: 0, w: 1, h: 1 };
  const result = normalizeLayout(layout);
  for (const name of PANELS) {
    // the smallest size, and still inside the grid: the panel moves left to keep its width
    assert.deepEqual(result.panels[name], { x: 24 - SMALLEST[name].w, y: 0, w: SMALLEST[name].w, h: SMALLEST[name].h });
  }
  // the default is above every smallest size
  for (const name of PANELS) {
    assert.ok(DEFAULT.panels[name].w >= SMALLEST[name].w && DEFAULT.panels[name].h >= SMALLEST[name].h);
  }
});

test("an unknown panel is dropped (ntml is a panel since #105)", () => {
  const layout = arranged();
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
  expected.panels.plans = { x: 0, y: 79, w: 24, h: 24 };
  expected.panels.weather = { x: 8, y: 103, w: 8, h: 14 };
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
  layout.panels.warnings = { x: 0, y: 0, w: 24 };
  assert.deepEqual(normalizeLayout(layout), DEFAULT);
  const list = arranged();
  list.panels.kden = [0, 0, 24, 23];
  assert.deepEqual(normalizeLayout(list).panels.kden, DEFAULT.panels.kden);
});

test("values outside the grid are clamped, fractions rounded", () => {
  const layout = arranged();
  layout.panels.kden = { x: -3, y: -1, w: 0, h: 0 };
  layout.panels.airports = { x: 30, y: 2001, w: 40, h: 501 };
  layout.panels.plans = { x: 20, y: 30, w: 14, h: 30 };
  layout.panels.charts = { x: 1.4, y: 60.5, w: 5.6, h: 19.49 };
  layout.panels.weather = { x: 18, y: 1e9, w: 6, h: -1e9 };
  assert.deepEqual(normalizeLayout(layout).panels, {
    warnings: { ...WARNINGS },
    // up to the smallest size (vzdv-work#78)
    kden: { x: 0, y: 0, w: 12, h: 12 },
    airports: { x: 0, y: 2000, w: 24, h: 500 },
    // x + w <= 24: the panel keeps its width and moves left
    plans: { x: 10, y: 30, w: 14, h: 30 },
    charts: { x: 1, y: 61, w: 6, h: 19 },
    weather: { x: 18, y: 2000, w: 6, h: 10 },
    ntml: { ...NTML },
  });
  for (const place of Object.values(normalizeLayout(layout).panels)) {
    for (const [key, value] of Object.entries(place)) if (key !== "dock") assert.ok(Number.isInteger(value));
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
// (packed upward, the design's Q1). A panel pinned to an edge (#105) is not in the grid.
function assertTidy(layout, names = PANELS) {
  const places = names.filter((name) => !layout.panels[name].dock).map((name) => [name, layout.panels[name]]);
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
    const { x, y, w, h, dock, i } = arranged().panels[name];
    shuffled.panels[name] = dock ? { i, dock, h, w, y, x } : { h, w, y, x };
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
  partly.panels.ntml = "right";
  assert.deepEqual(savedLayout(JSON.stringify(partly)).panels, { ...arranged().panels, kden: { x: 0, y: 12, w: 24, h: 23 } });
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
  assert.deepEqual(place(packed, "kden"), [0, 12, 24, 23]);
  assert.deepEqual(place(packed, "airports"), [0, 35, 24, 44]);
  assert.deepEqual(place(packed, "plans"), [0, 79, 24, 24]);
  assert.deepEqual(place(packed, "charts"), [0, 103, 8, 14]);
  assert.deepEqual(place(packed, "weather"), [16, 103, 8, 14]);
  assertTidy(packed);
  // the default is packed already; the input is not changed
  assert.deepEqual(packLayout(defaultLayout()), DEFAULT);
  assert.equal(loose.panels.kden.y, 10);
  // reading order: top to bottom, then left to right
  assert.deepEqual(readingOrder(packed), ["warnings", "kden", "airports", "plans", "charts", "weather"]);
  // a panel the page does not show takes no room and is not moved
  const withoutKden = packLayout(loose, ["airports", "plans", "charts", "weather"]);
  assert.deepEqual(place(withoutKden, "airports"), [0, 0, 24, 44]);
  assert.deepEqual(place(withoutKden, "kden"), [0, 10, 24, 23]);
});

test("a panel put on others pushes them down, then all settle", () => {
  const result = movePanel(defaultLayout(), "weather", { x: 8, y: 0 });
  assert.deepEqual(place(result, "weather"), [8, 0, 8, 14]);
  assert.deepEqual(place(result, "kden"), [0, 26, 24, 23]);
  assertTidy(result);
});

test("the panel over and under another", () => {
  const layout = defaultLayout();
  assert.equal(neighbour(layout, "warnings", "up"), null);
  assert.equal(neighbour(layout, "kden", "up"), "warnings");
  assert.equal(neighbour(layout, "kden", "down"), "airports");
  assert.equal(neighbour(layout, "plans", "up"), "airports");
  assert.equal(neighbour(layout, "plans", "down"), "charts");
  assert.equal(neighbour(layout, "weather", "up"), "plans");
  assert.equal(neighbour(layout, "weather", "down"), null);
});

test("the keyboard: Left and Right move a panel one column, and stop at the edges", () => {
  const start = defaultLayout();
  const right = keyMove(start, "charts", "ArrowRight");
  assert.deepEqual(place(right.layout, "charts"), [1, 103, 8, 14]);
  // weather beside it made room: below it
  assert.deepEqual(place(right.layout, "weather"), [8, 117, 8, 14]);
  assert.equal(right.edge, null);
  assertTidy(right.layout);
  assert.equal(moveMessage("charts", "ArrowRight", right, right.layout.panels.charts), "Charts lookup: column 2, row 104.");
  const back = keyMove(right.layout, "charts", "ArrowLeft");
  assert.deepEqual(place(back.layout, "charts"), [0, 103, 8, 14]);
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
  assert.deepEqual(place(layout, "weather"), [16, 103, 8, 14]);
  const last = keyMove(layout, "weather", "ArrowRight");
  assert.equal(last.edge, "right");
  assert.equal(last.layout, layout);
});

test("the keyboard: Down puts a panel below the panel under it, Up above the panel over it", () => {
  const start = defaultLayout();
  const down = keyMove(start, "kden", "ArrowDown");
  assert.equal(down.past, "airports");
  assert.deepEqual(place(down.layout, "airports"), [0, 12, 24, 44]);
  assert.deepEqual(place(down.layout, "kden"), [0, 56, 24, 23]);
  assert.deepEqual(place(down.layout, "plans"), [0, 79, 24, 24]);
  assertTidy(down.layout);
  assert.equal(moveMessage("kden", "ArrowDown", down, down.layout.panels.kden), "KDEN corridors and gates: column 1, row 57, below Airport table.");
  // and back up
  const up = keyMove(down.layout, "kden", "ArrowUp");
  assert.equal(up.past, "airports");
  assert.deepEqual(up.layout, start);
  assert.equal(moveMessage("kden", "ArrowUp", up, up.layout.panels.kden), "KDEN corridors and gates: column 1, row 13, above Airport table.");
  // nothing above the top panel, nothing below the last
  const top = keyMove(start, "warnings", "ArrowUp");
  assert.equal(top.layout, start);
  assert.equal(top.past, null);
  assert.equal(moveMessage("warnings", "ArrowUp", top, start.panels.warnings), "Nothing above Weather warnings.");
  const bottom = keyMove(start, "weather", "ArrowDown");
  assert.equal(bottom.layout, start);
  assert.equal(moveMessage("weather", "ArrowDown", bottom, start.panels.weather), "Nothing below Weather lookup.");
  // a narrow panel goes above the wide one over it; its neighbour stays below
  const weatherUp = keyMove(start, "weather", "ArrowUp");
  assert.equal(weatherUp.past, "plans");
  assert.deepEqual(place(weatherUp.layout, "weather"), [8, 79, 8, 14]);
  assert.deepEqual(place(weatherUp.layout, "plans"), [0, 93, 24, 24]);
  assert.deepEqual(place(weatherUp.layout, "charts"), [0, 117, 8, 14]);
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
      // sizes never change (resizing has its own keys, Shift), and a move that moves nothing gives the same object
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
  assert.equal(focusMessage("kden", start.panels.kden), "KDEN corridors and gates: column 1, row 13, 24 wide, 23 tall.");
  assert.equal(putBackMessage("weather", start.panels.weather), "Weather lookup put back: column 9, row 104, 8 wide, 14 tall.");
  assert.deepEqual(PANEL_NAMES, {
    warnings: "Weather warnings", kden: "KDEN corridors and gates", airports: "Airport table", plans: "Flight plans", charts: "Charts lookup", weather: "Weather lookup", ntml: "NTML",
  });
  assert.equal(MESSAGES.saved, "Layout saved");
});

// ---- vzdv-work#78: resizing, the smallest sizes, the content rule, the take-over from #72 ----

const RESIZE_KEYS = ["ArrowRight", "ArrowLeft", "ArrowDown", "ArrowUp"];

test("the keyboard: Shift + Right and Left make a panel one column wider or narrower, Down and Up one row taller or shorter", () => {
  const start = defaultLayout();
  const narrower = keyResize(start, "kden", "ArrowLeft");
  assert.equal(narrower.limit, null);
  assert.deepEqual(place(narrower.layout, "kden"), [0, 12, 23, 23]);
  assert.equal(resizeMessage("kden", narrower, narrower.layout.panels.kden), "KDEN corridors and gates: 23 wide, 23 tall.");
  const wider = keyResize(narrower.layout, "kden", "ArrowRight");
  assert.deepEqual(wider.layout, start);
  assert.equal(resizeMessage("kden", wider, wider.layout.panels.kden), "KDEN corridors and gates: 24 wide, 23 tall.");
  // taller: the panels under it move down by the row; shorter: they move up again
  const taller = keyResize(start, "kden", "ArrowDown");
  assert.deepEqual(place(taller.layout, "kden"), [0, 12, 24, 24]);
  assert.deepEqual(place(taller.layout, "airports"), [0, 36, 24, 44]);
  assert.deepEqual(place(taller.layout, "weather"), [8, 104, 8, 14]);
  assertTidy(taller.layout);
  assert.deepEqual(keyResize(taller.layout, "kden", "ArrowUp").layout, start);
  // a panel growing beside another: that one gives up the column, its right edge staying put (the owner's
  // rework of #77, 2026-12-21; before it, the weather lookup moved below at its own width)
  const charts = keyResize(start, "charts", "ArrowRight");
  assert.deepEqual(place(charts.layout, "charts"), [0, 103, 9, 14]);
  assert.deepEqual(place(charts.layout, "weather"), [9, 103, 7, 14]);
  assertTidy(charts.layout);
  // the input is never changed
  assert.deepEqual(start, DEFAULT);
});

test("the keyboard: a resize stops at the smallest size, at the grid's width and at the right edge, and says so", () => {
  for (const name of PANELS) {
    let layout = defaultLayout();
    let result;
    // narrower until it stops: at its smallest width
    for (let i = 0; i < 30; i++) {
      result = keyResize(layout, name, "ArrowLeft");
      if (result.layout === layout) break;
      layout = result.layout;
    }
    assert.equal(layout.panels[name].w, SMALLEST[name].w);
    assert.equal(result.limit, "smallest width");
    assert.equal(resizeMessage(name, result, layout.panels[name]), `${PANEL_NAMES[name]} is at its smallest width.`);
    // shorter until it stops: at its smallest height
    for (let i = 0; i < 60; i++) {
      result = keyResize(layout, name, "ArrowUp");
      if (result.layout === layout) break;
      layout = result.layout;
    }
    assert.equal(layout.panels[name].h, SMALLEST[name].h);
    assert.equal(result.limit, "smallest height");
    assert.equal(resizeMessage(name, result, layout.panels[name]), `${PANEL_NAMES[name]} is at its smallest height.`);
  }
  assert.equal(resizeMessage("kden", { limit: "smallest width" }, null), "KDEN corridors and gates is at its smallest width.");
  // 24 columns: the largest width
  const full = keyResize(defaultLayout(), "airports", "ArrowRight");
  assert.equal(full.limit, "largest width");
  assert.equal(resizeMessage("airports", full, null), "Airport table is at its largest width.");
  // at the right edge, narrower than the grid: no wider
  const right = defaultLayout();
  right.panels.weather.x = 16;
  const edge = keyResize(right, "weather", "ArrowRight");
  assert.equal(edge.limit, "right edge");
  assert.equal(edge.layout, right);
  assert.equal(resizeMessage("weather", edge, null), "Weather lookup is at the right edge.");
  // 500 rows: the largest height
  const tall = defaultLayout();
  tall.panels.weather.h = 500;
  const tallest = keyResize(tall, "weather", "ArrowDown");
  assert.equal(tallest.limit, "largest height");
  assert.equal(resizeMessage("weather", tallest, null), "Weather lookup is at its largest height.");
});

test("the keyboard: any run of moves and resizes keeps the panels inside the grid, apart, settled, and no smaller than their smallest", () => {
  let seed = 78;
  const next = (n) => {
    seed = (seed * 1103515245 + 12345) % 2147483648;
    return seed % n;
  };
  const six = PANELS.filter((name) => name !== "warnings");
  for (const names of [six, ["airports", "plans", "charts", "weather"], PANELS]) {
    let layout = packLayout(defaultLayout(), names);
    for (let i = 0; i < 600; i++) {
      const name = names[next(names.length)];
      const resize = next(2) === 0;
      const result = resize ? keyResize(layout, name, RESIZE_KEYS[next(4)], names) : keyMove(layout, name, ARROW_KEYS[next(4)], names);
      assertTidy(result.layout, names);
      for (const other of PANELS) {
        assert.ok(result.layout.panels[other].w >= SMALLEST[other].w && result.layout.panels[other].h >= SMALLEST[other].h);
      }
      // only the panel resized changes size; in the third run, whose sequence widens panels beside others, those
      // may give up width too (the owner's rework of #77), and nothing else
      for (const other of names.filter((n) => n !== name)) {
        const gave = names === PANELS && resize && result.layout.panels[other].w < layout.panels[other].w;
        if (!gave) assert.equal(result.layout.panels[other].w, layout.panels[other].w);
        assert.equal(result.layout.panels[other].h, layout.panels[other].h);
      }
      assert.equal(layoutText(packLayout(result.layout, names)), layoutText(result.layout));
      layout = result.layout;
    }
  }
});

test("saved sizes: a resized layout kept in the browser comes back with its sizes", () => {
  const storage = fakeStorage();
  let layout = defaultLayout();
  for (let i = 0; i < 6; i++) layout = keyResize(layout, "plans", "ArrowLeft").layout;
  for (let i = 0; i < 4; i++) layout = keyResize(layout, "plans", "ArrowDown").layout;
  layout = keyResize(layout, "charts", "ArrowLeft").layout;
  assert.ok(writeLayout(storage, "1234567", layout));
  const back = readLayout(storage, "1234567");
  assert.deepEqual(back, layout);
  assert.deepEqual(place(back, "plans"), [0, 79, 18, 28]);
  assert.deepEqual(place(back, "charts"), [0, 107, 7, 14]);
  assert.ok(!isDefaultLayout(back));
  // reset: the default sizes again
  clearLayout(storage, "1234567");
  assert.equal(readLayout(storage, "1234567"), null);
});

test("the content rule: a panel is never taller than its content, and at most its saved height", () => {
  // a panel of h rows shows h * 16 - 16 px: the margins are 8 px above and below
  assert.equal(ROW_HEIGHT, 16);
  assert.equal(PANEL_MARGIN, 8);
  assert.equal(contentRows(16 * 23 - 16, 23), 23);
  assert.equal(contentRows(16 * 23 - 15, 23), 23);
  assert.equal(contentRows(16 * 10 - 16, 23), 10);
  assert.equal(contentRows(16 * 10 - 17, 23), 10);
  assert.equal(contentRows(16 * 10 - 16 + 1, 23), 11);
  // never taller than saved, never less than a row
  assert.equal(contentRows(5000, 23), 23);
  assert.equal(contentRows(0, 23), 1);
  assert.equal(contentRows(-4, 23), 1);
  // a closed flight plan list (its summary, about 34 px): 4 rows, whatever is saved
  assert.equal(contentRows(34, 24), 4);
  assert.equal(contentRows(34, 60), 4);
});

test("the content rule: a shorter panel lets the panels under it move up, and they move down when it grows again", () => {
  const saved = defaultLayout();
  // the flight plans hold less than their 24 rows: 4 rows (the list closed)
  const closed = fitLayout(saved, { plans: 4 });
  assert.deepEqual(place(closed, "plans"), [0, 79, 24, 4]);
  assert.deepEqual(place(closed, "charts"), [0, 83, 8, 14]);
  assert.deepEqual(place(closed, "weather"), [8, 83, 8, 14]);
  assertTidy(closed);
  // the rows come back: up to the height chosen, not past it
  const open = fitLayout(saved, { plans: 40 });
  assert.deepEqual(open, saved);
  const some = fitLayout(saved, { plans: 15 });
  assert.deepEqual(place(some, "plans"), [0, 79, 24, 15]);
  assert.deepEqual(place(some, "charts"), [0, 94, 8, 14]);
  // the saved layout itself never changes
  assert.deepEqual(saved, DEFAULT);
  // several at once, beside each other: each column of panels closes up on its own
  const arrangedLayout = arranged();
  const fitted = fitLayout(arrangedLayout, { kden: 5, airports: 20, weather: 3, charts: 20, plans: 30 });
  assert.deepEqual(place(fitted, "kden"), [12, 0, 12, 5]);
  assert.deepEqual(place(fitted, "weather"), [12, 5, 6, 3]);
  assert.deepEqual(place(fitted, "airports"), [0, 0, 12, 20]);
  assert.deepEqual(place(fitted, "plans"), [10, 20, 14, 30]);
  assert.deepEqual(place(fitted, "charts"), [0, 20, 6, 20]);
  assertTidy(fitted);
  // a panel the page does not show keeps its entry and takes no room
  const withoutKden = fitLayout(saved, { airports: 10 }, ["airports", "plans", "charts", "weather"]);
  assert.deepEqual(place(withoutKden, "airports"), [0, 0, 24, 10]);
  assert.deepEqual(place(withoutKden, "kden"), [0, 12, 24, 23]);
  assert.deepEqual(place(withoutKden, "plans"), [0, 10, 24, 24]);
});

test("the content rule: an inner list takes what the panel's height leaves it, never less than three rows", () => {
  // 24 rows: 368 px of content; the summary and switches take 80 px
  assert.equal(listHeight(24, 80), 288);
  assert.equal(listHeight(30, 80), 384);
  // the smallest Flight plans panel, 12 rows
  assert.equal(listHeight(12, 80), 96);
  assert.equal(listHeight(12, 400), 48);
  assert.equal(listHeight(10, -5), 144);
});

test("the take-over from #72: the overview's list height is read, the airport page's left alone", () => {
  assert.equal(plansHeightKey("1234567"), "vzdv.ids.planHeight.1234567");
  assert.equal(plansHeightKey(""), "vzdv.ids.planHeight");
  const storage = fakeStorage({
    "vzdv.ids.planHeight.1234567": JSON.stringify({ overview: 300.4, airport: 500 }),
    "vzdv.ids.planHeight.7654321": JSON.stringify({ airport: 200 }),
    "vzdv.ids.planHeight.1111111": "not json",
    "vzdv.ids.planHeight.2222222": JSON.stringify({ overview: -5 }),
    "vzdv.ids.planHeight.3333333": JSON.stringify([300]),
  });
  assert.equal(readPlansHeight(storage, "1234567"), 300);
  for (const user of ["7654321", "1111111", "2222222", "3333333", "9999999"]) assert.equal(readPlansHeight(storage, user), null);
  assert.equal(readPlansHeight(fakeStorage({}, { blocked: true }), "1234567"), null);
  assert.equal(readPlansHeight(null, "1234567"), null);
  // Reset to default forgets the overview's height; the airport page's stays, other controllers' too
  forgetPlansHeight(storage, "1234567");
  assert.deepEqual(JSON.parse(storage.data.get("vzdv.ids.planHeight.1234567")), { airport: 500 });
  forgetPlansHeight(storage, "7654321");
  assert.deepEqual(JSON.parse(storage.data.get("vzdv.ids.planHeight.7654321")), { airport: 200 });
  const only = fakeStorage({ "vzdv.ids.planHeight.1234567": JSON.stringify({ overview: 300 }) });
  forgetPlansHeight(only, "1234567");
  assert.equal(only.data.has("vzdv.ids.planHeight.1234567"), false);
  forgetPlansHeight(fakeStorage({}, { blocked: true }), "1234567");
});

test("the take-over from #72: the Flight plans panel is as tall as the list #72 left, with the rest of the panel", () => {
  // 300 px of list under 82 px of summary, switches and edges: 382 px of content, 25 rows
  assert.equal(plansRows(82, 300), 25);
  assert.equal(plansRows(82, 302), 25);
  assert.equal(plansRows(82, 303), 26);
  // never under the smallest size nor over the grid's
  assert.equal(plansRows(82, 20), SMALLEST.plans.h);
  assert.equal(plansRows(82, 1e6), 500);
  // the start layout: the default with that panel, the lookups under it moved to fit
  const start = startLayout(30);
  assert.deepEqual(place(start, "plans"), [0, 79, 24, 30]);
  assert.deepEqual(place(start, "charts"), [0, 109, 8, 14]);
  assert.deepEqual(place(start, "weather"), [8, 109, 8, 14]);
  assertTidy(start);
  const shorter = startLayout(14);
  assert.deepEqual(place(shorter, "plans"), [0, 79, 24, 14]);
  assert.deepEqual(place(shorter, "charts"), [0, 93, 8, 14]);
  // nothing taken over: the default
  assert.deepEqual(startLayout(), DEFAULT);
  assert.deepEqual(startLayout(null), DEFAULT);
  assert.deepEqual(startLayout(24), DEFAULT);
  assert.ok(!isDefaultLayout(start));
});

test("the messages name the grips and Shift + arrow keys", () => {
  // the hint as #104 words it, with pinning (#105)
  assert.equal(MESSAGES.arrange, "Drag a panel to move it or pin it to an edge, a grip to resize it. Nothing is saved until Done.");
  assert.equal(MESSAGES.arrangeTouch, "Press and hold a panel or one of its grips, then drag.");
  assert.equal(MESSAGES.keys, "Arrow keys move it, Shift + arrow keys resize it, L R T B pin it to an edge, Esc puts it back, Delete removes it.");
  // the airport table cannot be removed, so its hint has no Delete
  assert.equal(MESSAGES.keysFixed, "Arrow keys move it, Shift + arrow keys resize it, L R T B pin it to an edge, Esc puts it back.");
  assert.equal(MESSAGES.keysDocked, "Arrow keys along the edge move it, Shift + arrow keys resize it, L R T B pin it to another edge, G takes it back.");
});

// ---- the account's copy (vzdv-work#79) ----

// the account's copy as the page gets it, from a layout or none
const fromAccount = (layout, at = "2026-12-20T18:00:00+00:00") => ({ state: "ok", layout, at: layout ? at : "" });
const ACCOUNT_OFF = Object.freeze({ state: "off", layout: null, at: "" });

// another arrangement than `arranged()`, as another device saved it
function otherDevice() {
  const layout = defaultLayout();
  layout.panels.weather = { x: 16, y: 0, w: 8, h: 14 };
  return normalizeLayout(layout);
}

test("the account's mark sits beside the controller's layout in the browser, apart for each controller", () => {
  assert.equal(syncKey("1234567"), "vzdv.ids.layout.sync.v1.1234567");
  assert.notEqual(syncKey("1234567"), syncKey("7654321"));
  const storage = fakeStorage();
  assert.equal(readSync(storage, "1234567"), null);
  for (const mark of [{ at: "2026-12-20T18:00:00+00:00" }, { pending: "save" }, { pending: "reset" }]) {
    writeSync(storage, "1234567", mark);
    assert.deepEqual(readSync(storage, "1234567"), mark);
    assert.equal(readSync(storage, "7654321"), null);
  }
  writeSync(storage, "1234567", null);
  assert.equal(storage.data.has(syncKey("1234567")), false);
  // a damaged mark is none; blocked storage keeps nothing and throws nothing
  for (const damaged of ["{", "[]", "null", '{"pending":"other"}', '{"at":5}', '"save"']) {
    storage.data.set(syncKey("1234567"), damaged);
    assert.equal(readSync(storage, "1234567"), null, damaged);
  }
  const blocked = fakeStorage({}, { blocked: true });
  writeSync(blocked, "1234567", { pending: "save" });
  writeSync(blocked, "1234567", null);
  assert.equal(readSync(blocked, "1234567"), null);
  assert.equal(readSync(null, "1234567"), null);
});

test("the account's copy as the page gets it: read (with a layout or none), or not readable", () => {
  const text = JSON.stringify(arranged());
  assert.deepEqual(accountCopy({ account: "ok", accountLayout: text, accountTime: "2026-12-20T18:00:00+00:00" }), {
    state: "ok", layout: arranged(), at: "2026-12-20T18:00:00+00:00",
  });
  assert.deepEqual(accountCopy({ account: "ok", accountLayout: "", accountTime: "" }), { state: "ok", layout: null, at: "" });
  // the table is not there yet, or the read failed
  assert.deepEqual(accountCopy({ account: "off", accountLayout: "", accountTime: "" }), ACCOUNT_OFF);
  assert.deepEqual(accountCopy({}), ACCOUNT_OFF);
  assert.deepEqual(accountCopy(undefined), ACCOUNT_OFF);
  // a layout of another version is none
  assert.equal(accountCopy({ account: "ok", accountLayout: '{"v":2,"cols":24,"panels":{}}' }).layout, null);
});

test("which copy wins (AC2, the decision record's 2d): each row of the rule", () => {
  const at = "2026-12-20T18:00:00+00:00";
  const earlier = { at: "2026-12-20T17:00:00+00:00" };
  const rows = [
    // [what it is, browser's copy, mark, account's copy, expected]
    ["two devices differ: the account's copy, the last one saved, wins", arranged(), earlier, fromAccount(otherDevice(), at),
      { layout: otherDevice(), send: null, sync: { at } }],
    ["this browser has none: the account's copy", null, null, fromAccount(otherDevice(), at),
      { layout: otherDevice(), send: null, sync: { at } }],
    ["the same on both: the account's copy, nothing sent", arranged(), { at }, fromAccount(arranged(), at),
      { layout: arranged(), send: null, sync: { at } }],
    ["a save this browser could not send: it is sent and wins over the account's", arranged(), { pending: "save" }, fromAccount(otherDevice(), at),
      { layout: arranged(), send: "save", sync: { pending: "save" } }],
    ["a reset this browser could not send: it is sent and wins", null, { pending: "reset" }, fromAccount(otherDevice(), at),
      { layout: null, send: "reset", sync: { pending: "reset" } }],
    ["a layout kept before the account kept any: stored in the account (AC10)", arranged(), null, fromAccount(null),
      { layout: arranged(), send: "save", sync: { pending: "save" } }],
    ["the account's copy was reset on another device: reset here too", arranged(), earlier, fromAccount(null),
      { layout: null, send: null, sync: null }],
    ["nothing anywhere: today's page", null, null, fromAccount(null),
      { layout: null, send: null, sync: null }],
    ["the account could not be read: this browser's copy, its mark as it is", arranged(), { pending: "save" }, ACCOUNT_OFF,
      { layout: arranged(), send: null, sync: { pending: "save" } }],
    ["the account could not be read, nothing kept here: today's page", null, null, ACCOUNT_OFF,
      { layout: null, send: null, sync: null }],
  ];
  for (const [what, local, sync, account, expected] of rows) {
    assert.deepEqual(pickLayout({ local, sync, account }), expected, what);
  }
});

// A page load in a browser holding `storage`, with the account holding `server` ({layout, at} or null): the
// rule's choice is kept, and its request answered as the server answers it (`reachable`: whether it can).
// Returns what was sent.
function load(storage, user, server, { reachable = true, read = true } = {}) {
  const account = read ? fromAccount(server.copy?.layout ?? null, server.copy?.at) : ACCOUNT_OFF;
  const choice = pickLayout({ local: readLayout(storage, user), sync: readSync(storage, user), account });
  if (choice.layout) writeLayout(storage, user, choice.layout);
  else storage.removeItem(`vzdv.ids.layout.v1.${user}`);
  writeSync(storage, user, choice.sync);
  if (choice.send && reachable) {
    server.requests.push(choice.send);
    const at = `2026-12-20T18:0${server.requests.length}:00+00:00`;
    server.copy = choice.send === "save" ? { layout: readLayout(storage, user), at } : null;
    writeSync(storage, user, choice.send === "save" ? { at } : null);
  }
  return choice;
}

test("a layout in the browser and none in the account is stored in the account once (AC10)", () => {
  const storage = fakeStorage();
  writeLayout(storage, "1234567", arranged());
  const server = { copy: null, requests: [] };
  // the first signed-in load after this story: stored
  load(storage, "1234567", server);
  assert.deepEqual(server.requests, ["save"]);
  assert.deepEqual(server.copy.layout, arranged());
  // later loads: nothing more is sent, and the layout stays
  for (let i = 0; i < 3; i++) assert.equal(load(storage, "1234567", server).send, null);
  assert.deepEqual(server.requests, ["save"]);
  assert.deepEqual(readLayout(storage, "1234567"), arranged());
});

test("before the table exists (AC9), the browser's layout stays, and is stored once when the account can keep it", () => {
  const storage = fakeStorage();
  writeLayout(storage, "1234567", arranged());
  const server = { copy: null, requests: [] };
  // the account cannot be read: nothing sent, nothing lost
  for (let i = 0; i < 2; i++) assert.deepEqual(load(storage, "1234567", server, { read: false }).layout, arranged());
  assert.deepEqual(server.requests, []);
  // a "Done" whose save is refused (503) leaves a save not sent
  writeSync(storage, "1234567", { pending: "save" });
  assert.equal(load(storage, "1234567", server, { read: false }).send, null);
  // the SQL is run: the next load sends it, once
  load(storage, "1234567", server);
  load(storage, "1234567", server);
  assert.deepEqual(server.requests, ["save"]);
  assert.deepEqual(server.copy.layout, arranged());
});

test("a send that fails is tried again on the next load, until the account has it", () => {
  const storage = fakeStorage();
  writeLayout(storage, "1234567", arranged());
  const server = { copy: null, requests: [] };
  assert.equal(load(storage, "1234567", server, { reachable: false }).send, "save");
  assert.deepEqual(readSync(storage, "1234567"), { pending: "save" });
  // meanwhile another device saved: the save this browser could not send still wins (the decision record)
  server.copy = { layout: otherDevice(), at: "2026-12-20T18:30:00+00:00" };
  load(storage, "1234567", server);
  assert.deepEqual(server.copy.layout, arranged());
  assert.deepEqual(load(storage, "1234567", server).layout, arranged());
  assert.deepEqual(server.requests, ["save"]);
});

test("a layout saved on one device is found on another, and a reset on one resets the other (AC1, AC11)", () => {
  const laptop = fakeStorage();
  const desk = fakeStorage();
  const server = { copy: null, requests: [] };
  // "Done" on the laptop: sent and stored
  writeLayout(laptop, "1234567", arranged());
  load(laptop, "1234567", server);
  // the desk finds it
  assert.deepEqual(load(desk, "1234567", server).layout, arranged());
  assert.deepEqual(readLayout(desk, "1234567"), arranged());
  // "Reset to default" on the desk: the account's copy goes
  desk.removeItem("vzdv.ids.layout.v1.1234567");
  writeSync(desk, "1234567", { pending: "reset" });
  load(desk, "1234567", server);
  assert.equal(server.copy, null);
  // the laptop follows
  assert.equal(load(laptop, "1234567", server).layout, null);
  assert.equal(readLayout(laptop, "1234567"), null);
  assert.deepEqual(server.requests, ["save", "reset"]);
});

test("the message after Done when the account could not be reached", () => {
  assert.equal(MESSAGES.saved, "Layout saved");
  assert.equal(MESSAGES.savedHere, "Layout saved on this device only");
});

// ---- the panel picker (vzdv-work#82) ----

// the places of the panels a layout shows, and of the removed ones with their marks
// the places of the panels shown in the grid (a pinned panel, NTML by default, is not in it)
const shownPlaces = (layout) => Object.fromEntries(shownPanels(layout).filter((name) => !layout.panels[name].dock).map((name) => [name, place(layout, name)]));

test("remove: the panel keeps its place and size with the mark; the panels under it move up, those beside keep their columns", () => {
  const removed = removePanel(DEFAULT, "kden");
  assert.deepEqual(removed.panels.kden, { x: 0, y: 12, w: 24, h: 23, removed: true });
  assert.equal(isRemoved(removed, "kden"), true);
  assert.deepEqual(shownPanels(removed), ["warnings", "airports", "plans", "charts", "weather", "ntml"]);
  assert.deepEqual(shownPlaces(removed), {
    warnings: [0, 0, 24, 12], airports: [0, 12, 24, 44], plans: [0, 56, 24, 24], charts: [0, 80, 8, 14], weather: [8, 80, 8, 14],
  });
  assertTidy(removed, shownPanels(removed));
  // a panel beside another: the charts lookup goes, the weather lookup keeps its column and its width
  const charts = removePanel(DEFAULT, "charts");
  assert.deepEqual(place(charts, "weather"), [8, 103, 8, 14]);
  // in a two-column layout, the panels under a removed one move up, the other column stays
  const side = removePanel(arranged(), "kden");
  assert.deepEqual(place(side, "weather"), [12, 0, 6, 10]);
  assert.deepEqual(place(side, "airports"), [0, 0, 12, 60]);
  assert.deepEqual(place(side, "plans"), [10, 60, 14, 30]);
  assertTidy(side, shownPanels(side));
  // the input is never changed
  assert.deepEqual(DEFAULT.panels.kden, { x: 0, y: 12, w: 24, h: 23 });
});

test("remove: the airport table cannot be removed, a removed panel is not removed again, an unknown name is nothing", () => {
  assert.deepEqual(removePanel(DEFAULT, "airports"), DEFAULT);
  // NTML can be removed since #105: the grid does not change, it keeps its place in the right dock
  const ntml = removePanel(DEFAULT, "ntml");
  assert.deepEqual(ntml.panels.ntml, { ...NTML, removed: true });
  assert.deepEqual(shownPlaces(ntml), shownPlaces(DEFAULT));
  assert.deepEqual(bringBack(ntml, "ntml"), DEFAULT);
  const once = removePanel(DEFAULT, "plans");
  assert.deepEqual(removePanel(once, "plans"), once);
  // a panel the page does not have
  const names = PANELS.filter((name) => name !== "kden");
  assert.deepEqual(removePanel(DEFAULT, "kden", names), DEFAULT);
});

test("bring back to the old place: the panel has its size and place again, and the page is as before it was removed", () => {
  for (const start of [DEFAULT, normalizeLayout(arranged())]) {
    for (const name of REMOVABLE_PANELS) {
      const removed = removePanel(start, name);
      const back = bringBack(removed, name);
      assert.deepEqual(back, start, `${name} removed and brought back`);
      assert.equal(isRemoved(back, name), false);
    }
  }
  // two removed, brought back in either order
  const two = removePanel(removePanel(DEFAULT, "kden"), "charts");
  assert.deepEqual(bringBack(bringBack(two, "kden"), "charts"), DEFAULT);
  assert.deepEqual(bringBack(bringBack(two, "charts"), "kden"), DEFAULT);
  // only one of them back: KDEN at its old place, the charts lookup still removed (the design's picture 15)
  const kden = bringBack(two, "kden");
  assert.deepEqual(place(kden, "kden"), [0, 12, 24, 23]);
  assert.equal(isRemoved(kden, "charts"), true);
  assert.deepEqual(place(kden, "weather"), [8, 103, 8, 14]);
  assertTidy(kden, shownPanels(kden));
});

test("bring back when its place is taken: at its old place, the panel there moves down below it, no two overlap", () => {
  // the charts lookup removed, then the weather lookup moved onto its place
  const removed = removePanel(DEFAULT, "charts");
  const taken = movePanel(removed, "weather", { x: 0, y: 103 }, shownPanels(removed));
  assert.deepEqual(place(taken, "weather"), [0, 103, 8, 14]);
  const back = bringBack(taken, "charts");
  assert.deepEqual(place(back, "charts"), [0, 103, 8, 14]);
  assert.deepEqual(place(back, "weather"), [0, 117, 8, 14]);
  assertTidy(back);
  // the airport table made wide and tall over where KDEN was: KDEN comes back above it
  const kdenGone = removePanel(DEFAULT, "kden");
  const grown = movePanel(kdenGone, "airports", { h: 60 }, shownPanels(kdenGone));
  const kdenBack = bringBack(grown, "kden");
  assert.deepEqual(place(kdenBack, "kden"), [0, 12, 24, 23]);
  assert.deepEqual(place(kdenBack, "airports"), [0, 35, 24, 60]);
  assertTidy(kdenBack);
  // a place far below the others: it settles upward like any panel
  const far = normalizeLayout(DEFAULT);
  far.panels.weather = { x: 16, y: 400, w: 8, h: 14, removed: true };
  assert.deepEqual(place(bringBack(far, "weather"), "weather"), [16, 103, 8, 14]);
});

test("a removed panel keeps its room in the flow: a panel moved or resized onto its place moves it down too", () => {
  // the flight plans removed, then the airport table made taller over its place
  const removed = removePanel(DEFAULT, "plans");
  const taller = keyResize(removed, "airports", "ArrowDown", shownPanels(removed)).layout;
  assert.deepEqual(place(taller, "plans"), [0, 80, 24, 24]);
  // brought back, it is under the airport table again, above the lookups, as before
  const back = bringBack(taller, "plans");
  assert.deepEqual(shownPlaces(back), {
    warnings: [0, 0, 24, 12], kden: [0, 12, 24, 23], airports: [0, 35, 24, 45], plans: [0, 80, 24, 24], charts: [0, 104, 8, 14],
    weather: [8, 104, 8, 14],
  });
  // a panel that does not reach its place leaves it where it is
  const beside = keyMove(removed, "weather", "ArrowRight", shownPanels(removed)).layout;
  assert.deepEqual(place(beside, "plans"), [0, 79, 24, 24]);
});

test("any run of removes, brings back, moves and resizes keeps the panels shown inside the grid, apart and settled; a panel removed and brought back at once changes nothing", () => {
  let seed = 7;
  const random = (n) => {
    seed = (seed * 1103515245 + 12345) % 2147483648;
    return seed % n;
  };
  for (let run = 0; run < 200; run++) {
    let layout = normalizeLayout(arranged());
    for (let step = 0; step < 25; step++) {
      const name = PANELS[random(PANELS.length)];
      const shown = shownPanels(layout);
      const what = random(4);
      if (what === 0) layout = removePanel(layout, name);
      else if (what === 1) layout = bringBack(layout, name);
      else if (shown.includes(name)) layout = (what === 2 ? keyMove : keyResize)(layout, name, ARROW_KEYS[random(4)], shown).layout;
      assertTidy(layout, shownPanels(layout));
      assert.ok(shownPanels(layout).includes("airports"), "the airport table is always shown");
      // W2: a panel removed and brought back at once leaves the page as it was (with no other panel removed;
      // with two removed panels stacked in the same columns, see the next test)
      const others = PANELS.filter((n) => isRemoved(layout, n));
      for (const shown of others.length ? [] : shownPanels(layout).filter((n) => REMOVABLE_PANELS.includes(n))) {
        assert.deepEqual(bringBack(removePanel(layout, shown), shown), layout, `${shown} removed and brought back, run ${run} step ${step}`);
      }
      for (const removed of PANELS.filter((n) => isRemoved(layout, n))) assert.ok(REMOVABLE_PANELS.includes(removed));
    }
  }
});

test("several panels removed: brought back in any order, the page is as before", () => {
  for (const start of [DEFAULT, normalizeLayout(arranged())]) {
    for (const first of REMOVABLE_PANELS) {
      for (const second of REMOVABLE_PANELS.filter((n) => n !== first)) {
        const two = removePanel(removePanel(start, first), second);
        assertTidy(two, shownPanels(two));
        assert.deepEqual(bringBack(bringBack(two, first), second), start, `${first}, ${second} removed; ${first} back first`);
        assert.deepEqual(bringBack(bringBack(two, second), first), start, `${first}, ${second} removed; ${second} back first`);
      }
    }
    // three removed, brought back in reverse order
    const three = removePanel(removePanel(removePanel(start, "kden"), "plans"), "weather");
    assert.deepEqual(shownPanels(three), ["warnings", "airports", "charts", "ntml"]);
    assert.deepEqual(bringBack(bringBack(bringBack(three, "weather"), "plans"), "kden"), start);
    assert.deepEqual(bringBack(bringBack(bringBack(three, "kden"), "plans"), "weather"), start);
  }
});

test("saved and restored: the marks are kept in the browser with the places and sizes", () => {
  const storage = fakeStorage();
  const layout = removePanel(removePanel(arranged(), "charts"), "weather");
  writeLayout(storage, "1234567", layout);
  const back = readLayout(storage, "1234567");
  assert.deepEqual(back, layout);
  assert.deepEqual(shownPanels(back), ["warnings", "kden", "airports", "plans", "ntml"]);
  assert.match(storage.data.get(storageKey("1234567")), /"charts":\{"x":0,"y":60,"w":6,"h":20,"removed":true\}/);
  // another controller signed in on that browser has their own choice
  writeLayout(storage, "7654321", DEFAULT);
  assert.deepEqual(shownPanels(readLayout(storage, "7654321")), PANELS);
  assert.deepEqual(shownPanels(readLayout(storage, "1234567")), ["warnings", "kden", "airports", "plans", "ntml"]);
});

test("reset: every panel is shown again at its default place and size", () => {
  const storage = fakeStorage();
  writeLayout(storage, "1234567", removePanel(removePanel(DEFAULT, "kden"), "plans"));
  clearLayout(storage, "1234567");
  assert.equal(readLayout(storage, "1234567"), null);
  assert.deepEqual(shownPanels(defaultLayout()), PANELS);
  assert.deepEqual(defaultLayout(), DEFAULT);
});

test("a damaged mark or a mark on the airport table is ignored: every panel shown", () => {
  for (const [what, change] of [
    ["a mark of another value", (l) => { l.panels.kden.removed = "yes"; }],
    ["a mark of 1", (l) => { l.panels.plans.removed = 1; }],
    ["a mark on the airport table", (l) => { l.panels.airports.removed = true; }],
  ]) {
    const layout = arranged();
    change(layout);
    const read = savedLayout(JSON.stringify(layout));
    assert.deepEqual(shownPanels(read), PANELS, what);
  }
  // #105: NTML is a panel now, and its mark is kept like the others' (until #105 an entry for ntml was dropped)
  const layout = arranged();
  layout.panels.ntml = { x: 0, y: 0, w: 6, h: 12, removed: true };
  assert.deepEqual(savedLayout(JSON.stringify(layout)).panels.ntml, { x: 0, y: 0, w: 6, h: 12, removed: true });
});

test("what the message line says when a panel is removed and brought back", () => {
  assert.equal(removedMessage("kden"), "KDEN corridors and gates removed. Bring it back from Layout, Panels.");
  assert.equal(backMessage("kden", { x: 0, y: 0, w: 24, h: 23 }), "KDEN corridors and gates is back: column 1, row 1, 24 wide, 23 tall.");
  assert.equal(removedMessage("weather"), "Weather lookup removed. Bring it back from Layout, Panels.");
});

// ---- vzdv-work#81: the controller's own named layouts ----

// `count` own layouts named "Layout 1" and on, each the arrangement above with KDEN a row lower than the last
function ownLayouts(count) {
  let own = [];
  for (let i = 1; i <= count; i++) {
    const layout = arranged();
    layout.panels.kden.y = i;
    own = saveOwn(own, `Layout ${i}`, layout).own;
  }
  return own;
}

test("save as: the arrangement is listed under its name, after the others (AC1)", () => {
  const first = saveOwn([], "Tower", arranged());
  assert.equal(first.problem, null);
  assert.deepEqual(first.own, [{ name: "Tower", panels: normalizeLayout(arranged()).panels }]);
  const second = saveOwn(first.own, "  Center session  ", DEFAULT);
  assert.equal(second.problem, null);
  assert.deepEqual(second.own.map((item) => item.name), ["Tower", "Center session"]);
  // the list before the save is not changed
  assert.deepEqual(first.own.map((item) => item.name), ["Tower"]);
  assert.equal(ownSavedMessage("Tower"), "“Tower” is saved in My layouts.");
});

test("choose: a named layout gives its places and sizes, and is marked; a panel moved by hand marks none (AC2)", () => {
  const own = saveOwn(saveOwn([], "Tower", arranged()).own, "Center", DEFAULT).own;
  assert.deepEqual(ownLayout(own, "Tower"), normalizeLayout(arranged()));
  assert.deepEqual(ownLayout(own, "Center"), normalizeLayout(DEFAULT));
  assert.equal(ownLayout(own, "None"), null);
  assert.deepEqual(shownLayout(arranged(), { own }), { kind: "own", name: "Tower" });
  const moved = arranged();
  moved.panels.weather.y += 1;
  assert.equal(shownLayout(moved, { own }), null);
  assert.equal(shownLayout(null, { own }), null);
  assert.equal(chosenMessage("Tower"), "“Tower” is on the page. Done keeps it.");
});

test("two listed layouts alike: the one this browser chose is marked, else the first listed", () => {
  const own = saveOwn(saveOwn([], "A", arranged()).own, "B", arranged()).own;
  const facility = [{ name: "Default", layout: normalizeLayout(DEFAULT) }];
  assert.deepEqual(shownLayout(arranged(), { facility, own }), { kind: "own", name: "A" });
  assert.deepEqual(shownLayout(arranged(), { facility, own, chosen: { kind: "own", name: "B" } }), { kind: "own", name: "B" });
  const withDefault = saveOwn(own, "Mine", DEFAULT).own;
  assert.deepEqual(shownLayout(DEFAULT, { facility, own: withDefault }), { kind: "facility", name: "Default" });
  assert.deepEqual(shownLayout(DEFAULT, { facility, own: withDefault, chosen: { kind: "own", name: "Mine" } }), { kind: "own", name: "Mine" });
  // a remembered choice that is no longer alike is not marked
  assert.deepEqual(shownLayout(DEFAULT, { facility, own: withDefault, chosen: { kind: "own", name: "A" } }), { kind: "facility", name: "Default" });
});

test("which listed layout this browser shows is kept for each controller, and forgotten", () => {
  const storage = fakeStorage();
  assert.equal(shownKey("1234567"), "vzdv.ids.layout.shown.v1.1234567");
  assert.equal(readShown(storage, "1234567"), null);
  writeShown(storage, "1234567", { kind: "own", name: "Tower" });
  assert.deepEqual(readShown(storage, "1234567"), { kind: "own", name: "Tower" });
  assert.equal(readShown(storage, "7654321"), null);
  writeShown(storage, "1234567", null);
  assert.equal(readShown(storage, "1234567"), null);
  for (const text of ["{", "[]", '{"kind":"other","name":"x"}', '{"kind":"own","name":3}']) {
    storage.setItem(shownKey("1"), text);
    assert.equal(readShown(storage, "1"), null, text);
  }
  const blocked = fakeStorage({}, { blocked: true });
  assert.equal(readShown(blocked, "1"), null);
  assert.doesNotThrow(() => writeShown(blocked, "1", { kind: "own", name: "x" }));
});

test("rename: the layout keeps its places under the new name; delete removes it alone (AC3)", () => {
  const own = saveOwn(saveOwn([], "Tower", arranged()).own, "Center", DEFAULT).own;
  const renamed = renameOwn(own, "Tower", "Local");
  assert.equal(renamed.problem, null);
  assert.deepEqual(renamed.own.map((item) => item.name), ["Local", "Center"]);
  assert.deepEqual(ownLayout(renamed.own, "Local"), normalizeLayout(arranged()));
  // its own name in another case is allowed
  assert.deepEqual(renameOwn(own, "Tower", "TOWER").own.map((item) => item.name), ["TOWER", "Center"]);
  // to another's name: refused, nothing changes
  const taken = renameOwn(own, "Tower", "center");
  assert.equal(taken.problem, "You already have a layout named “Center”.");
  assert.equal(taken.own, own);
  assert.deepEqual(deleteOwn(own, "Tower").own.map((item) => item.name), ["Center"]);
  assert.deepEqual(deleteOwn(own, "None").own, own);
  assert.equal(renamedMessage("Tower", "Local"), "“Tower” is now “Local”.");
  assert.equal(deletedMessage("Tower"), "“Tower” deleted.");
});

test("a name is refused when empty, longer than 40 characters, already used, or with a control character (AC4)", () => {
  const own = saveOwn([], "Tower", arranged()).own;
  assert.equal(MAX_NAME, 40);
  assert.equal(nameProblem("", own), "Give the layout a name.");
  assert.equal(nameProblem("   ", own), "Give the layout a name.");
  assert.equal(nameProblem(undefined, own), "Give the layout a name.");
  assert.equal(nameProblem("x".repeat(40), own), null);
  assert.equal(nameProblem(`  ${"x".repeat(40)}  `, own), null, "the spaces around it do not count");
  assert.equal(nameProblem("x".repeat(41), own), "A name has at most 40 characters.");
  // characters as the server counts them (code points): a four-byte character is one
  assert.equal(nameProblem("🛫".repeat(40), own), null);
  assert.equal(nameProblem("🛫".repeat(41), own), "A name has at most 40 characters.");
  assert.equal(nameProblem("Tower", own), "You already have a layout named “Tower”.");
  assert.equal(nameProblem("tower ", own), "You already have a layout named “Tower”.");
  for (const bad of ["a\tb", "a\nb", "a\u0000b", "a\u007fb", "a\u0085b"]) {
    assert.equal(nameProblem(bad, own), "A name cannot hold a tab, a line break or another control character.", JSON.stringify(bad));
  }
  const refused = saveOwn(own, "x".repeat(41), DEFAULT);
  assert.equal(refused.problem, NAME_MESSAGES.long);
  assert.equal(refused.own, own);
});

test("a name is kept as text: markup in it stays as it was typed (AC4)", () => {
  const name = `<img src=x onerror=alert(1)>&<b>"'</b>`;
  const own = saveOwn([], name, arranged()).own;
  assert.equal(own[0].name, name);
  const document = joinDocument(null, own);
  assert.equal(savedLayout(layoutText(document)).layouts[0].name, name);
  assert.equal(ownSavedMessage(name), `“${name}” is saved in My layouts.`);
});

test("the eleventh layout is refused with a message, whatever its name (AC5)", () => {
  assert.equal(MAX_OWN, 10);
  const nine = ownLayouts(9);
  const ten = saveOwn(nine, "Ten", DEFAULT);
  assert.equal(ten.problem, null);
  assert.equal(ten.own.length, 10);
  const eleven = saveOwn(ten.own, "Eleven", DEFAULT);
  assert.equal(eleven.problem, "You have 10 layouts. Delete one to save another.");
  assert.equal(eleven.own, ten.own);
  // a name that would be refused anyway still gets the limit's message
  assert.equal(saveOwn(ten.own, "", DEFAULT).problem, NAME_MESSAGES.limit);
  // one deleted: one more can be saved
  assert.equal(saveOwn(deleteOwn(ten.own, "Ten").own, "Eleven", DEFAULT).problem, null);
});

test("the named layouts are in the same document as the layout, and come back from its text (AC6)", () => {
  const own = ownLayouts(3);
  const document = joinDocument(arranged(), own);
  assert.deepEqual(Object.keys(document), ["v", "cols", "panels", "layouts"]);
  assert.deepEqual(document.layouts.map((item) => Object.keys(item)), [["name", "panels"], ["name", "panels"], ["name", "panels"]]);
  // the text another device reads gives the same layout and the same named layouts
  const read = savedLayout(layoutText(document));
  assert.deepEqual(splitDocument(read), { arrangement: normalizeLayout(arranged()), own });
  // the account's copy gives them too
  const account = accountCopy({ account: "ok", accountLayout: layoutText(document), accountTime: "2026-12-20 10:00:00" });
  assert.deepEqual(splitDocument(pickLayout({ local: null, sync: null, account }).layout).own, own);
  // without named layouts the document is the layout as before
  assert.deepEqual(joinDocument(arranged(), []), normalizeLayout(arranged()));
  assert.equal(layoutText(joinDocument(arranged(), [])), layoutText(arranged()));
});

test("named layouts and today's page: the document keeps the default for it, and gives it back", () => {
  const own = ownLayouts(2);
  // nothing at all: no document
  assert.equal(joinDocument(null, []), null);
  assert.deepEqual(splitDocument(null), { arrangement: null, own: [] });
  // today's page with named layouts: the default panels and the layouts
  const document = joinDocument(null, own);
  assert.deepEqual(normalizeLayout(document), normalizeLayout(DEFAULT));
  assert.deepEqual(splitDocument(document), { arrangement: null, own });
  // a default arrangement without named layouts stays a saved layout (as before #81)
  assert.deepEqual(splitDocument(normalizeLayout(DEFAULT)), { arrangement: normalizeLayout(DEFAULT), own: [] });
});

test("a damaged list of named layouts: the entries that are no layout, a bad name, a second name or past ten are left out", () => {
  const good = { name: "Good", panels: arranged().panels };
  const list = [
    good,
    "text",
    null,
    { name: "No panels" },
    { name: "", panels: DEFAULT.panels },
    { name: "x".repeat(41), panels: DEFAULT.panels },
    { name: 7, panels: DEFAULT.panels },
    { name: "good", panels: DEFAULT.panels },
    { name: "Line\nbreak", panels: DEFAULT.panels },
    { name: " Spaced ", panels: { kden: { x: 0, y: 0, w: 99, h: 23 }, ntml: { x: 0, y: 0, w: 1, h: 1 } }, extra: 1 },
  ];
  const own = normalizeOwn(list);
  assert.deepEqual(own.map((item) => item.name), ["Good", "Spaced"]);
  // the panels are repaired by the layout's rules: the unknown one dropped, a missing one at its default place
  assert.deepEqual(own[1].panels, normalizeLayout({ v: 1, cols: 24, panels: list[9].panels }).panels);
  assert.deepEqual(normalizeOwn("text"), []);
  assert.deepEqual(normalizeOwn(undefined), []);
  // past ten: the first ten are kept
  const twelve = Array.from({ length: 12 }, (_, i) => ({ name: `L${i}`, panels: DEFAULT.panels }));
  assert.deepEqual(normalizeOwn(twelve).map((item) => item.name), twelve.slice(0, 10).map((item) => item.name));
  // a document with a damaged list still gives its layout
  const document = savedLayout(JSON.stringify({ ...arranged(), layouts: "text" }));
  assert.deepEqual(document, normalizeLayout(arranged()));
  assert.deepEqual(normalizeDocument({ ...arranged(), layouts: [] }), normalizeLayout(arranged()));
});

test("a named layout saved with a panel removed removes it again; one saved with every panel shows every panel (AC8)", () => {
  const without = removePanel(removePanel(arranged(), "charts"), "kden");
  const own = saveOwn(saveOwn([], "Without", without).own, "All", arranged()).own;
  const read = splitDocument(savedLayout(layoutText(joinDocument(null, own)))).own;
  const chosen = ownLayout(read, "Without");
  assert.deepEqual(chosen, normalizeLayout(without));
  assert.deepEqual(PANELS.filter((name) => isRemoved(chosen, name)), ["kden", "charts"]);
  // the removed panels keep their places and sizes, to come back to
  assert.deepEqual(chosen.panels.charts, { ...normalizeLayout(without).panels.charts, removed: true });
  const all = ownLayout(read, "All");
  assert.deepEqual(PANELS.filter((name) => isRemoved(all, name)), []);
  assert.deepEqual(shownPanels(all), PANELS);
});

test("the largest document the page keeps (ten layouts, names of 40 four-byte characters, every mark) is under 16 KB; the server takes 18", () => {
  const removedAll = REMOVABLE_PANELS.reduce((layout, name) => removePanel(layout, name), arranged());
  for (const name of PANELS) Object.assign(removedAll.panels[name], { x: 0, y: 1999, w: 24, h: 500 });
  let own = [];
  for (let i = 0; i < MAX_OWN; i++) own = saveOwn(own, `${String.fromCodePoint(0x1f6eb + i)}`.repeat(MAX_NAME), removedAll).own;
  assert.equal(own.length, 10);
  const bytes = Buffer.byteLength(layoutText(joinDocument(removedAll, own)));
  assert.ok(bytes < 16 * 1024, `${bytes} bytes`);
});

// ---- vzdv-work#80: the facility's layouts, from one file in the repo ----

const PRESETS_TEXT = require("node:fs").readFileSync(require("node:path").join(__dirname, "../src/endpoints/ids_layout_presets.json"), "utf8");

// the design's table "The facility layouts" (x, y, w, h)
// (#105: and NTML pinned on the right edge in each, its grid place 16, 0, 8, 30)
// (#108: and the weather warnings at the top of each, the design's rows 12 further down)
const DRAWN = {
  Default: { warnings: [0, 0, 24, 12], kden: [0, 12, 24, 23], airports: [0, 35, 24, 44], plans: [0, 79, 24, 24], charts: [0, 103, 8, 14], weather: [8, 103, 8, 14], ntml: [16, 0, 8, 30] },
  "KDEN focus": { warnings: [0, 0, 24, 12], kden: [0, 12, 12, 23], airports: [0, 35, 12, 20], plans: [12, 12, 12, 55], charts: [0, 55, 6, 12], weather: [6, 55, 6, 12], ntml: [16, 0, 8, 30] },
  Center: { warnings: [0, 0, 24, 12], kden: [0, 64, 24, 23], airports: [0, 12, 24, 26], plans: [0, 38, 15, 26], charts: [15, 47, 9, 17], weather: [15, 38, 9, 9], ntml: [16, 0, 8, 30] },
};
const drawnLayout = (places) => ({
  v: 1,
  cols: 24,
  panels: Object.fromEntries(PANELS.map((name) => {
    const [x, y, w, h] = places[name];
    return [name, name === "ntml" ? { x, y, w, h, dock: "right", i: 0 } : { x, y, w, h }];
  })),
});
const presetFile = (layouts) => JSON.stringify({ about: "test", layouts });
// the page's floors for the shipped file while `run` runs (the page sets them once, on load)
function withPresetFloors(run, text = PRESETS_TEXT) {
  useFloors(facilityLayouts(text).floors);
  try {
    return run();
  } finally {
    useFloors(null);
  }
}

test("the shipped file: the three layouts the design draws, by name, in its order, as drawn (AC1, AC2)", () => {
  const { layouts, floors } = facilityLayouts(PRESETS_TEXT);
  assert.deepEqual(layouts.map((item) => item.name), ["Default", "KDEN focus", "Center"]);
  for (const { name, layout } of layouts) assert.deepEqual(layout, drawnLayout(DRAWN[name]), name);
  // "Default" is today's page in grid form
  assert.deepEqual(layouts[0].layout, defaultLayout());
  // the design draws two panels smaller than their smallest size: the layouts keep them so
  assert.deepEqual(floors.plans, { w: 12, h: 12 });
  assert.deepEqual(floors.weather, { w: 6, h: 9 });
  for (const name of ["kden", "airports", "charts"]) assert.deepEqual(floors[name], SMALLEST[name], name);
  // reading the file changes nothing for the page until it uses the floors
  assert.equal(normalizeLayout(drawnLayout(DRAWN["KDEN focus"])).panels.plans.w, 14);
});

test("each shipped layout is settled: the page shows it at its numbers, nothing moves up (AC2)", () => {
  withPresetFloors(() => {
    for (const { name, layout } of facilityLayouts(PRESETS_TEXT).layouts) {
      assert.deepEqual(packLayout(layout), layout, name);
      assert.deepEqual(normalizeLayout(layout), layout, name);
      assertTidy(layout);
    }
  });
});

test("with the facility's floors, a layout saved from a facility layout comes back as it was drawn", () => {
  const focus = drawnLayout(DRAWN["KDEN focus"]);
  withPresetFloors(() => {
    assert.deepEqual(savedLayout(layoutText(focus)), focus);
    assert.deepEqual(splitDocument(savedLayout(layoutText(joinDocument(focus, [])))).arrangement, focus);
    // and an own layout saved from it
    const own = saveOwn([], "Mine", focus).own;
    assert.deepEqual(ownLayout(normalizeOwn(JSON.parse(layoutText(joinDocument(null, own))).layouts), "Mine"), focus);
    // a layout smaller than any facility layout draws a panel is still repaired
    const tiny = drawnLayout(DRAWN["KDEN focus"]);
    tiny.panels.plans.w = 10;
    tiny.panels.weather.h = 8;
    assert.equal(normalizeLayout(tiny).panels.plans.w, 12);
    assert.equal(normalizeLayout(tiny).panels.weather.h, 9);
  });
});

test("a controller's resize still stops at the smallest size; a panel the facility made smaller is not made smaller still", () => {
  withPresetFloors(() => {
    const focus = drawnLayout(DRAWN["KDEN focus"]);
    assert.deepEqual(resizeFloor("plans", focus.panels.plans), { w: 12, h: 12 });
    // narrower: refused; wider: one column
    assert.equal(keyResize(focus, "plans", "ArrowRight").limit, "right edge");
    const plansLeft = drawnLayout(DRAWN["KDEN focus"]);
    assert.equal(keyResize(plansLeft, "plans", "ArrowLeft").limit, "smallest width");
    const center = drawnLayout(DRAWN.Center);
    const shorter = keyResize(center, "weather", "ArrowUp");
    assert.equal(shorter.limit, "smallest height");
    assert.equal(shorter.layout, center);
    const taller = keyResize(center, "weather", "ArrowDown");
    assert.equal(taller.limit, null);
    assert.equal(taller.layout.panels.weather.h, 10);
    // at the smallest size now: no shorter again
    assert.equal(keyResize(taller.layout, "weather", "ArrowUp").limit, "smallest height");
    // a panel at its smallest size elsewhere stops there, as before (#78)
    const def = defaultLayout();
    def.panels.charts.w = 6;
    assert.equal(keyResize(def, "charts", "ArrowLeft").limit, "smallest width");
    // the plans list 13 wide (from 12): still smaller than 14, so no narrower
    const thirteen = drawnLayout(DRAWN.Center);
    thirteen.panels.plans.w = 13;
    assert.equal(keyResize(thirteen, "plans", "ArrowLeft").limit, "smallest width");
    assert.equal(keyResize(thirteen, "plans", "ArrowRight").layout.panels.plans.w, 14);
  });
});

test("the file damaged: an entry left out, or repaired by the layout module's rules; the others stay (AC4)", () => {
  const good = { name: "Good", layout: drawnLayout(DRAWN.Center) };
  const cases = [
    ["no JSON", "{", []],
    ["empty", "", []],
    ["no list", JSON.stringify({ layouts: { name: "x" } }), []],
    ["a list of nothing usable", presetFile([null, "text", 3, [], {}]), []],
  ];
  for (const [what, text, names] of cases) assert.deepEqual(facilityLayouts(text).layouts.map((item) => item.name), names, what);
  assert.deepEqual(facilityLayouts(null).layouts, []);
  assert.deepEqual(facilityLayouts("{").floors, SMALLEST);
  const entries = [
    good,
    { name: "", layout: drawnLayout(DRAWN.Default) },
    { name: "x".repeat(41), layout: drawnLayout(DRAWN.Default) },
    { name: "good", layout: drawnLayout(DRAWN.Default) },
    { name: "Tab\there", layout: drawnLayout(DRAWN.Default) },
    { name: 7, layout: drawnLayout(DRAWN.Default) },
    { name: "Version 2", layout: { ...drawnLayout(DRAWN.Default), v: 2 } },
    { name: "Twelve columns", layout: { ...drawnLayout(DRAWN.Default), cols: 12 } },
    { name: "No panels", layout: { v: 1, cols: 24 } },
    { name: "No layout" },
    // repaired: an unknown panel dropped, a missing one at its default place (NTML is a panel since #105)
    { name: "Unknown panel", layout: { v: 1, cols: 24, panels: { ...drawnLayout(DRAWN.Default).panels, foo: { x: 0, y: 0, w: 1, h: 1 } } } },
    { name: "Missing panel", layout: { v: 1, cols: 24, panels: { kden: { x: 0, y: 0, w: 24, h: 23 } } } },
    // repaired: out of the grid, overlapping, a value that is no number
    { name: "Out of the grid", layout: { v: 1, cols: 24, panels: { ...drawnLayout(DRAWN.Default).panels, weather: { x: 30, y: -5, w: 99, h: 9999 } } } },
    { name: "Overlapping", layout: { v: 1, cols: 24, panels: { ...drawnLayout(DRAWN.Default).panels, charts: { x: 0, y: 0, w: 8, h: 14 } } } },
    { name: "Not a number", layout: { v: 1, cols: 24, panels: { ...drawnLayout(DRAWN.Default).panels, plans: { x: "0", y: 67, w: 2, h: 24 } } } },
  ];
  const { layouts, floors } = facilityLayouts(presetFile(entries));
  assert.deepEqual(layouts.map((item) => item.name), ["Good", "Unknown panel", "Missing panel", "Out of the grid", "Overlapping", "Not a number"]);
  const byName = Object.fromEntries(layouts.map((item) => [item.name, item.layout]));
  assert.deepEqual(byName["Unknown panel"], defaultLayout());
  assert.deepEqual(Object.keys(byName["Missing panel"].panels), PANELS);
  assert.deepEqual(byName["Missing panel"], defaultLayout());
  const weather = byName["Out of the grid"].panels.weather;
  assert.deepEqual([weather.x, weather.w, weather.h], [0, 24, 500]);
  assertTidy(byName["Out of the grid"]);
  assertTidy(byName.Overlapping);
  assert.deepEqual(byName["Not a number"].panels.plans, { ...defaultLayout().panels.plans });
  // floors come only from places of the entries kept that are whole and within the grid: the "2" of a place
  // that is not whole lowers none
  assert.deepEqual(floors.plans, { w: 14, h: 12 });
  assert.deepEqual(floors.weather, { w: 6, h: 9 });
  const outside = facilityLayouts(presetFile([{ name: "Outside", layout: { v: 1, cols: 24, panels: { ...drawnLayout(DRAWN.Default).panels, weather: { x: 20, y: 0, w: 6, h: 2 }, charts: { x: 0, y: -1, w: 1, h: 1 } } } }]));
  assert.deepEqual(outside.floors, SMALLEST);
  assert.equal(outside.layouts[0].layout.panels.weather.h, 10);
  // the layout module's own floors are not changed by reading a file
  assert.equal(normalizeLayout(drawnLayout(DRAWN.Center)).panels.weather.h, 10);
});

test("a facility layout that leaves a panel out removes it, and it comes back from the Panels list (AC7)", () => {
  const without = drawnLayout(DRAWN.Center);
  without.panels.kden.removed = true;
  without.panels.airports.removed = true;
  const { layouts } = facilityLayouts(presetFile([{ name: "Without KDEN", layout: without }]));
  const layout = layouts[0].layout;
  // the airport table cannot be removed: its mark is dropped
  assert.deepEqual(PANELS.filter((name) => isRemoved(layout, name)), ["kden"]);
  assert.deepEqual(shownPanels(layout), ["warnings", "airports", "plans", "charts", "weather", "ntml"]);
  const back = bringBack(layout, "kden");
  assert.deepEqual(shownPanels(back), PANELS);
  assert.deepEqual(back.panels.kden, { x: 0, y: 64, w: 24, h: 23 });
});

test("choosing a facility layout asks first only when it would replace the controller's own arrangement (AC3)", () => {
  const { layouts: facility } = facilityLayouts(PRESETS_TEXT);
  const own = saveOwn([], "Mine", arranged()).own;
  const focus = drawnLayout(DRAWN["KDEN focus"]);
  withPresetFloors(() => {
    // nothing saved, the page as it started: nothing of theirs is replaced
    assert.equal(isOwnArrangement(defaultLayout(), { facility, own }), false);
    assert.equal(isOwnArrangement(startLayout(40), { facility, own, start: startLayout(40) }), false);
    // a facility layout or one of their own on the page: it can be chosen again
    assert.equal(isOwnArrangement(focus, { facility, own, saved: focus }), false);
    assert.equal(isOwnArrangement(arranged(), { facility, own, saved: arranged() }), false);
    // their own saved arrangement, listed nowhere: asked
    const mine = arranged();
    mine.panels.weather.y = 40;
    assert.equal(isOwnArrangement(mine, { facility, own: [], saved: mine }), true);
    // an arrangement made by hand, not saved yet: asked
    assert.equal(isOwnArrangement(arranged(), { facility, own: [] }), true);
    // their saved arrangement, changed back to the start by hand: still theirs (it was saved)
    assert.equal(isOwnArrangement(startLayout(40), { facility, own: [], saved: mine, start: startLayout(40) }), true);
    assert.equal(isOwnArrangement(null, { facility }), false);
  });
  assert.equal(replaceQuestion("KDEN focus"), "Replace your arrangement with “KDEN focus”? To keep yours, save it in My layouts first.");
});

test("a facility layout chosen and saved is the controller's layout like one arranged by hand, and marked (AC2)", () => {
  const { layouts: facility } = facilityLayouts(PRESETS_TEXT);
  withPresetFloors(() => {
    const center = facility[2].layout;
    assert.deepEqual(shownLayout(center, { facility }), { kind: "facility", name: "Center" });
    // its document is a layout as any other: the same text, the same check
    const text = layoutText(joinDocument(center, []));
    assert.deepEqual(savedLayout(text), center);
    assert.deepEqual(shownLayout(savedLayout(text), { facility }), { kind: "facility", name: "Center" });
    // an own layout alike: the one this browser chose is marked
    const own = saveOwn([], "My center", center).own;
    assert.deepEqual(shownLayout(center, { facility, own, chosen: { kind: "own", name: "My center" } }), { kind: "own", name: "My center" });
    // moved by hand: none
    const moved = movePanel(center, "weather", { x: 15, y: 0 });
    assert.equal(shownLayout(moved, { facility, own }), null);
  });
});

// ---- vzdv-work#105: docks on the four edges, and NTML a panel ----

const gridPlaces = (layout) => Object.fromEntries(gridPanels(layout).map((name) => [name, place(layout, name)]));

test("NTML is a panel pinned on the right edge by default; a layout saved before #105 gets it there", () => {
  assert.deepEqual(DOCKS, ["left", "right", "top", "bottom"]);
  assert.deepEqual(defaultLayout().panels.ntml, NTML);
  assert.deepEqual(dockPanels(defaultLayout(), "right"), ["ntml"]);
  for (const dock of ["left", "top", "bottom"]) assert.deepEqual(dockPanels(defaultLayout(), dock), []);
  // a layout of #77 to #82: five panels, no NTML, no docks; it loads as it was, NTML pinned right
  const before = { v: 1, cols: 24, panels: { ...arranged().panels } };
  delete before.panels.ntml;
  const loaded = savedLayout(JSON.stringify(before));
  assert.deepEqual(loaded.panels.ntml, NTML);
  for (const name of ["kden", "airports", "plans", "charts", "weather"]) assert.deepEqual(loaded.panels[name], before.panels[name]);
  assert.equal(loaded.docks, undefined);
  // the old default is today's page still
  const oldDefault = { v: 1, cols: 24, panels: { ...DEFAULT.panels } };
  delete oldDefault.panels.ntml;
  assert.equal(isDefaultLayout(oldDefault), true);
});

test("a dock and a place in it are kept both or neither; an unknown dock puts the panel in the grid", () => {
  const layout = arranged();
  layout.panels.charts = { ...layout.panels.charts, dock: "left", i: 0 };
  layout.panels.weather = { ...layout.panels.weather, dock: "middle", i: 1 };
  layout.panels.kden = { ...layout.panels.kden, dock: "top" };
  layout.panels.plans = { ...layout.panels.plans, i: 2 };
  const read = savedLayout(JSON.stringify(layout));
  assert.deepEqual(read.panels.charts, { ...arranged().panels.charts, dock: "left", i: 0 });
  for (const name of ["weather", "kden", "plans"]) assert.equal(isDocked(read, name), false, name);
  // two at one place, or gaps: numbered again in their order, then the page's
  const twice = arranged();
  twice.panels.charts = { ...twice.panels.charts, dock: "left", i: 3 };
  twice.panels.weather = { ...twice.panels.weather, dock: "left", i: 3 };
  twice.panels.kden = { ...twice.panels.kden, dock: "left", i: 0 };
  const numbered = normalizeLayout(twice);
  assert.deepEqual(dockPanels(numbered, "left"), ["kden", "charts", "weather"]);
  assert.deepEqual(dockPanels(numbered, "left").map((name) => numbered.panels[name].i), [0, 1, 2]);
  // a place past 15 or not whole is no place
  for (const i of [16, -1, 1.5, "0", null]) {
    const bad = arranged();
    bad.panels.charts = { ...bad.panels.charts, dock: "left", i };
    assert.equal(isDocked(normalizeLayout(bad), "charts"), false, String(i));
  }
});

test("pin: a panel goes to an edge at the place asked, the grid closes up, and its grid place is kept", () => {
  const left = pinPanel(DEFAULT, "charts", "left");
  assert.equal(left.refused, null);
  assert.deepEqual(left.layout.panels.charts, { x: 0, y: 103, w: 8, h: 14, dock: "left", i: 0 });
  assert.deepEqual(gridPanels(left.layout), ["warnings", "kden", "airports", "plans", "weather"]);
  assertTidy(left.layout, gridPanels(left.layout));
  // two in one dock: the second below the first, or above it when asked
  const two = pinPanel(left.layout, "weather", "left").layout;
  assert.deepEqual(dockPanels(two, "left"), ["charts", "weather"]);
  const first = pinPanel(left.layout, "weather", "left", 0).layout;
  assert.deepEqual(dockPanels(first, "left"), ["weather", "charts"]);
  // the airport table can be pinned too, and NTML moved to another edge
  const table = pinPanel(DEFAULT, "airports", "left").layout;
  assert.deepEqual(dockPanels(table, "left"), ["airports"]);
  assertTidy(table, gridPanels(table));
  const ntml = pinPanel(DEFAULT, "ntml", "left").layout;
  assert.deepEqual(dockPanels(ntml, "right"), []);
  assert.deepEqual(dockPanels(ntml, "left"), ["ntml"]);
  // the input is never changed
  assert.deepEqual(DEFAULT.panels.charts, { x: 0, y: 103, w: 8, h: 14 });
});

test("reorder in a dock by its keys: along the edge, and at an end it says so; other arrows mean nothing", () => {
  const two = pinPanel(pinPanel(DEFAULT, "charts", "left").layout, "weather", "left").layout;
  const up = dockKey(two, "weather", "ArrowUp", false);
  assert.equal(up.kind, "place");
  assert.deepEqual(dockPanels(up.layout, "left"), ["weather", "charts"]);
  assert.equal(dockKey(up.layout, "weather", "ArrowUp", false).end, "first");
  assert.equal(dockKey(two, "weather", "ArrowDown", false).end, "last");
  assert.equal(dockKey(two, "weather", "ArrowLeft", false).kind, "none");
  // at the top: Left and Right
  const top = pinPanel(pinPanel(DEFAULT, "charts", "top").layout, "weather", "top").layout;
  assert.deepEqual(dockPanels(top, "top"), ["charts", "weather"]);
  assert.deepEqual(dockPanels(dockKey(top, "weather", "ArrowLeft", false).layout, "top"), ["weather", "charts"]);
  assert.equal(dockKey(top, "weather", "ArrowUp", false).kind, "none");
});

test("resize in a dock: height at the sides, width at the top and bottom, within the floors and the row", () => {
  const left = pinPanel(DEFAULT, "charts", "left").layout;
  const taller = dockKey(left, "charts", "ArrowDown", true);
  assert.equal(taller.kind, "size");
  assert.equal(taller.layout.panels.charts.h, 15);
  assert.equal(taller.layout.panels.charts.w, 8);
  let short = left;
  for (let n = 0; n < 4; n++) short = dockKey(short, "charts", "ArrowUp", true).layout;
  assert.equal(short.panels.charts.h, 10);
  assert.equal(dockKey(short, "charts", "ArrowUp", true).limit, "smallest height");
  // at the top: the width, never more than the row leaves
  // 8 and 24 columns are cut to 6 and 18 in one row of 24
  const top = pinPanel(pinPanel(DEFAULT, "charts", "top").layout, "plans", "top").layout;
  assert.deepEqual(dockPanels(top, "top").map((name) => top.panels[name].w), [6, 18]);
  // wider, the panel after it gives up width (the owner's rework of #77, 2026-12-21: before it, "largest width")
  const wider = dockKey(top, "charts", "ArrowRight", true);
  assert.equal(wider.limit, null);
  assert.deepEqual(dockPanels(wider.layout, "top").map((name) => wider.layout.panels[name].w), [7, 17]);
  assert.equal(dockKey(top, "charts", "ArrowLeft", true).limit, "smallest width");
  const narrower = dockKey(top, "plans", "ArrowLeft", true).layout;
  assert.equal(narrower.panels.plans.w, 17);
  assert.equal(dockKey(narrower, "charts", "ArrowRight", true).layout.panels.charts.w, 7);
  // the last one has only the room at the end
  assert.equal(dockKey(top, "plans", "ArrowRight", true).limit, "largest width");
  assert.equal(dockKey(narrower, "plans", "ArrowRight", true).layout.panels.plans.w, 18);
  // by its grip
  assert.equal(dockResize(left, "charts", 30).panels.charts.h, 30);
  assert.equal(dockResize(left, "charts", 2).panels.charts.h, 10);
  // the flight plans at their smallest (14) leave charts 10 columns
  assert.deepEqual(dockPanels(dockResize(top, "charts", 20), "top").map((name) => dockResize(top, "charts", 20).panels[name].w), [10, 14]);
  assert.equal(dockResize(narrower, "charts", 20).panels.charts.w, 10);
});

test("the top and bottom edges are one row: widths cut in proportion, and a panel that does not fit is refused", () => {
  assert.deepEqual(flatWidths([24, 12], [12, 12]), [12, 12]);
  assert.deepEqual(flatWidths([8, 8], [6, 6]), [8, 8]);
  assert.deepEqual(flatWidths([24, 24, 8], [12, 6, 6]), [12, 6, 6]);
  for (const [widths, floors] of [[[24, 24], [12, 12]], [[20, 10, 9], [12, 6, 6]], [[24, 8, 8], [6, 6, 6]]]) {
    const cut = flatWidths(widths, floors);
    assert.ok(cut.reduce((a, b) => a + b, 0) <= 24, String(cut));
    cut.forEach((w, k) => assert.ok(w >= floors[k] && w <= widths[k]));
  }
  // the airport table (24) and KDEN (24) at the top: 12 and 12, saved so
  const two = pinPanel(pinPanel(DEFAULT, "airports", "top").layout, "kden", "top").layout;
  assert.deepEqual(dockPanels(two, "top").map((name) => two.panels[name].w), [12, 12]);
  // a third does not fit at the smallest widths: refused, nothing changes
  const third = pinPanel(two, "plans", "top");
  assert.equal(third.refused, "room");
  assert.equal(third.layout, two);
  assert.equal(noRoomMessage("plans", "top"), "No room on the top edge for Flight plans. Take a panel out of it first.");
  // the sides have no such limit
  assert.equal(pinPanel(pinPanel(two, "plans", "left").layout, "charts", "left").refused, null);
});

test("take back: into the grid at its old place, or where it was dropped; the panels there make room", () => {
  const pinned = pinPanel(DEFAULT, "charts", "left").layout;
  const back = unpinPanel(pinned, "charts");
  assert.deepEqual(back, DEFAULT);
  // its place taken meanwhile: it lands there, the panel there moves down below it
  const moved = keyMove(pinned, "weather", "ArrowLeft", gridPanels(pinned)).layout;
  const crowded = unpinPanel(moved, "charts");
  assert.deepEqual(place(crowded, "charts"), [0, 103, 8, 14]);
  assertTidy(crowded, gridPanels(crowded));
  // dropped at a cell
  const dropped = unpinPanel(pinned, "charts", PANELS, { x: 20, y: 0 });
  assert.deepEqual(place(dropped, "charts"), [16, 0, 8, 14]);
  assertTidy(dropped, gridPanels(dropped));
  // NTML taken back: column 17, row 1, 8 wide, 30 tall, as the design starts it
  const ntml = unpinPanel(DEFAULT, "ntml");
  assert.deepEqual(place(ntml, "ntml"), [16, 0, 8, 30]);
  assert.deepEqual(dockPanels(ntml, "right"), []);
  assertTidy(ntml, gridPanels(ntml));
  assert.equal(inGridMessage("weather", { x: 8, y: 91, w: 8, h: 14 }), "Weather lookup is back in the grid: column 9, row 92, 8 wide, 14 tall.");
});

test("a pinned panel's grid place does not move while the grid changes; any run of pins and moves stays tidy", () => {
  const pinned = pinPanel(DEFAULT, "charts", "left").layout;
  const kden = bringBack(removePanel(pinned, "kden"), "kden");
  assert.deepEqual(kden.panels.charts, pinned.panels.charts);
  assert.deepEqual(kden.panels.ntml, NTML);
  let seed = 11;
  const random = (n) => {
    seed = (seed * 1103515245 + 12345) % 2147483648;
    return seed % n;
  };
  for (let run = 0; run < 150; run++) {
    let layout = normalizeLayout(arranged());
    for (let step = 0; step < 25; step++) {
      const name = PANELS[random(PANELS.length)];
      const what = random(6);
      if (what === 0) layout = pinPanel(layout, name, DOCKS[random(4)]).layout;
      else if (what === 1) layout = unpinPanel(layout, name);
      else if (what === 2) layout = removePanel(layout, name);
      else if (what === 3) layout = bringBack(layout, name);
      else if (gridPanels(layout).includes(name)) layout = keyMove(layout, name, ARROW_KEYS[random(4)], gridPanels(layout)).layout;
      else if (isDocked(layout, name)) layout = dockKey(layout, name, ARROW_KEYS[random(4)], random(2) === 1).layout;
      // (a removed panel keeps its room in the flow with no height, #82: a panel may rest on it)
      const resting = PANELS.filter((n) => isRemoved(layout, n) && !isDocked(layout, n));
      assertTidy({ panels: { ...layout.panels, ...Object.fromEntries(resting.map((n) => [n, { ...layout.panels[n], h: 0 }])) } }, [...gridPanels(layout), ...resting]);
      for (const dock of DOCKS) {
        const all = PANELS.filter((n) => layout.panels[n].dock === dock).map((n) => layout.panels[n].i).sort((a, b) => a - b);
        assert.deepEqual(all, all.map((_, k) => k), `${dock} numbered`);
      }
      for (const dock of ["top", "bottom"]) {
        const widths = dockPanels(layout, dock).map((n) => layout.panels[n].w);
        assert.ok(widths.reduce((a, b) => a + b, 0) <= 24, `${dock} one row`);
      }
      // what the page saves passes the server's check: whole places within the grid, docks numbered 0 to 15
      assert.equal(layoutText(layout), layoutText(savedLayout(layoutText(layout))));
    }
  }
});

test("a dock's size: within its limits, kept only when it is not the size it starts with", () => {
  assert.deepEqual(DOCK_SIZES.side, { start: 420, min: 280, max: 640, step: 16 });
  assert.deepEqual(DOCK_SIZES.flat, { start: 12, min: 6, max: 24, step: 1 });
  assert.equal(dockSize(DEFAULT, "left"), 420);
  assert.equal(dockSize(DEFAULT, "top"), 12);
  const wide = withDockSize(DEFAULT, "left", 540);
  assert.deepEqual(wide.docks, { left: { size: 540 } });
  assert.equal(dockSize(wide, "left"), 540);
  assert.deepEqual(withDockSize(wide, "left", 420), DEFAULT);
  assert.deepEqual(withDockSize(DEFAULT, "right", 9999).docks, { right: { size: 640 } });
  assert.deepEqual(withDockSize(DEFAULT, "top", 1).docks, { top: { size: 6 } });
  // damaged sizes: dropped or clamped, unknown docks dropped
  const damaged = savedLayout(JSON.stringify({ ...DEFAULT, docks: { middle: { size: 400 }, left: { size: "500" }, right: 400, top: { size: 16.4 }, bottom: { size: 99 } } }));
  assert.deepEqual(damaged.docks, { top: { size: 16 }, bottom: { size: 24 } });
  // its keys: toward the page's middle it grows, by 16 px or a row; Home and End go to the limits
  assert.equal(dockSize(dockSizeKey(DEFAULT, "left", "ArrowRight").layout, "left"), 436);
  assert.equal(dockSize(dockSizeKey(DEFAULT, "right", "ArrowLeft").layout, "right"), 436);
  assert.equal(dockSize(dockSizeKey(DEFAULT, "right", "ArrowRight").layout, "right"), 404);
  assert.equal(dockSize(dockSizeKey(DEFAULT, "top", "ArrowDown").layout, "top"), 13);
  assert.equal(dockSize(dockSizeKey(DEFAULT, "bottom", "ArrowUp").layout, "bottom"), 13);
  assert.equal(dockSize(dockSizeKey(DEFAULT, "left", "End").layout, "left"), 640);
  assert.equal(dockSizeKey(withDockSize(DEFAULT, "left", 640), "left", "End").limit, "largest");
  assert.equal(dockSizeKey(withDockSize(DEFAULT, "left", 280), "left", "ArrowLeft").limit, "smallest");
  assert.equal(dockSizeKey(DEFAULT, "left", "a").taken, false);
  assert.equal(dockSizeMessage("left", 436, null), "The left edge: 436 px wide.");
  assert.equal(dockSizeMessage("left", 640, "largest"), "The left edge is at its widest.");
  assert.equal(dockSizeMessage("top", 13, null), "The top edge: 13 rows tall.");
});

test("own layouts and the presets keep the docks: pinned panels and sizes", () => {
  const docked = withDockSize(pinPanel(DEFAULT, "charts", "left").layout, "left", 540);
  const saved = saveOwn([], "Pinned", docked);
  assert.deepEqual(saved.own[0].docks, { left: { size: 540 } });
  assert.deepEqual(ownLayout(saved.own, "Pinned"), docked);
  const document = joinDocument(null, saved.own);
  assert.deepEqual(splitDocument(savedLayout(layoutText(document))).own, saved.own);
  // the shipped presets pin NTML on the right edge, first
  for (const { name, layout } of facilityLayouts(PRESETS_TEXT).layouts) {
    assert.deepEqual(layout.panels.ntml, NTML, name);
    assert.deepEqual(dockPanels(layout, "right"), ["ntml"], name);
  }
});

test("D4: the room between the side docks is never under 768 px; the docks get narrower, then the left one folds", () => {
  const both = (size) => ({ left: { count: 1, size }, right: { count: 1, size } });
  // NTML alone at 420 px: nothing happens, down to 1200 px
  for (const width of [1920, 1440, 1200]) {
    const drawn = drawDocks({ width, height: 900, docks: { right: { count: 1, size: 420 } } });
    assert.deepEqual(drawn.right, { px: 420, state: "open", auto: false }, String(width));
    assert.deepEqual(drawn.left, { px: 0, state: "none", auto: false });
  }
  // two at 420: room at 1920; at 1440 both 336 (the design's picture 10); at 1200 the left folds, the right 392
  assert.deepEqual([drawDocks({ width: 1920, height: 900, docks: both(420) }).left.px, drawDocks({ width: 1920, height: 900, docks: both(420) }).right.px], [420, 420]);
  const at1440 = drawDocks({ width: 1440, height: 900, docks: both(420) });
  assert.deepEqual([at1440.left.px, at1440.right.px], [336, 336]);
  const at1200 = drawDocks({ width: 1200, height: 900, docks: both(420) });
  assert.deepEqual(at1200.left, { px: 40, state: "folded", auto: true });
  assert.deepEqual(at1200.right, { px: 392, state: "open", auto: false });
  // opened by hand: the other folds instead
  const opened = drawDocks({ width: 1200, height: 900, docks: both(420), prefer: "left" });
  assert.deepEqual([opened.left.state, opened.right.state, opened.right.auto, opened.left.px], ["open", "folded", true, 392]);
  for (const width of [1200, 1280, 1366, 1440, 1600, 1920]) {
    for (const size of [280, 420, 640]) {
      const drawn = drawDocks({ width, height: 900, docks: both(size) });
      const used = drawn.left.px + drawn.right.px;
      assert.ok(width - used >= 768, `${width} ${size}`);
      for (const dock of ["left", "right"]) if (drawn[dock].state === "open") assert.ok(drawn[dock].px >= 280 && drawn[dock].px <= size);
    }
  }
  // folded by hand: a 40 px strip; empty: none, or in Arrange mode 72 px at the sides and 48 at the top and bottom
  const folded = drawDocks({ width: 1920, height: 900, docks: { left: { count: 2, size: 420, folded: true } } });
  assert.deepEqual(folded.left, { px: 40, state: "folded", auto: false });
  const arranging = drawDocks({ width: 1920, height: 900, arranging: true, docks: {} });
  assert.deepEqual([arranging.left.px, arranging.right.px, arranging.top.px, arranging.bottom.px], [72, 72, 48, 48]);
  // top and bottom together at most half the height: else the bottom folds
  const tall = drawDocks({ width: 1920, height: 600, docks: { top: { count: 1, size: 12 }, bottom: { count: 1, size: 12 } } });
  assert.deepEqual([tall.top.px, tall.bottom.px, tall.bottom.auto], [192, 32, true]);
  const fits = drawDocks({ width: 1920, height: 1080, docks: { top: { count: 1, size: 12 }, bottom: { count: 1, size: 12 } } });
  assert.deepEqual([fits.top.px, fits.bottom.px], [192, 192]);
});

test("folded or open is kept in the browser for each dock, the right one under the NTML sidebar's key", () => {
  assert.equal(foldKey("right", "1234567"), "vzdv.ids.ntmlSidebar.1234567");
  assert.equal(foldKey("left", "1234567"), "vzdv.ids.dock.left.folded.1234567");
  const storage = fakeStorage({ "vzdv.ids.ntmlSidebar.1234567": "folded" });
  assert.deepEqual(readFolded(storage, "1234567"), { left: false, right: true, top: false, bottom: false });
  writeFolded(storage, "1234567", "left", true);
  writeFolded(storage, "1234567", "right", false);
  assert.deepEqual(readFolded(storage, "1234567"), { left: true, right: false, top: false, bottom: false });
  assert.equal(storage.data.has("vzdv.ids.ntmlSidebar.1234567"), false);
  // never in a layout
  assert.ok(!layoutText(pinPanel(DEFAULT, "charts", "left").layout).includes("fold"));
  const blocked = fakeStorage({}, { blocked: true });
  assert.deepEqual(readFolded(blocked, "1234567"), { left: false, right: false, top: false, bottom: false });
  writeFolded(blocked, "1234567", "left", true);
  assert.equal(foldMessage("left", true), "Left edge folded.");
  assert.equal(foldMessage("left", false), "Left edge open.");
  assert.equal(autoFoldMessage("left"), "The left edge was folded to keep room for the page.");
});

test("what the message line says of pinned panels (the design's keyboard table)", () => {
  assert.equal(pinnedMessage("weather", "left", ["charts", "weather"]), "Weather lookup pinned to the left edge, 2 of 2, below Charts lookup.");
  assert.equal(pinnedMessage("weather", "top", ["charts", "weather"]), "Weather lookup pinned to the top edge, 2 of 2, right of Charts lookup.");
  assert.equal(pinnedMessage("weather", "left", ["weather"]), "Weather lookup pinned to the left edge, 1 of 1.");
  assert.equal(dockMoveMessage("weather", "left", ["weather", "charts"], null), "Weather lookup: 1 of 2 on the left edge, above Charts lookup.");
  assert.equal(dockMoveMessage("weather", "left", ["charts", "weather"], "last"), "Weather lookup is the last panel on the left edge.");
  assert.equal(dockResizeMessage("weather", "left", { h: 15, w: 8 }, null), "Weather lookup: 15 tall.");
  assert.equal(dockResizeMessage("weather", "top", { h: 15, w: 8 }, null), "Weather lookup: 8 wide.");
  assert.equal(pinnedArrowMessage("weather", "left"), "Weather lookup is pinned to the left edge. G takes it back into the grid.");
  assert.equal(dockedFocusMessage("ntml", "right", ["ntml"], NTML), "NTML: 1 of 1 on the right edge, 30 tall.");
  assert.equal(handleLabel("ntml", NTML), "NTML, pinned to the right edge, 30 tall");
});

// ---- airport widgets (vzdv-work#106) ----

const {
  MAX_WIDGETS, WIDGET_START, WIDGET_SMALLEST, isWidget, panelTitle, isRemovable, widgetsOf, namesOf, withoutWidgets,
  withListedWidgets, listedDocument, addWidget, withWidgets, addedMessage, refusedMessage, widgetCountText, goneMessage,
} = require("../../static/ids_layout.js");

// the 15 airports with a procedure (the design's Q2), as the page lists them
const AIRPORTS = ["KAPA", "KASE", "KBJC", "KCFO", "KCOS", "KCPR", "KCYS", "KDEN", "KEGE", "KFMN", "KFNL", "KGJT", "KGUR", "KPUB", "KRAP"];

// `icaos` added one after the other to `layout`
function withAdded(layout, ...icaos) {
  let result = layout;
  for (const icao of icaos) {
    const added = addWidget(result, icao, AIRPORTS);
    assert.equal(added.refused, null, icao);
    result = added.layout;
  }
  return result;
}

test("add: a widget lands at the left under the grid's last panel, 8 wide and 24 tall, and says so (AC1)", () => {
  const added = addWidget(defaultLayout(), "KEGE", AIRPORTS);
  assert.equal(added.refused, null);
  assert.deepEqual(added.layout.panels["airport:KEGE"], { x: 0, y: 117, w: 8, h: 24 });
  assert.deepEqual(WIDGET_START, { w: 8, h: 24 });
  // the six stay as they were
  for (const name of PANELS) assert.deepEqual(added.layout.panels[name], defaultLayout().panels[name], name);
  assert.equal(addedMessage("airport:KEGE", added.layout.panels["airport:KEGE"]), "KEGE details added: column 1, row 118, 8 wide, 24 tall.");
  assert.equal(panelTitle("airport:KEGE"), "KEGE details");
  // a second one goes under the first
  const two = addWidget(added.layout, "KASE", AIRPORTS).layout;
  assert.deepEqual(two.panels["airport:KASE"], { x: 0, y: 141, w: 8, h: 24 });
  assert.deepEqual(widgetsOf(two), ["airport:KEGE", "airport:KASE"]);
  assert.deepEqual(namesOf(two), [...PANELS, "airport:KEGE", "airport:KASE"]);
  // a removed panel takes no room: with charts and weather removed it lands under the flight plans
  const fewer = removePanel(removePanel(defaultLayout(), "charts"), "weather");
  assert.deepEqual(addWidget(fewer, "KEGE", AIRPORTS).layout.panels["airport:KEGE"], { x: 0, y: 103, w: 8, h: 24 });
});

test("add: the double, the limit and an airport a widget may not show are refused with a message (AC4)", () => {
  const one = withAdded(defaultLayout(), "KASE");
  const double = addWidget(one, "KASE", AIRPORTS);
  assert.equal(double.refused, "double");
  assert.equal(double.layout, one);
  assert.equal(refusedMessage("KASE", "double"), "KASE details are on the page already.");
  const four = withAdded(one, "KEGE", "KAPA", "KDEN");
  assert.equal(widgetsOf(four).length, MAX_WIDGETS);
  const fifth = addWidget(four, "KCOS", AIRPORTS);
  assert.equal(fifth.refused, "limit");
  assert.equal(fifth.layout, four);
  assert.equal(refusedMessage("KCOS", "limit"), "4 of 4 airports. Remove one to add another.");
  // at the limit the limit is what is said, as the menu says it
  assert.equal(addWidget(four, "KASE", AIRPORTS).refused, "limit");
  assert.equal(widgetCountText(1), "1 of 4 airports");
  assert.equal(widgetCountText(4), "4 of 4 airports. Remove one to add another.");
  for (const icao of ["KRIL", "KXYZ", "kase", "", "<b>"]) {
    const unknown = addWidget(one, icao, AIRPORTS);
    assert.equal(unknown.refused, "unknown", icao);
    assert.equal(unknown.layout, one);
  }
  assert.equal(refusedMessage("KRIL", "unknown"), "KRIL is not an airport with details in the IDS.");
});

test("a widget is saved and restored with its place, in its order, at most four, each once (AC5)", () => {
  let layout = withAdded(defaultLayout(), "KASE", "KEGE");
  layout = movePanel(layout, "airport:KEGE", { x: 8, y: 117 });
  layout = pinPanel(layout, "airport:KASE", "left").layout;
  layout = keyResize(layout, "airport:KEGE", "ArrowLeft").layout;
  const text = layoutText(layout);
  const back = savedLayout(text);
  assert.deepEqual(back, layout);
  assert.equal(layoutText(back), text);
  assert.deepEqual(back.panels["airport:KASE"], { x: 0, y: 117, w: 8, h: 24, dock: "left", i: 0 });
  assert.deepEqual(back.panels["airport:KEGE"], { x: 8, y: 117, w: 7, h: 24 });
  // the six first, then the widgets in their order, whatever order the text has
  const kept = JSON.parse(text);
  assert.deepEqual(Object.keys(kept.panels), [...PANELS, "airport:KASE", "airport:KEGE"]);
  const shuffled = { ...kept, panels: { "airport:KEGE": kept.panels["airport:KEGE"], ...kept.panels } };
  assert.deepEqual(Object.keys(normalizeLayout(shuffled).panels), [...PANELS, "airport:KEGE", "airport:KASE"]);
  // a fifth is dropped, a name that is no airport's is unknown, a widget without a place is left out,
  // a "removed" mark is not kept, a size under the smallest is repaired
  const place = { x: 0, y: 200, w: 8, h: 24 };
  const many = normalizeLayout({
    ...DEFAULT,
    panels: {
      ...DEFAULT.panels,
      "airport:KAPA": place,
      "airport:kase": place,
      "airport:": place,
      "airport:KBJC": { x: 0, y: "200", w: 8, h: 24 },
      "airport:KCOS": { ...place, removed: true },
      "airport:KDEN": { x: 0, y: 200, w: 2, h: 2 },
      "airport:KEGE": place,
      "airport:KGJT": place,
    },
  });
  assert.deepEqual(widgetsOf(many), ["airport:KAPA", "airport:KCOS", "airport:KDEN", "airport:KEGE"]);
  assert.equal(many.panels["airport:KCOS"].removed, undefined);
  assert.deepEqual(many.panels["airport:KDEN"], { x: 0, y: 200, w: WIDGET_SMALLEST.w, h: WIDGET_SMALLEST.h });
  assert.equal(isWidget("airport:KASE"), true);
  assert.equal(isWidget("airport:kase"), false);
  assert.equal(isWidget("kden"), false);
});

test("a widget moves, resizes, pins and is removed like a panel; removed, it can be added again (AC3)", () => {
  let layout = withAdded(defaultLayout(), "KASE", "KEGE");
  // moved by its keys: up above the charts lookup, the panels it lands on move down
  const up = keyMove(layout, "airport:KEGE", "ArrowUp");
  assert.equal(up.past, "airport:KASE");
  layout = up.layout;
  assert.deepEqual(layout.panels["airport:KEGE"], { x: 0, y: 117, w: 8, h: 24 });
  assert.deepEqual(layout.panels["airport:KASE"], { x: 0, y: 141, w: 8, h: 24 });
  // its smallest size is 6 x 8
  let small = layout;
  for (let k = 0; k < 30; k++) small = keyResize(small, "airport:KASE", "ArrowUp").layout;
  for (let k = 0; k < 30; k++) small = keyResize(small, "airport:KASE", "ArrowLeft").layout;
  assert.deepEqual(small.panels["airport:KASE"], { x: 0, y: 141, w: 6, h: 8 });
  assert.equal(keyResize(small, "airport:KASE", "ArrowUp").limit, "smallest height");
  assert.equal(keyResize(small, "airport:KASE", "ArrowLeft").limit, "smallest width");
  // pinned to an edge and back
  const pinned = pinPanel(layout, "airport:KASE", "bottom").layout;
  assert.deepEqual(dockPanels(pinned, "bottom"), ["airport:KASE"]);
  assert.equal(pinnedMessage("airport:KASE", "bottom", dockPanels(pinned, "bottom")), "KASE details pinned to the bottom edge, 1 of 1.");
  assert.deepEqual(unpinPanel(pinned, "airport:KASE").panels["airport:KASE"], { x: 0, y: 141, w: 8, h: 24 });
  // removed: its entry goes (no mark), the panels under it move up, and it can be added again
  assert.equal(isRemovable("airport:KASE"), true);
  const removed = removePanel(layout, "airport:KEGE");
  assert.deepEqual(widgetsOf(removed), ["airport:KASE"]);
  assert.deepEqual(removed.panels["airport:KASE"], { x: 0, y: 117, w: 8, h: 24 });
  assert.equal(removedMessage("airport:KEGE"), "KEGE details removed. Add it again from Layout, Airport details.");
  assert.equal(addWidget(removed, "KEGE", AIRPORTS).refused, null);
  // a pinned widget removed leaves its dock, whose others are numbered again
  const two = pinPanel(pinPanel(layout, "airport:KASE", "left").layout, "airport:KEGE", "left").layout;
  const left = removePanel(two, "airport:KASE");
  assert.deepEqual(dockPanels(left, "left"), ["airport:KEGE"]);
  assert.equal(left.panels["airport:KEGE"].i, 0);
});

test("a facility layout chosen keeps the widgets; an own layout holds its own; reset has none (D6)", () => {
  const facility = facilityLayouts(JSON.stringify({ layouts: [{ name: "Tower", layout: { v: 1, cols: 24, panels: { kden: { x: 0, y: 0, w: 12, h: 23 }, airports: { x: 12, y: 0, w: 12, h: 44 } } } }] })).layouts;
  const tower = facility[0].layout;
  let mine = withAdded(defaultLayout(), "KASE", "KEGE", "KAPA");
  mine = pinPanel(mine, "airport:KEGE", "left").layout;
  mine = pinPanel(mine, "ntml", "left").layout;
  const chosen = withWidgets(tower, mine);
  // the preset's panels as it places them
  for (const name of PANELS) assert.deepEqual(chosen.panels[name], tower.panels[name], name);
  // the pinned widget in its dock (the preset pins NTML right), the others under the preset's last panel, in their order
  assert.deepEqual(dockPanels(chosen, "left"), ["airport:KEGE"]);
  const bottom = Math.max(...gridPanels(tower).map((name) => tower.panels[name].y + tower.panels[name].h));
  assert.deepEqual(chosen.panels["airport:KASE"], { x: 0, y: bottom, w: 8, h: 24 });
  assert.deepEqual(chosen.panels["airport:KAPA"], { x: 0, y: bottom + 24, w: 8, h: 24 });
  // marked as the preset: the widgets do not count
  assert.deepEqual(shownLayout(chosen, { facility }), { kind: "facility", name: "Tower" });
  assert.equal(isOwnArrangement(withAdded(defaultLayout(), "KASE"), { facility }), false);
  // a widget a preset holds is not taken
  const presetWith = { ...tower, panels: { ...tower.panels, "airport:KDEN": { x: 0, y: 300, w: 8, h: 24 } } };
  assert.deepEqual(widgetsOf(withWidgets(presetWith, null)), []);
  // an own layout holds its widgets, and is marked only with them
  const own = saveOwn([], "Approach", chosen).own;
  assert.deepEqual(widgetsOf(ownLayout(own, "Approach")), ["airport:KASE", "airport:KEGE", "airport:KAPA"]);
  assert.deepEqual(shownLayout(chosen, { own }), { kind: "own", name: "Approach" });
  assert.equal(shownLayout(withoutWidgets(chosen), { own }), null);
  // a top or bottom edge with no room for it: the widget goes into the grid
  let top = defaultLayout();
  for (const name of ["kden", "airports"]) top = pinPanel(top, name, "top").layout;
  assert.deepEqual(dockPanels(top, "top"), ["kden", "airports"]);
  let wide = withAdded(defaultLayout(), "KASE");
  wide = pinPanel(wide, "airport:KASE", "top").layout;
  const kept = withWidgets(top, wide);
  assert.equal(kept.panels["airport:KASE"].dock, undefined);
  assert.deepEqual(dockPanels(kept, "top"), ["kden", "airports"]);
  assert.ok(gridPanels(kept).includes("airport:KASE"));
});

test("a widget whose airport left the IDS list is dropped from what the server keeps, in each own layout too (AC7)", () => {
  const layout = withAdded(defaultLayout(), "KASE", "KGUR");
  const listed = AIRPORTS.filter((icao) => icao !== "KGUR");
  assert.deepEqual(widgetsOf(withListedWidgets(layout, listed)), ["airport:KASE"]);
  const document = joinDocument(layout, saveOwn([], "Mine", layout).own);
  const sent = listedDocument(document, listed);
  assert.deepEqual(widgetsOf(sent), ["airport:KASE"]);
  assert.deepEqual(widgetsOf(ownLayout(sent.layouts, "Mine")), ["airport:KASE"]);
  assert.deepEqual(listedDocument(document, AIRPORTS), normalizeDocument(document));
  assert.equal(goneMessage(["airport:KGUR"]), "KGUR details removed: KGUR is no longer on the IDS list.");
});

test("the largest document with four widgets in every layout is within the server's limit", () => {
  let layout = withAdded(defaultLayout(), "KAPA", "KASE", "KBJC", "KCFO");
  for (const name of namesOf(layout)) layout = pinPanel(layout, name, "left").layout;
  let own = [];
  for (let k = 0; k < 10; k++) own = saveOwn(own, `${"𝄞".repeat(39)}${k}`, layout).own;
  const text = layoutText(joinDocument(layout, own));
  assert.ok(new TextEncoder().encode(text).length < 16 * 1024, String(text.length));
});

// ---- the owner's rework of vzdv-work#77 (2026-12-21): widening a panel shrinks the one beside it ----

const { resizePanel, flatResize, flatLargest } = require("../../static/ids_layout.js");

// `base` with the panels in `places` ({name: [x, y, w, h]}) put there, the others as they are
function placed(base, places) {
  const layout = normalizeLayout(base);
  for (const [name, [x, y, w, h]] of Object.entries(places)) layout.panels[name] = { x, y, w, h };
  return normalizeLayout(layout);
}
const KASE = "airport:KASE";
// the default layout with the KASE widget in the grid at `at`
const withKase = (at) => placed(withAdded(defaultLayout(), "KASE"), { [KASE]: at });

test("rework: widened to the right, the panel beside gives up width, its right edge put, down to its smallest; then it moves down", () => {
  const start = defaultLayout();
  const cases = [
    [9, [9, 103, 7, 14]],
    [10, [10, 103, 6, 14]],
    // weather is at its smallest (6): widened further, it moves down below at the width it had, as before
    [11, [8, 117, 8, 14]],
    [16, [8, 117, 8, 14]],
  ];
  for (const [w, weather] of cases) {
    const result = resizePanel(start, "charts", { w });
    assert.deepEqual(place(result, "charts"), [0, 103, w, 14], `charts ${w}`);
    assert.deepEqual(place(result, "weather"), weather, `charts ${w}`);
    assertTidy(result);
  }
  // nothing else moves
  const result = resizePanel(start, "charts", { w: 10 });
  for (const name of ["kden", "airports", "plans", "ntml"]) assert.deepEqual(result.panels[name], start.panels[name], name);
  assert.deepEqual(start, DEFAULT);
});

test("rework: the mirror, widened to the left, the panel beside gives up width, its left edge put", () => {
  const start = defaultLayout();
  const cases = [
    [7, [0, 103, 7, 14]],
    [6, [0, 103, 6, 14]],
    [5, [0, 117, 8, 14]],
  ];
  for (const [x, charts] of cases) {
    const result = resizePanel(start, "weather", { x, w: 16 - x });
    assert.deepEqual(place(result, "weather"), [x, 103, 16 - x, 14], `weather from ${x}`);
    assert.deepEqual(place(result, "charts"), charts, `weather from ${x}`);
    assertTidy(result);
  }
});

test("rework: two panels stacked beside the widened edge both give up width", () => {
  const start = withKase([8, 117, 8, 14]);
  const tall = placed(start, { charts: [0, 103, 8, 28] });
  assertTidy(tall, namesOf(tall));
  const result = resizePanel(tall, "charts", { w: 10 });
  assert.deepEqual(place(result, "weather"), [10, 103, 6, 14]);
  assert.deepEqual(place(result, KASE), [10, 117, 6, 14]);
  assertTidy(result, namesOf(result));
  // only the rows beside it: a panel under the widened one is not beside it
  const short = resizePanel(start, "charts", { w: 10 });
  assert.deepEqual(place(short, "weather"), [10, 103, 6, 14]);
  assert.deepEqual(place(short, KASE), [8, 117, 8, 14]);
});

test("rework: a chain, the nearest gives first, at its smallest it is pushed along and the next gives; then the nearest moves down", () => {
  const start = withKase([16, 103, 8, 14]);
  assertTidy(start, namesOf(start));
  const cases = [
    [9, [9, 103, 7, 14], [16, 103, 8, 14]],
    [10, [10, 103, 6, 14], [16, 103, 8, 14]],
    [11, [11, 103, 6, 14], [17, 103, 7, 14]],
    // the widget at its smallest (6, the design's "Sizes")
    [12, [12, 103, 6, 14], [18, 103, 6, 14]],
    // the whole chain at its smallest: the nearest moves down at the width it had, the widget is back as it was
    [13, [8, 117, 8, 14], [16, 103, 8, 14]],
  ];
  for (const [w, weather, kase] of cases) {
    const result = resizePanel(start, "charts", { w });
    assert.deepEqual(place(result, "weather"), weather, `charts ${w}`);
    assert.deepEqual(place(result, KASE), kase, `charts ${w}`);
    assertTidy(result, namesOf(result));
  }
  // widened past the widget's left edge too: it is then beside the widened edge itself, and gives
  assert.deepEqual(place(resizePanel(start, "charts", { w: 17 }), KASE), [17, 103, 7, 14]);
  assert.deepEqual(place(resizePanel(start, "charts", { w: 19 }), KASE), [16, 117, 8, 14]);
});

test("rework: an airport widget widened gives the same, and a widget beside gives down to the widget's smallest", () => {
  const start = withKase([16, 103, 8, 14]);
  const weather = resizePanel(start, "weather", { w: 10 });
  assert.deepEqual(place(weather, KASE), [18, 103, 6, 14]);
  assert.deepEqual(place(resizePanel(start, "weather", { w: 11 }), KASE), [16, 117, 8, 14]);
  const left = withKase([0, 117, 8, 14]);
  const widget = resizePanel(placed(left, { charts: [8, 117, 8, 14] }), KASE, { w: 10 });
  assert.deepEqual(place(widget, "charts"), [10, 117, 6, 14]);
});

test("rework: a panel already narrower than its smallest gives up nothing", () => {
  // a facility layout draws the weather lookup 4 wide (useFloors)
  const narrow = { v: 1, cols: 24, panels: { ...DEFAULT.panels, weather: { x: 8, y: 103, w: 4, h: 14 } } };
  const { floors } = facilityLayouts(presetFile([{ name: "Narrow", layout: narrow }]));
  useFloors(floors);
  try {
    const start = normalizeLayout(narrow);
    assert.equal(start.panels.weather.w, 4);
    const result = resizePanel(start, "charts", { w: 9 });
    assert.deepEqual(place(result, "weather"), [8, 117, 4, 14]);
    assertTidy(result);
  } finally {
    useFloors(null);
  }
});

test("rework: made narrower again from the same start, the panels beside get their width back, never more than they had", () => {
  const start = withKase([16, 103, 8, 14]);
  for (const w of [13, 12, 11, 10, 9]) resizePanel(start, "charts", { w });
  assert.deepEqual(resizePanel(start, "charts", { w: 8 }), start);
  const narrower = resizePanel(start, "charts", { w: 7 });
  assert.deepEqual(place(narrower, "weather"), [8, 103, 8, 14]);
  assert.deepEqual(place(narrower, KASE), [16, 103, 8, 14]);
  // the keyboard keeps the start while one panel's presses go on
  const names = gridPanels(start);
  let layout = start;
  const seen = [];
  for (const key of ["ArrowRight", "ArrowRight", "ArrowRight", "ArrowRight", "ArrowRight", "ArrowLeft", "ArrowLeft", "ArrowLeft", "ArrowLeft", "ArrowLeft", "ArrowLeft"]) {
    layout = keyResize(layout, "charts", key, names, start).layout;
    seen.push([layout.panels.charts.w, place(layout, "weather"), place(layout, KASE)]);
  }
  assert.deepEqual(seen, [
    [9, [9, 103, 7, 14], [16, 103, 8, 14]],
    [10, [10, 103, 6, 14], [16, 103, 8, 14]],
    [11, [11, 103, 6, 14], [17, 103, 7, 14]],
    [12, [12, 103, 6, 14], [18, 103, 6, 14]],
    [13, [8, 117, 8, 14], [16, 103, 8, 14]],
    [12, [12, 103, 6, 14], [18, 103, 6, 14]],
    [11, [11, 103, 6, 14], [17, 103, 7, 14]],
    [10, [10, 103, 6, 14], [16, 103, 8, 14]],
    [9, [9, 103, 7, 14], [16, 103, 8, 14]],
    [8, [8, 103, 8, 14], [16, 103, 8, 14]],
    [7, [8, 103, 8, 14], [16, 103, 8, 14]],
  ]);
  // cancelled (Esc): the start, every panel's size and place
  assert.deepEqual(resizePanel(start, "charts", { w: 8, h: 14 }), start);
});

test("rework: the sizes the panels beside gave are what is saved", () => {
  const result = resizePanel(withKase([16, 103, 8, 14]), "charts", { w: 12 });
  const saved = parseLayout(layoutText(result));
  assert.deepEqual(saved, result);
  assert.deepEqual(place(saved, "weather"), [12, 103, 6, 14]);
  assert.deepEqual(place(saved, KASE), [18, 103, 6, 14]);
  // and the page's own copy of the grid's places keeps them (layoutWith)
  const places = Object.fromEntries(gridPanels(result).map((name) => [name, result.panels[name]]));
  assert.deepEqual(layoutWith(defaultLayout(), places).panels.weather, { x: 12, y: 103, w: 6, h: 14 });
});

test("rework: heights, narrowing and a panel with nothing beside it resize as before (movePanel)", () => {
  const start = withKase([16, 103, 8, 14]);
  const names = namesOf(start);
  for (const name of gridPanels(start)) {
    const p = start.panels[name];
    for (const h of [p.h - 3, p.h - 1, p.h + 1, p.h + 9]) {
      if (h < resizeFloor(name, p).h) continue;
      assert.deepEqual(resizePanel(start, name, { h }, names), movePanel(start, name, { h }, names), `${name} h ${h}`);
    }
    for (let w = resizeFloor(name, p).w; w <= p.w; w++) assert.deepEqual(resizePanel(start, name, { w }, names), movePanel(start, name, { w }, names), `${name} w ${w}`);
  }
  // the airport table is the grid's width: nothing beside it
  const wide = placed(defaultLayout(), { plans: [0, 79, 20, 24] });
  for (const w of [21, 24]) assert.deepEqual(resizePanel(wide, "plans", { w }), movePanel(wide, "plans", { w }));
});

test("rework: any widening keeps the grid tidy, no panel beside wider than it was nor narrower than its smallest", () => {
  let seed = 7;
  const random = (n) => {
    seed = (seed * 1103515245 + 12345) % 2147483648;
    return seed % n;
  };
  for (let round = 0; round < 300; round++) {
    let layout = withAdded(defaultLayout(), "KASE", "KAPA");
    for (const name of namesOf(layout)) if (layout.panels[name].dock) layout = unpinPanel(layout, name);
    const names = gridPanels(layout);
    for (let k = 0; k < 12; k++) {
      const name = names[random(names.length)];
      layout = (random(2) ? keyMove : keyResize)(layout, name, ARROW_KEYS[random(4)], names).layout;
    }
    const name = names[random(names.length)];
    const from = layout.panels[name];
    const w = from.w + 1 + random(Math.max(1, GRID_COLUMNS - from.x - from.w));
    if (from.x + w > GRID_COLUMNS) continue;
    const result = resizePanel(layout, name, { w }, names);
    assertTidy(result, names);
    assert.equal(result.panels[name].w, w);
    for (const other of names.filter((n) => n !== name)) {
      const was = layout.panels[other];
      const now = result.panels[other];
      assert.ok(now.w <= was.w && now.w >= resizeFloor(other, was).w, `${other} round ${round}`);
      if (now.w < was.w) assert.equal(now.x + now.w, Math.max(was.x + was.w, now.x + now.w), `${other} right edge`);
    }
  }
});

test("rework: at the top and bottom edges the panels after the widened one give up width, then the room at the end", () => {
  let top = withAdded(defaultLayout(), "KASE");
  for (const name of ["charts", "weather", KASE]) top = pinPanel(top, name, "top").layout;
  const widths = (layout) => dockPanels(layout, "top", namesOf(layout)).map((name) => layout.panels[name].w);
  assert.deepEqual(widths(top), [8, 8, 8]);
  const names = namesOf(top);
  let layout = top;
  const seen = [];
  for (let k = 0; k < 5; k++) {
    const result = dockKey(layout, "charts", "ArrowRight", true, names, top);
    seen.push([widths(result.layout), result.limit]);
    layout = result.layout;
  }
  assert.deepEqual(seen, [
    [[9, 7, 8], null],
    [[10, 6, 8], null],
    [[11, 6, 7], null],
    [[12, 6, 6], null],
    // nothing can move down in a dock: as before, no wider
    [[12, 6, 6], "largest width"],
  ]);
  // back again from the same start: their widths back, never more
  for (let k = 0; k < 5; k++) layout = dockKey(layout, "charts", "ArrowLeft", true, names, top).layout;
  assert.deepEqual(widths(layout), [7, 8, 8]);
  // the room at the end goes last
  let room = withAdded(defaultLayout(), "KASE");
  for (const name of ["charts", "weather"]) room = pinPanel(room, name, "top").layout;
  assert.deepEqual(widths(flatResize(room, "charts", 10)), [10, 6]);
  assert.deepEqual(widths(flatResize(room, "charts", 13)), [13, 6]);
  assert.deepEqual(widths(flatResize(room, "charts", 18)), [18, 6]);
  assert.equal(flatResize(room, "charts", 19), null);
  assert.equal(flatLargest(room, "charts"), 18);
  assert.equal(flatLargest(room, "weather"), 16);
  // the grip: from the start of the drag, within the room the panels after it leave
  assert.deepEqual(widths(dockResize(top, "charts", 20, names)), [12, 6, 6]);
  assert.deepEqual(widths(dockResize(top, "charts", 9, names)), [9, 7, 8]);
  assert.deepEqual(widths(dockResize(top, "charts", 8, names)), [8, 8, 8]);
  // the last one takes the room at the end only
  assert.deepEqual(widths(dockResize(top, KASE, 12, names)), [8, 8, 8]);
  // at the sides the panels sit one above the other, the dock's width each: no panel beside another
  let side = defaultLayout();
  for (const name of ["charts", "weather"]) side = pinPanel(side, name, "left").layout;
  assert.equal(dockKey(side, "charts", "ArrowRight", true).kind, "none");
});

// ---- vzdv-work#108: the weather warnings, a panel first of the page; layouts saved before them ----

// The layouts as they were before #108: the default and the facility's (their rows from the file's history), without the
// weather warnings' entry.
const without = (places) => {
  const layout = drawnLayout({ warnings: [0, 0, 24, 12], ntml: [16, 0, 8, 30], ...places });
  delete layout.panels.warnings;
  return layout;
};
const BEFORE = {
  Default: without({ kden: [0, 0, 24, 23], airports: [0, 23, 24, 44], plans: [0, 67, 24, 24], charts: [0, 91, 8, 14], weather: [8, 91, 8, 14] }),
  "KDEN focus": without({ kden: [0, 0, 12, 23], airports: [0, 23, 12, 20], plans: [12, 0, 12, 55], charts: [0, 43, 6, 12], weather: [6, 43, 6, 12] }),
  Center: without({ kden: [0, 52, 24, 23], airports: [0, 0, 24, 26], plans: [0, 26, 15, 26], charts: [15, 35, 9, 17], weather: [15, 26, 9, 9] }),
};
// the panels of `layout` as they were, each in the grid 12 rows further down, under the weather warnings
const madeRoom = (panels) => ({
  warnings: { x: 0, y: 0, w: 24, h: 12 },
  ...Object.fromEntries(Object.entries(panels).map(([name, p]) => [name, p.dock ? { ...p } : { ...p, y: p.y + 12 }])),
});

test("a layout saved before the weather warnings: they are at the top, the arrangement under them as it was, once (#108 AC9)", () => {
  const old = arranged();
  delete old.panels.warnings;
  const now = normalizeLayout(old);
  assert.deepEqual(now, { v: 1, cols: 24, panels: madeRoom(old.panels) });
  assertTidy(now);
  assert.deepEqual(Object.keys(now.panels), PANELS);
  // once: with the entry nothing moves again, in the object or through the browser's text
  assert.deepEqual(normalizeLayout(now), now);
  assert.deepEqual(savedLayout(layoutText(now)), now);
  assert.equal(layoutText(old), layoutText(now));
  // the input is not changed
  assert.equal(old.panels.warnings, undefined);
  // read from the browser, and from the account (the page's two ways)
  const storage = fakeStorage({ "vzdv.ids.layout.v1.1234567": JSON.stringify(old) });
  assert.deepEqual(readLayout(storage, "1234567"), now);
  const account = accountCopy({ account: "ok", accountLayout: JSON.stringify(old), accountTime: "2026-12-21T00:00:00Z" });
  assert.deepEqual(pickLayout({ local: null, sync: null, account }).layout, now);
});

test("a layout with the weather warnings' entry is left as it is: moved, removed or pinned, they stay so (#108 AC8, AC9)", () => {
  for (const entry of [
    { x: 0, y: 200, w: 12, h: 8 },
    { x: 0, y: 0, w: 24, h: 12, removed: true },
    { x: 0, y: 0, w: 24, h: 12, dock: "left", i: 0 },
  ]) {
    const layout = arranged();
    layout.panels.warnings = entry;
    assert.deepEqual(normalizeLayout(layout), layout);
  }
  // a layout without a usable panel is the default, its places counted once
  assert.deepEqual(normalizeLayout({ v: 1, cols: 24, panels: {} }), DEFAULT);
  assert.deepEqual(normalizeLayout({ v: 1, cols: 24, panels: { kden: "left", clock: { x: 0, y: 0, w: 4, h: 4 } } }), DEFAULT);
});

test("an older layout with a removed panel, a panel pinned to an edge, a panel missing, and airport widgets (#108 AC9)", () => {
  const old = structuredClone(BEFORE.Default);
  old.panels.kden.removed = true;
  Object.assign(old.panels.charts, { dock: "left", i: 0 });
  delete old.panels.weather;
  old.panels["airport:KASE"] = { x: 0, y: 105, w: 8, h: 24 };
  old.panels["airport:KEGE"] = { x: 8, y: 105, w: 8, h: 24, dock: "bottom", i: 0 };
  old.docks = { left: { size: 280 } };
  const now = normalizeLayout(old);
  // the removed panel and the widget in the grid moved down; the pinned ones kept their grid place; the missing one is
  // at its default place, which counts the warnings already
  assert.deepEqual(now.panels, {
    ...DEFAULT.panels,
    kden: { ...DEFAULT.panels.kden, removed: true },
    charts: { x: 0, y: 91, w: 8, h: 14, dock: "left", i: 0 },
    "airport:KASE": { x: 0, y: 117, w: 8, h: 24 },
    "airport:KEGE": { x: 8, y: 105, w: 8, h: 24, dock: "bottom", i: 0 },
  });
  assert.deepEqual(now.docks, { left: { size: 280 } });
  const shown = gridPanels(now);
  assertTidy(packLayout(now, shown), shown);
  // brought back, the removed panel is where it was: over the airport table, under the warnings
  const back = bringBack(packLayout(now, shown), "kden", namesOf(now));
  assert.deepEqual(place(back, "warnings"), [0, 0, 24, 12]);
  assert.deepEqual(place(back, "kden"), [0, 12, 24, 23]);
});

test("the default and each facility layout from before are today's of the same name; the menu still marks it (#108 AC9)", () => {
  assert.deepEqual(normalizeLayout(BEFORE.Default), DEFAULT);
  assert.equal(isDefaultLayout(BEFORE.Default), true);
  withPresetFloors(() => {
    const facility = facilityLayouts(PRESETS_TEXT).layouts;
    for (const { name, layout } of facility) {
      const saved = savedLayout(JSON.stringify(BEFORE[name]));
      assert.deepEqual(saved, layout, name);
      assert.deepEqual(shownLayout(saved, { facility }), { kind: "facility", name });
      assert.equal(isOwnArrangement(saved, { facility, saved }), false, name);
      // with an airport widget too, which a facility layout chosen keeps
      const withWidget = structuredClone(BEFORE[name]);
      withWidget.panels["airport:KASE"] = { x: 0, y: 105, w: 8, h: 24 };
      assert.deepEqual(shownLayout(savedLayout(JSON.stringify(withWidget)), { facility }), { kind: "facility", name });
    }
  });
});

test("the controller's own named layouts from before get the weather warnings too, each once (#108 AC9)", () => {
  const mine = arranged();
  delete mine.panels.warnings;
  const document = { ...BEFORE.Default, layouts: [{ name: "Mine", panels: mine.panels }, { name: "Default's", panels: BEFORE.Default.panels }] };
  const read = savedLayout(JSON.stringify(document));
  const { arrangement, own } = splitDocument(read);
  // the default arrangement with own layouts is today's page still
  assert.equal(arrangement, null);
  assert.deepEqual(own.map((entry) => entry.name), ["Mine", "Default's"]);
  assert.deepEqual(ownLayout(own, "Mine").panels, madeRoom(mine.panels));
  assert.deepEqual(ownLayout(own, "Default's"), DEFAULT);
  // the one the page shows is still marked, and the document keeps the same through another save and read
  assert.deepEqual(shownLayout(normalizeLayout(mine), { own }), { kind: "own", name: "Mine" });
  assert.deepEqual(savedLayout(layoutText(joinDocument(arrangement, own))), read);
  assert.deepEqual(listedDocument(read, AIRPORTS), read);
});

test("an older layout at the last row stays within the grid, and settles without an overlap (#108 AC9)", () => {
  const old = structuredClone(BEFORE.Default);
  old.panels.plans.y = 2000;
  old.panels.weather.y = 1990;
  const now = normalizeLayout(old);
  assert.equal(now.panels.plans.y, 2000);
  assert.equal(now.panels.weather.y, 2000);
  for (const name of PANELS) assert.ok(now.panels[name].y <= 2000, name);
  assertTidy(packLayout(now));
});

test("the weather warnings move, resize, pin, are removed and come back like the other panels (#108 AC8)", () => {
  assert.equal(isRemovable("warnings"), true);
  const down = keyMove(DEFAULT, "warnings", "ArrowDown");
  assert.equal(down.past, "kden");
  assert.deepEqual(place(down.layout, "kden"), [0, 0, 24, 23]);
  assert.deepEqual(place(down.layout, "warnings"), [0, 23, 24, 12]);
  assertTidy(down.layout);
  assert.equal(moveMessage("warnings", "ArrowDown", down, down.layout.panels.warnings), "Weather warnings: column 1, row 24, below KDEN corridors and gates.");
  // resized down to its smallest, 6 by 6
  let small = DEFAULT;
  for (let i = 0; i < 24; i++) small = keyResize(keyResize(small, "warnings", "ArrowLeft").layout, "warnings", "ArrowUp").layout;
  assert.deepEqual(place(small, "warnings"), [0, 0, 6, 6]);
  assertTidy(small);
  // pinned to a side and to the top edge, and taken back to its place
  for (const dock of ["left", "top"]) {
    const { layout, refused } = pinPanel(DEFAULT, "warnings", dock);
    assert.equal(refused, null);
    assert.deepEqual(dockPanels(layout, dock), ["warnings"]);
    assert.deepEqual(place(layout, "kden"), [0, 0, 24, 23]);
    assertTidy(layout);
    assert.deepEqual(savedLayout(layoutText(layout)), layout);
    assert.deepEqual(unpinPanel(layout, "warnings"), DEFAULT);
  }
  // removed, saved, and back
  const removed = removePanel(DEFAULT, "warnings");
  assert.deepEqual(place(removed, "kden"), [0, 0, 24, 23]);
  assert.deepEqual(savedLayout(layoutText(removed)), removed);
  assert.deepEqual(bringBack(removed, "warnings"), DEFAULT);
  assert.equal(removedMessage("warnings"), "Weather warnings removed. Bring it back from Layout, Panels.");
});
