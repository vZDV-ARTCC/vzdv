const test = require("node:test");
const assert = require("node:assert/strict");
const {
  PANELS, REMOVABLE_PANELS, LAYOUT_VERSION, GRID_COLUMNS, defaultLayout, normalizeLayout, parseLayout,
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
