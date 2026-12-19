const test = require("node:test");
const assert = require("node:assert/strict");
const {
  applySnapshot, startPolling, POLL_INTERVAL, applyFilters, setUpFilters, FILTER_STORAGE_KEY, chooseSort, setUpSort,
  setUpColumns, COLUMNS_STORAGE_KEY,
} = require("../../static/ids_page.js");

// What new elements and text nodes are created by.
const DOCUMENT = {
  createElement: () => new Element(),
  createTextNode(text) {
    const node = new Element();
    node._text = text;
    return node;
  },
};

class Element {
  constructor(attributes = {}) {
    this.ownerDocument = DOCUMENT;
    this.attributes = { ...attributes };
    this.dataset = {};
    this.children = [];
    this.style = { backgroundColor: "" };
    this.hidden = false;
    this.className = "";
    this.textWrites = 0;
    this.appends = 0;
    this._text = "";
  }

  get textContent() {
    return this._text + this.children.map((child) => child.textContent).join("");
  }

  set textContent(value) {
    this.textWrites++;
    this._text = value;
    this.children = [];
  }

  getAttribute(name) {
    return this.attributes[name] ?? null;
  }

  setAttribute(name, value) {
    this.attributes[name] = value;
  }

  replaceChildren(...nodes) {
    this.textWrites++;
    this._text = "";
    for (const child of [...this.children]) child.remove();
    for (const node of nodes) this.appendChild(node);
  }

  appendChild(child) {
    child.remove();
    this.children.push(child);
    child.parentNode = this;
    this.appends++;
    return child;
  }

  remove() {
    if (this.parentNode) {
      const siblings = this.parentNode.children;
      siblings.splice(siblings.indexOf(this), 1);
      this.parentNode = null;
    }
  }

  querySelector(selector) {
    for (const child of this.children) {
      if (selector.startsWith("#") && child.attributes.id === selector.slice(1)) return child;
      if (selector === `[data-field="${child.attributes["data-field"]}"]`) return child;
      const descendant = child.querySelector(selector);
      if (descendant) return descendant;
    }
    return null;
  }

  // `#id`, `[name]` and `[name="value"]` only
  matches(selector) {
    if (selector.startsWith("#")) return this.attributes.id === selector.slice(1);
    const [, name, value] = selector.match(/^\[([\w-]+)(?:="([^"]*)")?\]$/) ?? [];
    assert.ok(name, `the fake DOM can't match ${selector}`);
    return value === undefined ? Object.hasOwn(this.attributes, name) : this.attributes[name] === value;
  }

  querySelectorAll(selector) {
    return this.children.flatMap((child) => [...(child.matches(selector) ? [child] : []), ...child.querySelectorAll(selector)]);
  }

  closest(selector) {
    for (let node = this; node; node = node.parentNode) if (node.matches?.(selector)) return node;
    return null;
  }

  addEventListener(name, callback) {
    ((this.listeners ??= {})[name] ??= []).push(callback);
  }

  cloneNode() {
    const clone = new Element(this.attributes);
    clone.dataset = { ...this.dataset };
    clone.style = { ...this.style };
    clone.hidden = this.hidden;
    clone.className = this.className;
    clone._text = this._text;
    for (const child of this.children) clone.appendChild(child.cloneNode(true));
    return clone;
  }
}

const OVERVIEW_FIELDS = ["airport-link", "charts", "dep_rwys", "dep_source", "arr_rwys", "arr_source", "split", "dep_name",
  "arr_name", "flow_name", "suggestion", "issue", "atis_info", "conditions", "wind", "altimeter", "raw_metar",
  "departures", "arrivals", "total", "fp_departures", "fp_arrivals", "fp_total"];
const SECTION_FIELDS = {
  dep: ["direction", "rwy", "gates"],
  arr: ["gate", "rwy", "stars"],
  atis: ["label", "letter", "preset", "received", "airport_conditions", "notams", "text_atis"],
};
const SUMMARY_IDS = ["ids-issue", "ids-dep-rwys", "ids-dep-source", "ids-dep-name", "ids-arr-rwys", "ids-arr-source",
  "ids-arr-name", "ids-suggestion", "ids-suggested-flow", "ids-conditions", "ids-weather", "ids-metar",
  "ids-fp-departures", "ids-fp-arrivals", "ids-fp-total", "ids-fp-unknown"];

function addSection(page, name, fields, { table = true, empty = true, section = false } = {}) {
  const ids = [`ids-${name}-rows`, `ids-${name}-template`];
  if (table) ids.push(`ids-${name}-table`);
  if (empty) ids.push(`ids-${name}-empty`);
  if (section) ids.push(`ids-${name}-section`);
  for (const id of ids) page.appendChild(new Element({ id }));
  const prototype = new Element();
  for (const name of fields) prototype.appendChild(new Element({ "data-field": name }));
  page.querySelector(`#ids-${name}-template`).content = templateContent(prototype);
}

// A template's content: its one row.
function templateContent(row) {
  return { firstElementChild: row, querySelectorAll: (selector) => row.querySelectorAll(selector) };
}

// A fake IDS page. Airport pages for combined airports have no corridor or gate tables;
// a split airport's arrival-gate table is in a section that hides while there are no gates.
function fixture(mode = "overview", { warning = "", split = true } = {}) {
  const page = new Element();
  page.dataset = { mode, url: mode === "overview" ? "/ids/data" : "/ids/KDEN/data", warning };
  const listeners = new Map();
  page.ownerDocument = {
    hidden: false,
    addEventListener: (name, callback) => listeners.set(name, callback),
    removeEventListener: (name) => listeners.delete(name),
    setHidden(hidden) {
      this.hidden = hidden;
      listeners.get("visibilitychange")?.();
    },
  };
  for (const id of ["ids-status", "ids-warning", "ids-updated"]) page.appendChild(new Element({ id }));
  if (mode === "overview") {
    addSection(page, "airports", OVERVIEW_FIELDS);
  } else {
    for (const id of SUMMARY_IDS) page.appendChild(new Element({ id }));
    if (split) {
      addSection(page, "dep", SECTION_FIELDS.dep);
      addSection(page, "arr", SECTION_FIELDS.arr, { empty: false, section: true });
      page.appendChild(new Element({ id: "ids-arr-variant" }));
    }
    addSection(page, "atis", SECTION_FIELDS.atis, { table: false });
  }
  if (warning) page.querySelector("#ids-warning").textContent = `${warning} Displaying last available data; it may be stale.`;
  return page;
}

function airport(icao = "KDEN", changes = {}) {
  return {
    icao, dep_rwys: "25", arr_rwys: "26", dep_name: "WEST", arr_name: "WEST", arr_variant: null, dep_source: "atis",
    arr_source: "weather", match_icao: null, suggestion: null, is_split: true, atis_info: "DEP A 1453Z",
    conditions: "VFR", wind: "270@10", altimeter: "30.01", raw_metar: "KDEN 27010KT",
    metar_parts: [{ text: "KDEN 27010KT", conditions: null }], issue: null, towered: true, has_traffic: false,
    estimate_note: null, departures: 0, arrivals: 0, total: 0,
    ...changes,
  };
}

function snapshot(rows = [airport()], changes = {}) {
  return { updated_at: "2026-09-05T12:00:00Z", warning: null, rows, ...changes };
}

function atis(atis_type = "departure", changes = {}) {
  return {
    atis_type, label: "Departure ATIS", letter: "A", preset: "WEST", received: "1453Z", age: "just now",
    airport_conditions: "", notams: "", text_atis: "", ...changes,
  };
}

// a row of the arrival-gate table: a gate, a runway it lands on, and its STARs that land there
function arrival(gate, rwy, stars) {
  return { key: `${gate} ${rwy}`, gate, rwy, stars };
}

function detailSnapshot(detailChanges = {}, changes = {}) {
  return {
    updated_at: "2026-09-05T12:00:00Z", warning: null,
    detail: {
      ...airport("KDEN"), suggestion: "D WEST / A WEST", suggestion_differs: false,
      dep_rows: [], arr_rows: [], atis: [], ...detailChanges,
    },
    ...changes,
  };
}

function field(row, name) {
  return row.querySelector(`[data-field="${name}"]`);
}

function textWrites(element) {
  return element.textWrites + element.children.reduce((sum, child) => sum + textWrites(child), 0);
}

function environment(fetch) {
  const timers = new Map();
  let id = 0;
  let maxTimers = 0;
  return {
    fetch,
    AbortController,
    timers,
    get maxTimers() { return maxTimers; },
    setTimeout(callback, delay) {
      timers.set(++id, { callback, delay });
      maxTimers = Math.max(maxTimers, timers.size);
      return id;
    },
    clearTimeout(timer) { timers.delete(timer); },
    async tick(delay) {
      const entry = Array.from(timers).find(([, timer]) => timer.delay === delay);
      assert.ok(entry, `Expected a ${delay}ms timer`);
      timers.delete(entry[0]);
      await entry[1].callback();
    },
  };
}

function response(data, status = 200) {
  return { status, ok: status >= 200 && status < 300, json: async () => data };
}

const settle = () => new Promise((resolve) => setImmediate(resolve));

test("unchanged snapshots retain rows, cells, selected text, and user-sorted order without text writes", () => {
  const page = fixture();
  const data = snapshot([airport("KDEN"), airport("KAPA", { is_split: false })]);
  applySnapshot(page, data);
  const body = page.querySelector("#ids-airports-rows");
  const [den, apa] = body.children;
  const selected = field(den, "raw_metar");
  body.appendChild(den);
  const appends = body.appends;
  const writes = textWrites(page);
  applySnapshot(page, data);
  assert.deepEqual(body.children, [apa, den]);
  assert.equal(field(den, "raw_metar"), selected);
  assert.equal(textWrites(page), writes);
  assert.equal(body.appends, appends);
});

test("overview switches split flow, sources, issues, conditions, and membership in place", () => {
  const page = fixture();
  applySnapshot(page, snapshot([
    airport("KDEN", { issue: "No METAR available", conditions: null, arr_rwys: "", arr_name: null, arr_source: null }),
    airport("KAPA"),
  ]));
  const body = page.querySelector("#ids-airports-rows");
  const den = body.children[0];
  const badge = field(den, "conditions");
  const split = field(den, "split");
  assert.equal(field(den, "issue").hidden, false);
  assert.equal(field(den, "issue").textContent, "No METAR available");
  assert.equal(field(den, "arr_rwys").textContent, "—");
  assert.equal(field(den, "arr_source").hidden, true);
  assert.equal(field(den, "dep_source").textContent, "ATIS");
  assert.equal(field(den, "charts").getAttribute("aria-label"), "Show KDEN charts");
  assert.equal(split.hidden, false);
  assert.equal(field(den, "arr_name").textContent, "ARR: —");

  applySnapshot(page, snapshot([
    airport("KDEN", { conditions: "LIFR", dep_name: "NORTH", suggestion: "D SOUTH / A SOUTH" }),
    airport("KCOS"),
  ]));
  assert.equal(body.children[0], den);
  assert.deepEqual(body.children.map((row) => row.dataset.key), ["KDEN", "KCOS"]);
  assert.equal(field(den, "issue").hidden, true);
  assert.equal(field(den, "suggestion").textContent, "Suggested: D SOUTH / A SOUTH");
  assert.equal(field(den, "suggestion").hidden, false);
  assert.equal(field(den, "conditions"), badge);
  assert.equal(badge.style.backgroundColor, "purple");
  assert.equal(field(den, "dep_name").textContent, "DEP: NORTH");
  // estimated and matched runways aren't marked in the table
  assert.equal(field(den, "arr_source").hidden, true);

  applySnapshot(page, snapshot([airport("KDEN", {
    is_split: false, conditions: "IFR", dep_source: "matched", arr_source: "matched", match_icao: "KDEN",
  })]));
  assert.equal(split.hidden, true);
  assert.equal(field(den, "dep_name").textContent, "");
  assert.equal(field(den, "flow_name").textContent, "WEST");
  assert.equal(field(den, "suggestion").hidden, true);
  assert.equal(field(den, "airport-link").textContent, "KDEN");
  assert.equal(field(den, "dep_source").hidden, true);
  assert.equal(field(den, "dep_source").textContent, "");
  assert.equal(badge.style.backgroundColor, "");
  assert.equal(badge.className, "badge rounded-pill text-bg-danger");

  applySnapshot(page, snapshot([]));
  assert.equal(body.children.length, 0);
  assert.equal(page.querySelector("#ids-airports-table").hidden, true);
  assert.equal(page.querySelector("#ids-airports-empty").hidden, false);
});

test("METARs highlight low ceilings and visibilities and only rerender when they change", () => {
  const page = fixture();
  const ifr = [
    { text: "KDEN 27010KT ", conditions: null }, { text: "2SM", conditions: "IFR" },
    { text: " BR ", conditions: null }, { text: "OVC004", conditions: "LIFR" },
  ];
  applySnapshot(page, snapshot([airport("KDEN", { metar_parts: ifr })]));
  const metar = field(page.querySelector("#ids-airports-rows").children[0], "raw_metar");
  assert.equal(metar.textContent, "KDEN 27010KT 2SM BR OVC004");
  assert.equal(metar.className, "font-monospace small");
  assert.deepEqual(metar.children.map((child) => child.className), ["", "metar-ifr", "", "metar-lifr"]);
  assert.equal(metar.children[1].title, "IFR");

  const writes = textWrites(page);
  applySnapshot(page, snapshot([airport("KDEN", { metar_parts: ifr })]));
  assert.equal(textWrites(page), writes);

  applySnapshot(page, snapshot([airport("KDEN", { raw_metar: null, metar_parts: [] })]));
  assert.equal(metar.textContent, "—");
  assert.equal(metar.className, "text-muted");
  assert.equal(metar.children.length, 0);
});

test("detail sections keep row identity across corridor, gate, and ATIS changes", () => {
  const page = fixture("airport");
  applySnapshot(page, detailSnapshot({
    issue: "No METAR available", suggestion: null, wind: null, altimeter: null, raw_metar: null, metar_parts: [],
  }));
  assert.equal(page.querySelector("#ids-issue").hidden, false);
  assert.equal(page.querySelector("#ids-suggestion").hidden, true);
  assert.equal(page.querySelector("#ids-weather").textContent, "No METAR");
  assert.equal(page.querySelector("#ids-metar").hidden, true);
  assert.equal(page.querySelector("#ids-dep-empty").hidden, false);
  assert.equal(page.querySelector("#ids-arr-section").hidden, true);
  assert.equal(page.querySelector("#ids-atis-empty").hidden, false);

  const north = { corridor: "north", direction: "N", rwy: "34L", gates: ["BAYLR"] };
  const south = { corridor: "south", direction: "S", rwy: "16R", gates: [] };
  const arrivals = [arrival("NE", "8", ["AALLE", "LAWGR"]), arrival("SE", "7", [])];
  applySnapshot(page, detailSnapshot({
    dep_rows: [north, south], arr_rows: arrivals,
    atis: [atis("departure", { airport_conditions: "DEPG RWY 34L." }), atis("arrival", { label: "Arrival ATIS", letter: "N" })],
  }));
  const depBody = page.querySelector("#ids-dep-rows");
  const arrBody = page.querySelector("#ids-arr-rows");
  const atisBody = page.querySelector("#ids-atis-rows");
  const depRow = depBody.children[0];
  const runway = field(depRow, "rwy");
  const departureAtis = atisBody.children[0];
  assert.equal(page.querySelector("#ids-issue").hidden, true);
  assert.equal(page.querySelector("#ids-weather").textContent, "270@10 · 30.01");
  assert.equal(page.querySelector("#ids-dep-source").textContent, "ATIS");
  assert.equal(page.querySelector("#ids-arr-source").textContent, "EST");
  assert.equal(field(depBody.children[1], "gates").textContent, "No gates assigned");
  assert.equal(page.querySelector("#ids-arr-section").hidden, false);
  assert.deepEqual(arrBody.children.map((row) => row.dataset.key), ["NE 8", "SE 7"]);
  assert.equal(field(arrBody.children[0], "gate").textContent, "NE");
  assert.equal(field(arrBody.children[0], "rwy").textContent, "8");
  assert.equal(field(arrBody.children[0], "stars").textContent, "AALLE LAWGR");
  assert.equal(field(arrBody.children[1], "stars").textContent, "");
  assert.equal(field(departureAtis, "received").textContent, "Received 1453Z (just now)");
  assert.equal(field(departureAtis, "airport_conditions").hidden, false);
  assert.equal(field(departureAtis, "notams").hidden, true);

  applySnapshot(page, detailSnapshot({
    dep_name: "EAST", suggestion: "D WEST / A WEST", suggestion_differs: true,
    dep_rows: [{ ...north, rwy: "25", gates: ["BAYLR", "COORZ"] }, { ...south, corridor: "east" }],
    arr_rows: [arrivals[1]],
    atis: [atis("departure", { letter: "B", age: "2 min ago" })],
  }));
  assert.equal(depBody.children[0], depRow);
  assert.equal(field(depRow, "rwy"), runway);
  assert.equal(runway.textContent, "25");
  assert.equal(field(depRow, "gates").textContent, "BAYLR COORZ");
  assert.deepEqual(depBody.children.map((child) => child.dataset.key), ["north", "east"]);
  assert.deepEqual(arrBody.children.map((child) => child.dataset.key), ["SE 7"]);
  assert.equal(atisBody.children[0], departureAtis);
  assert.equal(atisBody.children.length, 1);
  assert.equal(field(departureAtis, "letter").textContent, "B");
  assert.equal(page.querySelector("#ids-dep-name").textContent, "EAST");
  assert.equal(page.querySelector("#ids-suggested-flow").className, "badge text-wrap text-start text-bg-warning");

  const writes = textWrites(page);
  applySnapshot(page, detailSnapshot({
    dep_name: "EAST", suggestion: "D WEST / A WEST", suggestion_differs: true,
    dep_rows: [{ ...north, rwy: "25", gates: ["BAYLR", "COORZ"] }, { ...south, corridor: "east" }],
    arr_rows: [arrivals[1]],
    atis: [atis("departure", { letter: "B", age: "2 min ago" })],
  }));
  assert.equal(textWrites(page), writes);
});

test("combined airport pages render without corridor or gate tables", () => {
  const page = fixture("airport", { split: false });
  applySnapshot(page, detailSnapshot({
    icao: "KAPA", is_split: false, dep_rwys: "17L, 17R", dep_source: "matched", match_icao: "KDEN",
    atis: [atis("combined", { label: "ATIS" })],
  }));
  assert.equal(page.querySelector("#ids-dep-rwys").textContent, "17L, 17R");
  assert.equal(page.querySelector("#ids-dep-source").getAttribute("title"), "Matched to KDEN's flow");
  assert.equal(page.querySelector("#ids-atis-rows").children.length, 1);
});

test("the arrival-gate table is hidden, heading and all, while the arrival flow has no gates", () => {
  const page = fixture("airport");
  const section = page.querySelector("#ids-arr-section");
  const arrBody = page.querySelector("#ids-arr-rows");
  const keys = () => arrBody.children.map((row) => row.dataset.key);
  const east = [
    arrival("NE", "8", ["AALLE", "LAWGR", "LANDR"]),
    arrival("NW", "8", ["FLATI", "LONGZ", "RAMMS", "TOMSN"]),
    arrival("SE", "7", ["CLASH", "NIIXX", "DANDD", "QUAIL"]),
    arrival("SW", "7", ["SSKII", "TBARR", "LARKS", "POWDR"]),
  ];
  applySnapshot(page, detailSnapshot({ arr_name: "EAST ALL", arr_rwys: "7, 8", arr_rows: east }));
  assert.equal(section.hidden, false);
  assert.equal(page.querySelector("#ids-arr-table").hidden, false);
  assert.deepEqual(keys(), ["NE 8", "NW 8", "SE 7", "SW 7"]);
  assert.equal(field(arrBody.children[3], "gate").textContent, "SW");
  assert.equal(field(arrBody.children[3], "rwy").textContent, "7");
  assert.equal(field(arrBody.children[3], "stars").textContent, "SSKII TBARR LARKS POWDR");

  // a flow without gates: no table, and the arrival runways and flow at the top stay
  applySnapshot(page, detailSnapshot({ arr_name: "NO GATES", arr_rwys: "16L, 16R, 17R", arr_rows: [] }));
  assert.equal(section.hidden, true);
  assert.deepEqual(keys(), []);
  assert.equal(page.querySelector("#ids-arr-rwys").textContent, "16L, 16R, 17R");
  assert.equal(page.querySelector("#ids-arr-name").textContent, "NO GATES");

  // and back to a flow with gates, where gates share a runway differently
  const badger = [arrival("NE", "26", ["AALLE", "LAWGR"]), arrival("NW", "7", ["FLATI", "LONGZ"])];
  applySnapshot(page, detailSnapshot({ arr_name: "HONEY BADGER (DEP)", arr_rwys: "7, 26", arr_rows: badger }));
  assert.equal(section.hidden, false);
  assert.deepEqual(keys(), ["NE 26", "NW 7"]);
  assert.equal(field(arrBody.children[0], "rwy").textContent, "26");
});

test("a converging arrival flow is named as its vATIS preset; the gate table names the half it shows", () => {
  const page = fixture("airport");
  const half = page.querySelector("#ids-arr-variant");
  const rows = [
    arrival("NE", "16L", ["AALLE", "LAWGR", "LANDR"]),
    arrival("SE", "17R", ["CLASH", "NIIXX", "DANDD", "QUAIL"]),
  ];
  applySnapshot(page, detailSnapshot({
    arr_name: "SOUTH EAST", arr_variant: "SOUTH EAST VISUAL (MORE SOUTH)", arr_rwys: "16L, 16R, 17R", arr_rows: rows,
  }));
  assert.equal(page.querySelector("#ids-arr-name").textContent, "SOUTH EAST");
  assert.equal(half.hidden, false);
  assert.equal(half.textContent, "Half for this weather: SOUTH EAST VISUAL (MORE SOUTH)");
  assert.deepEqual(page.querySelector("#ids-arr-rows").children.map((row) => row.dataset.key), ["NE 16L", "SE 17R"]);

  // a flow without halves: the line hides
  applySnapshot(page, detailSnapshot({ arr_name: "SOUTH CALM", arr_variant: null, arr_rows: rows }));
  assert.equal(page.querySelector("#ids-arr-name").textContent, "SOUTH CALM");
  assert.equal(half.hidden, true);
  assert.equal(half.textContent, "");

  // the overview's Flow column shows the vATIS name only
  const overview = fixture("overview");
  applySnapshot(overview, snapshot([airport("KDEN", {
    arr_name: "SOUTH EAST", arr_variant: "SOUTH EAST VISUAL (MORE SOUTH)", arr_rwys: "16L, 16R, 17R",
  })]));
  const den = overview.querySelector("#ids-airports-rows").children[0];
  assert.equal(field(den, "arr_name").textContent, "ARR: SOUTH EAST");
  assert.equal(field(den, "arr_rwys").textContent, "16L, 16R, 17R");
});

test("a detail without the half's field is refused", () => {
  const page = fixture("airport");
  const detail = detailSnapshot();
  delete detail.detail.arr_variant;
  assert.throws(() => applySnapshot(page, detail), /Invalid IDS detail/);
});

test("a gate whose STARs land on two runways has a row for each, kept in the data's order", () => {
  const page = fixture("airport");
  const arrBody = page.querySelector("#ids-arr-rows");
  const keys = () => arrBody.children.map((row) => row.dataset.key);
  const ne = arrival("NE", "35R", ["AALLE", "LAWGR", "LANDR"]);
  const nw = arrival("NW", "34R", ["FLATI", "LONGZ", "RAMMS", "TOMSN"]);
  applySnapshot(page, detailSnapshot({ arr_name: "NORTH CALM", arr_rows: [
    ne, nw, arrival("SE", "35R", ["CLASH", "NIIXX", "DANDD", "QUAIL"]),
    arrival("SW", "35L", ["SSKII", "LARKS", "POWDR"]), arrival("SW", "35R", ["TBARR", "LARKS", "POWDR"]),
  ] }));
  const [neRow, nwRow, seRow] = arrBody.children;
  assert.deepEqual(keys(), ["NE 35R", "NW 34R", "SE 35R", "SW 35L", "SW 35R"]);

  // NORTH IMC splits SE too: the new row goes in its place, the others stay the same rows
  applySnapshot(page, detailSnapshot({ arr_name: "NORTH IMC", arr_rows: [
    ne, nw, arrival("SE", "35L", ["NIIXX", "DANDD", "QUAIL"]), arrival("SE", "35R", ["CLASH", "DANDD", "QUAIL"]),
    arrival("SW", "35L", ["TBARR", "LARKS", "POWDR"]), arrival("SW", "35R", ["SSKII", "LARKS", "POWDR"]),
  ] }));
  assert.deepEqual(keys(), ["NE 35R", "NW 34R", "SE 35L", "SE 35R", "SW 35L", "SW 35R"]);
  assert.equal(arrBody.children[0], neRow);
  assert.equal(arrBody.children[1], nwRow);
  assert.equal(arrBody.children[3], seRow);
  assert.equal(field(seRow, "stars").textContent, "CLASH DANDD QUAIL");
  assert.equal(field(arrBody.children[2], "gate").textContent, "SE");
  assert.equal(field(arrBody.children[2], "rwy").textContent, "35L");
  assert.equal(field(arrBody.children[4], "stars").textContent, "TBARR LARKS POWDR");

  // an unchanged snapshot moves nothing
  const appends = arrBody.appends;
  applySnapshot(page, detailSnapshot({ arr_name: "NORTH IMC", arr_rows: [
    ne, nw, arrival("SE", "35L", ["NIIXX", "DANDD", "QUAIL"]), arrival("SE", "35R", ["CLASH", "DANDD", "QUAIL"]),
    arrival("SW", "35L", ["TBARR", "LARKS", "POWDR"]), arrival("SW", "35R", ["SSKII", "LARKS", "POWDR"]),
  ] }));
  assert.equal(arrBody.appends, appends);
});

test("server strings are literal text, not markup or executable URLs", () => {
  const page = fixture();
  const attack = '<img src=x onerror="alert(1)">';
  applySnapshot(page, snapshot([airport(attack, {
    issue: attack, raw_metar: attack, conditions: "__proto__", dep_source: "__proto__",
    metar_parts: [{ text: attack, conditions: "IFR" }, { text: attack, conditions: "__proto__" }],
  })]));
  const row = page.querySelector("#ids-airports-rows").children[0];
  for (const name of ["airport-link", "issue"]) {
    assert.equal(field(row, name).textContent, attack);
    assert.equal(field(row, name).children.length, 0);
  }
  const [highlight, plain] = field(row, "raw_metar").children;
  assert.equal(highlight.className, "metar-ifr");
  assert.equal(highlight.textContent, attack);
  assert.equal(highlight.children.length, 0);
  assert.equal(plain.className, "");
  assert.equal(plain.textContent, attack);
  assert.equal(field(row, "airport-link").getAttribute("href"), `/ids/${encodeURIComponent(attack)}`);
  assert.equal(field(row, "conditions").textContent, "—");
  assert.equal(field(row, "dep_source").hidden, true);
  const detail = fixture("airport");
  applySnapshot(detail, detailSnapshot({
    dep_rows: [{ corridor: attack, direction: attack, rwy: attack, gates: [attack] }],
    atis: [atis(attack, { text_atis: attack })],
  }));
  assert.equal(field(detail.querySelector("#ids-dep-rows").children[0], "gates").textContent, attack);
  assert.equal(field(detail.querySelector("#ids-atis-rows").children[0], "text_atis").textContent, attack);
});

test("polling waits 30 seconds, retains stale data on failure, and clears warnings after recovery", async () => {
  assert.equal(POLL_INTERVAL, 30000);
  const page = fixture("overview", { warning: "Weather source unavailable." });
  applySnapshot(page, snapshot());
  const body = page.querySelector("#ids-airports-rows");
  const row = body.children[0];
  const timestamp = page.querySelector("#ids-updated").textContent;
  assert.equal(timestamp, "12:00:00Z");
  const env = environment(async () => response(null, 503));
  const polling = startPolling(page, env);
  assert.equal(env.timers.size, 1);
  await env.tick(POLL_INTERVAL);
  assert.equal(body.children[0], row);
  assert.equal(page.querySelector("#ids-updated").textContent, timestamp);
  assert.match(page.querySelector("#ids-warning").textContent, /Weather source unavailable.*refresh failed.*stale/);
  const writes = textWrites(page);
  await env.tick(POLL_INTERVAL);
  assert.equal(textWrites(page), writes);
  env.fetch = async (url, options) => {
    assert.equal(url, "/ids/data");
    assert.equal(options.credentials, "same-origin");
    assert.equal(options.cache, "no-store");
    assert.equal(options.headers.Accept, "application/json");
    return response(snapshot([airport("KDEN", { wind: "180@5" })], { updated_at: "2026-09-05T12:02:00Z" }));
  };
  await env.tick(POLL_INTERVAL);
  assert.equal(body.children[0], row);
  assert.equal(field(row, "wind").textContent, "180@5");
  assert.equal(page.querySelector("#ids-warning").hidden, true);
  assert.equal(page.querySelector("#ids-status").className, "text-muted");
  assert.equal(page.querySelector("#ids-updated").textContent, "12:02:00Z");
  assert.equal(page.querySelector("#ids-updated").getAttribute("datetime"), "2026-09-05T12:02:00Z");
  assert.equal(env.maxTimers, 1);
  polling.stop();
  assert.equal(env.timers.size, 0);
});

test("a refreshed snapshot shows a variable wind as VRB in the row", async () => {
  const page = fixture("overview");
  applySnapshot(page, snapshot());
  const row = page.querySelector("#ids-airports-rows").children[0];
  assert.equal(field(row, "wind").textContent, "270@10");
  const env = environment(async () =>
    response(snapshot([airport("KDEN", { wind: "VRB@5" })], { updated_at: "2026-09-05T12:01:00Z" })));
  const polling = startPolling(page, env);
  await env.tick(POLL_INTERVAL);
  assert.equal(page.querySelector("#ids-airports-rows").children[0], row);
  assert.equal(field(row, "wind").textContent, "VRB@5");
  polling.stop();
});

for (const status of [401, 403]) {
  test(`HTTP ${status} stops polling and preserves data with an access/session warning`, async () => {
    const page = fixture();
    applySnapshot(page, snapshot());
    const row = page.querySelector("#ids-airports-rows").children[0];
    let requests = 0;
    const env = environment(async () => { requests++; return response(null, status); });
    const polling = startPolling(page, env);
    await polling.refresh();
    assert.equal(page.querySelector("#ids-airports-rows").children[0], row);
    assert.match(page.querySelector("#ids-warning").textContent, /access or session expired.*Automatic updates stopped/);
    assert.equal(env.timers.size, 0);
    page.ownerDocument.setHidden(true);
    page.ownerDocument.setHidden(false);
    await polling.refresh();
    assert.equal(requests, 1);
  });
}

test("visibility pauses polling and returning visible refreshes without overlapping requests", async () => {
  const page = fixture();
  applySnapshot(page, snapshot());
  let complete;
  let requests = 0;
  const env = environment(() => {
    requests++;
    return new Promise((resolve) => { complete = resolve; });
  });
  const polling = startPolling(page, env);
  page.ownerDocument.setHidden(true);
  assert.equal(env.timers.size, 0);
  await polling.refresh();
  assert.equal(requests, 0);
  page.ownerDocument.setHidden(false);
  assert.equal(requests, 1);
  await polling.refresh();
  page.ownerDocument.setHidden(true);
  page.ownerDocument.setHidden(false);
  assert.equal(requests, 1);
  assert.equal(env.timers.size, 1);
  complete(response(snapshot()));
  await settle();
  assert.equal(env.timers.size, 1);
  assert.equal(env.maxTimers, 1);
  polling.stop();
});

test("request and JSON-body timeout aborts and retries with one timer", async () => {
  for (const bodyStalls of [false, true]) {
    const page = fixture();
    applySnapshot(page, snapshot());
    let signal;
    const env = environment((url, options) => {
      signal = options.signal;
      const stalled = new Promise(() => {});
      return bodyStalls ? Promise.resolve({ ok: true, status: 200, json: () => stalled }) : stalled;
    });
    const polling = startPolling(page, env);
    const pending = polling.refresh();
    await env.tick(15000);
    await pending;
    assert.equal(signal.aborted, true);
    assert.match(page.querySelector("#ids-warning").textContent, /refresh failed/);
    assert.equal(env.timers.size, 1);
    assert.equal(env.maxTimers, 1);
    env.fetch = async () => response(snapshot());
    await env.tick(POLL_INTERVAL);
    assert.equal(page.querySelector("#ids-warning").hidden, true);
    polling.stop();
  }
});

test("network errors and malformed snapshots leave the last DOM and timestamp intact", async () => {
  for (const fetch of [
    async () => { throw new Error("offline"); },
    async () => ({ ok: true, status: 200, json: async () => { throw new SyntaxError("invalid JSON"); } }),
    async () => response(snapshot([airport(), airport()])),
    async () => response(snapshot([airport()], { updated_at: "invalid" })),
    async () => response(snapshot([airport("KDEN", { dep_source: 5 })])),
    async () => response({ updated_at: "2026-09-05T12:00:00Z", warning: null, rows: null }),
  ]) {
    const page = fixture();
    applySnapshot(page, snapshot());
    const row = page.querySelector("#ids-airports-rows").children[0];
    const timestamp = page.querySelector("#ids-updated").textContent;
    const env = environment(fetch);
    const polling = startPolling(page, env);
    await polling.refresh();
    assert.equal(page.querySelector("#ids-airports-rows").children[0], row);
    assert.equal(page.querySelector("#ids-updated").textContent, timestamp);
    assert.match(page.querySelector("#ids-warning").textContent, /refresh failed/);
    assert.equal(env.timers.size, 1);
    polling.stop();
  }
  for (const bad of [
    detailSnapshot({ atis: null }),
    detailSnapshot({ atis: [atis(), atis()] }),
    detailSnapshot({ arr_rows: [{ key: "NE 8", gate: "NE", rwy: "8", stars: "LAWGR" }] }),
    detailSnapshot({ arr_rows: [{ rwy: "8", gates: ["NE"] }] }),
    detailSnapshot({ arr_rows: [{ gate: "NE", rwy: "8", stars: ["LAWGR"] }] }),
    detailSnapshot({ arr_rows: [arrival("NE", "8", ["LAWGR"]), arrival("NE", "8", ["LANDR"])] }),
    detailSnapshot({ suggestion_differs: "yes" }),
    detailSnapshot({ metar_parts: null }),
    detailSnapshot({ metar_parts: [{ text: 5, conditions: null }] }),
  ]) {
    assert.throws(() => applySnapshot(fixture("airport"), bad), /Invalid IDS/);
  }
});

test("successful server stale warnings remain visible and unchanged polls do not announce again", async () => {
  const page = fixture();
  applySnapshot(page, snapshot());
  const env = environment(async () => response(snapshot([airport()], { warning: "Cached weather." })));
  const polling = startPolling(page, env);
  await polling.refresh();
  const warning = page.querySelector("#ids-warning");
  assert.match(warning.textContent, /Cached weather.*stale/);
  assert.equal(warning.hidden, false);
  const writes = textWrites(page);
  await polling.refresh();
  assert.equal(textWrites(page), writes);
  polling.stop();
});

// The list's filter: base.jinja's switch, select and presets (by row key).
const PRESETS = {
  D01: ["KDEN", "KAPA", "KBJC", "KBKF", "KCFO", "KFNL", "KGXY", "KBDU", "KLMO", "KEIK"],
  COS: ["KCOS", "KAFF", "KFCS", "KFLY"],
};
const OPTIONS = ["all", "towered", "D01", "COS"];

class Control extends Element {
  constructor(attributes) {
    super(attributes);
    this.listeners = {};
    this.checked = false;
    this._value = "all";
  }

  addEventListener(name, callback) {
    (this.listeners[name] ||= []).push(callback);
  }

  // like a select, its value can only be one of its options
  get value() {
    return this._value;
  }

  set value(value) {
    this._value = OPTIONS.includes(value) ? value : "";
  }

  change(changes) {
    Object.assign(this, changes);
    for (const callback of this.listeners.change || []) callback();
  }
}

function filterPage() {
  const page = fixture();
  const filters = new Element({ id: "ids-filters" });
  filters.dataset = { presets: JSON.stringify(PRESETS) };
  page.appendChild(filters);
  page.appendChild(new Control({ id: "ids-filter-traffic" }));
  page.appendChild(new Control({ id: "ids-filter-set" }));
  page.appendChild(new Element({ id: "ids-filter-empty" }));
  page.querySelector("#ids-filter-empty").hidden = true;
  return page;
}

// A browser's localStorage.
function storage(items = {}) {
  const map = new Map(Object.entries(items));
  return {
    map,
    getItem: (key) => (map.has(key) ? map.get(key) : null),
    setItem: (key, value) => map.set(key, String(value)),
    removeItem: (key) => map.delete(key),
  };
}

const estimated = (icao, changes) => airport(icao, {
  is_split: false, dep_rwys: "28", arr_rwys: "28", dep_name: null, arr_name: null, dep_source: null,
  arr_source: null, atis_info: "—", towered: false, estimate_note: "Estimated from the wind", ...changes,
});

// DEN, COS and GXY have flight plans; FLY is still listed after its last one.
function list(changes = {}) {
  return [
    airport("KDEN", { has_traffic: true }),
    airport("KAPA"),
    airport("KCOS", { has_traffic: true }),
    estimated("KBKF", { towered: true }),
    estimated("KFLY"),
    estimated("KGXY", { has_traffic: true }),
  ].map((row) => ({ ...row, ...changes[row.icao] }));
}

const shown = (page) => page.querySelector("#ids-airports-rows").children
  .filter((row) => !row.hidden).map((row) => row.dataset.key);
const EVERY_AIRPORT = ["KDEN", "KAPA", "KCOS", "KBKF", "KFLY", "KGXY"];
const WITH_FLIGHT_PLANS = ["KDEN", "KCOS", "KGXY"];
const controls = (page) => ({ traffic: page.querySelector("#ids-filter-traffic"), set: page.querySelector("#ids-filter-set") });

test("rows carry whether a flight plan touches them and whether they are towered", () => {
  const page = fixture();
  applySnapshot(page, snapshot(list()));
  const rows = page.querySelector("#ids-airports-rows").children;
  assert.deepEqual(rows.map((row) => [row.dataset.key, row.dataset.traffic, row.dataset.towered]), [
    ["KDEN", "true", "true"], ["KAPA", "false", "true"], ["KCOS", "true", "true"],
    ["KBKF", "false", "true"], ["KFLY", "false", "false"], ["KGXY", "true", "false"],
  ]);
  const gxy = rows[5];
  assert.equal(field(gxy, "flow_name").textContent, "Estimated from the wind");
  assert.equal(field(gxy, "flow_name").className, "text-muted fst-italic");
  assert.equal(field(gxy, "dep_rwys").textContent, "28");
  assert.equal(field(gxy, "dep_source").hidden, true);

  // the next refresh moves the marks
  applySnapshot(page, snapshot(list({ KGXY: { has_traffic: false, estimate_note: "No runway data", dep_rwys: "" } })));
  assert.equal(gxy.dataset.traffic, "false");
  assert.equal(field(gxy, "flow_name").textContent, "No runway data");
  assert.equal(field(gxy, "dep_rwys").textContent, "—");
  applySnapshot(page, snapshot([airport("KGXY", { is_split: false })]));
  assert.equal(field(gxy, "flow_name").textContent, "WEST");
  assert.equal(field(gxy, "flow_name").className, "");
});

test("with no saved choice, the flight-plan switch starts on and lists only airports with flight plans (vzdv-work#49 AC1)", () => {
  // the server renders the rows, then the choice is applied to them
  const browser = storage();
  const page = filterPage();
  applySnapshot(page, snapshot(list()));
  setUpFilters(page, browser);
  const { traffic, set } = controls(page);
  assert.equal(traffic.checked, true);
  assert.equal(set.value, "all");
  // KAPA and KBKF are towered but have no flight plan, so they are hidden too
  assert.deepEqual(shown(page), WITH_FLIGHT_PLANS);
  assert.equal(page.querySelector("#ids-airports-table").hidden, false);
  assert.equal(page.querySelector("#ids-filter-empty").hidden, true);
  // nothing is saved until the controller makes a choice
  assert.equal(browser.map.has(FILTER_STORAGE_KEY), false);
});

test("flight-plan switch off lists every airport again without a reload, and on lists only those with flight plans (vzdv-work#49 AC2)", () => {
  const page = filterPage();
  setUpFilters(page, storage());
  applySnapshot(page, snapshot(list()));
  const { traffic, set } = controls(page);
  assert.deepEqual(shown(page), WITH_FLIGHT_PLANS);
  traffic.change({ checked: false });
  assert.deepEqual(shown(page), EVERY_AIRPORT);
  traffic.change({ checked: true });
  assert.deepEqual(shown(page), WITH_FLIGHT_PLANS);
  traffic.change({ checked: false });
  assert.deepEqual(shown(page), EVERY_AIRPORT);
  set.change({ value: "COS" });
  traffic.change({ checked: true });
  assert.deepEqual(shown(page), ["KCOS"]);
  traffic.change({ checked: false });
  assert.deepEqual(shown(page), ["KCOS", "KFLY"]);
});

test("each filter lists its own airports", () => {
  const page = filterPage();
  setUpFilters(page, storage());
  applySnapshot(page, snapshot(list()));
  const { traffic, set } = controls(page);
  traffic.change({ checked: false });
  for (const [choice, expected] of [
    ["towered", ["KDEN", "KAPA", "KCOS", "KBKF"]],
    ["D01", ["KDEN", "KAPA", "KBKF", "KGXY"]],
    ["COS", ["KCOS", "KFLY"]],
    ["all", EVERY_AIRPORT],
  ]) {
    set.change({ value: choice });
    assert.deepEqual(shown(page), expected, choice);
    assert.equal(page.querySelector("#ids-airports-table").hidden, false, choice);
    assert.equal(page.querySelector("#ids-filter-empty").hidden, true, choice);
  }
});

test("the switch and the set combine", () => {
  const page = filterPage();
  setUpFilters(page, storage());
  applySnapshot(page, snapshot(list()));
  const { traffic, set } = controls(page);
  traffic.change({ checked: true });
  for (const [choice, expected] of [
    ["towered", ["KDEN", "KCOS"]],
    ["D01", ["KDEN", "KGXY"]],
    ["COS", ["KCOS"]],
    ["all", ["KDEN", "KCOS", "KGXY"]],
  ]) {
    set.change({ value: choice });
    assert.deepEqual(shown(page), expected, choice);
  }
});

test("a filter that matches nothing says so in one line", () => {
  const page = filterPage();
  setUpFilters(page, storage());
  applySnapshot(page, snapshot(list({ KCOS: { has_traffic: false } })));
  const { traffic, set } = controls(page);
  set.change({ value: "COS" });
  traffic.change({ checked: true });
  assert.deepEqual(shown(page), []);
  assert.equal(page.querySelector("#ids-airports-table").hidden, true);
  assert.equal(page.querySelector("#ids-filter-empty").hidden, false);
  assert.equal(page.querySelector("#ids-airports-empty").hidden, true);
  traffic.change({ checked: false });
  assert.deepEqual(shown(page), ["KCOS", "KFLY"]);
  assert.equal(page.querySelector("#ids-airports-table").hidden, false);
  assert.equal(page.querySelector("#ids-filter-empty").hidden, true);
  // with no airports at all, the page says that instead
  applySnapshot(page, snapshot([]));
  assert.equal(page.querySelector("#ids-filter-empty").hidden, true);
  assert.equal(page.querySelector("#ids-airports-empty").hidden, false);
});

test("with the switch on by default and no airport with a flight plan, the list says no airport matches (vzdv-work#49 AC5)", () => {
  const none = list({ KDEN: { has_traffic: false }, KCOS: { has_traffic: false }, KGXY: { has_traffic: false } });
  const page = filterPage();
  applySnapshot(page, snapshot(none));
  assert.doesNotThrow(() => setUpFilters(page, storage()));
  assert.equal(controls(page).traffic.checked, true);
  assert.deepEqual(shown(page), []);
  assert.equal(page.querySelector("#ids-airports-rows").children.length, 6);
  assert.equal(page.querySelector("#ids-airports-table").hidden, true);
  assert.equal(page.querySelector("#ids-filter-empty").hidden, false);
  assert.equal(page.querySelector("#ids-airports-empty").hidden, true);
  // and the same after a refresh
  assert.doesNotThrow(() => applySnapshot(page, snapshot(none)));
  assert.equal(page.querySelector("#ids-airports-table").hidden, true);
  assert.equal(page.querySelector("#ids-filter-empty").hidden, false);
  assert.equal(page.querySelector("#ids-airports-empty").hidden, true);
});

test("a switch turned off stays off after a reload, and one turned back on stays on (vzdv-work#49 AC3)", () => {
  const browser = storage();
  const page = filterPage();
  applySnapshot(page, snapshot(list()));
  setUpFilters(page, browser);
  assert.equal(controls(page).traffic.checked, true);
  controls(page).traffic.change({ checked: false });
  assert.deepEqual(JSON.parse(browser.map.get(FILTER_STORAGE_KEY)), { traffic: false, set: "all" });

  // reload: the saved "off" is kept, not replaced by the default
  const off = filterPage();
  applySnapshot(off, snapshot(list()));
  setUpFilters(off, browser);
  assert.equal(controls(off).traffic.checked, false);
  assert.deepEqual(shown(off), EVERY_AIRPORT);

  // turned back on, and reloaded again
  controls(off).traffic.change({ checked: true });
  assert.deepEqual(JSON.parse(browser.map.get(FILTER_STORAGE_KEY)), { traffic: true, set: "all" });
  const on = filterPage();
  applySnapshot(on, snapshot(list()));
  setUpFilters(on, browser);
  assert.equal(controls(on).traffic.checked, true);
  assert.deepEqual(shown(on), WITH_FLIGHT_PLANS);

  // a saved "off", with or without a set, is never overridden
  for (const saved of [{ traffic: false, set: "all" }, { traffic: false }]) {
    const page = filterPage();
    applySnapshot(page, snapshot(list()));
    setUpFilters(page, storage({ [FILTER_STORAGE_KEY]: JSON.stringify(saved) }));
    assert.equal(controls(page).traffic.checked, false, JSON.stringify(saved));
    assert.equal(controls(page).set.value, "all", JSON.stringify(saved));
    assert.deepEqual(shown(page), EVERY_AIRPORT, JSON.stringify(saved));
  }
});

test("the choice is kept across a reload, in this browser only", () => {
  const browser = storage();
  const page = filterPage();
  setUpFilters(page, browser);
  applySnapshot(page, snapshot(list()));
  controls(page).traffic.change({ checked: true });
  controls(page).set.change({ value: "D01" });
  assert.deepEqual(JSON.parse(browser.map.get(FILTER_STORAGE_KEY)), { traffic: true, set: "D01" });

  // reload: the server renders the rows, then the choice is applied to them
  const reloaded = filterPage();
  applySnapshot(reloaded, snapshot(list()));
  setUpFilters(reloaded, browser);
  assert.equal(controls(reloaded).traffic.checked, true);
  assert.equal(controls(reloaded).set.value, "D01");
  assert.deepEqual(shown(reloaded), ["KDEN", "KGXY"]);

  // another controller's browser is unchanged: it starts with the default
  const other = filterPage();
  setUpFilters(other, storage());
  applySnapshot(other, snapshot(list()));
  assert.equal(controls(other).traffic.checked, true);
  assert.equal(controls(other).set.value, "all");
  assert.deepEqual(shown(other), WITH_FLIGHT_PLANS);
});

test("an unreadable or outdated choice, or no storage, falls back to the default: the switch on, all airports", () => {
  for (const saved of ["not JSON", JSON.stringify({ traffic: "yes", set: "D02" }), JSON.stringify({ traffic: 1 }),
    JSON.stringify({}), JSON.stringify(null)]) {
    const page = filterPage();
    setUpFilters(page, storage({ [FILTER_STORAGE_KEY]: saved }));
    applySnapshot(page, snapshot(list()));
    assert.equal(controls(page).traffic.checked, true, saved);
    assert.equal(controls(page).set.value, "all", saved);
    assert.deepEqual(shown(page), WITH_FLIGHT_PLANS, saved);
  }
  // storage blocked: the filter still works, it just isn't kept
  const blocked = {
    getItem() { throw new Error("blocked"); },
    setItem() { throw new Error("blocked"); },
  };
  for (const browser of [null, blocked]) {
    const page = filterPage();
    setUpFilters(page, browser);
    applySnapshot(page, snapshot(list()));
    assert.equal(controls(page).traffic.checked, true);
    assert.deepEqual(shown(page), WITH_FLIGHT_PLANS);
    controls(page).set.change({ value: "COS" });
    assert.deepEqual(shown(page), ["KCOS"]);
    controls(page).traffic.change({ checked: false });
    assert.deepEqual(shown(page), ["KCOS", "KFLY"]);
  }
});

test("with the switch on by default, a refresh hides an airport whose flight plans have gone and shows one that has one now (vzdv-work#49 AC4)", async () => {
  const page = filterPage();
  setUpFilters(page, storage());
  applySnapshot(page, snapshot(list()));
  assert.deepEqual(shown(page), WITH_FLIGHT_PLANS);
  const rows = page.querySelector("#ids-airports-rows").children;
  const [apa, gxy] = [rows[1], rows[5]];
  assert.equal(apa.hidden, true);
  // the next poll: GXY's last flight plan has gone, APA has one now
  const env = environment(async () => response(snapshot(list({ KGXY: { has_traffic: false }, KAPA: { has_traffic: true } }))));
  const poller = startPolling(page, env);
  await env.tick(POLL_INTERVAL);
  await settle();
  assert.deepEqual(shown(page), ["KDEN", "KAPA", "KCOS"]);
  assert.equal(apa.hidden, false);
  assert.equal(gxy.hidden, true);
  assert.equal(controls(page).traffic.checked, true);
  poller.stop();
});

test("the filter is applied again after each live refresh", async () => {
  const page = filterPage();
  setUpFilters(page, storage({ [FILTER_STORAGE_KEY]: JSON.stringify({ traffic: true, set: "D01" }) }));
  applySnapshot(page, snapshot(list()));
  assert.deepEqual(shown(page), ["KDEN", "KGXY"]);
  // LMO is listed with a flight plan, GXY's has gone, BKF has one now
  const next = snapshot([
    ...list({ KGXY: { has_traffic: false }, KBKF: { has_traffic: true } }),
    estimated("KLMO", { has_traffic: true }),
    estimated("1V6", { has_traffic: true }),
  ]);
  const env = environment(async () => response(next));
  const poller = startPolling(page, env);
  await env.tick(POLL_INTERVAL);
  await settle();
  assert.deepEqual(shown(page), ["KDEN", "KBKF", "KLMO"]);
  assert.equal(page.querySelector("#ids-airports-rows").children.length, 8);
  poller.stop();
  applyFilters(page);
  assert.deepEqual(shown(page), ["KDEN", "KBKF", "KLMO"]);
});

// The page of an airport without a procedure.
function estimatePage() {
  const page = new Element();
  page.dataset = { mode: "estimate", url: "/ids/KGXY/data", warning: "" };
  for (const id of ["ids-status", "ids-warning", "ids-updated", "ids-est", "ids-est-rwy", "ids-est-wind",
    "ids-est-basis", "ids-est-end", "ids-est-along", "ids-est-crosswind", "ids-est-heading", "ids-est-source",
    "ids-est-none", "ids-conditions", "ids-weather", "ids-metar", "ids-fp-departures", "ids-fp-arrivals", "ids-fp-total",
    "ids-fp-unknown"]) {
    page.appendChild(new Element({ id }));
  }
  return page;
}

function estimateSnapshot(changes = {}) {
  return {
    updated_at: "2026-12-12T18:00:00Z", warning: null,
    estimate: {
      icao: "KGXY", name: "GREELEY-WELD COUNTY", location: "GREELEY, CO", towered: false, has_traffic: true,
      conditions: "VFR", wind: "280@15G22", altimeter: "30.01", raw_metar: "KGXY 121853Z 28015G22KT",
      metar_parts: [{ text: "KGXY 121853Z 28015G22KT", conditions: null }],
      estimate_note: "Estimated from the wind", departures: 1, arrivals: 0, total: 1,
      runway: {
        runway: "28", wind: "280° at 15 kt", basis: "Most headwind", along: "Headwind 15 kt",
        crosswind: "Crosswind 1 kt", heading: "285° true", heading_source: "from OurAirports",
      },
      ...changes,
    },
  };
}

test("an airport without a procedure shows its runway estimate and weather, and updates them", () => {
  const page = estimatePage();
  const text = (id) => page.querySelector(`#ids-${id}`).textContent;
  const hidden = (id) => page.querySelector(`#ids-${id}`).hidden;
  applySnapshot(page, estimateSnapshot());
  assert.equal(text("est-rwy"), "28");
  assert.equal(text("est-wind"), "280° at 15 kt");
  assert.equal(text("est-basis"), "Most headwind");
  assert.equal(text("est-along"), "Headwind 15 kt");
  assert.equal(text("est-crosswind"), "Crosswind 1 kt");
  assert.equal(text("est-heading"), "285° true");
  assert.equal(text("est-source"), "from OurAirports");
  assert.equal(hidden("est"), false);
  assert.equal(hidden("est-end"), false);
  assert.equal(hidden("est-none"), true);
  assert.equal(text("weather"), "280@15G22 · 30.01");
  assert.equal(text("conditions"), "VFR");
  assert.equal(text("metar"), "KGXY 121853Z 28015G22KT");

  // calm: a whole runway, without wind components
  applySnapshot(page, estimateSnapshot({
    runway: { runway: "17/35", wind: "Calm", basis: "Calm wind: the longest runway", along: null, crosswind: null,
      heading: null, heading_source: null },
  }));
  assert.equal(text("est-rwy"), "17/35");
  assert.equal(hidden("est-end"), true);

  // no runway data
  applySnapshot(page, estimateSnapshot({ runway: null, estimate_note: "No runway data", conditions: null, wind: null,
    altimeter: null, raw_metar: null, metar_parts: [] }));
  assert.equal(hidden("est"), true);
  assert.equal(hidden("est-none"), false);
  assert.equal(text("est-none"), "No runway data");
  assert.equal(text("weather"), "No METAR");
  assert.equal(hidden("metar"), true);

  for (const bad of [{ runway: { runway: "28" } }, { estimate_note: null }, { towered: "no" }]) {
    assert.throws(() => applySnapshot(page, estimateSnapshot(bad)), /Invalid IDS estimate/);
  }
});

// The NTML panel on the overview, when the feed is on.
const NTML_FIELDS = {
  "ntml-legs": ["status", "destination", "fixes", "restriction", "window", "pair"],
  "ntml-configs": ["airport", "text", "time", "stale"],
  "ntml-notes": ["time", "text"],
};

function ntmlFixture() {
  const page = fixture();
  for (const id of ["ids-ntml", "ids-ntml-last", "ids-ntml-read-as-notes"]) page.appendChild(new Element({ id }));
  for (const [name, fields] of Object.entries(NTML_FIELDS)) addSection(page, name, fields);
  return page;
}

function leg(key, changes = {}) {
  return {
    key, status: "active", status_label: "Active", destination: "PHX", fixes: "GUP", restriction: "30 MIT",
    window: "0030-0400Z", pair: "ZAB:ZDV", raw: "20/2345 PHX via GUP 30 MIT 0030-0400 ZAB:ZDV", ...changes,
  };
}

function ntml(changes = {}) {
  return {
    legs: [leg("mit:1:0:4:ZDV"), leg("mit:1:0:5:ZDV", { status: "upcoming", status_label: "Upcoming", destination: "ABQ" })],
    configs: [{ key: "config:DEN", airport: "DEN", text: "VMC · ARR 16L", time: "0040Z", stale: false, raw: "21/0040 DEN VMC" }],
    notes: [],
    last_message: "Last message 0040Z (5 min ago)",
    read_as_notes: "0 entries read as notes in 36 h",
    ...changes,
  };
}

test("the NTML panel's rows and lines follow the overview's data", () => {
  const page = ntmlFixture();
  applySnapshot(page, snapshot([airport()], { ntml: ntml() }));
  const legs = page.querySelector("#ids-ntml-legs-rows");
  assert.deepEqual(legs.children.map((row) => row.dataset.key), ["mit:1:0:4:ZDV", "mit:1:0:5:ZDV"]);
  assert.equal(field(legs.children[0], "status").textContent, "Active");
  assert.equal(field(legs.children[0], "status").className, "fw-semibold");
  assert.equal(field(legs.children[1], "status").className, "text-muted");
  assert.equal(field(legs.children[1], "destination").textContent, "ABQ");
  assert.equal(legs.children[0].getAttribute("title"), "20/2345 PHX via GUP 30 MIT 0030-0400 ZAB:ZDV");
  assert.equal(field(page.querySelector("#ids-ntml-configs-rows").children[0], "stale").hidden, true);
  assert.equal(page.querySelector("#ids-ntml-notes-table").hidden, true);
  assert.equal(page.querySelector("#ids-ntml-notes-empty").hidden, false);
  assert.equal(page.querySelector("#ids-ntml-last").textContent, "Last message 0040Z (5 min ago)");

  // a refresh: the PHX leg is cancelled, ABQ becomes active, a note and a stale config arrive
  const kept = legs.children[1];
  applySnapshot(page, snapshot([airport()], {
    ntml: ntml({
      legs: [leg("mit:1:0:5:ZDV", { destination: "ABQ" })],
      configs: [{ key: "config:DEN", airport: "DEN", text: "VMC · ARR 16L", time: "0040Z", stale: true, raw: "21/0040 DEN VMC" }],
      notes: [{ key: "note:2:0:0:-", time: "0050Z", text: "DEN SNOW REMOVAL", raw: "21/0050 DEN SNOW REMOVAL" }],
      last_message: "Last message 0050Z (just now)",
    }),
  }));
  assert.deepEqual(legs.children, [kept]);
  assert.equal(field(kept, "status").textContent, "Active");
  assert.equal(field(kept, "status").className, "fw-semibold");
  assert.equal(field(page.querySelector("#ids-ntml-configs-rows").children[0], "stale").hidden, false);
  assert.equal(page.querySelector("#ids-ntml-notes-table").hidden, false);
  assert.equal(field(page.querySelector("#ids-ntml-notes-rows").children[0], "text").textContent, "DEN SNOW REMOVAL");
  assert.equal(page.querySelector("#ids-ntml-last").textContent, "Last message 0050Z (just now)");

  // nothing for ZDV any more
  applySnapshot(page, snapshot([airport()], { ntml: ntml({ legs: [] }) }));
  assert.equal(legs.children.length, 0);
  assert.equal(page.querySelector("#ids-ntml-legs-table").hidden, true);
  assert.equal(page.querySelector("#ids-ntml-legs-empty").hidden, false);
});

test("an overview without the panel ignores NTML data, and bad NTML data is refused", () => {
  const page = fixture();
  applySnapshot(page, snapshot([airport()], { ntml: ntml() }));
  applySnapshot(page, snapshot([airport()], { ntml: null }));
  assert.equal(page.querySelector("#ids-airports-rows").children.length, 1);

  const withPanel = ntmlFixture();
  assert.throws(() => applySnapshot(withPanel, snapshot([airport()], { ntml: ntml({ last_message: 5 }) })), /NTML/);
  assert.throws(() => applySnapshot(withPanel, snapshot([airport()], { ntml: ntml({ legs: [leg("a"), leg("a")] }) })), /row/);
  assert.throws(() => applySnapshot(withPanel, snapshot([airport()], {
    ntml: ntml({ configs: [{ key: "config:DEN", airport: "DEN", text: "", time: "", stale: "no", raw: "" }] }),
  })), /row/);
});

// Flight plans per airport: departures, arrivals and total, and the sort.
const counts = (departures, arrivals) => ({ departures, arrivals, total: departures + arrivals, has_traffic: departures + arrivals > 0 });
const UNKNOWN = { departures: null, arrivals: null, total: null };
const SORT_KEYS = ["icao", "departures", "arrivals", "total", "dep_rwys", "arr_rwys", "flow", "atis_info", "conditions",
  "wind", "altimeter", "raw_metar"];

// The overview as the template renders it: sorted by Total, highest first, with sorting headings.
function sortedPage() {
  const page = filterPage();
  const table = page.querySelector("#ids-airports-table");
  table.dataset = { sortKey: "total", sortDir: "desc" };
  for (const key of SORT_KEYS) page.appendChild(new Element({ id: `ids-sort-${key}`, "aria-sort": "none" }));
  // the counts' buttons under "Airport" on narrower screens
  for (const key of ["departures", "arrivals", "total"]) {
    page.appendChild(new Element({ id: `ids-sort-${key}-compact`, "data-sorted": "none" }));
  }
  return page;
}

const order = (page) => page.querySelector("#ids-airports-rows").children.map((row) => row.dataset.key);
const ariaSort = (page) => Object.fromEntries(SORT_KEYS
  .map((key) => [key, page.querySelector(`#ids-sort-${key}`).getAttribute("aria-sort")])
  .filter(([, value]) => value !== "none"));
const compactSort = (page) => Object.fromEntries(["departures", "arrivals", "total"]
  .map((key) => [key, page.querySelector(`#ids-sort-${key}-compact`).getAttribute("data-sorted")])
  .filter(([, value]) => value !== "none"));

test("each row shows its departures, arrivals and total, 0 without flight plans and ? while the feed can't be read", () => {
  const page = fixture();
  applySnapshot(page, snapshot([airport("KDEN", counts(12, 8)), airport("KAPA", counts(0, 0))]));
  const [den, apa] = page.querySelector("#ids-airports-rows").children;
  // the three columns, and the same figures in the line under the airport
  const names = ["departures", "arrivals", "total"];
  const figures = (row) => [...names, ...names.map((name) => `fp_${name}`)].map((name) => field(row, name).textContent);
  assert.deepEqual(figures(den), ["12", "8", "20", "12", "8", "20"]);
  assert.equal(field(den, "total").className, "");
  assert.equal(field(den, "fp_total").className, "");
  assert.deepEqual(figures(apa), ["0", "0", "0", "0", "0", "0"]);
  assert.equal(field(apa, "total").className, "text-muted");
  assert.equal(field(apa, "fp_total").className, "text-muted");

  // the feed can't be read: unknown, not 0
  applySnapshot(page, snapshot([airport("KDEN", UNKNOWN), airport("KAPA", UNKNOWN)]));
  assert.deepEqual(figures(den), ["?", "?", "?", "?", "?", "?"]);
  for (const name of ["total", "fp_total"]) {
    assert.equal(field(den, name).className, "text-muted");
    assert.equal(field(den, name).getAttribute("title"), "Unknown: the VATSIM data feed can't be read");
  }
  // and back
  applySnapshot(page, snapshot([airport("KDEN", counts(1, 0)), airport("KAPA", counts(0, 0))]));
  assert.deepEqual(figures(den), ["1", "0", "1", "1", "0", "1"]);
  assert.equal(field(den, "total").getAttribute("title"), "");

  for (const bad of [{ total: "5" }, { departures: -1 }, { arrivals: 1.5 }, { total: undefined }]) {
    assert.throws(() => applySnapshot(page, snapshot([airport("KDEN", bad)])), /Invalid IDS row/);
  }
  assert.deepEqual(figures(den), ["1", "0", "1", "1", "0", "1"]);
});

test("the table is sorted by total, highest first, ties by airport code, and a heading sorts by its column", () => {
  const page = sortedPage();
  setUpFilters(page, storage());
  applySnapshot(page, snapshot([
    airport("KAPA", counts(1, 1)),
    airport("KDEN", counts(12, 8)),
    airport("KCOS", counts(0, 2)),
    estimated("KGXY", counts(0, 0)),
    estimated("1V6", counts(2, 0)),
    airport("KASE", counts(0, 0)),
  ]));
  assert.deepEqual(order(page), ["KDEN", "1V6", "KAPA", "KCOS", "KASE", "KGXY"]);
  assert.deepEqual(ariaSort(page), { total: "descending" });
  assert.deepEqual(compactSort(page), { total: "descending" });

  // a second click reverses it; ties still go by code
  chooseSort(page, "total");
  assert.deepEqual(order(page), ["KASE", "KGXY", "1V6", "KAPA", "KCOS", "KDEN"]);
  assert.deepEqual(ariaSort(page), { total: "ascending" });
  // another count starts with the most
  chooseSort(page, "arrivals");
  assert.deepEqual(order(page), ["KDEN", "KCOS", "KAPA", "1V6", "KASE", "KGXY"]);
  assert.deepEqual(ariaSort(page), { arrivals: "descending" });
  assert.deepEqual(compactSort(page), { arrivals: "descending" });
  chooseSort(page, "departures");
  assert.deepEqual(order(page), ["KDEN", "1V6", "KAPA", "KASE", "KCOS", "KGXY"]);
  chooseSort(page, "departures");
  assert.deepEqual(order(page), ["KASE", "KCOS", "KGXY", "KAPA", "1V6", "KDEN"]);
  // text starts from A, and a second click reverses it
  chooseSort(page, "icao");
  assert.deepEqual(order(page), ["1V6", "KAPA", "KASE", "KCOS", "KDEN", "KGXY"]);
  assert.deepEqual(ariaSort(page), { icao: "ascending" });
  assert.deepEqual(compactSort(page), {});
  chooseSort(page, "icao");
  assert.deepEqual(order(page), ["KGXY", "KDEN", "KCOS", "KASE", "KAPA", "1V6"]);
  assert.deepEqual(ariaSort(page), { icao: "descending" });
  // every other heading sorts its column; empty cells go last
  applySnapshot(page, snapshot([
    airport("KAPA", { wind: "180@05", altimeter: "29.92", atis_info: "No ATIS" }),
    airport("KDEN", { wind: null, altimeter: "30.01", atis_info: "DEP A 1453Z" }),
    airport("KCOS", { wind: "090@12", altimeter: null, atis_info: "ATIS C 1453Z" }),
  ]));
  chooseSort(page, "wind");
  assert.deepEqual(order(page), ["KCOS", "KAPA", "KDEN"]);
  chooseSort(page, "wind");
  assert.deepEqual(order(page), ["KAPA", "KCOS", "KDEN"]);
  chooseSort(page, "altimeter");
  assert.deepEqual(order(page), ["KAPA", "KDEN", "KCOS"]);
  chooseSort(page, "atis_info");
  assert.deepEqual(order(page), ["KCOS", "KDEN", "KAPA"]);
  chooseSort(page, "flow");
  assert.deepEqual(order(page), ["KAPA", "KCOS", "KDEN"]);
  // an unknown column changes nothing
  chooseSort(page, "nonsense");
  assert.deepEqual(order(page), ["KAPA", "KCOS", "KDEN"]);
  assert.deepEqual(ariaSort(page), { flow: "ascending" });
});

test("unknown counts sort last, then by airport code", () => {
  const page = sortedPage();
  applySnapshot(page, snapshot([airport("KDEN", UNKNOWN), airport("KAPA", counts(0, 0)), airport("KCOS", UNKNOWN)]));
  assert.deepEqual(order(page), ["KAPA", "KCOS", "KDEN"]);
  chooseSort(page, "total");
  assert.deepEqual(order(page), ["KAPA", "KCOS", "KDEN"]);
});

test("a refresh updates the figures and the order, and keeps a chosen sort and the filter", async () => {
  const page = sortedPage();
  setUpFilters(page, storage({ [FILTER_STORAGE_KEY]: JSON.stringify({ traffic: true, set: "all" }) }));
  const first = snapshot([
    airport("KDEN", counts(3, 1)),
    airport("KAPA", counts(1, 0)),
    airport("KCOS", counts(0, 2)),
    airport("KASE", counts(0, 0)),
  ]);
  applySnapshot(page, first);
  assert.deepEqual(order(page), ["KDEN", "KCOS", "KAPA", "KASE"]);
  assert.deepEqual(shown(page), ["KDEN", "KCOS", "KAPA"]);

  // the default sort follows the new counts
  const second = snapshot([
    airport("KDEN", counts(0, 1)),
    airport("KAPA", counts(4, 1)),
    airport("KCOS", counts(0, 2)),
    airport("KASE", counts(0, 0)),
    estimated("KGXY", counts(1, 2)),
  ]);
  let next = second;
  const env = environment(async () => response(next));
  const poller = startPolling(page, env);
  await env.tick(POLL_INTERVAL);
  await settle();
  assert.deepEqual(order(page), ["KAPA", "KGXY", "KCOS", "KDEN", "KASE"]);
  const apa = page.querySelector("#ids-airports-rows").children[0];
  assert.equal(field(apa, "total").textContent, "5");

  // a chosen sort survives the next refreshes
  chooseSort(page, "arrivals");
  assert.deepEqual(order(page), ["KCOS", "KGXY", "KAPA", "KDEN", "KASE"]);
  next = snapshot([
    airport("KDEN", counts(0, 6)),
    airport("KAPA", counts(4, 1)),
    airport("KCOS", counts(0, 2)),
    airport("KASE", counts(0, 3)),
    estimated("KGXY", counts(1, 2)),
  ]);
  await env.tick(POLL_INTERVAL);
  await settle();
  assert.deepEqual(order(page), ["KDEN", "KASE", "KCOS", "KGXY", "KAPA"]);
  assert.equal(page.querySelector("#ids-airports-table").dataset.sortKey, "arrivals");
  assert.deepEqual(ariaSort(page), { arrivals: "descending" });
  assert.deepEqual(shown(page), ["KDEN", "KASE", "KCOS", "KGXY", "KAPA"]);
  assert.equal(field(apa, "arrivals").textContent, "1");

  // an unchanged refresh moves no row and writes no text
  const body = page.querySelector("#ids-airports-rows");
  const appends = body.appends;
  const writes = textWrites(page);
  await env.tick(POLL_INTERVAL);
  await settle();
  assert.equal(body.appends, appends);
  assert.equal(textWrites(page), writes);
  poller.stop();
});

test("a click on a heading's button sorts the table, and the page starts in the template's order", () => {
  const page = sortedPage();
  const head = new Element({ id: "ids-airports-head" });
  const listeners = {};
  head.addEventListener = (name, callback) => { listeners[name] = callback; };
  page.appendChild(head);
  applySnapshot(page, snapshot([airport("KDEN", counts(1, 0)), airport("KAPA", counts(2, 0))]));
  setUpSort(page);
  assert.deepEqual(order(page), ["KAPA", "KDEN"]);
  const click = (target) => listeners.click({ target });
  const button = (sort) => ({ closest: (selector) => (selector === "[data-sort]" ? { dataset: { sort } } : null) });
  click(button("icao"));
  assert.deepEqual(order(page), ["KAPA", "KDEN"]);
  click(button("icao"));
  assert.deepEqual(order(page), ["KDEN", "KAPA"]);
  // a click beside the buttons does nothing
  click({ closest: () => null });
  assert.deepEqual(order(page), ["KDEN", "KAPA"]);
});

test("an airport's page shows its departures, arrivals and total, or that they are unknown", () => {
  const text = (page, id) => page.querySelector(`#ids-fp-${id}`).textContent;
  const hidden = (page, id) => page.querySelector(`#ids-fp-${id}`).hidden;
  const page = fixture("airport");
  applySnapshot(page, detailSnapshot(counts(5, 3)));
  assert.deepEqual(["departures", "arrivals", "total"].map((id) => text(page, id)), ["5", "3", "8"]);
  assert.equal(hidden(page, "unknown"), true);
  applySnapshot(page, detailSnapshot(UNKNOWN));
  assert.deepEqual(["departures", "arrivals", "total"].map((id) => text(page, id)), ["?", "?", "?"]);
  assert.equal(hidden(page, "unknown"), false);
  assert.throws(() => applySnapshot(page, detailSnapshot({ total: "8" })), /Invalid IDS detail/);

  // an airport without a procedure, untowered
  const estimate = estimatePage();
  applySnapshot(estimate, estimateSnapshot());
  assert.deepEqual(["departures", "arrivals", "total"].map((id) => text(estimate, id)), ["1", "0", "1"]);
  assert.equal(hidden(estimate, "unknown"), true);
  applySnapshot(estimate, estimateSnapshot(UNKNOWN));
  assert.deepEqual(["departures", "arrivals", "total"].map((id) => text(estimate, id)), ["?", "?", "?"]);
  assert.equal(hidden(estimate, "unknown"), false);
  assert.throws(() => applySnapshot(estimate, estimateSnapshot({ departures: -2 })), /Invalid IDS estimate/);
});

// KDEN's gates on the overview: its corridor and gate rows, grouped by runway.
const GATE_IDS = ["ids-kden", "ids-kden-dep-name", "ids-kden-arr-name", "ids-kden-none", "ids-kden-body", "ids-kden-arr-variant"];

// An overview with the gate panel. Runway rows and their items come from templates, as on the page.
function gatesFixture(page = fixture()) {
  for (const id of GATE_IDS) page.appendChild(new Element({ id }));
  addSection(page, "kden-dep", ["rwy", "items"]);
  addSection(page, "kden-arr", ["rwy", "items"]);
  for (const [name, fields] of [["kden-dep-item", ["first", "rest"]], ["kden-arr-item", ["gate"]]]) {
    page.appendChild(new Element({ id: `ids-${name}-template` }));
    const prototype = new Element();
    for (const field of fields) prototype.appendChild(new Element({ "data-field": field }));
    page.querySelector(`#ids-${name}-template`).content = { firstElementChild: prototype };
  }
  return page;
}

function corridor(name, direction, rwy, gates) {
  return { corridor: name, direction, rwy, gates };
}

function runway(rwy, rows) {
  return { rwy, rows: rows.map((row) => ({ ...row, rwy })) };
}

// SOUTH CALM, as /ids/KDEN/data gives its rows
function gates(changes = {}) {
  return {
    icao: "KDEN", dep_name: "SOUTH CALM", arr_name: "SOUTH CALM", arr_variant: null,
    dep: [
      runway("17L", [corridor("SMMUR", "South", "", ["SMMUR", "ALS"]), corridor("SUDDZ", "South", "", ["SUDDZ"])]),
      runway("25", [corridor("BAYLR", "West", "", ["BAYLR", "BOBBA", "DVC", "HBU", "MTJ"])]),
      runway("8", [corridor("EEONS", "East", "", ["EEONS", "HCT", "AKO", "ASHBY"])]),
    ],
    arr: [
      runway("16R", [arrival("SW", "", ["SSKII", "TBARR"])].map((row) => ({ ...row, key: "SW 16R" }))),
      runway("17R", [arrival("NE", "", ["AALLE"]), arrival("SE", "", ["CLASH"])].map((row) => ({ ...row, key: `${row.gate} 17R` }))),
    ],
    ...changes,
  };
}

const runways = (page, side) => page.querySelector(`#ids-kden-${side}-rows`).children;
const items = (group) => field(group, "items").children;
// each runway with its items' text, as the panel reads
const panelText = (page) => ["dep", "arr"].map((side) => runways(page, side).map((group) => [
  field(group, "rwy").textContent,
  items(group).map((item) => (side === "dep" ? `${field(item, "first").textContent} ${field(item, "rest").textContent}`.trim() : field(item, "gate").textContent)),
]));

test("the overview shows KDEN's gates by runway: each corridor's gates, and each arrival gate", () => {
  const page = gatesFixture();
  applySnapshot(page, snapshot([airport()], { kden_gates: gates() }));
  assert.equal(page.querySelector("#ids-kden").hidden, false);
  assert.equal(page.querySelector("#ids-kden-dep-name").textContent, "SOUTH CALM");
  assert.equal(page.querySelector("#ids-kden-arr-name").textContent, "SOUTH CALM");
  assert.equal(page.querySelector("#ids-kden-none").hidden, true);
  assert.equal(page.querySelector("#ids-kden-body").hidden, false);
  assert.equal(page.querySelector("#ids-kden-arr-variant").hidden, true);
  assert.deepEqual(panelText(page), [
    [["17L", ["SMMUR ALS", "SUDDZ"]], ["25", ["BAYLR BOBBA DVC HBU MTJ"]], ["8", ["EEONS HCT AKO ASHBY"]]],
    [["16R", ["SW"]], ["17R", ["NE", "SE"]]],
  ]);
  const [smmur, suddz] = items(runways(page, "dep")[0]);
  assert.equal(field(smmur, "first").textContent, "SMMUR");
  assert.equal(field(smmur, "rest").textContent, "ALS");
  assert.equal(smmur.getAttribute("title"), "South");
  assert.equal(field(suddz, "rest").textContent, "");
  assert.deepEqual(items(runways(page, "dep")[0]).map((item) => item.dataset.key), ["SMMUR", "SUDDZ"]);
  assert.deepEqual(items(runways(page, "arr")[1]).map((item) => item.dataset.key), ["NE 17R", "SE 17R"]);
  assert.equal(items(runways(page, "arr")[0])[0].getAttribute("title"), "STARs: SSKII TBARR");
  for (const id of ["kden-dep-table", "kden-arr-table"]) assert.equal(page.querySelector(`#ids-${id}`).hidden, false, id);
  for (const id of ["kden-dep-empty", "kden-arr-empty"]) assert.equal(page.querySelector(`#ids-${id}`).hidden, true, id);
  // the airports' rows are the airports' only
  assert.deepEqual(page.querySelector("#ids-airports-rows").children.map((row) => row.dataset.key), ["KDEN"]);
});

test("a refresh changes KDEN's gates in place: kept runways and corridors keep their nodes", () => {
  const page = gatesFixture();
  applySnapshot(page, snapshot([airport()], { kden_gates: gates() }));
  const [, west, east] = runways(page, "dep");
  const [baylr] = items(west);
  const eeons = items(east)[0];
  const panel = page.querySelector("#ids-kden");

  // NORTH CALM's departures: 17L goes, 34L comes, BAYLR stays on 25 and EEONS on 8 with SABTH
  const north = gates({
    dep_name: "NORTH CALM", arr_name: "SOUTH EAST", arr_variant: "SOUTH EAST VISUAL (MORE SOUTH)",
    dep: [
      runway("25", [corridor("BAYLR", "West", "", ["BAYLR", "BOBBA", "DVC", "HBU", "MTJ"]), corridor("SMMUR", "South", "", ["SMMUR", "ALS"])]),
      runway("34L", [corridor("DDRTH", "North", "", ["DDRTH", "LAR", "MBW", "NATTI"])]),
      runway("8", [corridor("EEONS", "East", "", ["EEONS", "HCT", "AKO", "ASHBY"]), corridor("SABTH", "South", "", ["SABTH"])]),
    ],
    arr: [runway("16L", [{ key: "NE 16L", gate: "NE", rwy: "", stars: ["AALLE"] }])],
  });
  applySnapshot(page, snapshot([airport()], { kden_gates: north }));
  assert.equal(page.querySelector("#ids-kden"), panel);
  assert.equal(runways(page, "dep")[0], west);
  assert.equal(runways(page, "dep")[2], east);
  assert.deepEqual(runways(page, "dep").map((group) => group.dataset.key), ["25", "34L", "8"]);
  assert.equal(items(west)[0], baylr);
  assert.equal(items(east)[0], eeons);
  assert.deepEqual(panelText(page), [
    [["25", ["BAYLR BOBBA DVC HBU MTJ", "SMMUR ALS"]], ["34L", ["DDRTH LAR MBW NATTI"]], ["8", ["EEONS HCT AKO ASHBY", "SABTH"]]],
    [["16L", ["NE"]]],
  ]);
  assert.equal(page.querySelector("#ids-kden-dep-name").textContent, "NORTH CALM");
  assert.equal(page.querySelector("#ids-kden-arr-name").textContent, "SOUTH EAST");
  const variant = page.querySelector("#ids-kden-arr-variant");
  assert.equal(variant.hidden, false);
  assert.equal(variant.textContent, "half: SOUTH EAST VISUAL (MORE SOUTH)");
  assert.equal(variant.getAttribute("title"), "The half of SOUTH EAST for this weather, whose gates these are");

  // the same data again writes nothing
  const writes = textWrites(page);
  const appends = runways(page, "dep").reduce((sum, group) => sum + field(group, "items").appends, 0);
  applySnapshot(page, snapshot([airport()], { kden_gates: north }));
  assert.equal(textWrites(page), writes);
  assert.equal(runways(page, "dep").reduce((sum, group) => sum + field(group, "items").appends, 0), appends);
});

test("KDEN's gates say when there's no flow, no departure runway data or no arrival gates", () => {
  const page = gatesFixture();
  const shown = (id) => !page.querySelector(`#ids-${id}`).hidden;
  applySnapshot(page, snapshot([airport()], { kden_gates: gates({ dep_name: null, arr_name: null, dep: [], arr: [] }) }));
  assert.equal(shown("kden-none"), true);
  assert.equal(shown("kden-body"), false);
  assert.equal(page.querySelector("#ids-kden-dep-name").textContent, "—");
  assert.equal(page.querySelector("#ids-kden-arr-name").textContent, "—");

  applySnapshot(page, snapshot([airport()], { kden_gates: gates({ arr_name: null, arr: [] }) }));
  assert.equal(shown("kden-none"), false);
  assert.equal(shown("kden-body"), true);
  assert.deepEqual([shown("kden-dep-table"), shown("kden-dep-empty")], [true, false]);
  assert.deepEqual([shown("kden-arr-table"), shown("kden-arr-empty")], [false, true]);
  assert.equal(runways(page, "arr").length, 0);

  applySnapshot(page, snapshot([airport()], { kden_gates: gates({ dep_name: null, dep: [] }) }));
  assert.deepEqual([shown("kden-dep-table"), shown("kden-dep-empty")], [false, true]);
  assert.deepEqual([shown("kden-arr-table"), shown("kden-arr-empty")], [true, false]);
  assert.equal(runways(page, "dep").length, 0);

  // a corridor without gates says so, like /ids/KDEN
  applySnapshot(page, snapshot([airport()], { kden_gates: gates({ dep: [runway("8", [corridor("EEONS", "East", "", [])])] }) }));
  const [eeons] = items(runways(page, "dep")[0]);
  assert.equal(field(eeons, "first").textContent, "EEONS");
  assert.equal(field(eeons, "rest").textContent, "no gates assigned");
});

test("a null gate panel hides it; an overview without the panel ignores the gates; bad gates are refused", () => {
  const page = gatesFixture();
  applySnapshot(page, snapshot([airport()], { kden_gates: gates() }));
  applySnapshot(page, snapshot([airport()], { kden_gates: null }));
  assert.equal(page.querySelector("#ids-kden").hidden, true);
  assert.equal(runways(page, "dep").length, 0);
  applySnapshot(page, snapshot([airport()]));
  assert.equal(page.querySelector("#ids-kden").hidden, true);

  // the template leaves the panel out when KDEN has no procedure
  const without = fixture();
  applySnapshot(without, snapshot([airport()], { kden_gates: gates() }));
  assert.equal(without.querySelector("#ids-airports-rows").children.length, 1);

  assert.throws(() => applySnapshot(page, snapshot([airport()], { kden_gates: gates({ dep_name: 5 }) })), /KDEN gates/);
  assert.throws(() => applySnapshot(page, snapshot([airport()], { kden_gates: gates({ dep: [runway("8", [])], arr: "17R" }) })), /rows/);
  const twice = corridor("EEONS", "East", "", ["EEONS"]);
  assert.throws(() => applySnapshot(page, snapshot([airport()], { kden_gates: gates({ dep: [runway("8", [twice, twice])] }) })), /row/);
  assert.throws(() => applySnapshot(page, snapshot([airport()], { kden_gates: gates({ dep: [runway("8", [{ ...twice, gates: "EEONS" }])] }) })), /row/);
  assert.throws(() => applySnapshot(page, snapshot([airport()], { kden_gates: gates({ dep: [runway("8", []), runway("8", [])] }) })), /row/);
  // a refused snapshot leaves the panel as it was
  assert.equal(page.querySelector("#ids-kden").hidden, true);
});

test("the list's filter leaves KDEN's gates in view, also when it hides KDEN's row", () => {
  const page = gatesFixture(filterPage());
  setUpFilters(page, storage());
  applySnapshot(page, snapshot(list({ KDEN: { has_traffic: false } }), { kden_gates: gates() }));
  const { traffic, set } = controls(page);
  // the switch starts on: KDEN, without flight plans, is not listed, but its gates stay
  assert.equal(traffic.checked, true);
  assert.deepEqual(shown(page), ["KCOS", "KGXY"]);
  assert.equal(page.querySelector("#ids-kden").hidden, false);
  traffic.change({ checked: false });
  set.change({ value: "COS" });
  assert.deepEqual(shown(page), ["KCOS", "KFLY"]);
  assert.equal(page.querySelector("#ids-kden").hidden, false);
  assert.equal(runways(page, "dep").length, 3);
});

// The Columns menu (#47): base.jinja's headings, each cell's column, and the menu.
const COLUMN_LABELS = [
  ["icao", "Airport"], ["departures", "Departing flight plans"], ["arrivals", "Arriving flight plans"],
  ["total", "Total flight plans"], ["dep_rwys", "Departure Runways"], ["arr_rwys", "Arrival Runways"], ["flow", "Flow"],
  ["atis_info", "ATIS"], ["conditions", "Conditions"], ["wind", "Wind"], ["altimeter", "Altimeter"], ["raw_metar", "METAR"],
];
const COUNT_KEYS = ["departures", "arrivals", "total"];
// a row's cells after the airport and the counts, and the fields in each
const ROW_CELLS = {
  dep_rwys: ["dep_rwys", "dep_source"], arr_rwys: ["arr_rwys", "arr_source"],
  flow: ["split", "dep_name", "arr_name", "flow_name", "suggestion", "issue"], atis_info: ["atis_info"],
  conditions: ["conditions"], wind: ["wind"], altimeter: ["altimeter"], raw_metar: ["raw_metar"],
};
const columnsKey = (user = "1234567") => `${COLUMNS_STORAGE_KEY}.${user}`;

function element(attributes, children = []) {
  const node = new Element(attributes);
  for (const child of children) node.appendChild(child);
  return node;
}

// The overview as base.jinja renders it: the heading row, rows whose cells name their column
// (the counts also as parts of the line under the airport, and as sort buttons under its
// heading), and the Columns menu.
function columnsPage({ user = "1234567" } = {}) {
  const page = filterPage();
  const table = page.querySelector("#ids-airports-table");
  const compact = COUNT_KEYS.map((key) => element({ "data-column": key }, [element({ id: `ids-sort-${key}-compact` })]));
  const headings = COLUMN_LABELS.map(([key, label]) => element(
    { id: `ids-sort-${key}`, "data-column": key, "data-column-label": label, ...(key === "icao" && { "data-column-fixed": "true" }) },
    key === "icao" ? compact : [],
  ));
  table.appendChild(element({ id: "ids-airports-head" }, [element({}, headings)]));
  table.appendChild(page.querySelector("#ids-airports-rows"));
  const row = element({}, [
    element({}, [
      element({ "data-field": "airport-link" }), element({ "data-field": "charts" }),
      ...COUNT_KEYS.map((key) => element({ "data-column": key }, [element({ "data-field": `fp_${key}` })])),
    ]),
    ...COUNT_KEYS.map((key) => element({ "data-column": key }, [element({ "data-field": key })])),
    ...Object.entries(ROW_CELLS).map(([key, fields]) => element({ "data-column": key }, fields.map((name) => element({ "data-field": name })))),
  ]);
  page.querySelector("#ids-airports-template").content = templateContent(row);
  page.appendChild(element({ id: "ids-columns", "data-user": user }, [
    element({ id: "ids-columns-button" }, [element({ id: "ids-columns-count" })]),
    element({ id: "ids-columns-list" }),
    element({ id: "ids-columns-show-all" }),
  ]));
  page.querySelector("#ids-columns-show-all").disabled = true;
  return page;
}

// An event from `target`, seen by it and then by each element around it.
function bubble(target, name) {
  for (let node = target; node; node = node.parentNode) {
    for (const callback of node.listeners?.[name] ?? []) callback({ target });
  }
}

const toggle = (page, key, checked) => {
  const box = page.querySelector(`#ids-column-${key}`);
  box.checked = checked;
  bubble(box, "change");
};
const menu = (page) => page.querySelector("#ids-columns-list").querySelectorAll("[data-column-toggle]")
  .map((box) => [box.getAttribute("data-column-toggle"), box.checked, box.disabled]);
const airportRow = (page, icao) => page.querySelector("#ids-airports-rows").children.find((row) => row.dataset.key === icao);

// The hidden columns, from every heading and cell in the table and the template; a column
// with some of its cells hidden and others not is listed as "key: mixed".
function hiddenColumns(page) {
  const elements = [
    ...page.querySelector("#ids-airports-table").querySelectorAll("[data-column]"),
    ...page.querySelector("#ids-airports-template").content.querySelectorAll("[data-column]"),
  ];
  const state = new Map();
  for (const cell of elements) {
    const key = cell.getAttribute("data-column");
    state.set(key, !state.has(key) || state.get(key) === cell.hidden ? cell.hidden : "mixed");
  }
  return Array.from(state).filter(([, hidden]) => hidden !== false)
    .map(([key, hidden]) => (hidden === "mixed" ? `${key}: mixed` : key)).sort();
}

test("the Columns menu lists every column with a checkbox, all shown, and the airport's can't be cleared", () => {
  const page = columnsPage();
  applySnapshot(page, snapshot(list()));
  setUpColumns(page, storage());
  assert.deepEqual(menu(page), COLUMN_LABELS.map(([key]) => [key, true, key === "icao"]));
  assert.deepEqual(page.querySelector("#ids-columns-list").children.map((item) => item.children[1].textContent),
    ["Airport (always shown)", ...COLUMN_LABELS.slice(1).map(([, label]) => label)]);
  assert.equal(page.querySelector("#ids-column-wind").attributes.type, "checkbox");
  assert.deepEqual(hiddenColumns(page), []);
  assert.equal(page.querySelector("#ids-columns-count").textContent, "");
  assert.equal(page.querySelector("#ids-columns-show-all").disabled, true);

  // a row is never anonymous: clearing the airport's box, or a saved choice with it, hides nothing
  toggle(page, "icao", false);
  assert.deepEqual(hiddenColumns(page), []);
  assert.equal(page.querySelector("#ids-column-icao").checked, true);
  const saved = columnsPage();
  setUpColumns(saved, storage({ [columnsKey()]: JSON.stringify(["icao", "wind"]) }));
  assert.deepEqual(hiddenColumns(saved), ["wind"]);
  assert.equal(saved.querySelector("#ids-column-icao").checked, true);
});

test("clearing a column's box hides its heading and every cell in it at once, and keeps the choice", () => {
  const browser = storage();
  const page = columnsPage();
  applySnapshot(page, snapshot(list()));
  setUpColumns(page, browser);
  const table = page.querySelector("#ids-airports-table");

  toggle(page, "wind", false);
  assert.deepEqual(hiddenColumns(page), ["wind"]);
  // the heading and the six rows' cells
  assert.equal(table.querySelectorAll('[data-column="wind"]').filter((cell) => cell.hidden).length, 7);
  assert.equal(table.dataset.hiddenColumns, "wind");
  // a count: its column, its part of the line under each airport, and its sort button there
  toggle(page, "total", false);
  assert.deepEqual(hiddenColumns(page), ["total", "wind"]);
  assert.equal(table.querySelectorAll('[data-column="total"]').filter((cell) => cell.hidden).length, 14);
  assert.equal(page.querySelector("#ids-sort-total-compact").parentNode.hidden, true);
  assert.equal(page.querySelector("#ids-sort-arrivals-compact").parentNode.hidden, false);
  assert.deepEqual(JSON.parse(browser.map.get(columnsKey())), ["total", "wind"]);
  assert.equal(page.querySelector("#ids-columns-count").textContent, " · 2 hidden");
  assert.equal(page.querySelector("#ids-columns-show-all").disabled, false);
  assert.deepEqual(menu(page).filter(([, checked]) => !checked).map(([key]) => key), ["total", "wind"]);

  // and shown again
  toggle(page, "wind", true);
  assert.deepEqual(hiddenColumns(page), ["total"]);
  assert.deepEqual(JSON.parse(browser.map.get(columnsKey())), ["total"]);
  assert.equal(page.querySelector("#ids-columns-count").textContent, " · 1 hidden");
});

test("hidden columns stay hidden when the page polls, for rows that are updated or added", async () => {
  const page = columnsPage();
  setUpColumns(page, storage({ [columnsKey()]: JSON.stringify(["flow", "wind"]) }));
  applySnapshot(page, snapshot([airport("KDEN")]));
  assert.deepEqual(hiddenColumns(page), ["flow", "wind"]);

  // KDEN changes and five airports are added
  const env = environment(async () => response(snapshot(list({ KDEN: { wind: "VRB03KT", is_split: false } }))));
  startPolling(page, env);
  await env.tick(POLL_INTERVAL);
  assert.equal(page.querySelector("#ids-airports-rows").children.length, 6);
  assert.equal(field(airportRow(page, "KDEN"), "wind").textContent, "VRB03KT");
  assert.deepEqual(hiddenColumns(page), ["flow", "wind"]);
  assert.equal(page.querySelector("#ids-airports-table").querySelectorAll('[data-column="wind"]').length, 7);
});

test("the choice comes back after a reload, and each controller has their own", () => {
  const browser = storage();
  const page = columnsPage({ user: "1111111" });
  applySnapshot(page, snapshot(list()));
  setUpColumns(page, browser);
  toggle(page, "altimeter", false);

  // reload: the server renders the rows, then the choice is applied to them
  const reloaded = columnsPage({ user: "1111111" });
  applySnapshot(reloaded, snapshot(list()));
  setUpColumns(reloaded, browser);
  assert.deepEqual(hiddenColumns(reloaded), ["altimeter"]);
  assert.equal(reloaded.querySelector("#ids-column-altimeter").checked, false);

  // another controller signed in on the same browser sees their own choice
  const other = columnsPage({ user: "2222222" });
  applySnapshot(other, snapshot(list()));
  setUpColumns(other, browser);
  assert.deepEqual(hiddenColumns(other), []);
  toggle(other, "raw_metar", false);
  assert.deepEqual(JSON.parse(browser.map.get(columnsKey("1111111"))), ["altimeter"]);
  assert.deepEqual(JSON.parse(browser.map.get(columnsKey("2222222"))), ["raw_metar"]);
  const again = columnsPage({ user: "1111111" });
  setUpColumns(again, browser);
  assert.deepEqual(hiddenColumns(again), ["altimeter"]);

  // and another browser has nothing saved
  const elsewhere = columnsPage({ user: "1111111" });
  setUpColumns(elsewhere, storage());
  assert.deepEqual(hiddenColumns(elsewhere), []);
});

test("an unreadable or outdated choice, or no storage, shows every column", () => {
  for (const saved of ["not JSON", JSON.stringify({ wind: true }), JSON.stringify(["nope"]), JSON.stringify(null)]) {
    const page = columnsPage();
    applySnapshot(page, snapshot(list()));
    setUpColumns(page, storage({ [columnsKey()]: saved }));
    assert.deepEqual(hiddenColumns(page), [], saved);
  }
  // storage blocked: columns still hide, the choice just isn't kept
  const blocked = {
    getItem() { throw new Error("blocked"); },
    setItem() { throw new Error("blocked"); },
    removeItem() { throw new Error("blocked"); },
  };
  for (const browser of [null, blocked]) {
    const page = columnsPage();
    applySnapshot(page, snapshot(list()));
    setUpColumns(page, browser);
    toggle(page, "conditions", false);
    assert.deepEqual(hiddenColumns(page), ["conditions"]);
    bubble(page.querySelector("#ids-columns-show-all"), "click");
    assert.deepEqual(hiddenColumns(page), []);
  }
});

test("Show all shows every column again and clears the saved choice", () => {
  const browser = storage({ [columnsKey()]: JSON.stringify(["departures", "flow", "raw_metar"]) });
  const page = columnsPage();
  applySnapshot(page, snapshot(list()));
  setUpColumns(page, browser);
  assert.deepEqual(hiddenColumns(page), ["departures", "flow", "raw_metar"]);
  bubble(page.querySelector("#ids-columns-show-all"), "click");
  assert.deepEqual(hiddenColumns(page), []);
  assert.equal(browser.map.has(columnsKey()), false);
  assert.deepEqual(menu(page).map(([, checked]) => checked), COLUMN_LABELS.map(() => true));
  assert.equal(page.querySelector("#ids-columns-count").textContent, "");
  assert.equal(page.querySelector("#ids-columns-show-all").disabled, true);
});
