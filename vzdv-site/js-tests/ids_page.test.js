const test = require("node:test");
const assert = require("node:assert/strict");
const {
  applySnapshot, startPolling, POLL_INTERVAL, applyFilters, setUpFilters, FILTER_STORAGE_KEY, ALWAYS_LISTED, chooseSort,
  setUpSort, sortAirports, setUpColumns, COLUMNS_STORAGE_KEY, setUpSidebar, SIDEBAR_STORAGE_KEY, setUpPlanSides,
  SIDES_STORAGE_KEY, setUpHiddenPlans, HIDDEN_PLANS_STORAGE_KEY, HIDDEN_PLAN_TTL, MAX_HIDDEN_PLANS, setUpPlanCard,
  setUpPlansResize, clampPlansHeight, PLANS_HEIGHT_STORAGE_KEY, MIN_PLANS_HEIGHT, PLANS_HEIGHT_STEP,
  setUpWarnings, newWarnings, WARNINGS_STORAGE_KEY, NEW_WARNING_MS, WARNING_KEPT_MS,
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

  removeAttribute(name) {
    delete this.attributes[name];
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

  insertBefore(child, next) {
    child.remove();
    this.children.splice(this.children.indexOf(next), 0, child);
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

  // where the keyboard is: the element focused last
  focus() {
    DOCUMENT.activeElement = this;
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
  // KDEN is pinned to the top (vzdv-work#51), so moving it below KAPA is undone: both are re-appended
  assert.deepEqual(body.children, [den, apa]);
  assert.equal(field(den, "raw_metar"), selected);
  assert.equal(textWrites(page), writes);
  assert.equal(body.appends, appends + 2);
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
  GJT: ["KGJT"],
  PUB: ["KPUB", "1V6"],
};
const OPTIONS = ["all", "towered", "D01", "COS", "GJT", "PUB"];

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

// KDEN is always listed (vzdv-work#51), so it takes a set without KDEN to match nothing.
test("with the switch on by default, no airport with a flight plan and a set without KDEN, the list says no airport matches (vzdv-work#49 AC5)", () => {
  const none = list({ KDEN: { has_traffic: false }, KCOS: { has_traffic: false }, KGXY: { has_traffic: false } });
  const page = filterPage();
  applySnapshot(page, snapshot(none));
  assert.doesNotThrow(() => setUpFilters(page, storage({ [FILTER_STORAGE_KEY]: JSON.stringify({ traffic: true, set: "COS" }) })));
  assert.equal(controls(page).traffic.checked, true);
  assert.equal(controls(page).set.value, "COS");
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

// KDEN is listed with the flight-plan switch on, flight plans or not (vzdv-work#51).
const NO_FLIGHT_PLANS = { KDEN: { has_traffic: false }, KCOS: { has_traffic: false }, KGXY: { has_traffic: false } };
const rowOf = (page, icao) => page.querySelector("#ids-airports-rows").children.find((row) => row.dataset.key === icao);
// every cell of a row as the controller sees it
const cells = (row) => Object.fromEntries(OVERVIEW_FIELDS.map((name) => {
  const element = field(row, name);
  return [name, { text: element.textContent, className: element.className, hidden: element.hidden }];
}));

test("with the switch on, KDEN without a flight plan is listed with the airports that have one (vzdv-work#51 AC1)", () => {
  const page = filterPage();
  applySnapshot(page, snapshot(list({ KDEN: { has_traffic: false } })));
  setUpFilters(page, storage());
  assert.equal(controls(page).traffic.checked, true);
  assert.deepEqual(shown(page), ["KDEN", "KCOS", "KGXY"]);
  for (const icao of ["KAPA", "KBKF", "KFLY"]) assert.equal(rowOf(page, icao).hidden, true, icao);
  assert.equal(page.querySelector("#ids-airports-table").hidden, false);
  assert.equal(page.querySelector("#ids-filter-empty").hidden, true);

  // its runways, flow, METAR and ATIS are filled in as for any row
  const den = rowOf(page, "KDEN");
  assert.equal(den.dataset.traffic, "false");
  assert.equal(field(den, "dep_rwys").textContent, "25");
  assert.equal(field(den, "arr_rwys").textContent, "26");
  assert.equal(field(den, "dep_name").textContent, "DEP: WEST");
  assert.equal(field(den, "arr_name").textContent, "ARR: WEST");
  assert.equal(field(den, "atis_info").textContent, "DEP A 1453Z");
  assert.equal(field(den, "raw_metar").textContent, "KDEN 27010KT");
  assert.equal(field(den, "conditions").textContent, "VFR");
  assert.equal(field(den, "wind").textContent, "270@10");
  assert.equal(field(den, "altimeter").textContent, "30.01");
  assert.equal(field(den, "total").textContent, "0");
  // the same cells as a KDEN with flight plans: only the filter's mark differs
  const busy = filterPage();
  applySnapshot(busy, snapshot(list()));
  assert.deepEqual(cells(den), cells(rowOf(busy, "KDEN")));
});

test("with the switch on, KDEN with flight plans is listed exactly once (vzdv-work#51 AC2)", () => {
  const page = filterPage();
  applySnapshot(page, snapshot(list()));
  setUpFilters(page, storage());
  assert.equal(controls(page).traffic.checked, true);
  assert.deepEqual(shown(page), WITH_FLIGHT_PLANS);
  assert.equal(shown(page).filter((icao) => icao === "KDEN").length, 1);
  assert.equal(page.querySelector("#ids-airports-rows").children.filter((row) => row.dataset.key === "KDEN").length, 1);
  // and with a set that has KDEN
  controls(page).set.change({ value: "D01" });
  assert.deepEqual(shown(page), ["KDEN", "KGXY"]);
});

test("with the switch off, every airport is listed, KDEN included (vzdv-work#51 AC3)", () => {
  for (const changes of [{}, { KDEN: { has_traffic: false } }, NO_FLIGHT_PLANS]) {
    const page = filterPage();
    applySnapshot(page, snapshot(list(changes)));
    setUpFilters(page, storage({ [FILTER_STORAGE_KEY]: JSON.stringify({ traffic: false, set: "all" }) }));
    assert.equal(controls(page).traffic.checked, false);
    assert.deepEqual(shown(page), EVERY_AIRPORT, JSON.stringify(changes));
  }
});

test("with the switch on and no airport with a flight plan, KDEN is the only row listed (vzdv-work#51 AC4)", () => {
  const page = filterPage();
  applySnapshot(page, snapshot(list(NO_FLIGHT_PLANS)));
  assert.doesNotThrow(() => setUpFilters(page, storage()));
  assert.equal(controls(page).traffic.checked, true);
  assert.deepEqual(shown(page), ["KDEN"]);
  assert.equal(page.querySelector("#ids-airports-rows").children.length, 6);
  assert.equal(page.querySelector("#ids-airports-table").hidden, false);
  assert.equal(page.querySelector("#ids-filter-empty").hidden, true);
  assert.equal(page.querySelector("#ids-airports-empty").hidden, true);
  // and the same after a refresh
  assert.doesNotThrow(() => applySnapshot(page, snapshot(list(NO_FLIGHT_PLANS))));
  assert.deepEqual(shown(page), ["KDEN"]);
  assert.equal(page.querySelector("#ids-airports-table").hidden, false);
  assert.equal(page.querySelector("#ids-filter-empty").hidden, true);
  assert.equal(page.querySelector("#ids-airports-empty").hidden, true);
});

test("with the switch on, other airports without a flight plan stay hidden as before (vzdv-work#51 AC5)", () => {
  // KAPA is towered with a procedure, KBKF towered without one, KFLY untowered
  for (const changes of [{}, { KDEN: { has_traffic: false } }, NO_FLIGHT_PLANS]) {
    const page = filterPage();
    applySnapshot(page, snapshot(list(changes)));
    setUpFilters(page, storage());
    for (const choice of ["all", "towered", "D01", "COS"]) {
      controls(page).set.change({ value: choice });
      for (const icao of ["KAPA", "KBKF", "KFLY"]) {
        assert.equal(rowOf(page, icao).hidden, true, `${icao} ${choice} ${JSON.stringify(changes)}`);
      }
    }
  }
  // with a flight plan they are listed, as before
  const page = filterPage();
  applySnapshot(page, snapshot(list({ KAPA: { has_traffic: true }, KBKF: { has_traffic: true }, KFLY: { has_traffic: true } })));
  setUpFilters(page, storage());
  assert.deepEqual(shown(page), EVERY_AIRPORT);
});

test("across refreshes, KDEN stays listed as the same row while other airports come and go (vzdv-work#51 AC6)", () => {
  const page = filterPage();
  setUpFilters(page, storage());
  applySnapshot(page, snapshot(list()));
  const den = rowOf(page, "KDEN");
  const apa = rowOf(page, "KAPA");
  for (const [changes, expected] of [
    // KDEN's flight plans have gone, APA has one now
    [{ KDEN: { has_traffic: false }, KAPA: { has_traffic: true } }, ["KDEN", "KAPA", "KCOS", "KGXY"]],
    // COS's and GXY's have gone too
    [{ KDEN: { has_traffic: false }, KAPA: { has_traffic: true }, KCOS: { has_traffic: false }, KGXY: { has_traffic: false } },
      ["KDEN", "KAPA"]],
    // KDEN has one again, APA's has gone, FLY has one
    [{ KAPA: { has_traffic: false }, KCOS: { has_traffic: false }, KGXY: { has_traffic: false }, KFLY: { has_traffic: true } },
      ["KDEN", "KFLY"]],
    // nobody has one
    [NO_FLIGHT_PLANS, ["KDEN"]],
    // back to the start
    [{}, WITH_FLIGHT_PLANS],
  ]) {
    applySnapshot(page, snapshot(list(changes)));
    const label = JSON.stringify(changes);
    assert.deepEqual(shown(page), expected, label);
    assert.equal(rowOf(page, "KDEN"), den, label);
    assert.equal(den.hidden, false, label);
    assert.equal(rowOf(page, "KAPA"), apa, label);
    assert.equal(apa.hidden, !expected.includes("KAPA"), label);
  }
});

test("the airports always listed are KDEN only (vzdv-work#51 AC7)", () => {
  assert.deepEqual(ALWAYS_LISTED, ["KDEN"]);
});

test("the set of airports still applies to KDEN (vzdv-work#51 AC11)", () => {
  for (const changes of [{}, { KDEN: { has_traffic: false } }]) {
    const label = JSON.stringify(changes);
    const page = filterPage();
    applySnapshot(page, snapshot(list(changes)));
    setUpFilters(page, storage());
    const { traffic, set } = controls(page);
    assert.equal(traffic.checked, true);
    // a preset without KDEN hides it
    set.change({ value: "COS" });
    assert.deepEqual(shown(page), ["KCOS"], label);
    assert.equal(rowOf(page, "KDEN").hidden, true, label);
    // KDEN is towered and in D01
    set.change({ value: "towered" });
    assert.deepEqual(shown(page), ["KDEN", "KCOS"], label);
    set.change({ value: "D01" });
    assert.deepEqual(shown(page), ["KDEN", "KGXY"], label);
    // with the switch off, each set lists its own airports as before
    traffic.change({ checked: false });
    for (const [choice, expected] of [
      ["towered", ["KDEN", "KAPA", "KCOS", "KBKF"]],
      ["D01", ["KDEN", "KAPA", "KBKF", "KGXY"]],
      ["COS", ["KCOS", "KFLY"]],
      ["all", EVERY_AIRPORT],
    ]) {
      set.change({ value: choice });
      assert.deepEqual(shown(page), expected, `${choice} ${label}`);
    }
  }
});

// The page of an airport without a procedure.
function estimatePage() {
  const page = new Element();
  page.dataset = { mode: "estimate", url: "/ids/KGXY/data", warning: "" };
  for (const id of ["ids-status", "ids-warning", "ids-updated", "ids-est", "ids-est-rwy", "ids-est-wind",
    "ids-est-reason", "ids-est-basis", "ids-est-end", "ids-est-along", "ids-est-crosswind", "ids-est-heading", "ids-est-source",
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
  assert.equal(hidden("est-reason"), false);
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

test("a light wind names the favored end without a reason, and the end switches in place with the wind", () => {
  const page = estimatePage();
  const text = (id) => page.querySelector(`#ids-${id}`).textContent;
  const hidden = (id) => page.querySelector(`#ids-${id}`).hidden;
  // Durango, 03/21: what the server sends for 080 and 260 at 3 kt, and calm
  const east = { runway: "03", wind: "080° at 3 kt", basis: null, along: "Headwind 2 kt", crosswind: "Crosswind 2 kt",
    heading: "037° true", heading_source: "from OurAirports" };
  const west = { ...east, runway: "21", wind: "260° at 3 kt", heading: "217° true" };
  const calm = { runway: "03/21", wind: "Calm", basis: "Calm wind: the longest runway", along: null, crosswind: null,
    heading: null, heading_source: null };
  applySnapshot(page, estimateSnapshot({ runway: east }));
  assert.equal(text("est-rwy"), "03");
  assert.equal(text("est-wind"), "080° at 3 kt");
  assert.equal(hidden("est-reason"), true);
  assert.equal(text("est-basis"), "");
  assert.equal(hidden("est-end"), false);
  assert.equal(text("est-along"), "Headwind 2 kt");
  assert.equal(text("est-heading"), "037° true");

  // the wind turns: the same elements show the other end
  const rwy = page.querySelector("#ids-est-rwy");
  const reason = page.querySelector("#ids-est-reason");
  applySnapshot(page, estimateSnapshot({ runway: west }));
  assert.equal(page.querySelector("#ids-est-rwy"), rwy);
  assert.equal(text("est-rwy"), "21");
  assert.equal(text("est-heading"), "217° true");
  assert.equal(hidden("est-reason"), true);

  // calm: the pair, and its reason comes back in place
  applySnapshot(page, estimateSnapshot({ runway: calm }));
  assert.equal(page.querySelector("#ids-est-reason"), reason);
  assert.equal(text("est-rwy"), "03/21");
  assert.equal(hidden("est-reason"), false);
  assert.equal(text("est-basis"), "Calm wind: the longest runway");
  assert.equal(hidden("est-end"), true);

  // and a stronger wind keeps its reason
  applySnapshot(page, estimateSnapshot());
  assert.equal(text("est-rwy"), "28");
  assert.equal(hidden("est-reason"), false);
  assert.equal(text("est-basis"), "Most headwind");

  applySnapshot(page, estimateSnapshot({ runway: east }));
  assert.equal(page.querySelector("#ids-est-rwy"), rwy);
  assert.equal(text("est-rwy"), "03");
  assert.equal(hidden("est-reason"), true);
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
  assert.deepEqual(order(page), ["KDEN", "KASE", "KGXY", "1V6", "KAPA", "KCOS"]);
  assert.deepEqual(ariaSort(page), { total: "ascending" });
  // another count starts with the most
  chooseSort(page, "arrivals");
  assert.deepEqual(order(page), ["KDEN", "KCOS", "KAPA", "1V6", "KASE", "KGXY"]);
  assert.deepEqual(ariaSort(page), { arrivals: "descending" });
  assert.deepEqual(compactSort(page), { arrivals: "descending" });
  chooseSort(page, "departures");
  assert.deepEqual(order(page), ["KDEN", "1V6", "KAPA", "KASE", "KCOS", "KGXY"]);
  chooseSort(page, "departures");
  assert.deepEqual(order(page), ["KDEN", "KASE", "KCOS", "KGXY", "KAPA", "1V6"]);
  // text starts from A, and a second click reverses it
  chooseSort(page, "icao");
  assert.deepEqual(order(page), ["KDEN", "1V6", "KAPA", "KASE", "KCOS", "KGXY"]);
  assert.deepEqual(ariaSort(page), { icao: "ascending" });
  assert.deepEqual(compactSort(page), {});
  chooseSort(page, "icao");
  assert.deepEqual(order(page), ["KDEN", "KGXY", "KCOS", "KASE", "KAPA", "1V6"]);
  assert.deepEqual(ariaSort(page), { icao: "descending" });
  // every other heading sorts its column; empty cells go last
  applySnapshot(page, snapshot([
    airport("KAPA", { wind: "180@05", altimeter: "29.92", atis_info: "No ATIS" }),
    airport("KDEN", { wind: null, altimeter: "30.01", atis_info: "DEP A 1453Z" }),
    airport("KCOS", { wind: "090@12", altimeter: null, atis_info: "ATIS C 1453Z" }),
  ]));
  chooseSort(page, "wind");
  assert.deepEqual(order(page), ["KDEN", "KCOS", "KAPA"]);
  chooseSort(page, "wind");
  assert.deepEqual(order(page), ["KDEN", "KAPA", "KCOS"]);
  chooseSort(page, "altimeter");
  assert.deepEqual(order(page), ["KDEN", "KAPA", "KCOS"]);
  chooseSort(page, "atis_info");
  assert.deepEqual(order(page), ["KDEN", "KCOS", "KAPA"]);
  chooseSort(page, "flow");
  assert.deepEqual(order(page), ["KDEN", "KAPA", "KCOS"]);
  // an unknown column changes nothing
  chooseSort(page, "nonsense");
  assert.deepEqual(order(page), ["KDEN", "KAPA", "KCOS"]);
  assert.deepEqual(ariaSort(page), { flow: "ascending" });
});

test("unknown counts sort last, then by airport code", () => {
  const page = sortedPage();
  applySnapshot(page, snapshot([airport("KDEN", UNKNOWN), airport("KAPA", counts(0, 0)), airport("KCOS", UNKNOWN)]));
  assert.deepEqual(order(page), ["KDEN", "KAPA", "KCOS"]);
  chooseSort(page, "total");
  assert.deepEqual(order(page), ["KDEN", "KAPA", "KCOS"]);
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
  assert.deepEqual(order(page), ["KDEN", "KAPA", "KGXY", "KCOS", "KASE"]);
  const apa = page.querySelector("#ids-airports-rows").children[1];
  assert.equal(field(apa, "total").textContent, "5");

  // a chosen sort survives the next refreshes
  chooseSort(page, "arrivals");
  assert.deepEqual(order(page), ["KDEN", "KCOS", "KGXY", "KAPA", "KASE"]);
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
  // KDEN is pinned to the top (vzdv-work#51); KCOS keeps the clicks' effect visible
  applySnapshot(page, snapshot([airport("KDEN", counts(1, 0)), airport("KAPA", counts(2, 0)), airport("KCOS", counts(3, 0))]));
  setUpSort(page);
  assert.deepEqual(order(page), ["KDEN", "KCOS", "KAPA"]);
  const click = (target) => listeners.click({ target });
  const button = (sort) => ({ closest: (selector) => (selector === "[data-sort]" ? { dataset: { sort } } : null) });
  click(button("icao"));
  assert.deepEqual(order(page), ["KDEN", "KAPA", "KCOS"]);
  click(button("icao"));
  assert.deepEqual(order(page), ["KDEN", "KCOS", "KAPA"]);
  // a click beside the buttons does nothing
  click({ closest: () => null });
  assert.deepEqual(order(page), ["KDEN", "KCOS", "KAPA"]);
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

// KDEN's gates on the overview: /ids/KDEN's corridor and gate tables (the same "dep" and "arr"
// sections, ids and fields), under a line with its flows. Unlike its page, the arrival table has no
// section that hides: a line says when the flow has no gates.
const GATE_IDS = ["ids-kden", "ids-kden-dep-name", "ids-kden-arr-name", "ids-kden-none", "ids-kden-body", "ids-arr-variant"];

// An overview with KDEN's tables, made as the airport page's are.
function gatesFixture(page = fixture()) {
  for (const id of GATE_IDS) page.appendChild(new Element({ id }));
  addSection(page, "dep", SECTION_FIELDS.dep);
  addSection(page, "arr", SECTION_FIELDS.arr);
  return page;
}

function corridor(name, direction, rwy, gates) {
  return { corridor: name, direction, rwy, gates };
}

// SOUTH CALM's rows, as /ids/KDEN/data gives them
function gates(changes = {}) {
  return {
    icao: "KDEN", dep_name: "SOUTH CALM", arr_name: "SOUTH CALM", arr_variant: null,
    dep_rows: [
      corridor("EEONS", "East", "8", ["EEONS", "HCT", "AKO", "ASHBY"]),
      corridor("SMMUR", "South", "17L", ["SMMUR", "ALS"]),
      corridor("SUDDZ", "South", "17L", ["SUDDZ"]),
      corridor("BAYLR", "West", "25", ["BAYLR", "BOBBA", "DVC", "HBU", "MTJ"]),
    ],
    arr_rows: [arrival("SW", "16R", ["SSKII", "TBARR"]), arrival("NE", "17R", ["AALLE"]), arrival("SE", "17R", ["CLASH"])],
    ...changes,
  };
}

const tableRows = (page, side) => page.querySelector(`#ids-${side}-rows`).children;
// each row's key and cells, as a table reads
const tableText = (page, side) => tableRows(page, side).map((row) => [
  row.dataset.key, ...SECTION_FIELDS[side].map((name) => field(row, name).textContent),
]);

test("the overview shows KDEN's corridor and gate tables, a row for each corridor and each gate's runway", () => {
  const page = gatesFixture();
  applySnapshot(page, snapshot([airport()], { kden_gates: gates() }));
  assert.equal(page.querySelector("#ids-kden").hidden, false);
  assert.equal(page.querySelector("#ids-kden-dep-name").textContent, "SOUTH CALM");
  assert.equal(page.querySelector("#ids-kden-arr-name").textContent, "SOUTH CALM");
  assert.equal(page.querySelector("#ids-kden-none").hidden, true);
  assert.equal(page.querySelector("#ids-kden-body").hidden, false);
  assert.equal(page.querySelector("#ids-arr-variant").hidden, true);
  assert.deepEqual(tableText(page, "dep"), [
    ["EEONS", "East", "8", "EEONS HCT AKO ASHBY"],
    ["SMMUR", "South", "17L", "SMMUR ALS"],
    ["SUDDZ", "South", "17L", "SUDDZ"],
    ["BAYLR", "West", "25", "BAYLR BOBBA DVC HBU MTJ"],
  ]);
  assert.deepEqual(tableText(page, "arr"), [
    ["SW 16R", "SW", "16R", "SSKII TBARR"], ["NE 17R", "NE", "17R", "AALLE"], ["SE 17R", "SE", "17R", "CLASH"],
  ]);
  for (const id of ["dep-table", "arr-table"]) assert.equal(page.querySelector(`#ids-${id}`).hidden, false, id);
  for (const id of ["dep-empty", "arr-empty"]) assert.equal(page.querySelector(`#ids-${id}`).hidden, true, id);
  // the airports' rows are the airports' only
  assert.deepEqual(page.querySelector("#ids-airports-rows").children.map((row) => row.dataset.key), ["KDEN"]);
});

test("the overview and KDEN's page fill their tables alike from the same rows", () => {
  const overview = gatesFixture();
  const airportPage = fixture("airport");
  const flows = [gates(), gates({ dep_rows: gates().dep_rows.slice(1), arr_rows: [arrival("NE", "35R", ["AALLE", "LAWGR"])] })];
  for (const flow of flows) {
    applySnapshot(overview, snapshot([airport()], { kden_gates: flow }));
    applySnapshot(airportPage, detailSnapshot({ dep_rows: flow.dep_rows, arr_rows: flow.arr_rows }));
    for (const side of ["dep", "arr"]) assert.deepEqual(tableText(overview, side), tableText(airportPage, side), side);
    assert.equal(field(tableRows(overview, "dep")[0], "rwy").textContent, field(tableRows(airportPage, "dep")[0], "rwy").textContent);
  }
  // a corridor without gates says so on both
  const none = gates({ dep_rows: [corridor("EEONS", "East", "8", [])] });
  applySnapshot(overview, snapshot([airport()], { kden_gates: none }));
  applySnapshot(airportPage, detailSnapshot({ dep_rows: none.dep_rows }));
  for (const page of [overview, airportPage]) {
    const gatesCell = field(tableRows(page, "dep")[0], "gates");
    assert.equal(gatesCell.textContent, "No gates assigned");
    assert.equal(gatesCell.className, "text-muted");
  }
});

test("a refresh changes KDEN's tables in place: kept corridors and gates keep their rows and cells", () => {
  const page = gatesFixture();
  applySnapshot(page, snapshot([airport()], { kden_gates: gates() }));
  const [eeons, smmur, , baylr] = tableRows(page, "dep");
  const runway = field(baylr, "rwy");
  const [, ne] = tableRows(page, "arr");
  const panel = page.querySelector("#ids-kden");

  // NORTH CALM's departures and SOUTH EAST's arrivals: SUDDZ goes, DDRTH comes, BAYLR and SMMUR
  // move to 25 and EEONS stays on 8
  const north = gates({
    dep_name: "NORTH CALM", arr_name: "SOUTH EAST", arr_variant: "SOUTH EAST VISUAL (MORE SOUTH)",
    dep_rows: [
      corridor("EEONS", "East", "8", ["EEONS", "HCT", "AKO", "ASHBY"]),
      corridor("DDRTH", "North", "34L", ["DDRTH", "LAR", "MBW", "NATTI"]),
      corridor("SMMUR", "South", "25", ["SMMUR", "ALS"]),
      corridor("BAYLR", "West", "25", ["BAYLR", "BOBBA", "DVC", "HBU", "MTJ"]),
    ],
    arr_rows: [arrival("NE", "16L", ["AALLE"]), arrival("SE", "17R", ["CLASH"])],
  });
  applySnapshot(page, snapshot([airport()], { kden_gates: north }));
  assert.equal(page.querySelector("#ids-kden"), panel);
  assert.equal(tableRows(page, "dep")[0], eeons);
  assert.equal(tableRows(page, "dep")[1], smmur);
  assert.equal(tableRows(page, "dep")[2], baylr);
  assert.equal(field(baylr, "rwy"), runway);
  // new rows go last, as on /ids/KDEN; the arrival table follows the data's order
  assert.deepEqual(tableText(page, "dep"), [
    ["EEONS", "East", "8", "EEONS HCT AKO ASHBY"],
    ["SMMUR", "South", "25", "SMMUR ALS"],
    ["BAYLR", "West", "25", "BAYLR BOBBA DVC HBU MTJ"],
    ["DDRTH", "North", "34L", "DDRTH LAR MBW NATTI"],
  ]);
  assert.deepEqual(tableText(page, "arr"), [["NE 16L", "NE", "16L", "AALLE"], ["SE 17R", "SE", "17R", "CLASH"]]);
  assert.notEqual(tableRows(page, "arr")[0], ne);
  assert.equal(page.querySelector("#ids-kden-dep-name").textContent, "NORTH CALM");
  assert.equal(page.querySelector("#ids-kden-arr-name").textContent, "SOUTH EAST");
  const variant = page.querySelector("#ids-arr-variant");
  assert.equal(variant.hidden, false);
  assert.equal(variant.textContent, "Half for this weather: SOUTH EAST VISUAL (MORE SOUTH)");

  // the same data again writes nothing
  const writes = textWrites(page);
  const appends = ["dep", "arr"].map((side) => page.querySelector(`#ids-${side}-rows`).appends);
  applySnapshot(page, snapshot([airport()], { kden_gates: north }));
  assert.equal(textWrites(page), writes);
  assert.deepEqual(["dep", "arr"].map((side) => page.querySelector(`#ids-${side}-rows`).appends), appends);
});

test("KDEN's tables say when there's no flow, no departure runway data or no arrival gates", () => {
  const page = gatesFixture();
  const shown = (id) => !page.querySelector(`#ids-${id}`).hidden;
  applySnapshot(page, snapshot([airport()], { kden_gates: gates({ dep_name: null, arr_name: null, dep_rows: [], arr_rows: [] }) }));
  assert.equal(shown("kden-none"), true);
  assert.equal(shown("kden-body"), false);
  assert.equal(page.querySelector("#ids-kden-dep-name").textContent, "—");
  assert.equal(page.querySelector("#ids-kden-arr-name").textContent, "—");

  applySnapshot(page, snapshot([airport()], { kden_gates: gates({ arr_name: null, arr_rows: [] }) }));
  assert.equal(shown("kden-none"), false);
  assert.equal(shown("kden-body"), true);
  assert.deepEqual([shown("dep-table"), shown("dep-empty")], [true, false]);
  assert.deepEqual([shown("arr-table"), shown("arr-empty")], [false, true]);
  assert.equal(tableRows(page, "arr").length, 0);

  applySnapshot(page, snapshot([airport()], { kden_gates: gates({ dep_name: null, dep_rows: [] }) }));
  assert.deepEqual([shown("dep-table"), shown("dep-empty")], [false, true]);
  assert.deepEqual([shown("arr-table"), shown("arr-empty")], [true, false]);
  assert.equal(tableRows(page, "dep").length, 0);
});

test("null KDEN gates hide the tables; an overview without them ignores the gates; bad gates are refused", () => {
  const page = gatesFixture();
  applySnapshot(page, snapshot([airport()], { kden_gates: gates() }));
  applySnapshot(page, snapshot([airport()], { kden_gates: null }));
  assert.equal(page.querySelector("#ids-kden").hidden, true);
  assert.equal(tableRows(page, "dep").length, 0);
  assert.equal(tableRows(page, "arr").length, 0);
  applySnapshot(page, snapshot([airport()]));
  assert.equal(page.querySelector("#ids-kden").hidden, true);

  // the template leaves the tables out when KDEN has no procedure
  const without = fixture();
  applySnapshot(without, snapshot([airport()], { kden_gates: gates() }));
  assert.equal(without.querySelector("#ids-airports-rows").children.length, 1);

  assert.throws(() => applySnapshot(page, snapshot([airport()], { kden_gates: gates({ dep_name: 5 }) })), /KDEN gates/);
  assert.throws(() => applySnapshot(page, snapshot([airport()], { kden_gates: gates({ arr_rows: "17R" }) })), /rows/);
  const twice = corridor("EEONS", "East", "8", ["EEONS"]);
  assert.throws(() => applySnapshot(page, snapshot([airport()], { kden_gates: gates({ dep_rows: [twice, twice] }) })), /row/);
  assert.throws(() => applySnapshot(page, snapshot([airport()], { kden_gates: gates({ dep_rows: [{ ...twice, gates: "EEONS" }] }) })), /row/);
  // a refused snapshot leaves the tables as they were
  assert.equal(page.querySelector("#ids-kden").hidden, true);
});

test("the list's filter leaves KDEN's tables in view, also when it hides KDEN's row", () => {
  const page = gatesFixture(filterPage());
  setUpFilters(page, storage());
  applySnapshot(page, snapshot(list({ KDEN: { has_traffic: false } }), { kden_gates: gates() }));
  const { traffic, set } = controls(page);
  // the switch starts on, and KDEN stays listed without flight plans (#83)
  assert.equal(traffic.checked, true);
  assert.deepEqual(shown(page), ["KDEN", "KCOS", "KGXY"]);
  assert.equal(page.querySelector("#ids-kden").hidden, false);
  // the COS set doesn't list KDEN; its gates stay
  set.change({ value: "COS" });
  assert.deepEqual(shown(page), ["KCOS"]);
  traffic.change({ checked: false });
  assert.deepEqual(shown(page), ["KCOS", "KFLY"]);
  assert.equal(page.querySelector("#ids-kden").hidden, false);
  assert.equal(tableRows(page, "dep").length, 4);
  assert.equal(tableRows(page, "arr").length, 3);
});

// The flight plans behind the counts (vzdv-work#50): the overview's list under the table and the table on an
// airport's page.
// The columns in their order (vzdv-work#70), the EOBT in the Departure cell (vzdv-work#84).
const PLAN_FIELDS = ["callsign", "departure", "eobt", "arrival", "altitude", "route"];
// The callsign's cell and its hidden side, which take the plan's side: on an airport's page there, and on the
// overview at the airports the table shows (vzdv-work#85).
const AIRPORT_PLAN_FIELDS = [...PLAN_FIELDS, "callsign_cell", "side_text"];

// The rest of a flight plan, for its card (vzdv-work#71): none of it filed.
const NO_DETAILS = Object.fromEntries(["flight_rules", "aircraft_type", "equipment_suffix", "equipment_codes",
  "alternate", "cruise_tas", "departure_time", "enroute_time", "fuel_time", "remarks", "beacon_code"].map((key) => [key, ""]));

// A flight plan in the overview's list, with the airports among `airports` it departs and arrives at;
// local (vzdv-work#85) when both ends are among them, as the server says when both are ZDV airports.
function listed(callsign, departure, arrival, airports, route = "DCT", altitude = "350", eobt = "1530Z") {
  const at = (icao) => (airports.includes(icao) ? icao : null);
  return {
    key: callsign, callsign, departure, eobt, route, arrival, altitude, dep_airport: at(departure), arr_airport: at(arrival),
    local: !!at(departure) && !!at(arrival), prefile: false, details: { ...NO_DETAILS },
  };
}

// A flight plan on an airport's page, and whether it departs or arrives there; local (vzdv-work#85) for
// one there and back, else as `local` says.
function planAt(callsign, departure, arrival, departs, arrives, route = "DCT", altitude = "350", eobt = "1530Z", local = departs && arrives) {
  return {
    key: callsign, callsign, departure, eobt, route, arrival, altitude, departs, arrives, local, prefile: false,
    details: { ...NO_DETAILS },
  };
}

// The overview with its filters and the closed list of flight plans under the table.
function plansPage() {
  return addPlans(filterPage());
}

function addPlans(page) {
  const details = new Element({ id: "ids-plans" });
  details.dataset = { known: "true" };
  details.open = false;
  page.appendChild(details);
  for (const id of ["ids-plans-count", "ids-plans-unknown"]) page.appendChild(new Element({ id }));
  addSection(page, "plans", AIRPORT_PLAN_FIELDS);
  return page;
}

// DEN, COS and GXY have flight plans in list(); AAL1 touches two of them.
const PLANS = [
  listed("AAL1", "KDEN", "KCOS", ["KDEN", "KCOS"]),
  listed("SWA2", "KLAX", "KGXY", ["KGXY"], ""),
  listed("UAL3", "KCOS", "KORD", ["KCOS"], "PSO   J10 OBH"),
];

const shownPlans = (page) => page.querySelector("#ids-plans-rows").children
  .filter((row) => !row.hidden).map((row) => row.dataset.key);

test("the overview's flight plans follow the table's filters, each once, in the data's order", () => {
  const page = plansPage();
  // every airport listed, switch off (it is on by default)
  setUpFilters(page, storage({ [FILTER_STORAGE_KEY]: JSON.stringify({ traffic: false, set: "all" }) }));
  applySnapshot(page, snapshot(list(), { plans: PLANS }));
  const { traffic, set } = controls(page);
  const count = () => page.querySelector("#ids-plans-count").textContent;
  assert.deepEqual(shownPlans(page), ["AAL1", "SWA2", "UAL3"]);
  assert.equal(count(), "3");
  const [aal] = page.querySelector("#ids-plans-rows").children;
  assert.deepEqual(PLAN_FIELDS.map((name) => field(aal, name).textContent), ["AAL1", "KDEN", "1530Z", "KCOS", "350", "DCT"]);
  assert.deepEqual([aal.dataset.dep, aal.dataset.arr], ["KDEN", "KCOS"]);
  // an empty route is a dash
  const swa = page.querySelector("#ids-plans-rows").children[1];
  assert.equal(field(swa, "route").textContent, "—");
  assert.equal(field(swa, "route").className, "font-monospace text-muted");

  // the COS set: COS's flight plans, AAL1 (DEN to COS) once
  set.change({ value: "COS" });
  assert.deepEqual(shown(page), ["KCOS", "KFLY"]);
  assert.deepEqual(shownPlans(page), ["AAL1", "UAL3"]);
  assert.equal(count(), "2");
  // D01 with the switch: DEN and GXY
  set.change({ value: "D01" });
  traffic.change({ checked: true });
  assert.deepEqual(shown(page), ["KDEN", "KGXY"]);
  assert.deepEqual(shownPlans(page), ["AAL1", "SWA2"]);
  // towered airports with flight plans: DEN and COS
  set.change({ value: "towered" });
  assert.deepEqual(shownPlans(page), ["AAL1", "UAL3"]);
  assert.equal(page.querySelector("#ids-plans-table").hidden, false);
  assert.equal(page.querySelector("#ids-plans-empty").hidden, true);

  // a set whose airports have no flight plans: the list says so, without an empty table
  applySnapshot(page, snapshot(list(), { plans: [listed("SWA2", "KLAX", "KGXY", ["KGXY"])] }));
  assert.deepEqual(shownPlans(page), []);
  assert.equal(count(), "0");
  assert.equal(page.querySelector("#ids-plans-table").hidden, true);
  assert.equal(page.querySelector("#ids-plans-empty").hidden, false);
  assert.equal(page.querySelector("#ids-plans-unknown").hidden, true);
});

// The GJT set (vzdv-work#89): DEN, GJT, PUB and ASE, each with a flight plan
// in WEST_PLANS, apart from list() so its expectations stay as they are.
function westList(changes = {}) {
  return [
    airport("KDEN", { has_traffic: true }),
    airport("KGJT", { has_traffic: true }),
    airport("KPUB", { has_traffic: true }),
    airport("KASE", { has_traffic: true }),
  ].map((row) => ({ ...row, ...changes[row.icao] }));
}

const WEST_PLANS = [
  listed("SKW1", "KDEN", "KGJT", ["KDEN", "KGJT"]),
  listed("UAL2", "KDEN", "KPUB", ["KDEN", "KPUB"]),
  listed("N3", "KGJT", "KASE", ["KGJT", "KASE"]),
];

test("the GJT set lists only KGJT, and combines with the switch, KDEN and the flight plans (vzdv-work#89)", () => {
  const page = plansPage();
  setUpFilters(page, storage({ [FILTER_STORAGE_KEY]: JSON.stringify({ traffic: false, set: "all" }) }));
  applySnapshot(page, snapshot(westList(), { plans: WEST_PLANS }));
  const { traffic, set } = controls(page);
  const count = () => page.querySelector("#ids-plans-count").textContent;
  assert.deepEqual(shown(page), ["KDEN", "KGJT", "KPUB", "KASE"]);

  // switch off: only KGJT, and the plans departing or arriving there
  set.change({ value: "GJT" });
  assert.deepEqual(shown(page), ["KGJT"]);
  assert.deepEqual(shownPlans(page), ["SKW1", "N3"]);
  assert.equal(count(), "2");
  // switch on, KGJT with flight plans: still KGJT alone, the set hides KDEN though it is always listed
  traffic.change({ checked: true });
  assert.deepEqual(shown(page), ["KGJT"]);
  assert.equal(rowOf(page, "KDEN").hidden, true);
  assert.deepEqual(shownPlans(page), ["SKW1", "N3"]);

  // a refresh where KGJT has no flight plan left: nothing matches, and no plan is listed
  applySnapshot(page, snapshot(westList({ KGJT: { has_traffic: false }, KASE: { has_traffic: false } }), { plans: [WEST_PLANS[1]] }));
  assert.deepEqual(shown(page), []);
  assert.equal(page.querySelector("#ids-airports-table").hidden, true);
  assert.equal(page.querySelector("#ids-filter-empty").hidden, false);
  assert.deepEqual(shownPlans(page), []);
  assert.equal(count(), "0");

  // all airports again: KDEN and KPUB with the switch on, all four with it off
  set.change({ value: "all" });
  assert.deepEqual(shown(page), ["KDEN", "KPUB"]);
  assert.equal(page.querySelector("#ids-airports-table").hidden, false);
  assert.equal(page.querySelector("#ids-filter-empty").hidden, true);
  assert.deepEqual(shownPlans(page), ["UAL2"]);
  traffic.change({ checked: false });
  assert.deepEqual(shown(page), ["KDEN", "KGJT", "KPUB", "KASE"]);
});

test("a choice saved before GJT was added still loads, and GJT can be chosen and is kept (vzdv-work#89 AC5)", () => {
  const browser = storage({ [FILTER_STORAGE_KEY]: JSON.stringify({ traffic: false, set: "PUB" }) });
  const page = filterPage();
  applySnapshot(page, snapshot(westList()));
  assert.doesNotThrow(() => setUpFilters(page, browser));
  const { traffic, set } = controls(page);
  assert.equal(traffic.checked, false);
  assert.equal(set.value, "PUB");
  assert.deepEqual(shown(page), ["KPUB"]);

  // GJT is offered, and kept once chosen
  set.change({ value: "GJT" });
  assert.deepEqual(shown(page), ["KGJT"]);
  assert.deepEqual(JSON.parse(browser.map.get(FILTER_STORAGE_KEY)), { traffic: false, set: "GJT" });

  // reload: the server renders the rows, then the choice is applied to them
  const reloaded = filterPage();
  applySnapshot(reloaded, snapshot(westList()));
  setUpFilters(reloaded, browser);
  assert.equal(controls(reloaded).traffic.checked, false);
  assert.equal(controls(reloaded).set.value, "GJT");
  assert.deepEqual(shown(reloaded), ["KGJT"]);
});

test("the list of flight plans stays open through a poll, keeps its rows, and puts new ones in their EOBT place", async () => {
  const page = plansPage();
  setUpFilters(page, storage());
  applySnapshot(page, snapshot(list(), { plans: PLANS }));
  const details = page.querySelector("#ids-plans");
  details.open = true;
  const body = page.querySelector("#ids-plans-rows");
  const [aal, , ual] = body.children;
  // the data comes by EOBT (vzdv-work#84), not by callsign: N999 departs
  // before the others, DAL9 after them; SWA2 has gone; UAL3's route changed
  const next = snapshot(list(), {
    plans: [
      listed("N999", "KDEN", "KASE", ["KDEN"], "DCT", "350", "1400Z"), PLANS[0],
      listed("UAL3", "KCOS", "KORD", ["KCOS"], "PSO J10"), listed("DAL9", "KATL", "KDEN", ["KDEN"], "DCT", "350", "1700Z"),
    ],
  });
  const env = environment(async () => response(next));
  const poller = startPolling(page, env);
  await env.tick(POLL_INTERVAL);
  await settle();
  poller.stop();
  assert.equal(details.open, true);
  assert.deepEqual(body.children.map((row) => row.dataset.key), ["N999", "AAL1", "UAL3", "DAL9"]);
  // the rows that stayed are the same elements, in the same order
  assert.equal(body.children[1], aal);
  assert.equal(body.children[2], ual);
  assert.equal(field(ual, "route").textContent, "PSO J10");
  assert.equal(page.querySelector("#ids-plans-count").textContent, "4");

  // the feed can't be read: unknown, not none
  applySnapshot(page, snapshot(list(), { plans: null }));
  assert.equal(details.dataset.known, "false");
  assert.equal(page.querySelector("#ids-plans-count").textContent, "?");
  assert.equal(page.querySelector("#ids-plans-table").hidden, true);
  assert.equal(page.querySelector("#ids-plans-empty").hidden, true);
  assert.equal(page.querySelector("#ids-plans-unknown").hidden, false);
  // and known again
  applySnapshot(page, snapshot(list(), { plans: PLANS }));
  assert.equal(page.querySelector("#ids-plans-unknown").hidden, true);
  assert.deepEqual(shownPlans(page), ["AAL1", "SWA2", "UAL3"]);
  // a malformed flight plan is refused
  assert.throws(() => applySnapshot(page, snapshot(list(), { plans: [{ ...PLANS[0], dep_airport: 5 }] })), /Invalid IDS row/);
  assert.throws(() => applySnapshot(page, snapshot(list(), { plans: [{ ...PLANS[0], altitude: 350 }] })), /Invalid IDS row/);
});

test("an airport's page lists its flight plans in the data's order, with the side, none, or unknown", () => {
  const page = fixture("airport");
  addSection(page, "plans", AIRPORT_PLAN_FIELDS);
  page.appendChild(new Element({ id: "ids-plans-unknown" }));
  const body = page.querySelector("#ids-plans-rows");
  const hidden = (id) => page.querySelector(`#ids-plans-${id}`).hidden;
  const sides = (row) => [row.dataset.dep, row.dataset.arr];
  // the side, no column of its own (vzdv-work#70): the callsign's colour (the counts' classes), its title,
  // and its hidden text for a screen reader
  const mark = (row) => [field(row, "callsign_cell").className.trim(), field(row, "callsign_cell").getAttribute("title"),
    field(row, "side_text").textContent];
  // by EOBT (the server's order, vzdv-work#84), not by callsign
  const plans = [
    planAt("UAL3", "KORD", "KDEN", false, true, "DCT", "350", "1400Z"),
    planAt("AAL1", "KDEN", "KCOS", true, false),
    // there and back: both sides; no route, altitude or EOBT
    planAt("N123", "KDEN", "KDEN", true, true, "", "", ""),
  ];
  applySnapshot(page, detailSnapshot({ ...counts(2, 2), plans }));
  assert.deepEqual(body.children.map((row) => row.dataset.key), ["UAL3", "AAL1", "N123"]);
  assert.deepEqual(body.children.map(sides), [["", "true"], ["true", ""], ["true", "true"]]);
  assert.deepEqual(body.children.map(mark), [
    ["ids-fp-arr", "Arriving", " arriving"],
    ["ids-fp-dep", "Departing", " departing"],
    // there and back: a local flight (vzdv-work#85), so purple, and its title says both
    ["ids-fp-local", "Local: departing and arriving (there and back)", " local: departing and arriving (there and back)"],
  ]);
  assert.equal(field(body.children[0], "callsign").textContent, "UAL3");
  assert.deepEqual(PLAN_FIELDS.map((name) => field(body.children[2], name).textContent), ["N123", "KDEN", "—", "KDEN", "—", "—"]);
  assert.deepEqual([hidden("table"), hidden("empty"), hidden("unknown")], [false, true, true]);

  // a poll: BAW8, departing before the others, lands first and ZZZ7, after them, last;
  // N123 has gone; UAL3 and AAL1 keep their rows and their order and update in place
  const [ual, aal] = body.children;
  applySnapshot(page, detailSnapshot({
    ...counts(1, 3), plans: [
      planAt("BAW8", "EGLL", "KDEN", false, true, "DCT", "350", "1300Z"), plans[0],
      planAt("AAL1", "KDEN", "KCOS", true, false, "TOMSN", "370"), planAt("ZZZ7", "KPHX", "KDEN", false, true, "DCT", "350", "1700Z"),
    ],
  }));
  assert.deepEqual(body.children.map((row) => row.dataset.key), ["BAW8", "UAL3", "AAL1", "ZZZ7"]);
  assert.equal(body.children[1], ual);
  assert.equal(body.children[2], aal);
  assert.equal(field(aal, "route").textContent, "TOMSN");
  assert.equal(field(aal, "altitude").textContent, "370");

  // none: said plainly, no empty table
  applySnapshot(page, detailSnapshot({ ...counts(0, 0), plans: [] }));
  assert.deepEqual([hidden("table"), hidden("empty"), hidden("unknown")], [true, false, true]);
  // the feed can't be read: unknown, like the counts
  applySnapshot(page, detailSnapshot({ ...UNKNOWN, plans: null }));
  assert.deepEqual([hidden("table"), hidden("empty"), hidden("unknown")], [true, true, false]);
  assert.throws(() => applySnapshot(page, detailSnapshot({ plans: [{ ...plans[0], departs: "yes" }] })), /Invalid IDS row/);

  // an airport without a procedure has the same table
  const estimate = estimatePage();
  addSection(estimate, "plans", AIRPORT_PLAN_FIELDS);
  estimate.appendChild(new Element({ id: "ids-plans-unknown" }));
  applySnapshot(estimate, estimateSnapshot({ plans: [planAt("N456", "KGXY", "KCYS", true, false)] }));
  const row = estimate.querySelector("#ids-plans-rows").children[0];
  assert.deepEqual(PLAN_FIELDS.map((name) => field(row, name).textContent), ["N456", "KGXY", "1530Z", "KCYS", "350", "DCT"]);
  assert.deepEqual(sides(row), ["true", ""]);
  assert.deepEqual(mark(row), ["ids-fp-dep", "Departing", " departing"]);
  // its side changes: the colour, title and hidden text follow, one side at a time
  applySnapshot(estimate, estimateSnapshot({ plans: [planAt("N456", "KCYS", "KGXY", false, true)] }));
  assert.equal(estimate.querySelector("#ids-plans-rows").children[0], row);
  assert.deepEqual(mark(row), ["ids-fp-arr", "Arriving", " arriving"]);
});

// The Departure and Arrival switches (vzdv-work#50), added to a page with a list of flight plans.
function addSides(page) {
  if (!page.querySelector("#ids-plans")) {
    const section = new Element({ id: "ids-plans" });
    section.dataset = { known: "true" };
    page.appendChild(section);
  }
  for (const id of ["ids-plans-dep", "ids-plans-arr"]) page.appendChild(new Control({ id }));
  page.appendChild(new Element({ id: "ids-plans-none" }));
  page.querySelector("#ids-plans-none").hidden = true;
  return page;
}

const sides = (page) => ({ dep: page.querySelector("#ids-plans-dep"), arr: page.querySelector("#ids-plans-arr") });
const planMessages = (page) => ["table", "empty", "none", "unknown"]
  .filter((id) => !page.querySelector(`#ids-plans-${id}`).hidden);
const SIDE_PLANS = [
  listed("AAL1", "KDEN", "KCOS", ["KDEN", "KCOS"], "DCT", "350", "1500Z"),
  listed("SWA2", "KLAX", "KGXY", ["KGXY"], "DCT", "350", "1510Z"),
  // there and back
  listed("N123", "KGXY", "KGXY", ["KGXY"], "DCT", "350", "1520Z"),
  listed("UAL3", "KCOS", "KORD", ["KCOS"], "DCT", "350", "1530Z"),
];

test("the overview lists departures by default; Arrival adds arrivals, a plan there and back by either, and both off says so (vzdv-work#50)", () => {
  const page = addSides(plansPage());
  // every airport listed, so only the switches choose
  setUpFilters(page, storage({ [FILTER_STORAGE_KEY]: JSON.stringify({ traffic: false, set: "all" }) }));
  const browser = storage();
  setUpPlanSides(page, browser);
  applySnapshot(page, snapshot(list(), { plans: SIDE_PLANS }));
  const { dep, arr } = sides(page);
  const count = () => page.querySelector("#ids-plans-count").textContent;
  assert.deepEqual([dep.checked, arr.checked], [true, false]);
  assert.deepEqual(shownPlans(page), ["AAL1", "N123", "UAL3"]);
  assert.equal(count(), "3");
  // both on: every plan
  arr.change({ checked: true });
  assert.deepEqual(shownPlans(page), ["AAL1", "SWA2", "N123", "UAL3"]);
  assert.equal(count(), "4");
  // arrivals only: the one there and back still, by its arrival
  dep.change({ checked: false });
  assert.deepEqual(shownPlans(page), ["AAL1", "SWA2", "N123"]);
  assert.equal(count(), "3");
  // both off: none, and a message naming the switches, not "no flight plans"
  arr.change({ checked: false });
  assert.deepEqual(shownPlans(page), []);
  assert.equal(count(), "0");
  assert.deepEqual(planMessages(page), ["none"]);
  assert.equal(page.querySelector("#ids-plans-none").textContent, "Departure and Arrival are both off: turn one on to list flight plans.");
  // kept in this browser after each change, under a key with nothing about the controller in it
  assert.equal(SIDES_STORAGE_KEY, "vzdv.ids.planSides");
  assert.deepEqual(JSON.parse(browser.map.get(SIDES_STORAGE_KEY)), { dep: false, arr: false });
  // the rows stay in the data's order whatever is shown
  assert.deepEqual(page.querySelector("#ids-plans-rows").children.map((row) => row.dataset.key), ["AAL1", "SWA2", "N123", "UAL3"]);
});

test("the switches combine with the table's filters: a plan is listed by its side at an airport the table shows", () => {
  const page = addSides(plansPage());
  setUpFilters(page, storage({ [FILTER_STORAGE_KEY]: JSON.stringify({ traffic: false, set: "all" }) }));
  setUpPlanSides(page, storage());
  applySnapshot(page, snapshot(list(), { plans: SIDE_PLANS }));
  const { traffic, set } = controls(page);
  const { dep, arr } = sides(page);
  // COS: UAL3 departs it; AAL1 only arrives there, so Arrival adds it
  set.change({ value: "COS" });
  assert.deepEqual(shownPlans(page), ["UAL3"]);
  arr.change({ checked: true });
  assert.deepEqual(shownPlans(page), ["AAL1", "UAL3"]);
  // D01 with the flight-plan switch: DEN and GXY
  set.change({ value: "D01" });
  traffic.change({ checked: true });
  assert.deepEqual(shownPlans(page), ["AAL1", "SWA2", "N123"]);
  dep.change({ checked: false });
  assert.deepEqual(shownPlans(page), ["SWA2", "N123"]);
  // departures only, and the airports shown have only an arrival: the switches' message
  dep.change({ checked: true });
  arr.change({ checked: false });
  applySnapshot(page, snapshot(list(), { plans: [SIDE_PLANS[1]] }));
  assert.deepEqual(shownPlans(page), []);
  assert.deepEqual(planMessages(page), ["none"]);
  assert.equal(page.querySelector("#ids-plans-none").textContent, "No departing flight plans. Turn on Arrival to see arriving ones.");
  // no flight plan at all for the airports shown: "no flight plans", as before
  applySnapshot(page, snapshot(list(), { plans: [] }));
  assert.deepEqual(planMessages(page), ["empty"]);
  // the feed can't be read: unknown, whatever the switches
  applySnapshot(page, snapshot(list(), { plans: null }));
  assert.deepEqual(planMessages(page), ["unknown"]);
  assert.equal(page.querySelector("#ids-plans-count").textContent, "?");
});

test("the saved choice is restored on load and holds through a poll; an unreadable one, or none, gives the default", async () => {
  // arrivals only, saved earlier in this browser
  const page = addSides(plansPage());
  setUpFilters(page, storage({ [FILTER_STORAGE_KEY]: JSON.stringify({ traffic: false, set: "all" }) }));
  setUpPlanSides(page, storage({ [SIDES_STORAGE_KEY]: JSON.stringify({ dep: false, arr: true }) }));
  applySnapshot(page, snapshot(list(), { plans: SIDE_PLANS }));
  assert.deepEqual([sides(page).dep.checked, sides(page).arr.checked], [false, true]);
  assert.deepEqual(shownPlans(page), ["AAL1", "SWA2", "N123"]);
  const body = page.querySelector("#ids-plans-rows");
  const [aal] = body.children;
  // a poll brings a departure with an earlier EOBT and an arrival with a later one: only the arrival is shown
  const next = snapshot(list(), {
    plans: [listed("DAL9", "KDEN", "KATL", ["KDEN"], "DCT", "350", "1400Z"), ...SIDE_PLANS, listed("SKW7", "KPHX", "KDEN", ["KDEN"], "DCT", "350", "1700Z")],
  });
  const env = environment(async () => response(next));
  const poller = startPolling(page, env);
  await env.tick(POLL_INTERVAL);
  await settle();
  poller.stop();
  assert.deepEqual(body.children.map((row) => row.dataset.key), ["DAL9", "AAL1", "SWA2", "N123", "UAL3", "SKW7"]);
  assert.equal(body.children[1], aal);
  assert.deepEqual(shownPlans(page), ["AAL1", "SWA2", "N123", "SKW7"]);
  assert.equal(page.querySelector("#ids-plans-count").textContent, "4");

  for (const browser of [storage({ [SIDES_STORAGE_KEY]: "not JSON" }), storage({ [SIDES_STORAGE_KEY]: '{"dep":"yes"}' }), storage(), null]) {
    const fresh = addSides(plansPage());
    setUpFilters(fresh, storage({ [FILTER_STORAGE_KEY]: JSON.stringify({ traffic: false, set: "all" }) }));
    setUpPlanSides(fresh, browser);
    applySnapshot(fresh, snapshot(list(), { plans: SIDE_PLANS }));
    assert.deepEqual([sides(fresh).dep.checked, sides(fresh).arr.checked], [true, false]);
    assert.deepEqual(shownPlans(fresh), ["AAL1", "N123", "UAL3"]);
    // a change still applies, even where it can't be kept
    sides(fresh).arr.change({ checked: true });
    assert.equal(shownPlans(fresh).length, 4);
  }
});

test("an airport's page lists its departures by default, and the switches choose its sides there too", () => {
  const page = fixture("airport");
  addSection(page, "plans", AIRPORT_PLAN_FIELDS);
  page.appendChild(new Element({ id: "ids-plans-unknown" }));
  addSides(page);
  setUpPlanSides(page, storage());
  const plans = [
    planAt("UAL3", "KORD", "KDEN", false, true),
    planAt("AAL1", "KDEN", "KCOS", true, false),
    // there and back: listed by either switch
    planAt("N123", "KDEN", "KDEN", true, true, ""),
  ];
  applySnapshot(page, detailSnapshot({ ...counts(2, 2), plans }));
  const rows = () => page.querySelector("#ids-plans-rows").children.filter((row) => !row.hidden).map((row) => row.dataset.key);
  const { dep, arr } = sides(page);
  assert.deepEqual(rows(), ["AAL1", "N123"]);
  assert.deepEqual(planMessages(page), ["table"]);
  arr.change({ checked: true });
  assert.deepEqual(rows(), ["UAL3", "AAL1", "N123"]);
  dep.change({ checked: false });
  assert.deepEqual(rows(), ["UAL3", "N123"]);
  // a poll with Departure off: a new departure stays hidden, a new arrival is shown
  applySnapshot(page, detailSnapshot({
    ...counts(3, 3), plans: [...plans, planAt("DAL9", "KDEN", "KATL", true, false), planAt("SKW7", "KPHX", "KDEN", false, true)],
  }));
  assert.deepEqual(rows(), ["UAL3", "N123", "SKW7"]);
  // arrivals only and only departures here: the switches' message
  applySnapshot(page, detailSnapshot({ ...counts(1, 0), plans: [plans[1]] }));
  assert.deepEqual(planMessages(page), ["none"]);
  assert.equal(page.querySelector("#ids-plans-none").textContent, "No arriving flight plans. Turn on Departure to see departing ones.");
  // both off
  arr.change({ checked: false });
  assert.deepEqual(planMessages(page), ["none"]);
  // none at all: the airport's own message, as before
  arr.change({ checked: true });
  applySnapshot(page, detailSnapshot({ ...counts(0, 0), plans: [] }));
  assert.deepEqual(planMessages(page), ["empty"]);
  // the feed can't be read: unknown
  applySnapshot(page, detailSnapshot({ ...UNKNOWN, plans: null }));
  assert.deepEqual(planMessages(page), ["unknown"]);
});

// Hidden flight plans (vzdv-work#56): a hide button in each row, and "Show hidden flight plans" beside the
// Departure and Arrival switches. `clock.now` is the time the page sees.
const HIDE_FIELDS = ["hide", "hide_icon", "hide_text"];
const T0 = Date.UTC(2026, 11, 19, 12);
const HOUR = 60 * 60 * 1000;
const ALL_SIDE_PLANS = ["AAL1", "SWA2", "N123", "UAL3"];

function addHiding(page) {
  addSides(page);
  page.appendChild(new Control({ id: "ids-plans-hidden" }));
  page.querySelector("#ids-plans-hidden").disabled = true;
  // as a browser that restores a form's state after a reload might leave it
  page.querySelector("#ids-plans-hidden").checked = true;
  page.appendChild(new Element({ id: "ids-plans-hidden-count" }));
  return page;
}

// The overview with every airport listed and both sides on, so that only hiding chooses.
function hidingOverview(browser, clock = { now: T0 }) {
  const page = filterPage();
  const details = new Element({ id: "ids-plans" });
  details.dataset = { known: "true" };
  page.appendChild(details);
  for (const id of ["ids-plans-count", "ids-plans-unknown"]) page.appendChild(new Element({ id }));
  addSection(page, "plans", [...AIRPORT_PLAN_FIELDS, ...HIDE_FIELDS]);
  addHiding(page);
  setUpFilters(page, storage({ [FILTER_STORAGE_KEY]: JSON.stringify({ traffic: false, set: "all" }) }));
  setUpPlanSides(page, storage({ [SIDES_STORAGE_KEY]: JSON.stringify({ dep: true, arr: true }) }));
  setUpHiddenPlans(page, browser, () => clock.now);
  return page;
}

const planRow = (page, key) => page.querySelector("#ids-plans-rows").children.find((row) => row.dataset.key === key);
const hidePlan = (page, key) => bubble(field(planRow(page, key), "hide"), "click");
const hidingSwitch = (page) => ({
  count: page.querySelector("#ids-plans-hidden-count").textContent,
  disabled: page.querySelector("#ids-plans-hidden").disabled,
  checked: page.querySelector("#ids-plans-hidden").checked,
});
const hideButton = (row) => ({
  label: field(row, "hide").getAttribute("aria-label"),
  title: field(row, "hide").getAttribute("title"),
  icon: field(row, "hide_icon").className,
  unhide: !field(row, "hide_text").hidden,
  dimmed: row.dataset.hiddenPlan === "true",
});
const savedMarks = (browser) => JSON.parse(browser.map.get(HIDDEN_PLANS_STORAGE_KEY) ?? "{}");

test("each flight plan has a hide button; it takes the plan out at once, and the switch lists it again, dimmed, with Unhide (vzdv-work#56 AC1 to AC4)", () => {
  const browser = storage();
  const page = hidingOverview(browser);
  applySnapshot(page, snapshot(list(), { plans: SIDE_PLANS }));
  const count = () => page.querySelector("#ids-plans-count").textContent;
  const hiddenSwitch = page.querySelector("#ids-plans-hidden");
  assert.deepEqual(shownPlans(page), ALL_SIDE_PLANS);
  // AC1: a button in every row, named for screen readers, with a tooltip
  for (const key of ALL_SIDE_PLANS) {
    assert.deepEqual(hideButton(planRow(page, key)),
      { label: `Hide flight plan ${key}`, title: "Hide flight plan", icon: "bi bi-eye-slash", unhide: false, dimmed: false });
  }
  // AC3: none hidden: the switch is off, can't be turned on, and shows (0)
  assert.deepEqual(hidingSwitch(page), { count: "0", disabled: true, checked: false });
  // AC2: gone at once, and the count beside "Show all flight plans" follows
  hidePlan(page, "SWA2");
  assert.deepEqual(shownPlans(page), ["AAL1", "N123", "UAL3"]);
  assert.equal(count(), "3");
  assert.deepEqual(hidingSwitch(page), { count: "1", disabled: false, checked: false });
  hidePlan(page, "UAL3");
  assert.deepEqual(shownPlans(page), ["AAL1", "N123"]);
  assert.deepEqual(hidingSwitch(page), { count: "2", disabled: false, checked: false });
  // AC4: listed again, dimmed, each with Unhide instead of Hide
  hiddenSwitch.change({ checked: true });
  assert.deepEqual(shownPlans(page), ALL_SIDE_PLANS);
  assert.equal(count(), "4");
  assert.deepEqual(hideButton(planRow(page, "SWA2")),
    { label: "Unhide flight plan SWA2", title: "Unhide flight plan", icon: "bi bi-eye", unhide: true, dimmed: true });
  assert.equal(hideButton(planRow(page, "AAL1")).dimmed, false);
  // Unhide: an ordinary row again, still listed
  hidePlan(page, "SWA2");
  assert.deepEqual(hideButton(planRow(page, "SWA2")),
    { label: "Hide flight plan SWA2", title: "Hide flight plan", icon: "bi bi-eye-slash", unhide: false, dimmed: false });
  assert.deepEqual(shownPlans(page), ALL_SIDE_PLANS);
  assert.deepEqual(hidingSwitch(page), { count: "1", disabled: false, checked: true });
  // the last one unhidden: the switch goes off and can't be turned on, and nothing is saved
  hidePlan(page, "UAL3");
  assert.deepEqual(shownPlans(page), ALL_SIDE_PLANS);
  assert.deepEqual(hidingSwitch(page), { count: "0", disabled: true, checked: false });
  assert.equal(browser.map.has(HIDDEN_PLANS_STORAGE_KEY), false);
});

test("hiding combines with the side switches and the table's filters, leaves the table's counts alone, and all hidden says so (vzdv-work#56 AC10, AC11)", () => {
  const page = hidingOverview(storage());
  applySnapshot(page, snapshot(list({ KDEN: counts(1, 0), KCOS: counts(1, 1), KGXY: counts(1, 2) }), { plans: SIDE_PLANS }));
  const tableCounts = () => page.querySelector("#ids-airports-rows").children
    .map((row) => ["departures", "arrivals", "total"].map((name) => field(row, name).textContent).join("/"));
  const before = tableCounts();
  const hiddenSwitch = page.querySelector("#ids-plans-hidden");
  const { dep, arr } = sides(page);
  // SWA2 only arrives at GXY; AAL1 departs DEN and arrives at COS
  hidePlan(page, "SWA2");
  hidePlan(page, "AAL1");
  assert.deepEqual(shownPlans(page), ["N123", "UAL3"]);
  // AC11: the table's counts are the same
  assert.deepEqual(tableCounts(), before);
  // departures only: SWA2 isn't listed by the switches anyway, so only AAL1 counts as hidden
  arr.change({ checked: false });
  assert.deepEqual(shownPlans(page), ["N123", "UAL3"]);
  assert.equal(hidingSwitch(page).count, "1");
  // shown again only where the side switch allows it
  hiddenSwitch.change({ checked: true });
  assert.deepEqual(shownPlans(page), ["AAL1", "N123", "UAL3"]);
  arr.change({ checked: true });
  assert.deepEqual(shownPlans(page), ALL_SIDE_PLANS);
  assert.equal(hidingSwitch(page).count, "2");
  dep.change({ checked: false });
  assert.deepEqual(shownPlans(page), ["AAL1", "SWA2", "N123"]);
  hiddenSwitch.change({ checked: false });
  assert.deepEqual(shownPlans(page), ["N123"]);
  // COS with arrivals only: AAL1 is the one, and it is hidden; the message says so, not "no arriving flight plans"
  controls(page).set.change({ value: "COS" });
  assert.deepEqual(shownPlans(page), []);
  assert.deepEqual(planMessages(page), ["none"]);
  assert.equal(page.querySelector("#ids-plans-none").textContent,
    "Every flight plan here is hidden. Turn on Show hidden flight plans to see them.");
  assert.equal(page.querySelector("#ids-plans-count").textContent, "0");
  hiddenSwitch.change({ checked: true });
  assert.deepEqual(shownPlans(page), ["AAL1"]);
  assert.deepEqual(planMessages(page), ["table"]);
  // both side switches off: their own message, and nothing hidden to show
  arr.change({ checked: false });
  assert.equal(page.querySelector("#ids-plans-none").textContent, "Departure and Arrival are both off: turn one on to list flight plans.");
  assert.deepEqual(hidingSwitch(page), { count: "0", disabled: true, checked: false });
  assert.deepEqual(tableCounts(), before);
});

test("hidden plans and the side switches hold when a poll re-sorts the list by EOBT (vzdv-work#84 AC7)", async () => {
  const browser = storage();
  const page = hidingOverview(browser);
  applySnapshot(page, snapshot(list(), { plans: SIDE_PLANS }));
  const body = page.querySelector("#ids-plans-rows");
  const rows = new Map(body.children.map((row) => [row.dataset.key, row]));
  const { arr } = sides(page);
  // AAL1 hidden, departures only: SWA2 only arrives
  hidePlan(page, "AAL1");
  arr.change({ checked: false });
  assert.deepEqual(shownPlans(page), ["N123", "UAL3"]);
  assert.deepEqual(hidingSwitch(page), { count: "1", disabled: false, checked: false });
  // the next poll: UAL3's EOBT is now the earliest and AAL1's the latest
  const next = snapshot(list(), {
    plans: [{ ...SIDE_PLANS[3], eobt: "1400Z" }, SIDE_PLANS[1], SIDE_PLANS[2], { ...SIDE_PLANS[0], eobt: "1700Z" }],
  });
  const env = environment(async () => response(next));
  const poller = startPolling(page, env);
  await env.tick(POLL_INTERVAL);
  await settle();
  poller.stop();
  // the same rows, in the new order, AAL1 still hidden in its row
  assert.deepEqual(body.children.map((row) => row.dataset.key), ["UAL3", "SWA2", "N123", "AAL1"]);
  assert.ok(body.children.every((row) => rows.get(row.dataset.key) === row));
  assert.equal(field(rows.get("UAL3"), "eobt").textContent, "1400Z");
  assert.deepEqual(shownPlans(page), ["UAL3", "N123"]);
  assert.equal(rows.get("AAL1").hidden, true);
  assert.deepEqual(hidingSwitch(page), { count: "1", disabled: false, checked: false });
  assert.deepEqual(savedMarks(browser), { "AAL1 KDEN KCOS": T0 });
  // the switches still choose, in the new order
  arr.change({ checked: true });
  assert.deepEqual(shownPlans(page), ["UAL3", "SWA2", "N123"]);
  page.querySelector("#ids-plans-hidden").change({ checked: true });
  assert.deepEqual(shownPlans(page), ["UAL3", "SWA2", "N123", "AAL1"]);
  assert.deepEqual(hideButton(rows.get("AAL1")),
    { label: "Unhide flight plan AAL1", title: "Unhide flight plan", icon: "bi bi-eye", unhide: true, dimmed: true });
  hidePlan(page, "AAL1");
  assert.deepEqual(hideButton(rows.get("AAL1")).dimmed, false);
  assert.equal(browser.map.has(HIDDEN_PLANS_STORAGE_KEY), false);
});

test("hidden plans stay hidden after a reload and through polls; a new flight plan under the same callsign is listed (vzdv-work#56 AC5, AC6, AC8)", async () => {
  const browser = storage();
  const first = hidingOverview(browser);
  applySnapshot(first, snapshot(list(), { plans: SIDE_PLANS }));
  hidePlan(first, "SWA2");
  // AC8: kept in this browser under the callsign, departure and destination, with when it was last seen
  assert.equal(HIDDEN_PLANS_STORAGE_KEY, "vzdv.ids.hiddenPlans");
  assert.deepEqual(savedMarks(browser), { "SWA2 KLAX KGXY": T0 });
  // AC5: a reload ten minutes later; the switch itself starts off again
  const page = hidingOverview(browser, { now: T0 + 10 * 60 * 1000 });
  applySnapshot(page, snapshot(list(), { plans: SIDE_PLANS }));
  assert.deepEqual(shownPlans(page), ["AAL1", "N123", "UAL3"]);
  assert.deepEqual(hidingSwitch(page), { count: "1", disabled: false, checked: false });
  // AC6: a poll: SWA2 stays hidden in its row; AAL1's new route goes into its row; SKW7 is new
  const aal = planRow(page, "AAL1");
  const swa = planRow(page, "SWA2");
  const next = snapshot(list(), {
    plans: [listed("AAL1", "KDEN", "KCOS", ["KDEN", "KCOS"], "TOMSN6 TOMSN"), ...SIDE_PLANS.slice(1), listed("SKW7", "KPHX", "KDEN", ["KDEN"])],
  });
  const env = environment(async () => response(next));
  const poller = startPolling(page, env);
  await env.tick(POLL_INTERVAL);
  await settle();
  poller.stop();
  assert.deepEqual(shownPlans(page), ["AAL1", "N123", "UAL3", "SKW7"]);
  assert.equal(planRow(page, "AAL1"), aal);
  assert.equal(field(aal, "route").textContent, "TOMSN6 TOMSN");
  assert.equal(planRow(page, "SWA2"), swa);
  assert.equal(swa.hidden, true);
  // AC8: SWA2 files a new flight plan, to Denver: listed in the same row, and the switch has none to show
  applySnapshot(page, snapshot(list(), { plans: [SIDE_PLANS[0], listed("SWA2", "KLAX", "KDEN", ["KDEN"]), ...SIDE_PLANS.slice(2)] }));
  assert.deepEqual(shownPlans(page), ALL_SIDE_PLANS);
  assert.equal(planRow(page, "SWA2"), swa);
  assert.deepEqual(hideButton(swa).dimmed, false);
  assert.deepEqual(hidingSwitch(page), { count: "0", disabled: true, checked: false });
});

test("a plan hidden on an airport's page is hidden on the overview, and unhidden there, it is back on the airport's page (vzdv-work#56 AC9, AC11)", () => {
  const browser = storage();
  const airportPage = fixture("airport");
  addSection(airportPage, "plans", [...AIRPORT_PLAN_FIELDS, ...HIDE_FIELDS]);
  airportPage.appendChild(new Element({ id: "ids-plans-unknown" }));
  addHiding(airportPage);
  setUpPlanSides(airportPage, storage({ [SIDES_STORAGE_KEY]: JSON.stringify({ dep: true, arr: true }) }));
  setUpHiddenPlans(airportPage, browser, () => T0);
  const kden = detailSnapshot({ ...counts(1, 1), plans: [planAt("AAL1", "KDEN", "KCOS", true, false), planAt("SKW3", "KAPA", "KDEN", false, true)] });
  applySnapshot(airportPage, kden);
  const total = () => airportPage.querySelector("#ids-fp-total").textContent;
  assert.equal(total(), "2");
  hidePlan(airportPage, "AAL1");
  assert.deepEqual(shownPlans(airportPage), ["SKW3"]);
  assert.deepEqual(hidingSwitch(airportPage), { count: "1", disabled: false, checked: false });
  // AC11: the airport's own counts are the same
  assert.equal(total(), "2");
  // the overview in the same browser: one list of hidden plans for both
  const overview = hidingOverview(browser);
  applySnapshot(overview, snapshot(list(), { plans: SIDE_PLANS }));
  assert.deepEqual(shownPlans(overview), ["SWA2", "N123", "UAL3"]);
  overview.querySelector("#ids-plans-hidden").change({ checked: true });
  hidePlan(overview, "AAL1");
  // the airport's page on its next poll
  applySnapshot(airportPage, kden);
  assert.deepEqual(shownPlans(airportPage), ["AAL1", "SKW3"]);
  assert.deepEqual(hidingSwitch(airportPage), { count: "0", disabled: true, checked: false });
});

test("a hidden mark is forgotten a day after its plan was last seen, and at most 200 are kept, the most recently seen (vzdv-work#56 AC7)", () => {
  const clock = { now: T0 };
  const browser = storage();
  const page = hidingOverview(browser, clock);
  applySnapshot(page, snapshot(list(), { plans: SIDE_PLANS }));
  hidePlan(page, "SWA2");
  hidePlan(page, "UAL3");
  // UAL3 leaves the feed at once; SWA2 stays, and the page notes that it is still there once an hour
  const without = snapshot(list(), { plans: SIDE_PLANS.slice(0, 3) });
  for (let hour = 1; hour <= 23; hour++) {
    clock.now = T0 + hour * HOUR;
    applySnapshot(page, without);
  }
  assert.deepEqual(savedMarks(browser), { "SWA2 KLAX KGXY": T0 + 23 * HOUR, "UAL3 KCOS KORD": T0 });
  clock.now = T0 + 24 * HOUR;
  applySnapshot(page, without);
  assert.deepEqual(savedMarks(browser), { "SWA2 KLAX KGXY": T0 + 24 * HOUR });
  assert.equal(HIDDEN_PLAN_TTL, 24 * HOUR);
  // the same plan filed again after that is listed
  applySnapshot(page, snapshot(list(), { plans: SIDE_PLANS }));
  assert.deepEqual(shownPlans(page), ["AAL1", "N123", "UAL3"]);
  // the only hidden plan has left: the first poll a day after it was last seen forgets it
  const lone = storage();
  const loneClock = { now: T0 };
  const alone = hidingOverview(lone, loneClock);
  applySnapshot(alone, snapshot(list(), { plans: SIDE_PLANS }));
  hidePlan(alone, "N123");
  const gone = snapshot(list(), { plans: SIDE_PLANS.filter((plan) => plan.key !== "N123") });
  loneClock.now = T0 + 24 * HOUR - 1;
  applySnapshot(alone, gone);
  assert.deepEqual(savedMarks(lone), { "N123 KGXY KGXY": T0 });
  loneClock.now = T0 + 24 * HOUR;
  applySnapshot(alone, gone);
  assert.equal(lone.map.has(HIDDEN_PLANS_STORAGE_KEY), false);

  // a list over the cap, from an older page: cut to the 200 most recently seen on load, and a new hide is kept
  assert.equal(MAX_HIDDEN_PLANS, 200);
  const marks = Object.fromEntries(Array.from({ length: MAX_HIDDEN_PLANS + 50 }, (_, i) => [`N${i} KDEN KCOS`, T0 - i * 60000]));
  const full = storage({ [HIDDEN_PLANS_STORAGE_KEY]: JSON.stringify(marks) });
  const crowded = hidingOverview(full);
  applySnapshot(crowded, snapshot(list(), { plans: SIDE_PLANS }));
  assert.equal(Object.keys(savedMarks(full)).length, MAX_HIDDEN_PLANS);
  hidePlan(crowded, "AAL1");
  const kept = savedMarks(full);
  assert.equal(Object.keys(kept).length, MAX_HIDDEN_PLANS);
  assert.ok(Object.hasOwn(kept, "AAL1 KDEN KCOS"));
  assert.ok(Object.hasOwn(kept, "N0 KDEN KCOS"));
  assert.ok(!Object.hasOwn(kept, `N${MAX_HIDDEN_PLANS - 1} KDEN KCOS`));
  assert.deepEqual(shownPlans(crowded), ["SWA2", "N123", "UAL3"]);
});

test("an unreadable saved list hides nothing, hiding works without storage, and the page writes only on a change (vzdv-work#56)", () => {
  for (const browser of [
    storage({ [HIDDEN_PLANS_STORAGE_KEY]: "not JSON" }),
    storage({ [HIDDEN_PLANS_STORAGE_KEY]: '["SWA2 KLAX KGXY"]' }),
    storage({ [HIDDEN_PLANS_STORAGE_KEY]: '{"SWA2 KLAX KGXY":"yesterday"}' }),
    null,
  ]) {
    const page = hidingOverview(browser);
    applySnapshot(page, snapshot(list(), { plans: SIDE_PLANS }));
    assert.deepEqual(shownPlans(page), ALL_SIDE_PLANS);
    hidePlan(page, "SWA2");
    assert.deepEqual(shownPlans(page), ["AAL1", "N123", "UAL3"]);
    applySnapshot(page, snapshot(list(), { plans: SIDE_PLANS }));
    assert.deepEqual(shownPlans(page), ["AAL1", "N123", "UAL3"]);
  }
  // a storage that refuses writes: still applied in the page
  const refusing = storage();
  refusing.setItem = () => { throw new Error("QuotaExceededError"); };
  const page = hidingOverview(refusing);
  applySnapshot(page, snapshot(list(), { plans: SIDE_PLANS }));
  hidePlan(page, "UAL3");
  hidePlan(page, "SWA2");
  assert.deepEqual(shownPlans(page), ["AAL1", "N123"]);

  // polls within the hour write nothing, so two pages open in this browser don't answer each other's writes
  const browser = storage();
  let writes = 0;
  const setItem = browser.setItem;
  browser.setItem = (key, value) => {
    writes++;
    setItem(key, value);
  };
  const clock = { now: T0 };
  const watched = hidingOverview(browser, clock);
  applySnapshot(watched, snapshot(list(), { plans: SIDE_PLANS }));
  assert.equal(writes, 0);
  hidePlan(watched, "SWA2");
  assert.equal(writes, 1);
  for (const minutes of [30, 59]) {
    clock.now = T0 + minutes * 60000;
    applySnapshot(watched, snapshot(list(), { plans: SIDE_PLANS }));
  }
  assert.equal(writes, 1);
  clock.now = T0 + HOUR;
  applySnapshot(watched, snapshot(list(), { plans: SIDE_PLANS }));
  applySnapshot(watched, snapshot(list(), { plans: SIDE_PLANS }));
  assert.equal(writes, 2);
});

// The overview's flight plans coloured by their side, as on an airport's page (vzdv-work#85): the callsign's class,
// its title and its hidden text, at the airports the table shows.
const sideMark = (row) => [field(row, "callsign_cell").className.trim(), field(row, "callsign_cell").getAttribute("title") ?? "",
  field(row, "side_text").textContent];
const sideMarks = (page) => Object.fromEntries(page.querySelector("#ids-plans-rows").children.map((row) => [row.dataset.key, sideMark(row)]));
const DEPARTING = ["ids-fp-dep", "Departing", " departing"];
const ARRIVING = ["ids-fp-arr", "Arriving", " arriving"];
const BOTH = ["ids-fp-dep", "Departing and arriving", " departing and arriving"];
const THERE_AND_BACK = ["ids-fp-dep", "Departing and arriving (there and back)", " departing and arriving (there and back)"];
const NO_SIDE = ["", "", ""];
// a local flight's (vzdv-work#85): purple, and its title and hidden text say so
const localMark = ([, title]) => ["ids-fp-local", `Local: ${title.toLowerCase()}`, ` local: ${title.toLowerCase()}`];
// SIDE_PLANS, and one that touches no IDS airport
const COLOUR_PLANS = [...SIDE_PLANS, listed("BAW8", "EGLL", "KJFK", [])];

test("on the overview, a callsign takes its side at the airports shown: departing, arriving, purple for a local flight (vzdv-work#85 AC1, AC2, AC4, AC9)", () => {
  const page = addSides(plansPage());
  // every airport listed, both sides on
  setUpFilters(page, storage({ [FILTER_STORAGE_KEY]: JSON.stringify({ traffic: false, set: "all" }) }));
  setUpPlanSides(page, storage({ [SIDES_STORAGE_KEY]: JSON.stringify({ dep: true, arr: true }) }));
  applySnapshot(page, snapshot(list(), { plans: COLOUR_PLANS }));
  assert.deepEqual(shownPlans(page), ["AAL1", "SWA2", "N123", "UAL3"]);
  assert.deepEqual(sideMarks(page), {
    // DEN to COS, both ZDV airports: a local flight, purple, and its title says both sides shown
    AAL1: localMark(BOTH),
    // arrival only: LAX isn't an IDS airport
    SWA2: ARRIVING,
    // there and back at GXY: local too
    N123: localMark(THERE_AND_BACK),
    // departure only: ORD isn't an IDS airport
    UAL3: DEPARTING,
    // neither: not listed, and no side
    BAW8: NO_SIDE,
  });
  // the same classes as the airport page's callsigns and the counts
  const departingRow = planRow(page, "UAL3");
  assert.equal(field(departingRow, "callsign_cell").className, " ids-fp-dep");
  assert.equal(field(planRow(page, "SWA2"), "callsign_cell").className, " ids-fp-arr");
  assert.equal(field(planRow(page, "AAL1"), "callsign_cell").className, " ids-fp-local");
  // the side switches choose the plans listed, not their side: AAL1, listed by its arrival, still departs DEN
  sides(page).dep.change({ checked: false });
  assert.deepEqual(shownPlans(page), ["AAL1", "SWA2", "N123"]);
  assert.deepEqual(sideMark(planRow(page, "AAL1")), localMark(BOTH));
  assert.equal(planRow(page, "UAL3"), departingRow);
  assert.deepEqual(sideMark(departingRow), DEPARTING);
});

test("on the overview, the colours follow the table's filters: a plan is not coloured for an airport filtered out, and a local one stays purple (vzdv-work#85 AC3)", () => {
  const page = addSides(plansPage());
  setUpFilters(page, storage({ [FILTER_STORAGE_KEY]: JSON.stringify({ traffic: false, set: "all" }) }));
  setUpPlanSides(page, storage({ [SIDES_STORAGE_KEY]: JSON.stringify({ dep: true, arr: true }) }));
  applySnapshot(page, snapshot(list(), { plans: COLOUR_PLANS }));
  const { traffic, set } = controls(page);
  // COS and FLY: AAL1 only arrives there, still purple, UAL3 departs it; GXY's plans have no side
  set.change({ value: "COS" });
  assert.deepEqual(shownPlans(page), ["AAL1", "UAL3"]);
  assert.deepEqual(sideMarks(page), { AAL1: localMark(ARRIVING), SWA2: NO_SIDE, N123: NO_SIDE, UAL3: DEPARTING, BAW8: NO_SIDE });
  // D01: AAL1 departs DEN, COS is out; GXY's are back
  set.change({ value: "D01" });
  assert.deepEqual(sideMarks(page),
    { AAL1: localMark(DEPARTING), SWA2: ARRIVING, N123: localMark(THERE_AND_BACK), UAL3: NO_SIDE, BAW8: NO_SIDE });
  // the flight-plan switch on, GXY without one now: GXY's row is hidden, and its plans lose their side, local or not
  traffic.change({ checked: true });
  applySnapshot(page, snapshot(list({ KGXY: { has_traffic: false } }), { plans: COLOUR_PLANS }));
  assert.deepEqual(shown(page), ["KDEN"]);
  assert.deepEqual(sideMarks(page), { AAL1: localMark(DEPARTING), SWA2: NO_SIDE, N123: NO_SIDE, UAL3: NO_SIDE, BAW8: NO_SIDE });
  // every airport again: each coloured as at first
  traffic.change({ checked: false });
  set.change({ value: "all" });
  assert.deepEqual(sideMarks(page),
    { AAL1: localMark(BOTH), SWA2: ARRIVING, N123: localMark(THERE_AND_BACK), UAL3: DEPARTING, BAW8: NO_SIDE });
});

test("on the overview, a poll changes a plan's colour in its own row, local or not, and a new plan comes coloured (vzdv-work#85 AC5)", async () => {
  const page = addSides(plansPage());
  setUpFilters(page, storage({ [FILTER_STORAGE_KEY]: JSON.stringify({ traffic: false, set: "COS" }) }));
  setUpPlanSides(page, storage({ [SIDES_STORAGE_KEY]: JSON.stringify({ dep: true, arr: true }) }));
  applySnapshot(page, snapshot(list(), { plans: SIDE_PLANS }));
  page.querySelector("#ids-plans").open = true;
  const aal = planRow(page, "AAL1");
  const ual = planRow(page, "UAL3");
  assert.deepEqual(sideMark(aal), localMark(ARRIVING));
  assert.deepEqual(sideMark(ual), DEPARTING);
  // AAL1 refiled from COS to ORD, no longer local; UAL3 from COS to DEN, local now; SKW7 filed to COS
  const next = snapshot(list(), {
    plans: [
      listed("AAL1", "KCOS", "KORD", ["KCOS"]), ...SIDE_PLANS.slice(1, 3), listed("UAL3", "KCOS", "KDEN", ["KCOS", "KDEN"]),
      listed("SKW7", "KPHX", "KCOS", ["KCOS"]),
    ],
  });
  const env = environment(async () => response(next));
  const poller = startPolling(page, env);
  await env.tick(POLL_INTERVAL);
  await settle();
  poller.stop();
  assert.equal(page.querySelector("#ids-plans").open, true);
  assert.equal(planRow(page, "AAL1"), aal);
  assert.deepEqual(sideMark(aal), DEPARTING);
  assert.equal(planRow(page, "UAL3"), ual);
  assert.deepEqual(sideMark(ual), localMark(DEPARTING));
  assert.deepEqual(shownPlans(page), ["AAL1", "UAL3", "SKW7"]);
  assert.deepEqual(sideMark(planRow(page, "SKW7")), ARRIVING);
});

test("on the overview, a hidden plan listed again keeps its colour, purple too, dimmed, and its hide button works as before (vzdv-work#85 AC6)", () => {
  const page = hidingOverview(storage());
  applySnapshot(page, snapshot(list(), { plans: SIDE_PLANS }));
  hidePlan(page, "SWA2");
  hidePlan(page, "AAL1");
  assert.deepEqual(shownPlans(page), ["N123", "UAL3"]);
  page.querySelector("#ids-plans-hidden").change({ checked: true });
  assert.deepEqual(shownPlans(page), ALL_SIDE_PLANS);
  // AAL1, DEN to COS, is local
  for (const [key, mark] of [["SWA2", ARRIVING], ["AAL1", localMark(BOTH)]]) {
    const row = planRow(page, key);
    assert.deepEqual(sideMark(row), mark);
    assert.deepEqual(hideButton(row),
      { label: `Unhide flight plan ${key}`, title: "Unhide flight plan", icon: "bi bi-eye", unhide: true, dimmed: true });
  }
  // unhidden: an ordinary row, with its colour
  hidePlan(page, "SWA2");
  assert.equal(hideButton(planRow(page, "SWA2")).dimmed, false);
  assert.deepEqual(sideMark(planRow(page, "SWA2")), ARRIVING);
  hidePlan(page, "AAL1");
  assert.equal(hideButton(planRow(page, "AAL1")).dimmed, false);
  assert.deepEqual(sideMark(planRow(page, "AAL1")), localMark(BOTH));
});

test("on an airport's page and an estimate page, a local flight is purple, the others green or red, and a refresh changes it in its own row (vzdv-work#85)", () => {
  const page = fixture("airport");
  addSection(page, "plans", AIRPORT_PLAN_FIELDS);
  page.appendChild(new Element({ id: "ids-plans-unknown" }));
  const marks = (on) => Object.fromEntries(on.querySelector("#ids-plans-rows").children.map((row) => [row.dataset.key, sideMark(row)]));
  // KDEN's page: AAL1 to COS and SKW3 from APA are local, as the server says; UAL3 from ORD and DAL4 to ATL are not;
  // N123 there and back is local
  const plans = [
    planAt("AAL1", "KDEN", "KCOS", true, false, "DCT", "350", "1530Z", true),
    planAt("SKW3", "KAPA", "KDEN", false, true, "DCT", "350", "1530Z", true),
    planAt("UAL3", "KORD", "KDEN", false, true),
    planAt("DAL4", "KDEN", "KATL", true, false),
    planAt("N123", "KDEN", "KDEN", true, true),
  ];
  applySnapshot(page, detailSnapshot({ ...counts(3, 3), plans }));
  assert.deepEqual(marks(page), {
    AAL1: localMark(DEPARTING), SKW3: localMark(ARRIVING), UAL3: ARRIVING, DAL4: DEPARTING, N123: localMark(THERE_AND_BACK),
  });
  assert.equal(field(planRow(page, "AAL1"), "callsign_cell").className, " ids-fp-local");
  // a refresh: AAL1 refiled to ATL, no longer local; DAL4 to ASE, local now; each in its own row
  const [aal, , , dal] = page.querySelector("#ids-plans-rows").children;
  applySnapshot(page, detailSnapshot({
    ...counts(3, 3),
    plans: [planAt("AAL1", "KDEN", "KATL", true, false), ...plans.slice(1, 3),
      planAt("DAL4", "KDEN", "KASE", true, false, "DCT", "350", "1530Z", true), plans[4]],
  }));
  assert.equal(planRow(page, "AAL1"), aal);
  assert.equal(planRow(page, "DAL4"), dal);
  assert.deepEqual(marks(page), {
    AAL1: DEPARTING, SKW3: localMark(ARRIVING), UAL3: ARRIVING, DAL4: localMark(DEPARTING), N123: localMark(THERE_AND_BACK),
  });

  // an airport without a procedure has the same colours
  const estimate = estimatePage();
  addSection(estimate, "plans", AIRPORT_PLAN_FIELDS);
  estimate.appendChild(new Element({ id: "ids-plans-unknown" }));
  applySnapshot(estimate, estimateSnapshot({
    plans: [planAt("N456", "KGXY", "KCYS", true, false, "DCT", "350", "1530Z", true), planAt("N789", "KLAX", "KGXY", false, true)],
  }));
  assert.deepEqual(marks(estimate), { N456: localMark(DEPARTING), N789: ARRIVING });
});

test("a local flight has no switch of its own: the switches and the table's filters list the same plans as before (vzdv-work#85)", () => {
  // every combination of the sides and some sets, for the plans as sent and for the same plans none of them local
  const listing = (plans) => {
    const page = addSides(plansPage());
    setUpFilters(page, storage({ [FILTER_STORAGE_KEY]: JSON.stringify({ traffic: false, set: "all" }) }));
    setUpPlanSides(page, storage());
    applySnapshot(page, snapshot(list(), { plans }));
    const { dep, arr } = sides(page);
    const seen = [];
    for (const value of ["all", "COS", "D01", "towered"]) {
      controls(page).set.change({ value });
      for (const [depOn, arrOn] of [[true, false], [false, true], [true, true], [false, false]]) {
        dep.change({ checked: depOn });
        arr.change({ checked: arrOn });
        seen.push([value, depOn, arrOn, shownPlans(page), page.querySelector("#ids-plans-count").textContent]);
      }
    }
    return seen;
  };
  assert.deepEqual(COLOUR_PLANS.filter((plan) => plan.local).map((plan) => plan.key), ["AAL1", "N123"]);
  const asSent = listing(COLOUR_PLANS);
  assert.deepEqual(asSent, listing(COLOUR_PLANS.map((plan) => ({ ...plan, local: false }))));
  // AAL1, DEN to COS, is listed by Departure and by Arrival with every airport shown, once with both
  const at = (value, depOn, arrOn) => asSent.find(([v, d, a]) => v === value && d === depOn && a === arrOn)[3];
  assert.ok(at("all", true, false).includes("AAL1") && at("all", false, true).includes("AAL1"));
  assert.equal(at("all", true, true).filter((key) => key === "AAL1").length, 1);
});

// The flight plans box's height (vzdv-work#72), with a layout: a 28 px heading and 24 px for each row
// listed. The box is as high as its list, up to its max-height: the one the script set, else the
// stylesheet's (`cssMax`: min(24rem, 45vh) on the overview at 1920 x 1080, none on an airport's page).
const HEAD = 28;
const ROW = 24;
const OVERVIEW_DEFAULT = 384;
const CONTROLLER = "1234567";

function addResize(page, { box, user = CONTROLLER, cssMax }) {
  const rows = page.querySelector("#ids-plans-rows");
  page.querySelector("#ids-plans-table").tHead = { offsetHeight: HEAD };
  const scroll = new Element({ id: "ids-plans-scroll" });
  Object.defineProperty(scroll, "scrollHeight", { get: () => HEAD + ROW * rows.children.filter((row) => !row.hidden).length });
  Object.defineProperty(scroll, "offsetHeight", {
    get: () => Math.min(scroll.style.maxHeight ? parseFloat(scroll.style.maxHeight) : cssMax, scroll.scrollHeight),
  });
  page.appendChild(scroll);
  page.appendChild(new Element({ id: "ids-plans-resize", "data-plans-box": box, "data-user": user, "aria-valuenow": "100" }));
  return page;
}

const departing = (count, from = 1) => Array.from({ length: count }, (_, i) => listed(`AAL${from + i}`, "KDEN", "KORD", ["KDEN"]));
const arriving = (count) => Array.from({ length: count }, (_, i) => listed(`SKW${i + 1}`, "KORD", "KDEN", ["KDEN"]));

// The overview with every airport listed and both sides on, and its list of flight plans open.
function resizeOverview(browser, { user, plans = departing(30) } = {}) {
  const page = hidingOverview(storage());
  addResize(page, { box: "overview", user, cssMax: OVERVIEW_DEFAULT });
  applySnapshot(page, snapshot(list(), { plans }));
  setUpPlansResize(page, browser);
  return page;
}

function resizeAirport(browser, { user, count = 10 } = {}) {
  const page = fixture("airport");
  addSection(page, "plans", [...AIRPORT_PLAN_FIELDS, ...HIDE_FIELDS]);
  page.appendChild(new Element({ id: "ids-plans-unknown" }));
  addHiding(page);
  setUpPlanSides(page, storage({ [SIDES_STORAGE_KEY]: JSON.stringify({ dep: true, arr: true }) }));
  setUpHiddenPlans(page, storage(), () => T0);
  addResize(page, { box: "airport", user, cssMax: Infinity });
  const plans = Array.from({ length: count }, (_, i) => planAt(`AAL${i + 1}`, "KDEN", "KORD", true, false));
  applySnapshot(page, detailSnapshot({ ...counts(count, 0), plans }));
  setUpPlansResize(page, browser);
  return page;
}

const resizeBox = (page) => page.querySelector("#ids-plans-scroll");
const resizeHandle = (page) => page.querySelector("#ids-plans-resize");
const boxHeight = (page) => resizeBox(page).offsetHeight;
const boxLimit = (page) => resizeBox(page).style.maxHeight;
const savedHeights = (browser, user = CONTROLLER) => JSON.parse(browser.map.get(`${PLANS_HEIGHT_STORAGE_KEY}.${user}`) ?? "null");
// rows laid out as the browser does before an event: a hidden row takes no room
function onHandle(page, name, event = {}) {
  for (const row of page.querySelector("#ids-plans-rows").children) row.offsetHeight = row.hidden ? 0 : ROW;
  let prevented = false;
  for (const callback of resizeHandle(page).listeners?.[name] ?? []) {
    callback({ button: 0, pointerId: 1, pointerType: "mouse", preventDefault: () => { prevented = true; }, ...event });
  }
  return prevented;
}
function dragHandle(page, by, event = {}) {
  const prevented = onHandle(page, "pointerdown", { clientY: 600, ...event });
  onHandle(page, "pointermove", { clientY: 600 + by / 2, ...event });
  onHandle(page, "pointermove", { clientY: 600 + by, ...event });
  onHandle(page, "pointerup", { clientY: 600 + by, ...event });
  return prevented;
}
const press = (page, key) => onHandle(page, "keydown", { key });
// the heading and three rows; the whole list of 30
const MIN_BOX = HEAD + 3 * ROW;
const WHOLE_30 = HEAD + 30 * ROW;

test("a height is kept from about three rows to the whole list, and a list shorter than that is shown whole (vzdv-work#72 AC2, AC3, AC11)", () => {
  assert.equal(clampPlansHeight(300, 100, 748), 300);
  assert.equal(clampPlansHeight(40, 100, 748), 100);
  assert.equal(clampPlansHeight(5000, 100, 748), 748);
  // two rows: the limit stays at the minimum, which is above the list, so the box shows it whole
  assert.equal(clampPlansHeight(5000, 100, 76), 100);
  assert.equal(clampPlansHeight(10, 100, 76), 100);
});

test("dragging the handle resizes the box, from about three rows to the whole list, without scrolling the page (vzdv-work#72 AC1 to AC3, AC8)", () => {
  const browser = storage();
  const page = resizeOverview(browser);
  // the default: the stylesheet's, no height of its own
  assert.equal(boxLimit(page), "");
  assert.equal(boxHeight(page), OVERVIEW_DEFAULT);
  // smaller, then larger; the rows scroll inside it
  assert.equal(dragHandle(page, -184), true);
  assert.equal(boxHeight(page), 200);
  assert.ok(resizeBox(page).scrollHeight > boxHeight(page));
  dragHandle(page, 150);
  assert.equal(boxHeight(page), 350);
  // never under about three rows
  dragHandle(page, -1000);
  assert.equal(boxLimit(page), `${MIN_BOX}px`);
  assert.equal(resizeHandle(page).getAttribute("aria-valuenow"), "0");
  // never taller than the whole list: no empty area under the last row
  dragHandle(page, 5000);
  assert.equal(boxLimit(page), `${WHOLE_30}px`);
  assert.equal(boxHeight(page), resizeBox(page).scrollHeight);
  assert.equal(resizeHandle(page).getAttribute("aria-valuenow"), "100");
  // a finger: the same, and the page is told not to scroll (with the handle's touch-action: none)
  assert.equal(dragHandle(page, -300, { pointerType: "touch", pointerId: 7 }), true);
  assert.equal(boxHeight(page), WHOLE_30 - 300);
  // another pointer's moves, and a right click, change nothing
  onHandle(page, "pointerdown", { clientY: 600 });
  onHandle(page, "pointermove", { clientY: 700, pointerId: 2 });
  onHandle(page, "pointerup", { clientY: 700 });
  assert.equal(boxHeight(page), WHOLE_30 - 300);
  assert.equal(dragHandle(page, -100, { button: 2 }), false);
  assert.equal(boxHeight(page), WHOLE_30 - 300);
});

test("the height comes back after a reload, per controller and per box, and the whole list wins over it (vzdv-work#72 AC4)", () => {
  const browser = storage();
  dragHandle(resizeOverview(browser), -184);
  dragHandle(resizeAirport(browser), -100);
  assert.deepEqual(savedHeights(browser), { overview: 200, airport: HEAD + 10 * ROW - 100 });
  // reloaded
  assert.equal(boxHeight(resizeOverview(browser)), 200);
  assert.equal(boxHeight(resizeAirport(browser)), HEAD + 10 * ROW - 100);
  // a shorter list now: shown whole, and the height is kept for when it grows
  const short = resizeOverview(browser, { plans: departing(4) });
  assert.equal(boxHeight(short), HEAD + 4 * ROW);
  assert.equal(boxLimit(short), "200px");
  // another controller in this browser has their own, here the default
  const other = resizeOverview(browser, { user: "7654321" });
  assert.equal(boxLimit(other), "");
  assert.equal(boxHeight(other), OVERVIEW_DEFAULT);
  // signed out: its own key
  dragHandle(resizeOverview(browser, { user: "" }), -84);
  assert.equal(browser.map.get(PLANS_HEIGHT_STORAGE_KEY), JSON.stringify({ overview: 300 }));
  // a short list dragged: kept at the minimum, never at a height under three rows
  const two = storage();
  dragHandle(resizeOverview(two, { plans: departing(2) }), -50);
  assert.deepEqual(savedHeights(two), { overview: MIN_PLANS_HEIGHT });
  assert.equal(boxHeight(resizeOverview(two)), MIN_PLANS_HEIGHT);
  // a click without a move keeps nothing
  const clicked = storage();
  const page = resizeOverview(clicked);
  onHandle(page, "pointerdown", { clientY: 600 });
  onHandle(page, "pointerup", { clientY: 600 });
  assert.equal(clicked.map.size, 0);
});

test("an unreadable saved height, or no storage, gives the default; a storage that refuses writes still resizes (vzdv-work#72 AC4)", () => {
  for (const value of ["not JSON", "[200]", "200", '{"overview":"tall"}', '{"overview":-5}', '{"overview":null}']) {
    const page = resizeOverview(storage({ [`${PLANS_HEIGHT_STORAGE_KEY}.${CONTROLLER}`]: value }));
    assert.equal(boxLimit(page), "", value);
    assert.equal(boxHeight(page), OVERVIEW_DEFAULT, value);
  }
  for (const browser of [null, Object.assign(storage(), { setItem: () => { throw new Error("QuotaExceededError"); } })]) {
    const page = resizeOverview(browser);
    dragHandle(page, -184);
    assert.equal(boxHeight(page), 200);
    onHandle(page, "dblclick");
    assert.equal(boxHeight(page), OVERVIEW_DEFAULT);
  }
});

test("through the 30 s poll the box keeps the chosen height, up to the whole list, without a jump (vzdv-work#72 AC5)", async () => {
  const browser = storage();
  const page = resizeOverview(browser);
  dragHandle(page, -184);
  const polls = [departing(5), departing(40), departing(29, 2), departing(30)];
  let next = 0;
  const env = environment(async () => response(snapshot(list(), { plans: polls[next++] })));
  const poller = startPolling(page, env);
  const heights = [];
  for (let i = 0; i < polls.length; i++) {
    await env.tick(POLL_INTERVAL);
    await settle();
    heights.push(boxHeight(page));
  }
  poller.stop();
  // five plans: the whole list; forty, and back to thirty: the chosen 200 each time
  assert.deepEqual(heights, [HEAD + 5 * ROW, 200, 200, 200]);
  assert.equal(boxLimit(page), "200px");
  assert.deepEqual(savedHeights(browser), { overview: 200 });
});

test("the switches and hide buttons change the rows: the box stays within the whole list, measured again (vzdv-work#72 AC9)", () => {
  const browser = storage();
  const page = resizeOverview(browser, { plans: [...departing(6), ...arriving(6)] });
  const whole = (rows) => HEAD + rows * ROW;
  press(page, "End");
  assert.equal(boxHeight(page), whole(12));
  // Arrival off: six rows; the box follows them and End is their height now
  sides(page).arr.change({ checked: false });
  assert.equal(boxHeight(page), whole(6));
  press(page, "End");
  assert.deepEqual(savedHeights(browser), { overview: whole(6) });
  // back on: the chosen height, the rest scroll
  sides(page).arr.change({ checked: true });
  assert.equal(boxHeight(page), whole(6));
  // hidden plans leave the list: the box follows; shown again, the chosen height holds
  dragHandle(page, 5000);
  assert.equal(boxHeight(page), whole(12));
  for (const key of ["AAL1", "AAL2", "SKW1"]) hidePlan(page, key);
  assert.equal(boxHeight(page), whole(9));
  page.querySelector("#ids-plans-hidden").change({ checked: true });
  assert.equal(boxHeight(page), whole(12));
});

test("a double click on the handle goes back to the default height and forgets this box's saved one (vzdv-work#72 AC6, AC11)", () => {
  const browser = storage();
  const overview = resizeOverview(browser);
  const airportPage = resizeAirport(browser, { count: 30 });
  // an airport's page shows the whole list by default, as before
  assert.equal(boxHeight(airportPage), WHOLE_30);
  dragHandle(overview, -184);
  dragHandle(airportPage, -300);
  assert.equal(boxHeight(airportPage), WHOLE_30 - 300);
  onHandle(overview, "dblclick");
  assert.equal(boxLimit(overview), "");
  assert.equal(boxHeight(overview), OVERVIEW_DEFAULT);
  assert.deepEqual(savedHeights(browser), { airport: WHOLE_30 - 300 });
  onHandle(airportPage, "dblclick");
  assert.equal(boxHeight(airportPage), WHOLE_30);
  assert.equal(browser.map.size, 0);
  // and after a reload, the defaults
  assert.equal(boxHeight(resizeOverview(browser)), OVERVIEW_DEFAULT);
});

test("with the keyboard, the arrow keys change the height in steps, Home is the minimum and End the whole list (vzdv-work#72 AC7)", () => {
  const browser = storage();
  const page = resizeOverview(browser);
  assert.equal(press(page, "ArrowDown"), true);
  assert.equal(boxHeight(page), OVERVIEW_DEFAULT + PLANS_HEIGHT_STEP);
  press(page, "ArrowUp");
  press(page, "ArrowUp");
  assert.equal(boxHeight(page), OVERVIEW_DEFAULT - PLANS_HEIGHT_STEP);
  assert.deepEqual(savedHeights(browser), { overview: OVERVIEW_DEFAULT - PLANS_HEIGHT_STEP });
  press(page, "Home");
  assert.equal(boxHeight(page), MIN_BOX);
  assert.equal(resizeHandle(page).getAttribute("aria-valuenow"), "0");
  press(page, "ArrowUp");
  assert.equal(boxHeight(page), MIN_BOX);
  press(page, "End");
  assert.equal(boxHeight(page), WHOLE_30);
  assert.equal(resizeHandle(page).getAttribute("aria-valuenow"), "100");
  press(page, "ArrowDown");
  assert.equal(boxHeight(page), WHOLE_30);
  // other keys are the browser's
  assert.equal(press(page, "Tab"), false);
  assert.equal(press(page, "Enter"), false);
  // the value a screen reader hears follows the list when the handle gets focus
  onHandle(page, "dblclick");
  onHandle(page, "focus");
  const percent = Math.round(((OVERVIEW_DEFAULT - MIN_BOX) / (WHOLE_30 - MIN_BOX)) * 100);
  assert.equal(resizeHandle(page).getAttribute("aria-valuenow"), String(percent));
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

// KDEN is pinned to the top of the table, whatever the sort (vzdv-work#51 AC8 to AC10).

// Six airports whose columns each sort differently, with KDEN's flight plans as given.
function pinList(den, changes = {}) {
  const row = (icao, values) => airport(icao, { is_split: false, ...values, metar_parts: [{ text: values.metar, conditions: null }] });
  return [
    row("KAPA", { ...counts(2, 1), dep_rwys: "35R", arr_rwys: "35L", dep_name: "NORTH", atis_info: "ATIS B 1453Z",
      conditions: "MVFR", wind: "350@12", altimeter: "30.12", metar: "KAPA 35012KT" }),
    row("KASE", { ...counts(0, 3), dep_rwys: "33", arr_rwys: "15", dep_name: "VMC", atis_info: "No ATIS",
      conditions: "IFR", wind: "160@04", altimeter: "29.80", metar: "KASE 16004KT" }),
    row("KBJC", { ...counts(1, 0), dep_rwys: "12L", arr_rwys: "12R", dep_name: "EAST VMC", atis_info: "ATIS K 1453Z",
      conditions: "VFR", wind: "090@08", altimeter: "30.20", metar: "KBJC 09008KT" }),
    row("KCOS", { ...counts(4, 0), dep_rwys: "17L", arr_rwys: "17R", dep_name: "SOUTH", atis_info: "ATIS X 1453Z",
      conditions: "LIFR", wind: "180@15", altimeter: "29.95", metar: "KCOS 18015KT" }),
    row("KDEN", { ...den, dep_rwys: "25", arr_rwys: "26", dep_name: "WEST", atis_info: "DEP D 1453Z",
      conditions: "VFR", wind: "270@10", altimeter: "30.01", metar: "KDEN 27010KT" }),
    { ...estimated("KGXY", { ...counts(0, 0), dep_rwys: "34", arr_rwys: "34", conditions: "VFR", wind: "340@06",
      altimeter: "30.05", metar_parts: [{ text: "KGXY 34006KT", conditions: null }] }) },
  ].map((data) => ({ ...data, ...changes[data.icao] }));
}

// The sorted overview with its heading row, sorted by clicks on its buttons, as setUpSort listens for them.
function pinPage({ traffic = false } = {}) {
  const page = sortedPage();
  page.appendChild(new Element({ id: "ids-airports-head" }));
  setUpFilters(page, storage({ [FILTER_STORAGE_KEY]: JSON.stringify({ traffic, set: "all" }) }));
  return page;
}
function clickSort(page, key) {
  const button = new Element({ "data-sort": key });
  button.dataset.sort = key;
  for (const callback of page.querySelector("#ids-airports-head").listeners.click) callback({ target: button });
}

// Run `callback` with ALWAYS_LISTED holding `airports`, then put it back as it was.
function withAlwaysListed(airports, callback) {
  const saved = [...ALWAYS_LISTED];
  ALWAYS_LISTED.splice(0, ALWAYS_LISTED.length, ...airports);
  try {
    return callback();
  } finally {
    ALWAYS_LISTED.splice(0, ALWAYS_LISTED.length, ...saved);
  }
}
// The order the table's sort gives without any pinned airport.
const unpinnedOrder = (page) => withAlwaysListed([], () => {
  sortAirports(page);
  return order(page);
});

// The NTML sidebar (vzdv-work#83): its button folds it and opens it again, kept for each controller.
function sidebarPage(user = "990001") {
  const page = new Element();
  const sidebar = page.appendChild(new Element({ id: "ids-ntml", "data-user": user }));
  sidebar.appendChild(new Element({ id: "ids-ntml-toggle", "aria-expanded": "true", title: "Fold the NTML sidebar" }));
  sidebar.appendChild(new Element({ id: "ids-ntml-content" }));
  return page;
}

const sidebarKey = (user = "990001") => (user ? `${SIDEBAR_STORAGE_KEY}.${user}` : SIDEBAR_STORAGE_KEY);

// open or folded, as every part of the sidebar shows it
function sidebarState(page) {
  const folded = page.querySelector("#ids-ntml").dataset.folded === "true";
  const toggle = page.querySelector("#ids-ntml-toggle");
  assert.equal(toggle.getAttribute("aria-expanded"), String(!folded));
  assert.equal(toggle.getAttribute("title"), folded ? "Open the NTML sidebar" : "Fold the NTML sidebar");
  assert.equal(page.querySelector("#ids-ntml-content").hidden, folded);
  return folded ? "folded" : "open";
}

test("the NTML sidebar is open at first, and its button folds it and opens it again, keeping the choice", () => {
  const browser = storage();
  const page = sidebarPage();
  setUpSidebar(page, browser);
  assert.equal(sidebarState(page), "open");
  assert.equal(browser.map.size, 0);
  bubble(page.querySelector("#ids-ntml-toggle"), "click");
  assert.equal(sidebarState(page), "folded");
  assert.deepEqual([...browser.map], [[sidebarKey(), "folded"]]);
  // the next visit starts folded
  const again = sidebarPage();
  setUpSidebar(again, browser);
  assert.equal(sidebarState(again), "folded");
  bubble(again.querySelector("#ids-ntml-toggle"), "click");
  assert.equal(sidebarState(again), "open");
  assert.equal(browser.map.size, 0);
});

test("the sidebar's choice is apart for each controller, and kept without one when nobody is signed in", () => {
  const browser = storage({ [sidebarKey("990002")]: "folded" });
  const mine = sidebarPage("990001");
  setUpSidebar(mine, browser);
  assert.equal(sidebarState(mine), "open");
  const theirs = sidebarPage("990002");
  setUpSidebar(theirs, browser);
  assert.equal(sidebarState(theirs), "folded");
  const anonymous = sidebarPage("");
  setUpSidebar(anonymous, browser);
  assert.equal(sidebarState(anonymous), "open");
  bubble(anonymous.querySelector("#ids-ntml-toggle"), "click");
  assert.equal(browser.map.get(sidebarKey("")), "folded");
  assert.equal(browser.map.get(sidebarKey("990002")), "folded");
  assert.equal(browser.map.has(sidebarKey("990001")), false);
});

test("an unknown saved value, or no storage, leaves the sidebar open, and its button still works", () => {
  const page = sidebarPage();
  setUpSidebar(page, storage({ [sidebarKey()]: "sideways" }));
  assert.equal(sidebarState(page), "open");
  const blocked = {
    getItem() { throw new Error("blocked"); },
    setItem() { throw new Error("blocked"); },
    removeItem() { throw new Error("blocked"); },
  };
  for (const browser of [null, blocked]) {
    const page = sidebarPage();
    setUpSidebar(page, browser);
    assert.equal(sidebarState(page), "open");
    bubble(page.querySelector("#ids-ntml-toggle"), "click");
    assert.equal(sidebarState(page), "folded");
    bubble(page.querySelector("#ids-ntml-toggle"), "click");
    assert.equal(sidebarState(page), "open");
  }
  // with the feed off there is no sidebar, and nothing to set up
  setUpSidebar(new Element(), storage());
});

test("KDEN is the first row under every column's sort, both ways, with the switch on and off (vzdv-work#51 AC8)", () => {
  let pinnedUp = 0;
  for (const [name, den] of [["busy", counts(9, 9)], ["quiet", counts(0, 0)]]) {
    for (const traffic of [true, false]) {
      for (const key of SORT_KEYS) {
        for (const clicks of [1, 2]) {
          const label = `KDEN ${name}, switch ${traffic ? "on" : "off"}, ${key} clicked ${clicks}x`;
          const page = pinPage({ traffic });
          applySnapshot(page, snapshot(pinList(den)));
          setUpSort(page);
          for (let click = 0; click < clicks; click++) clickSort(page, key);
          assert.equal(page.querySelector("#ids-airports-table").dataset.sortKey, key, label);
          // the others keep exactly the column's order, below KDEN
          const unpinned = unpinnedOrder(page);
          if (unpinned[0] !== "KDEN") pinnedUp++;
          sortAirports(page);
          assert.deepEqual(order(page), ["KDEN", ...unpinned.filter((icao) => icao !== "KDEN")], label);
          assert.equal(shown(page)[0], "KDEN", label);
          assert.equal(page.querySelector("#ids-airports-rows").children[0].hidden, false, label);
        }
      }
    }
  }
  // most of these sorts put KDEN elsewhere without the pin
  assert.ok(pinnedUp >= 60, `the pin moved KDEN up in only ${pinnedUp} of 96 sorts`);

  // KDEN with the most flight plans, Total lowest first: still first
  const most = pinPage();
  applySnapshot(most, snapshot(pinList(counts(9, 9))));
  setUpSort(most);
  clickSort(most, "total");
  assert.equal(most.querySelector("#ids-airports-table").dataset.sortDir, "asc");
  assert.deepEqual(order(most), ["KDEN", "KGXY", "KBJC", "KAPA", "KASE", "KCOS"]);
  assert.deepEqual(ariaSort(most), { total: "ascending" });
  // KDEN with none, Total highest first (the default), switch on: still first, and listed
  const none = pinPage({ traffic: true });
  applySnapshot(none, snapshot(pinList(counts(0, 0))));
  setUpSort(none);
  assert.deepEqual(order(none), ["KDEN", "KCOS", "KAPA", "KASE", "KBJC", "KGXY"]);
  assert.deepEqual(shown(none), ["KDEN", "KCOS", "KAPA", "KASE", "KBJC"]);
  // the airport's code, A to Z and Z to A
  clickSort(none, "icao");
  assert.deepEqual(order(none), ["KDEN", "KAPA", "KASE", "KBJC", "KCOS", "KGXY"]);
  clickSort(none, "icao");
  assert.deepEqual(order(none), ["KDEN", "KGXY", "KCOS", "KBJC", "KASE", "KAPA"]);

  // a table without a sort still puts KDEN first and keeps the others' order
  const unsorted = filterPage();
  applySnapshot(unsorted, snapshot([airport("KAPA"), airport("KCOS"), airport("KDEN"), airport("KASE")]));
  assert.deepEqual(order(unsorted), ["KDEN", "KAPA", "KCOS", "KASE"]);
});

test("KDEN stays first when the column it is sorted by, or another, is hidden, and after a refresh (vzdv-work#51 AC8)", () => {
  const page = columnsPage();
  const table = page.querySelector("#ids-airports-table");
  table.dataset = { sortKey: "total", sortDir: "desc" };
  setUpFilters(page, storage({ [FILTER_STORAGE_KEY]: JSON.stringify({ traffic: false, set: "all" }) }));
  setUpColumns(page, storage());
  applySnapshot(page, snapshot(pinList(counts(0, 0))));
  chooseSort(page, "wind");
  const byWind = ["KDEN", ...unpinnedOrder(page).filter((icao) => icao !== "KDEN")];
  sortAirports(page);
  assert.deepEqual(order(page), byWind);
  assert.deepEqual(byWind, ["KDEN", "KBJC", "KASE", "KCOS", "KGXY", "KAPA"]);

  // the sorted column hidden, then another one too
  toggle(page, "wind", false);
  assert.deepEqual(hiddenColumns(page), ["wind"]);
  assert.deepEqual(order(page), byWind);
  toggle(page, "altimeter", false);
  assert.deepEqual(hiddenColumns(page), ["altimeter", "wind"]);
  assert.deepEqual(order(page), byWind);
  assert.equal(table.dataset.sortKey, "wind");

  // a refresh: the hidden column's new values reorder the others, KDEN stays first
  applySnapshot(page, snapshot(pinList(counts(0, 0), { KAPA: { wind: "010@03" }, KBJC: { wind: "300@20" } })));
  const unpinned = unpinnedOrder(page);
  sortAirports(page);
  assert.deepEqual(unpinned, ["KAPA", "KASE", "KCOS", "KDEN", "KBJC", "KGXY"]);
  assert.deepEqual(order(page), ["KDEN", "KAPA", "KASE", "KCOS", "KBJC", "KGXY"]);
  assert.deepEqual(hiddenColumns(page), ["altimeter", "wind"]);

  // and with a hidden column that isn't the sorted one
  chooseSort(page, "total");
  assert.deepEqual(order(page), ["KDEN", "KCOS", "KAPA", "KASE", "KBJC", "KGXY"]);
});

test("KDEN stays the same first row, never moved, through refreshes and sort changes while others reorder (vzdv-work#51 AC9)", async () => {
  const page = pinPage();
  applySnapshot(page, snapshot(pinList(counts(0, 0))));
  setUpSort(page);
  const body = page.querySelector("#ids-airports-rows");
  const den = body.children[0];
  assert.equal(den.dataset.key, "KDEN");

  // count every move and removal of each row from now on
  const moves = new Map();
  const append = body.appendChild.bind(body);
  body.appendChild = (child) => {
    moves.set(child.dataset.key, (moves.get(child.dataset.key) ?? 0) + 1);
    return append(child);
  };
  let removed = 0;
  const remove = den.remove.bind(den);
  den.remove = () => {
    removed++;
    return remove();
  };

  let next = null;
  const env = environment(async () => response(next));
  const poller = startPolling(page, env);
  const poll = async (data) => {
    next = data;
    await env.tick(POLL_INTERVAL);
    await settle();
  };
  let reorders = 0;
  for (const [label, step] of [
    ["poll: APA has the most", () => poll(snapshot(pinList(counts(0, 0), { KAPA: counts(5, 5) })))],
    ["poll: GXY has some, COS none", () => poll(snapshot(pinList(counts(0, 0), { KAPA: counts(5, 5), KGXY: counts(7, 0), KCOS: counts(0, 0) })))],
    ["sort: Airport A to Z", () => clickSort(page, "icao")],
    ["sort: Airport Z to A", () => clickSort(page, "icao")],
    ["poll: KDEN has the most", () => poll(snapshot(pinList(counts(9, 9))))],
    ["sort: Arrivals", () => clickSort(page, "arrivals")],
    ["sort: Total", () => clickSort(page, "total")],
    ["sort: Total lowest first", () => clickSort(page, "total")],
    ["poll: counts change again", () => poll(snapshot(pinList(counts(9, 9), { KBJC: counts(0, 6), KASE: counts(0, 0) })))],
    ["poll: unchanged", () => poll(snapshot(pinList(counts(9, 9), { KBJC: counts(0, 6), KASE: counts(0, 0) })))],
    ["sort: Wind", () => clickSort(page, "wind")],
  ]) {
    const before = order(page);
    await step();
    assert.equal(body.children[0], den, label);
    assert.equal(den.hidden, false, label);
    assert.equal(moves.get("KDEN") ?? 0, 0, label);
    assert.equal(removed, 0, label);
    if (order(page).join() !== before.join()) reorders++;
  }
  poller.stop();
  // the other rows did reorder, by moves of theirs
  assert.ok(reorders >= 8, `only ${reorders} steps reordered the rows`);
  assert.ok([...moves.keys()].length >= 4);
  assert.equal(body.children.length, 6);
});

test("airports always listed sit at the top in that list's order, under every sort (vzdv-work#51 AC10)", () => {
  for (const pins of [["KDEN", "KCOS"], ["KCOS", "KDEN"]]) {
    withAlwaysListed(pins, () => {
      for (const key of SORT_KEYS) {
        for (const clicks of [1, 2]) {
          const label = `${pins.join(", ")}: ${key} clicked ${clicks}x`;
          const page = pinPage();
          applySnapshot(page, snapshot(pinList(counts(0, 0))));
          setUpSort(page);
          for (let click = 0; click < clicks; click++) clickSort(page, key);
          const unpinned = unpinnedOrder(page);
          sortAirports(page);
          assert.deepEqual(order(page), [...pins, ...unpinned.filter((icao) => !pins.includes(icao))], label);
        }
      }
      // and in a table without a sort, the others keep their order
      const unsorted = filterPage();
      applySnapshot(unsorted, snapshot([airport("KAPA"), airport("KCOS"), airport("KASE"), airport("KDEN")]));
      assert.deepEqual(order(unsorted), [...pins, "KAPA", "KASE"]);
    });
  }
  // the module's list is as it was
  assert.deepEqual(ALWAYS_LISTED, ["KDEN"]);
});

test("the Columns menu and the Departure and Arrival switches leave each other alone (vzdv-work#50)", () => {
  const page = addSides(addPlans(columnsPage()));
  setUpFilters(page, storage({ [FILTER_STORAGE_KEY]: JSON.stringify({ traffic: false, set: "all" }) }));
  setUpPlanSides(page, storage());
  applySnapshot(page, snapshot(list(), { plans: SIDE_PLANS }));
  setUpColumns(page, storage());
  toggle(page, "wind", false);
  toggle(page, "raw_metar", false);
  assert.deepEqual(hiddenColumns(page), ["raw_metar", "wind"]);
  assert.deepEqual(shownPlans(page), ["AAL1", "N123", "UAL3"]);
  sides(page).arr.change({ checked: true });
  assert.deepEqual(shownPlans(page), ["AAL1", "SWA2", "N123", "UAL3"]);
  assert.deepEqual(hiddenColumns(page), ["raw_metar", "wind"]);
  sides(page).dep.change({ checked: false });
  toggle(page, "wind", true);
  assert.deepEqual(hiddenColumns(page), ["raw_metar"]);
  assert.deepEqual(shownPlans(page), ["AAL1", "SWA2", "N123"]);
});

// The flight-plan card (vzdv-work#71): a click on a callsign (or Enter on it, which a button turns into a
// click) opens a dialog with the rest of that flight plan.

// A <dialog>; close() is also what Escape does.
class Dialog extends Element {
  constructor(attributes) {
    super(attributes);
    this.open = false;
  }

  showModal() {
    assert.equal(this.open, false, "an open dialog can't be opened again");
    this.open = true;
  }

  close() {
    if (!this.open) return;
    this.open = false;
    for (const callback of this.listeners?.close ?? []) callback({ target: this });
  }
}

const CARD_FIELDS = ["callsign", "status", "flight_rules", "aircraft_type", "equipment_suffix", "equipment_codes",
  "departure", "arrival", "alternate", "altitude", "cruise_tas", "departure_time", "enroute_time", "fuel_time",
  "route", "remarks", "aid", "beacon_code"];

// The card and the page's own flight plans, as the page has them before its first refresh.
function addCard(page, plans) {
  const data = new Element({ id: "ids-plans-data" });
  data.textContent = JSON.stringify(plans);
  page.appendChild(data);
  const dialog = new Dialog({ id: "ids-plan-card" });
  for (const name of [...CARD_FIELDS, "gone"]) dialog.appendChild(new Element({ "data-field": name }));
  field(dialog, "gone").hidden = true;
  dialog.appendChild(new Element({ "data-card-close": "" }));
  page.appendChild(dialog);
  setUpPlanCard(page);
  return dialog;
}

const card = (dialog) => Object.fromEntries(CARD_FIELDS.map((name) => [name, field(dialog, name).textContent]));
const clickCallsign = (page, key) => bubble(field(planRow(page, key), "callsign"), "click");

// UAL1 with all of its flight plan filed; its altitude as the table writes it, in hundreds of feet.
const FILED = {
  ...listed("UAL1", "KDEN", "KSFO", ["KDEN"], "TOMSN6 TOMSN/N0453F350 J10 OBH"),
  altitude: "350",
  eobt: "1830Z",
  details: {
    flight_rules: "IFR", aircraft_type: "B738", equipment_suffix: "L", equipment_codes: "M-SDE2E3FGHIRWXY/LB1",
    alternate: "KOAK", cruise_tas: "453", departure_time: "1830", enroute_time: "0215",
    fuel_time: "0400", remarks: "PBN/A1B1C1D1L1O1S1 DOF/261219 RMK/TCAS /V/", beacon_code: "4521",
  },
};
const FILED_CARD = {
  callsign: "UAL1", status: "Connected pilot", flight_rules: "IFR", aircraft_type: "B738", equipment_suffix: "L",
  equipment_codes: "M-SDE2E3FGHIRWXY/LB1", departure: "KDEN", arrival: "KSFO", alternate: "KOAK", altitude: "350",
  cruise_tas: "453", departure_time: "1830", enroute_time: "0215", fuel_time: "0400",
  route: "TOMSN6 TOMSN/N0453F350 J10 OBH", remarks: "PBN/A1B1C1D1L1O1S1 DOF/261219 RMK/TCAS /V/",
  aid: "UAL1", beacon_code: "4521",
};
const CARD_PLANS = [...SIDE_PLANS, FILED];

// The overview as it loads: its rows and its own data, before the first refresh.
function cardOverview() {
  const page = hidingOverview(storage());
  applySnapshot(page, snapshot(list(), { plans: CARD_PLANS }));
  return { page, dialog: addCard(page, CARD_PLANS) };
}

test("a callsign opens a card with all of its flight plan, from the page's own data before a refresh (vzdv-work#71 AC1, AC2, AC4)", () => {
  const { page, dialog } = cardOverview();
  assert.equal(dialog.open, false);
  clickCallsign(page, "UAL1");
  assert.equal(dialog.open, true);
  // the route as filed, its speed and level group too
  assert.deepEqual(card(dialog), FILED_CARD);
  assert.equal(field(dialog, "gone").hidden, true);
  // a click inside it leaves it open
  bubble(field(dialog, "route"), "click");
  assert.equal(dialog.open, true);
});

test("Escape, a click outside the card and its close button close it, and the callsign has the focus again (vzdv-work#71 AC5)", () => {
  const { page, dialog } = cardOverview();
  const callsign = field(planRow(page, "UAL1"), "callsign");
  const close = dialog.children.find((child) => child.matches("[data-card-close]"));
  for (const closeIt of [() => dialog.close(), () => bubble(dialog, "click"), () => bubble(close, "click")]) {
    DOCUMENT.activeElement = null;
    clickCallsign(page, "UAL1");
    assert.equal(dialog.open, true);
    closeIt();
    assert.equal(dialog.open, false);
    assert.equal(DOCUMENT.activeElement, callsign);
  }
  // another callsign: its own plan, and the focus back on it
  clickCallsign(page, "AAL1");
  assert.equal(card(dialog).callsign, "AAL1");
  dialog.close();
  assert.equal(DOCUMENT.activeElement, field(planRow(page, "AAL1"), "callsign"));
});

test("a field the plan has no value for shows a dash, and a prefile says so (vzdv-work#71 AC2, AC10)", () => {
  const page = hidingOverview(storage());
  const prefile = { ...listed("N123", "KGXY", "KGXY", ["KGXY"], "", ""), prefile: true };
  const plans = [prefile, { ...FILED, details: { ...FILED.details, alternate: "", remarks: "" } }];
  applySnapshot(page, snapshot(list(), { plans }));
  const dialog = addCard(page, plans);
  clickCallsign(page, "N123");
  const dashes = Object.fromEntries(CARD_FIELDS.map((name) => [name, "—"]));
  assert.deepEqual(card(dialog), { ...dashes, callsign: "N123", aid: "N123", status: "Prefile", departure: "KGXY", arrival: "KGXY" });
  dialog.close();
  // reopened on another plan, nothing of the first is left
  clickCallsign(page, "UAL1");
  assert.deepEqual(card(dialog), { ...FILED_CARD, alternate: "—", remarks: "—" });
});

test("while the card is open, a poll updates it in place, and a plan gone from the feed keeps its data and says so (vzdv-work#71 AC6, AC10)", () => {
  const { page, dialog } = cardOverview();
  clickCallsign(page, "UAL1");
  // the same data: nothing written, nothing moved
  const writes = textWrites(dialog);
  applySnapshot(page, snapshot(list(), { plans: CARD_PLANS }));
  assert.equal(textWrites(dialog), writes);
  // amended: the card follows, still open
  const amended = { ...FILED, route: "PLAIN1 PLAIN J60 OBH", altitude: "370" };
  applySnapshot(page, snapshot(list(), { plans: [...SIDE_PLANS, amended] }));
  assert.equal(dialog.open, true);
  assert.deepEqual(card(dialog), { ...FILED_CARD, altitude: "370", route: "PLAIN1 PLAIN J60 OBH" });
  assert.equal(field(dialog, "gone").hidden, true);
  // gone from the feed: the last data stays, and the card says so until it is closed
  applySnapshot(page, snapshot(list(), { plans: SIDE_PLANS }));
  assert.equal(dialog.open, true);
  assert.equal(field(dialog, "gone").hidden, false);
  assert.deepEqual(card(dialog), { ...FILED_CARD, altitude: "370", route: "PLAIN1 PLAIN J60 OBH" });
  // the feed can't be read: nothing changes
  applySnapshot(page, snapshot(list(), { plans: null }));
  assert.equal(field(dialog, "gone").hidden, false);
  // back in the feed
  applySnapshot(page, snapshot(list(), { plans: CARD_PLANS }));
  assert.equal(field(dialog, "gone").hidden, true);
  assert.deepEqual(card(dialog), FILED_CARD);
  dialog.close();
  // closed, a refresh leaves it closed, and the next card has the refresh's data
  applySnapshot(page, snapshot(list(), { plans: [...SIDE_PLANS, amended] }));
  assert.equal(dialog.open, false);
  clickCallsign(page, "UAL1");
  assert.equal(card(dialog).altitude, "370");
});

test("a poll reorders the rows by EOBT only when their data change, and an open card stays open on its plan (vzdv-work#84 AC6)", async () => {
  const { page, dialog } = cardOverview();
  const body = page.querySelector("#ids-plans-rows");
  const rows = new Map(body.children.map((row) => [row.dataset.key, row]));
  clickCallsign(page, "UAL3");
  assert.equal(dialog.open, true);
  // the next poll: UAL3's EOBT is now the earliest and AAL1's the latest
  const next = snapshot(list(), {
    plans: [
      { ...SIDE_PLANS[3], eobt: "1400Z", details: { ...NO_DETAILS, departure_time: "1400" } },
      SIDE_PLANS[1], SIDE_PLANS[2], FILED,
      { ...SIDE_PLANS[0], eobt: "1900Z", details: { ...NO_DETAILS, departure_time: "1900" } },
    ],
  });
  const env = environment(async () => response(next));
  const poller = startPolling(page, env);
  await env.tick(POLL_INTERVAL);
  await settle();
  // the same rows in the new order, each with its EOBT
  assert.deepEqual(body.children.map((row) => row.dataset.key), ["UAL3", "SWA2", "N123", "UAL1", "AAL1"]);
  assert.ok(body.children.every((row) => rows.get(row.dataset.key) === row));
  assert.deepEqual(body.children.map((row) => field(row, "eobt").textContent), ["1400Z", "1510Z", "1520Z", "1830Z", "1900Z"]);
  // the card is still open, on UAL3, with its new data
  assert.equal(dialog.open, true);
  assert.equal(card(dialog).callsign, "UAL3");
  assert.equal(card(dialog).departure_time, "1400");
  assert.equal(field(dialog, "gone").hidden, true);
  // the next poll, with the same data: no row moves
  const appends = body.appends;
  await env.tick(POLL_INTERVAL);
  await settle();
  poller.stop();
  assert.equal(body.appends, appends);
  assert.deepEqual(body.children.map((row) => row.dataset.key), ["UAL3", "SWA2", "N123", "UAL1", "AAL1"]);
  assert.equal(dialog.open, true);
  // closed, the focus is back on its callsign, in the row's new place
  DOCUMENT.activeElement = null;
  dialog.close();
  assert.equal(DOCUMENT.activeElement, field(body.children[0], "callsign"));
  // a plan without its EOBT, or with one that isn't text, is refused
  assert.throws(() => applySnapshot(page, snapshot(list(), { plans: [{ ...FILED, eobt: undefined }] })), /Invalid IDS row/);
  assert.throws(() => applySnapshot(page, snapshot(list(), { plans: [{ ...FILED, eobt: 1830 }] })), /Invalid IDS row/);
});

test("the hide button hides the plan and does not open the card (vzdv-work#71 AC7)", () => {
  const { page, dialog } = cardOverview();
  hidePlan(page, "UAL1");
  assert.equal(dialog.open, false);
  assert.equal(planRow(page, "UAL1").hidden, true);
});

test("the card shows the feed's text as text, never as markup, and rejects details that aren't text (vzdv-work#71 AC9)", () => {
  const page = hidingOverview(storage());
  const marked = { ...FILED, details: { ...FILED.details, remarks: "<img src=x onerror=alert(1)> /V/" } };
  applySnapshot(page, snapshot(list(), { plans: [marked] }));
  const dialog = addCard(page, [marked]);
  clickCallsign(page, "UAL1");
  const remarks = field(dialog, "remarks");
  assert.equal(remarks.textContent, "<img src=x onerror=alert(1)> /V/");
  assert.equal(remarks.children.length, 0);
  // a refresh whose plan has no details, or details that aren't all text, is not shown
  for (const details of [undefined, null, { ...NO_DETAILS, remarks: 7 }]) {
    assert.throws(() => applySnapshot(page, snapshot(list(), { plans: [{ ...marked, details }] })), /Invalid IDS row/);
  }
  assert.throws(() => applySnapshot(page, snapshot(list(), { plans: [{ ...marked, prefile: "no" }] })), /Invalid IDS row/);
});

test("on an airport's page, a callsign in its table opens the same card (vzdv-work#71 AC1)", () => {
  const page = fixture("airport");
  addSection(page, "plans", [...AIRPORT_PLAN_FIELDS, ...HIDE_FIELDS]);
  page.appendChild(new Element({ id: "ids-plans-unknown" }));
  addHiding(page);
  setUpPlanSides(page, storage({ [SIDES_STORAGE_KEY]: JSON.stringify({ dep: true, arr: true }) }));
  setUpHiddenPlans(page, storage(), () => T0);
  const at = { ...planAt("UAL1", "KDEN", "KSFO", true, false, FILED.route, "350", "1830Z"), details: FILED.details };
  applySnapshot(page, detailSnapshot({ ...counts(1, 0), plans: [at] }));
  const dialog = addCard(page, [at]);
  clickCallsign(page, "UAL1");
  assert.equal(dialog.open, true);
  assert.deepEqual(card(dialog), FILED_CARD);
  // and a refresh of the page updates it
  applySnapshot(page, detailSnapshot({ ...counts(1, 0), plans: [{ ...at, details: { ...FILED.details, fuel_time: "0330" } }] }));
  assert.equal(card(dialog).fuel_time, "0330");
});

// ---- vzdv-work#76: the overview's five panels ----------------------------------------------------------------

const PANEL_NAMES = ["kden", "airports", "plans", "charts", "weather"];

// The overview as vzdv-work#76 groups it: KDEN's tables (the panel is #ids-kden itself), the airport table with its
// filters, the flight plans, and the Charts and Weather lookups, each in a panel named by `data-panel`; the status and
// the stale-data warning in none. The script finds each node by its id, wherever its panel is.
function panelsPage() {
  const page = addPlans(gatesFixture(filterPage()));
  const into = (panel, ids) => {
    for (const id of ids) panel.appendChild(page.querySelector(`#${id}`));
    page.appendChild(panel);
    return panel;
  };
  const panel = (name) => new Element({ "data-panel": name });
  const kden = page.querySelector("#ids-kden");
  kden.setAttribute("data-panel", "kden");
  const tables = (side) => ["rows", "template", "table", "empty"].map((part) => `ids-${side}-${part}`);
  into(kden, [...GATE_IDS.slice(1), ...tables("dep"), ...tables("arr")]);
  into(panel("airports"), ["ids-filters", "ids-filter-traffic", "ids-filter-set", ...tables("airports"), "ids-filter-empty"]);
  into(panel("plans"), ["ids-plans", "ids-plans-count", "ids-plans-unknown", ...tables("plans")]);
  // the lookups, which htmx fills, not the poll: each with an earlier lookup's result
  for (const [name, result] of [["charts", "KDEN: DEN SIX"], ["weather", "KDEN 211953Z 18005KT 10SM CLR"]]) {
    page.appendChild(new Element({ id: `ids-${name}-form` }));
    page.appendChild(new Element({ id: `ids-${name}-result` }));
    page.querySelector(`#ids-${name}-result`).textContent = result;
    into(panel(name), [`ids-${name}-form`, `ids-${name}-result`]);
  }
  setUpFilters(page, storage({ [FILTER_STORAGE_KEY]: JSON.stringify({ traffic: false, set: "all" }) }));
  return page;
}

const panelOf = (page, name) => page.querySelectorAll(`[data-panel="${name}"]`)[0];
// every node under an element, in document order
const descendants = (element) => element.children.flatMap((child) => [child, ...descendants(child)]);

// the server's first data, then a poll's: the same airports, corridors, gates and plans, with other values
const FIRST = () => snapshot(list(), { kden_gates: gates(), plans: PLANS });
const POLLED = () => snapshot(list({ KDEN: { wind: "350@12", dep_rwys: "34L", arr_rwys: "35R" } }), {
  updated_at: "2026-09-05T12:00:30Z",
  kden_gates: gates({
    dep_name: "NORTH CALM", arr_name: "NORTH CALM",
    dep_rows: gates().dep_rows.map((row) => ({ ...row, rwy: "34L" })),
    arr_rows: gates().arr_rows.map((row) => ({ ...row, rwy: "35R" })),
  }),
  plans: PLANS.map((plan) => ({ ...plan, altitude: "390" })),
});

// One poll of the page with `data`, through the script's own polling.
async function pollOnce(page, data) {
  const env = environment(async () => response(data));
  const polling = startPolling(page, env);
  await env.tick(POLL_INTERVAL);
  polling.stop();
}

// a panel's place, its nodes and their text, to compare across a poll
function panelState(page, name) {
  const panel = panelOf(page, name);
  return { panel, at: page.children.indexOf(panel), nodes: descendants(panel), text: panel.textContent, writes: textWrites(panel) };
}

test("the overview's five panels are named once each; the script finds their nodes in them (vzdv-work#76 AC2)", () => {
  const page = panelsPage();
  for (const name of PANEL_NAMES) assert.equal(page.querySelectorAll(`[data-panel="${name}"]`).length, 1, name);
  assert.equal(page.querySelectorAll("[data-panel]").length, PANEL_NAMES.length);
  // the status, the clock's time and the stale-data warning are in no panel
  for (const id of ["ids-status", "ids-updated", "ids-warning"]) {
    assert.equal(page.querySelector(`#${id}`).closest("[data-panel]"), null, id);
  }
  applySnapshot(page, FIRST());
  assert.equal(page.querySelector("#ids-kden-dep-name").closest("[data-panel]"), panelOf(page, "kden"));
  assert.equal(page.querySelector("#ids-airports-rows").closest("[data-panel]"), panelOf(page, "airports"));
  assert.equal(page.querySelector("#ids-plans-rows").closest("[data-panel]"), panelOf(page, "plans"));
});

test("a poll updates the KDEN panel in place: the same nodes, its flows and runways changed (vzdv-work#76 AC5)", async () => {
  const page = panelsPage();
  applySnapshot(page, FIRST());
  const before = panelState(page, "kden");
  assert.equal(page.querySelector("#ids-kden-dep-name").textContent, "SOUTH CALM");
  assert.deepEqual(tableText(page, "dep").map((row) => row[2]), ["8", "17L", "17L", "25"]);
  await pollOnce(page, POLLED());
  const after = panelState(page, "kden");
  assert.equal(after.panel, before.panel);
  assert.equal(after.at, before.at);
  assert.equal(after.nodes.length, before.nodes.length);
  after.nodes.forEach((node, i) => assert.equal(node, before.nodes[i], `node ${i}`));
  assert.equal(page.querySelector("#ids-kden-dep-name").textContent, "NORTH CALM");
  assert.equal(page.querySelector("#ids-kden-arr-name").textContent, "NORTH CALM");
  assert.deepEqual(tableText(page, "dep").map((row) => row[2]), ["34L", "34L", "34L", "34L"]);
  assert.deepEqual(tableText(page, "arr").map((row) => row[2]), ["35R", "35R", "35R"]);
  assert.notEqual(after.text, before.text);
});

test("a poll updates the airports panel in place: the same rows and filters, their values changed (vzdv-work#76 AC5)", async () => {
  const page = panelsPage();
  applySnapshot(page, FIRST());
  const before = panelState(page, "airports");
  const kden = rowOf(page, "KDEN");
  assert.deepEqual([field(kden, "wind").textContent, field(kden, "dep_rwys").textContent], ["270@10", "25"]);
  await pollOnce(page, POLLED());
  const after = panelState(page, "airports");
  assert.equal(after.panel, before.panel);
  assert.equal(after.at, before.at);
  assert.equal(after.nodes.length, before.nodes.length);
  after.nodes.forEach((node, i) => assert.equal(node, before.nodes[i], `node ${i}`));
  assert.equal(rowOf(page, "KDEN"), kden);
  assert.deepEqual([field(kden, "wind").textContent, field(kden, "dep_rwys").textContent, field(kden, "arr_rwys").textContent],
    ["350@12", "34L", "35R"]);
  assert.deepEqual(shown(page), EVERY_AIRPORT);
  assert.equal(page.querySelector("#ids-updated").textContent, "12:00:30Z");
});

test("a poll updates the flight plans panel in place: the same plans, their values changed (vzdv-work#76 AC5)", async () => {
  const page = panelsPage();
  applySnapshot(page, FIRST());
  const before = panelState(page, "plans");
  const rows = [...page.querySelector("#ids-plans-rows").children];
  assert.deepEqual(rows.map((row) => field(row, "altitude").textContent), ["350", "350", "350"]);
  await pollOnce(page, POLLED());
  const after = panelState(page, "plans");
  assert.equal(after.panel, before.panel);
  assert.equal(after.at, before.at);
  assert.equal(after.nodes.length, before.nodes.length);
  after.nodes.forEach((node, i) => assert.equal(node, before.nodes[i], `node ${i}`));
  assert.deepEqual(page.querySelector("#ids-plans-rows").children, rows);
  assert.deepEqual(rows.map((row) => field(row, "altitude").textContent), ["390", "390", "390"]);
  assert.equal(page.querySelector("#ids-plans-count").textContent, "3");
});

test("a poll leaves the Charts and Weather panels, which it does not feed, as they were (vzdv-work#76 AC5)", async () => {
  const page = panelsPage();
  applySnapshot(page, FIRST());
  const before = Object.fromEntries(["charts", "weather"].map((name) => [name, panelState(page, name)]));
  await pollOnce(page, POLLED());
  for (const name of ["charts", "weather"]) {
    const after = panelState(page, name);
    assert.equal(after.panel, before[name].panel, name);
    assert.equal(after.at, before[name].at, name);
    assert.deepEqual(after.nodes, before[name].nodes, name);
    after.nodes.forEach((node, i) => assert.equal(node, before[name].nodes[i], `${name} node ${i}`));
    assert.equal(after.text, before[name].text, name);
    assert.equal(after.writes, before[name].writes, name);
  }
  assert.equal(page.querySelector("#ids-charts-result").textContent, "KDEN: DEN SIX");
  assert.equal(page.querySelector("#ids-weather-result").textContent, "KDEN 211953Z 18005KT 10SM CLR");
  // the panels keep their order in the page
  assert.deepEqual(page.children.filter((child) => child.attributes["data-panel"]).map((child) => child.attributes["data-panel"]),
    PANEL_NAMES);
});

// ---- airport widgets on the overview (vzdv-work#106; the decision record's Decision 4, option A) ----

// A widget's own parts (the page's #ids-widget-template, made by static/ids_layout.js): `data-field`s, its lists
// `data-rows`, their rows' templates `data-row`.
const WIDGET_FIELDS = ["link", "plain", "conditions", "wind", "altimeter", "departures", "arrivals", "charts", "state", "body",
  "dep_rwys", "dep_source", "dep_name", "arr_rwys", "arr_source", "arr_name", "issue", "suggestion", "suggested_flow",
  "metar", "gates", "dep_table", "arr_part", "arr_variant", "arr_table", "atis_empty", "plans_empty"];
const WIDGET_ROWS = { dep: SECTION_FIELDS.dep, arr: SECTION_FIELDS.arr, atis: SECTION_FIELDS.atis, plans: AIRPORT_PLAN_FIELDS };

function addWidgetPanel(page, icao, { gone = false } = {}) {
  const widget = new Element({ "data-widget": icao, "data-panel": `airport:${icao}` });
  widget.dataset = { widget: icao, panel: `airport:${icao}`, state: gone ? "gone" : "loading", ...(gone ? { gone: "true" } : {}) };
  for (const name of WIDGET_FIELDS) widget.appendChild(new Element({ "data-field": name }));
  field(widget, "body").hidden = true;
  for (const [section, fields] of Object.entries(WIDGET_ROWS)) {
    widget.appendChild(new Element({ "data-rows": section }));
    const template = new Element({ "data-row": section });
    const prototype = new Element();
    for (const name of fields) prototype.appendChild(new Element({ "data-field": name }));
    template.content = templateContent(prototype);
    widget.appendChild(template);
  }
  page.appendChild(widget);
  return widget;
}

// an airport's details as `/ids/data?airports=` gives them: its page's detail without its flight plans
function widgetDetail(icao, changes = {}) {
  return {
    ...airport(icao, { is_split: false }), suggestion: "D NORTH / A NORTH", suggestion_differs: false,
    dep_rows: [], arr_rows: [], atis: [], ...changes,
  };
}

const widgetRows = (widget, section) => widget.querySelectorAll(`[data-rows="${section}"]`)[0].children;
const widgetPlans = (widget) => widgetRows(widget, "plans").filter((row) => !row.hidden).map((row) => row.dataset.key);

// KASE and KEGE have flight plans; AAL1 flies between them
const WIDGET_PLANS = [
  listed("AAL1", "KASE", "KEGE", ["KASE", "KEGE"]),
  listed("SKW2", "KDEN", "KASE", ["KDEN", "KASE"]),
  listed("UAL3", "KEGE", "KORD", ["KEGE"]),
  listed("SWA4", "KDEN", "KCOS", ["KDEN", "KCOS"]),
];

function widgetSnapshot(airports, changes = {}) {
  return snapshot(list(), { plans: WIDGET_PLANS, airports, ...changes });
}

test("two widgets update in place from one answer, each with its own airport's data (vzdv-work#106 AC2)", () => {
  const page = plansPage();
  const kase = addWidgetPanel(page, "KASE");
  const kege = addWidgetPanel(page, "KEGE");
  const first = {
    KASE: widgetDetail("KASE", { dep_rwys: "15", arr_rwys: "15", wind: "140@08", atis: [atis("combined", { label: "ATIS", letter: "C" })] }),
    KEGE: widgetDetail("KEGE", { dep_rwys: "25", arr_rwys: "25", wind: "260@12", is_split: false }),
  };
  applySnapshot(page, widgetSnapshot(first), { asked: ["KASE", "KEGE"] });
  for (const [widget, rwys, wind] of [[kase, "15", "140@08"], [kege, "25", "260@12"]]) {
    assert.equal(widget.dataset.state, "shown");
    assert.equal(field(widget, "state").hidden, true);
    assert.equal(field(widget, "body").hidden, false);
    assert.equal(field(widget, "dep_rwys").textContent, rwys);
    assert.equal(field(widget, "wind").textContent, wind);
  }
  assert.deepEqual(widgetRows(kase, "atis").map((row) => field(row, "letter").textContent), ["C"]);
  assert.equal(field(kase, "atis_empty").hidden, true);
  assert.equal(field(kege, "atis_empty").hidden, false);
  // each its own flight plans, from the poll's list: those that depart or arrive there, in their side's colour
  assert.deepEqual(widgetPlans(kase), ["AAL1", "SKW2"]);
  assert.deepEqual(widgetPlans(kege), ["AAL1", "UAL3"]);
  const aal1 = widgetRows(kase, "plans")[0];
  assert.match(field(aal1, "callsign_cell").className, /ids-fp-local/);
  assert.match(field(widgetRows(kege, "plans")[1], "callsign_cell").className, /ids-fp-dep/);
  // the next answer changes both: the same elements, new text
  const atisRow = widgetRows(kase, "atis")[0];
  const body = field(kase, "body");
  const second = {
    KASE: widgetDetail("KASE", { dep_rwys: "33", arr_rwys: "33", wind: "320@15", atis: [atis("combined", { label: "ATIS", letter: "D" })] }),
    KEGE: widgetDetail("KEGE", { dep_rwys: "07", arr_rwys: "07", wind: "080@05" }),
  };
  applySnapshot(page, widgetSnapshot(second, { plans: WIDGET_PLANS.slice(1) }), { asked: ["KASE", "KEGE"] });
  assert.equal(field(kase, "body"), body);
  assert.equal(widgetRows(kase, "atis")[0], atisRow);
  assert.equal(field(atisRow, "letter").textContent, "D");
  assert.equal(field(kase, "dep_rwys").textContent, "33");
  assert.equal(field(kege, "dep_rwys").textContent, "07");
  assert.deepEqual(widgetPlans(kase), ["SKW2"]);
  assert.deepEqual(widgetPlans(kege), ["UAL3"]);
  // an answer like the last writes nothing
  const writes = textWrites(page);
  applySnapshot(page, widgetSnapshot(second, { plans: WIDGET_PLANS.slice(1) }), { asked: ["KASE", "KEGE"] });
  assert.equal(textWrites(page), writes);
});

test("a widget whose data cannot be read says so; the page and the other widgets go on (vzdv-work#106 AC7)", () => {
  const page = plansPage();
  const kase = addWidgetPanel(page, "KASE");
  const kege = addWidgetPanel(page, "KEGE");
  const kgur = addWidgetPanel(page, "KGUR", { gone: true });
  const kapa = addWidgetPanel(page, "KAPA");
  const nodata = (icao) => `No data for ${icao} right now. It is asked for again with the next update.`;
  // KEGE missing from the answer, KAPA not asked (added after the question): it waits
  applySnapshot(page, widgetSnapshot({ KASE: widgetDetail("KASE") }), { asked: ["KASE", "KEGE"] });
  assert.equal(kase.dataset.state, "shown");
  assert.equal(kege.dataset.state, "nodata");
  assert.equal(field(kege, "state").textContent, nodata("KEGE"));
  assert.equal(field(kege, "state").hidden, false);
  assert.equal(field(kege, "body").hidden, true);
  assert.equal(kapa.dataset.state, "loading");
  // its airport no longer on the IDS list
  assert.equal(kgur.dataset.state, "gone");
  assert.equal(field(kgur, "state").textContent, "KGUR is no longer on the IDS list. Remove this panel in Arrange.");
  // unreadable: another airport's detail, a row without its key, no object
  for (const bad of [widgetDetail("KASE"), widgetDetail("KEGE", { atis: [{ letter: "A" }] }), "KEGE", null]) {
    applySnapshot(page, widgetSnapshot({ KASE: widgetDetail("KASE"), KEGE: bad }), { asked: ["KASE", "KEGE"] });
    assert.equal(kege.dataset.state, "nodata", JSON.stringify(bad));
    assert.equal(kase.dataset.state, "shown");
  }
  // back: shown again
  applySnapshot(page, widgetSnapshot({ KASE: widgetDetail("KASE"), KEGE: widgetDetail("KEGE") }), { asked: ["KASE", "KEGE"] });
  assert.equal(kege.dataset.state, "shown");
  assert.equal(field(kege, "state").hidden, true);
  // no widget: the answer without `airports` leaves the page as before
  const plain = plansPage();
  applySnapshot(plain, snapshot(list(), { plans: WIDGET_PLANS }));
  assert.equal(plain.querySelectorAll("[data-widget]").length, 0);
});

test("a widget's flight plans leave out those hidden in the list, and an empty list says why (vzdv-work#106)", () => {
  const browser = storage();
  const page = hidingOverview(browser);
  const kase = addWidgetPanel(page, "KASE");
  applySnapshot(page, widgetSnapshot({ KASE: widgetDetail("KASE") }), { asked: ["KASE"] });
  assert.deepEqual(widgetPlans(kase), ["AAL1", "SKW2"]);
  assert.equal(field(kase, "plans_empty").hidden, true);
  hidePlan(page, "AAL1");
  assert.deepEqual(widgetPlans(kase), ["SKW2"]);
  hidePlan(page, "SKW2");
  assert.deepEqual(widgetPlans(kase), []);
  assert.equal(field(kase, "plans_empty").textContent, "The flight plans for KASE are hidden in the list.");
  assert.equal(field(kase, "plans_empty").hidden, false);
  applySnapshot(page, widgetSnapshot({ KASE: widgetDetail("KASE") }, { plans: [] }), { asked: ["KASE"] });
  assert.equal(field(kase, "plans_empty").textContent, "No flight plans for KASE.");
  applySnapshot(page, widgetSnapshot({ KASE: widgetDetail("KASE") }, { plans: null }), { asked: ["KASE"] });
  assert.equal(field(kase, "plans_empty").textContent, "Unknown: the VATSIM data feed can't be read right now.");
});

test("the poll asks the address the layout sets, and a widget added is asked for at once (vzdv-work#106 AC6)", async () => {
  const page = plansPage();
  const asked = [];
  let answer = null;
  const env = environment(async (url) => {
    asked.push(url);
    await answer;
    return response(widgetSnapshot({ KASE: widgetDetail("KASE") }));
  });
  const polling = startPolling(page, env);
  // no widget: the address of the page before this story
  await env.tick(POLL_INTERVAL);
  assert.deepEqual(asked, ["/ids/data"]);
  // a widget added: static/ids_layout.js sets the address and asks for a refresh, which runs at once
  const kase = addWidgetPanel(page, "KASE");
  page.dataset.url = "/ids/data?airports=KASE";
  for (const listener of page.listeners["ids:refresh"]) listener();
  await settle();
  assert.deepEqual(asked, ["/ids/data", "/ids/data?airports=KASE"]);
  assert.equal(kase.dataset.state, "shown");
  // one timer, as before
  assert.equal(env.timers.size, 1);
  // a refresh asked for while one runs follows it, with the address as it is then
  let release;
  answer = new Promise((resolve) => { release = resolve; });
  const running = env.tick(POLL_INTERVAL);
  await settle();
  page.dataset.url = "/ids/data?airports=KASE,KEGE";
  addWidgetPanel(page, "KEGE");
  for (const listener of page.listeners["ids:refresh"]) listener();
  assert.equal(asked.length, 3);
  release();
  await running;
  await settle();
  assert.deepEqual(asked.slice(3), ["/ids/data?airports=KASE,KEGE"]);
  assert.equal(env.timers.size, 1);
  polling.stop();
});

test("a failed poll leaves a widget still loading with no data; one already shown keeps its data (vzdv-work#106)", async () => {
  const page = plansPage();
  page.dataset.url = "/ids/data?airports=KASE,KEGE";
  const kase = addWidgetPanel(page, "KASE");
  const kege = addWidgetPanel(page, "KEGE");
  let fail = false;
  const env = environment(async () => {
    if (fail) throw new Error("offline");
    return response(widgetSnapshot({ KASE: widgetDetail("KASE"), KEGE: widgetDetail("KEGE") }));
  });
  const polling = startPolling(page, env);
  fail = true;
  await env.tick(POLL_INTERVAL);
  assert.equal(kase.dataset.state, "nodata");
  fail = false;
  await env.tick(POLL_INTERVAL);
  assert.equal(kase.dataset.state, "shown");
  fail = true;
  await env.tick(POLL_INTERVAL);
  assert.equal(kase.dataset.state, "shown");
  assert.equal(kege.dataset.state, "shown");
  polling.stop();
});

// ---- the weather warnings (vzdv-work#108) ----

const WARNING_USER = "999999919";
const WARNING_KEY = `${WARNINGS_STORAGE_KEY}.${WARNING_USER}`;
const A_MINUTE = 60 * 1000;
const WARNINGS_T0 = Date.parse("2026-12-21T02:00:00Z");

function warningRow() {
  const row = new Element();
  const details = row.appendChild(new Element({ "data-part": "details" }));
  const summary = details.appendChild(new Element({ "data-part": "summary" }));
  for (const name of ["new", "title", "altitude", "until", "near"]) summary.appendChild(new Element({ "data-field": name }));
  field(row, "new").textContent = "new";
  field(row, "new").hidden = true;
  field(row, "near").textContent = "near ZDV";
  details.appendChild(new Element({ "data-field": "raw_text" }));
  return row;
}

function weatherWarning(key, changes = {}) {
  return {
    key, title: "SIGMET · turbulence", altitude: "FL280 to FL370", until: "until 0545Z", zdv: "touches",
    raw_text: `${key}\nOCNL SEV TURB BTN FL280 AND FL370.`, kind: "sigmet", hazard: "TURB", ...changes,
  };
}

function weatherWarnings(keys, changes = {}) {
  const warnings = keys.map((key) => (typeof key === "string" ? weatherWarning(key) : key));
  const message = warnings.length ? null : "No SIGMETs or CWAs for ZDV · checked 0200Z";
  return { state: "ok", read_at: "2026-12-21T02:00:00Z", message, warnings, ...changes };
}

// /ids as the server renders it with `list`: KDEN's panel, the plans and the NTML panel beside the warnings
function warningsPage(list = weatherWarnings([])) {
  const page = plansPage();
  for (const id of ["ids-ntml", "ids-ntml-last", "ids-ntml-read-as-notes"]) page.appendChild(new Element({ id }));
  for (const [name, fields] of Object.entries(NTML_FIELDS)) addSection(page, name, fields);
  const panel = page.appendChild(new Element({ id: "ids-warnings", "data-user": WARNING_USER }));
  panel.dataset.state = list.state;
  const message = panel.appendChild(new Element({ id: "ids-warnings-message" }));
  message.textContent = list.message ?? "";
  message.hidden = !list.message;
  const rows = panel.appendChild(new Element({ id: "ids-warnings-rows" }));
  panel.appendChild(new Element({ id: "ids-warnings-template" })).content = templateContent(warningRow());
  for (const warning of list.warnings) {
    const row = rows.appendChild(warningRow());
    row.dataset.key = warning.key;
    for (const name of ["title", "altitude", "until", "raw_text"]) field(row, name).textContent = warning[name];
    field(row, "near").hidden = warning.zdv !== "near";
  }
  return page;
}

const warningRows = (page) => page.querySelector("#ids-warnings-rows").children;
const warningKeys = (page) => warningRows(page).map((row) => row.dataset.key);
const newKeys = (page) => warningRows(page).filter((row) => !field(row, "new").hidden).map((row) => row.dataset.key);
const warningsLine = (page) => {
  const line = page.querySelector("#ids-warnings-message");
  return line.hidden ? null : line.textContent;
};
const withWarnings = (weather_warnings, changes = {}) => snapshot([airport()], { weather_warnings, ntml: ntml(), ...changes });

// The page open in a browser whose clock is `clock.now`, with its timers in `clock.timers`.
function openWarnings(list, storage, clock) {
  const page = warningsPage(list);
  clock.timers = new Map();
  let id = 0;
  setUpWarnings(page, storage, {
    now: () => clock.now,
    environment: {
      setTimeout: (callback, delay) => (clock.timers.set(++id, { callback, at: clock.now + delay }), id),
      clearTimeout: (timer) => clock.timers.delete(timer),
    },
  });
  return page;
}

// Time passes: the timers due run.
function pass(clock, ms) {
  clock.now += ms;
  for (const [id, { callback, at }] of [...clock.timers]) {
    if (at > clock.now) continue;
    clock.timers.delete(id);
    callback();
  }
}

test("a weather warning this browser has not shown is added without a reload with a new mark, gone 10 minutes later (#108 AC4)", () => {
  const clock = { now: WARNINGS_T0 };
  const browser = storage();
  const page = openWarnings(weatherWarnings(["S1", "C1"]), browser, clock);
  // a first visit marks nothing
  assert.deepEqual(newKeys(page), []);
  assert.equal(clock.timers.size, 0);
  pass(clock, A_MINUTE);
  const kept = [...warningRows(page)];
  applySnapshot(page, withWarnings(weatherWarnings(["S2", "S1", "C1"])));
  assert.deepEqual(warningKeys(page), ["S2", "S1", "C1"]);
  assert.deepEqual(newKeys(page), ["S2"]);
  assert.equal(field(warningRows(page)[0], "title").textContent, "SIGMET · turbulence");
  // the rows that were there are the same ones
  assert.equal(warningRows(page)[1], kept[0]);
  assert.equal(warningRows(page)[2], kept[1]);
  // still new just before 10 minutes, a poll or not; gone at 10 minutes, without a poll
  pass(clock, 10 * A_MINUTE - 1);
  assert.deepEqual(newKeys(page), ["S2"]);
  applySnapshot(page, withWarnings(weatherWarnings(["S2", "S1", "C1"])));
  assert.deepEqual(newKeys(page), ["S2"]);
  pass(clock, 1);
  assert.deepEqual(newKeys(page), []);
  assert.equal(clock.timers.size, 0);
  // and it stays gone
  applySnapshot(page, withWarnings(weatherWarnings(["S2", "S1", "C1"])));
  assert.deepEqual(newKeys(page), []);
  // kept: identifiers and times, no text
  assert.deepEqual(JSON.parse(browser.getItem(WARNING_KEY)), { S1: WARNINGS_T0 - NEW_WARNING_MS, C1: WARNINGS_T0 - NEW_WARNING_MS, S2: WARNINGS_T0 + A_MINUTE });
});

test("the new mark through a reload, another controller, and a first visit's empty, stale or unavailable list (#108 AC4)", () => {
  const clock = { now: WARNINGS_T0 };
  const browser = storage();
  // an empty list first: remembered, so the next warning is new
  const page = openWarnings(weatherWarnings([]), browser, clock);
  assert.equal(browser.getItem(WARNING_KEY), "{}");
  pass(clock, 5 * A_MINUTE);
  applySnapshot(page, withWarnings(weatherWarnings(["S1"])));
  assert.deepEqual(newKeys(page), ["S1"]);
  // a reload keeps the mark for the rest of its 10 minutes
  pass(clock, 4 * A_MINUTE);
  const reloaded = openWarnings(weatherWarnings(["S1"]), browser, clock);
  assert.deepEqual(newKeys(reloaded), ["S1"]);
  pass(clock, 6 * A_MINUTE);
  assert.deepEqual(newKeys(reloaded), []);
  assert.deepEqual(newKeys(openWarnings(weatherWarnings(["S1"]), browser, clock)), []);
  // new since the last visit: marked on the page as it loads
  assert.deepEqual(newKeys(openWarnings(weatherWarnings(["S2", "S1"]), browser, clock)), ["S2"]);
  // nothing kept again: a first visit
  browser.removeItem(WARNING_KEY);
  // a stale list counts as a first visit's
  assert.deepEqual(newKeys(openWarnings(weatherWarnings(["S1"], { state: "stale" }), browser, clock)), []);
  assert.deepEqual(Object.keys(JSON.parse(browser.getItem(WARNING_KEY))), ["S1"]);
  // an unavailable one does not: the first list read after it marks nothing
  browser.removeItem(WARNING_KEY);
  const later = openWarnings(weatherWarnings([], { state: "unavailable" }), browser, clock);
  assert.equal(browser.getItem(WARNING_KEY), null);
  applySnapshot(later, withWarnings(weatherWarnings(["S1", "S2"])));
  assert.deepEqual(newKeys(later), []);
  assert.deepEqual(Object.keys(JSON.parse(browser.getItem(WARNING_KEY))), ["S1", "S2"]);
  // text there that is not what the page keeps is a first visit
  for (const text of ["{", "[]", "5", "null"]) {
    browser.setItem(WARNING_KEY, text);
    assert.deepEqual(newKeys(openWarnings(weatherWarnings(["S3"]), browser, clock)), [], text);
  }
});

test("a gap in the source marks nothing new twice; a key is forgotten a day after it was first shown, once it is gone (#108 AC4)", () => {
  const { marks, fresh } = newWarnings({ gone: WARNINGS_T0 - WARNING_KEPT_MS - 1, day: WARNINGS_T0 - WARNING_KEPT_MS, listed: WARNINGS_T0 - 2 * WARNING_KEPT_MS }, ["listed", "S"], WARNINGS_T0);
  assert.deepEqual(fresh, ["S"]);
  assert.deepEqual(marks, { day: WARNINGS_T0 - WARNING_KEPT_MS, listed: WARNINGS_T0 - 2 * WARNING_KEPT_MS, S: WARNINGS_T0 });
  // exactly 10 minutes is no longer new; a time ahead of the clock (it was set back) is not either
  assert.deepEqual(newWarnings({ S: WARNINGS_T0 }, ["S"], WARNINGS_T0 + NEW_WARNING_MS).fresh, []);
  assert.deepEqual(newWarnings({ S: WARNINGS_T0 }, ["S"], WARNINGS_T0 + NEW_WARNING_MS - 1).fresh, ["S"]);
  assert.deepEqual(newWarnings({ S: WARNINGS_T0 + 1 }, ["S"], WARNINGS_T0).fresh, []);
  // on the page: gone for three hours, then back
  const clock = { now: WARNINGS_T0 };
  const page = openWarnings(weatherWarnings(["S1"]), storage(), clock);
  applySnapshot(page, withWarnings(weatherWarnings([])));
  pass(clock, 180 * A_MINUTE);
  applySnapshot(page, withWarnings(weatherWarnings(["S1"])));
  assert.deepEqual(newKeys(page), []);
});

test("with storage blocked the new mark works for the life of the page (#108 AC4)", () => {
  const refuse = () => { throw new Error("SecurityError"); };
  for (const blocked of [null, { getItem: refuse, setItem: refuse, removeItem: refuse }, { getItem: () => null, setItem: refuse, removeItem: refuse }]) {
    const clock = { now: WARNINGS_T0 };
    const page = openWarnings(weatherWarnings(["S1"]), blocked, clock);
    assert.deepEqual(newKeys(page), []);
    applySnapshot(page, withWarnings(weatherWarnings(["S1", "S2"])));
    assert.deepEqual(newKeys(page), ["S2"]);
    pass(clock, NEW_WARNING_MS);
    assert.deepEqual(newKeys(page), []);
  }
});

test("a warning no longer in the data is gone without a reload; with none left the line says so (#108 AC3, AC5)", () => {
  const page = openWarnings(weatherWarnings(["S1", "S2"]), storage(), { now: WARNINGS_T0 });
  assert.equal(warningsLine(page), null);
  applySnapshot(page, withWarnings(weatherWarnings(["S2"])));
  assert.deepEqual(warningKeys(page), ["S2"]);
  applySnapshot(page, withWarnings(weatherWarnings([])));
  assert.deepEqual(warningKeys(page), []);
  assert.equal(warningsLine(page), "No SIGMETs or CWAs for ZDV · checked 0200Z");
});

test("stale: the rows stay and the line says when they were read (#108 AC6)", () => {
  const page = openWarnings(weatherWarnings(["S1", "S2"]), storage(), { now: WARNINGS_T0 });
  const rows = [...warningRows(page)];
  const message = "Last updated 2241Z · the source is not answering";
  applySnapshot(page, withWarnings(weatherWarnings(["S1", "S2"], { state: "stale", message })));
  assert.deepEqual([...warningRows(page)], rows);
  assert.equal(warningsLine(page), message);
  assert.equal(page.querySelector("#ids-warnings").dataset.state, "stale");
  // good again: no line
  applySnapshot(page, withWarnings(weatherWarnings(["S1", "S2"])));
  assert.equal(warningsLine(page), null);
});

// What a page shows, panel by panel, without the weather warnings'.
const shownBeside = (page) => page.children.filter((child) => child.attributes.id !== "ids-warnings").map(function shown(node) {
  return [node.attributes, { ...node.dataset }, node.className, node.hidden, node._text, node.children.map(shown)];
});

test("unavailable, missing or damaged: the panel says so and has no row, everything else is updated as with ok (#108 AC7)", () => {
  const rows = [airport("KDEN", { wind: "090@22" }), airport("KAPA")];
  const poll = (value) => snapshot(rows, { ntml: ntml({ last_message: "Last message 0050Z (just now)" }), weather_warnings: value });
  const ok = openWarnings(weatherWarnings(["S1"]), storage(), { now: WARNINGS_T0 });
  applySnapshot(ok, poll(weatherWarnings(["S1", "S2"])));
  const good = weatherWarnings(["S1"]);
  for (const [what, value] of Object.entries({
    unavailable: { state: "unavailable", read_at: null, message: "Weather warnings unavailable", warnings: [] },
    missing: undefined,
    null: null,
    "a list": [weatherWarning("S1")],
    text: "ok",
    "no state": { ...good, state: undefined },
    "an unknown state": { ...good, state: "fine" },
    "no rows": { ...good, warnings: null },
    "a row that is null": { ...good, warnings: [null] },
    "a row without its text": { ...good, warnings: [weatherWarning("S1", { raw_text: undefined })] },
    "a row whose altitude is a number": { ...good, warnings: [weatherWarning("S1", { altitude: 14000 })] },
    "a row without a key": { ...good, warnings: [weatherWarning("")] },
    "a key twice": { ...good, warnings: [weatherWarning("S1"), weatherWarning("S1")] },
    "a message that is no text": { ...good, message: 5 },
  })) {
    const page = openWarnings(weatherWarnings(["S1"]), storage(), { now: WARNINGS_T0 });
    applySnapshot(page, poll(value));
    assert.equal(warningsLine(page), "Weather warnings unavailable", what);
    assert.equal(warningRows(page).length, 0, what);
    assert.equal(page.querySelector("#ids-warnings").dataset.state, "unavailable", what);
    assert.deepEqual(shownBeside(page), shownBeside(ok), what);
    assert.equal(field(page.querySelector("#ids-airports-rows").children[0], "wind").textContent, "090@22");
    assert.equal(page.querySelector("#ids-ntml-last").textContent, "Last message 0050Z (just now)");
  }
  // a page without the panel takes no notice of the field
  applySnapshot(plansPage(), withWarnings("damaged"));
});

test("an open weather warning stays open through a poll, in its place, and keeps the keyboard; only the new row is put in (#108 AC2)", () => {
  const page = openWarnings(weatherWarnings(["S1", "C1"]), storage(), { now: WARNINGS_T0 });
  const body = page.querySelector("#ids-warnings-rows");
  const row = warningRows(page)[0];
  row.children[0].open = true;
  const summary = row.children[0].children[0];
  summary.focus();
  const moved = [];
  for (const element of warningRows(page)) {
    const remove = element.remove;
    element.remove = function () { moved.push(this.dataset.key); remove.call(this); };
  }
  const appends = body.appends;
  applySnapshot(page, withWarnings(weatherWarnings([weatherWarning("W1", { title: "Convective SIGMET · thunderstorms" }), weatherWarning("S1", { until: "until 0600Z" }), "C1"])));
  assert.deepEqual(warningKeys(page), ["W1", "S1", "C1"]);
  assert.equal(warningRows(page)[1], row);
  assert.equal(row.children[0].open, true);
  assert.equal(field(row, "until").textContent, "until 0600Z");
  // a row taken out and put back would lose the focus: none was
  assert.deepEqual(moved, []);
  assert.equal(body.appends, appends + 2);
  // the same data again writes nothing
  const writes = textWrites(body);
  applySnapshot(page, withWarnings(weatherWarnings([weatherWarning("W1", { title: "Convective SIGMET · thunderstorms" }), weatherWarning("S1", { until: "until 0600Z" }), "C1"])));
  assert.equal(textWrites(body), writes);
});

test("a weather warning's text is set as text, exactly as written; near ZDV is marked (#108 AC1, AC2)", () => {
  const page = openWarnings(weatherWarnings([]), storage(), { now: WARNINGS_T0 });
  const raw_text = "WSUS05 KKCI 210240\n  <b>TEST</b> & <script>alert(1)</script>\n....";
  const lists = weatherWarnings([weatherWarning("S1", { raw_text, zdv: "near" }), "S2"]);
  applySnapshot(page, withWarnings(lists));
  const [row, other] = warningRows(page);
  const text = field(row, "raw_text");
  assert.equal(text.textContent, raw_text);
  assert.equal(text.children.length, 0);
  assert.equal(text.innerHTML, undefined);
  assert.equal(field(row, "near").hidden, false);
  assert.equal(field(other, "near").hidden, true);
  // nothing of the script writes HTML
  const source = require("node:fs").readFileSync(require.resolve("../../static/ids_page.js"), "utf8");
  assert.doesNotMatch(source, /innerHTML|outerHTML|insertAdjacentHTML/);
});

// ---- the route check in the flight plan lists and in the card (vzdv-work#100) ----

// What the server says of five flights at KDEN, as `checks` has it: what is empty is left out.
const DEN_ATCT = {
  cite: "DEN ATCT 2-1-2.a.(1)", page: 23, name: "DEN ATCT - 7110.1G, 2-1-2.a.(1), page 23", link: "https://example.com/den.pdf#page=23",
};
const PREFERRED = { cite: "ZDV preferred routes", page: null, name: "ZDV preferred routes", link: null };
const suggestion = (route, changed, revision_known = true) => ({
  route, revision_known, parts: route.split(" ").map((text) => ({ text, changed: changed.includes(text) })),
});
const CHECKS = {
  TST1: {
    level: "invalid", checked: 3, route: [{ text: "DCT " }, { text: "DVC", mark: "invalid" }, { text: " J60 HEC" }],
    findings: [{ level: "invalid", wants: "No West RNAV SID" }],
    suggestion: suggestion("BAYLR6 TEHRU DVC J60 HEC", ["BAYLR6", "TEHRU"]), sources: [DEN_ATCT],
  },
  TST2: {
    level: "preferred_route", checked: 2, route: [{ text: "DBL", mark: "preferred_route" }],
    findings: [{ level: "preferred_route", wants: "Not ZDV's preferred route" }],
    suggestion: suggestion("CONNR8 CONNR MMARY MMARY1", ["CONNR8", "CONNR", "MMARY", "MMARY1"]), sources: [PREFERRED],
  },
  TST3: {
    level: "warning", checked: 1, route: [{ text: "PLAINS", mark: "warning" }, { text: " OBH" }],
    findings: [{ level: "warning", wants: "Should go by YELLO" }], no_suggestion: "Any route by YELLO.",
    sources: [{ cite: "TEST 1", page: 2, name: "TEST, 1, page 2", link: null }],
  },
  TST4: { level: "checked", checked: 1 },
  TST5: { level: "could_not_validate", reason: "No confirmed rule covers KDEN to KPUB." },
  TST6: { level: "vfr" },
};
// TST1 flies between two airports of the list and is local
const CHECKED_PLANS = [
  listed("TST1", "KDEN", "KCOS", ["KDEN", "KCOS"], "DCT DVC J60 HEC"),
  listed("TST2", "KDEN", "KASE", ["KDEN"], "DBL"),
  listed("TST3", "KDEN", "KOMA", ["KDEN"], "PLAINS OBH"),
  listed("TST4", "KDEN", "KSFO", ["KDEN"], "TOMSN6 TOMSN J10"),
  listed("TST5", "KDEN", "KPUB", ["KDEN"], "DCT"),
  listed("TST6", "KDEN", "KGJT", ["KDEN"], ""),
];
const routeOf = (page, key) => field(planRow(page, key), "route");
// a cell's marks: the word's level first, then each marked name's
const marksOf = (cell) => cell.querySelectorAll("[data-level]").map((mark) => [mark.getAttribute("data-level"), mark.textContent]);
const invalidCount = (page) => {
  const count = page.querySelector("#ids-routes-invalid");
  return count.hidden ? null : count.textContent;
};

function addCheckedCard(page, plans, checks, { airport = "", environment, tip } = {}) {
  if (tip) page.appendChild(tip);
  const data = new Element({ id: "ids-plans-data" });
  data.textContent = JSON.stringify(plans);
  const checkData = new Element({ id: "ids-checks-data" });
  checkData.textContent = JSON.stringify(checks);
  const dialog = new Dialog({ id: "ids-plan-card" });
  for (const name of [...CARD_FIELDS, "gone"]) dialog.appendChild(new Element({ "data-field": name }));
  const part = new Element({ "data-field": "check" });
  part.appendChild(new Element({ "data-field": "check_link", "data-airport": airport }));
  for (const name of ["check_result", "check_said"]) part.appendChild(new Element({ "data-field": name }));
  dialog.appendChild(part);
  for (const node of [data, checkData, dialog]) page.appendChild(node);
  setUpPlanCard(page, environment);
  return dialog;
}

const poll = (plans, checks) => snapshot(list(), { plans, checks });

// The overview with both sides on, its count of Invalid routes, and the card.
function checkedOverview(plans = CHECKED_PLANS, checks = CHECKS, options = {}) {
  const page = hidingOverview(storage());
  page.appendChild(new Element({ id: "ids-routes-invalid" }));
  page.querySelector("#ids-routes-invalid").hidden = true;
  applySnapshot(page, poll(plans, checks));
  return { page, dialog: addCheckedCard(page, plans, checks, options) };
}

const cardLines = (dialog) => field(dialog, "check_result").children.map((line) => line.textContent.replace(/\s+/g, " ").trim());
const openCard = (page, dialog, key) => {
  dialog.close();
  clickCallsign(page, key);
  assert.equal(dialog.open, true);
  return dialog;
};

test("a list marks a route that is Invalid or not the preferred one, and nothing else (vzdv-work#100 AC1)", () => {
  const { page } = checkedOverview();
  assert.equal(routeOf(page, "TST1").textContent, " Invalid DCT DVC J60 HEC");
  assert.deepEqual(marksOf(routeOf(page, "TST1")), [["invalid", " Invalid"], ["invalid", "DVC"]]);
  assert.equal(routeOf(page, "TST2").textContent, " Preferred route DBL");
  assert.deepEqual(marksOf(routeOf(page, "TST2")), [["preferred_route", " Preferred route"], ["preferred_route", "DBL"]]);
  // read without colour: an icon and the word, on a button that opens the card
  const [flag] = routeOf(page, "TST1").children;
  assert.equal(flag.children[0].className, "bi bi-x-octagon-fill");
  assert.equal(flag.getAttribute("type"), "button");
  assert.equal(flag.getAttribute("aria-haspopup"), "dialog");
  // the Warning, the one without a finding, the one no rule covers and the VFR one: the route as filed, no element in it
  for (const [key, route] of [["TST3", "PLAINS OBH"], ["TST4", "TOMSN6 TOMSN J10"], ["TST5", "DCT"], ["TST6", "—"]]) {
    assert.equal(routeOf(page, key).textContent, route, key);
    assert.equal(routeOf(page, key).children.length, 0, key);
  }
  // the callsign keeps its side's colour: TST1 is local and Invalid (AC3)
  assert.match(field(planRow(page, "TST1"), "callsign_cell").className, /ids-fp-local/);
  // the next poll with the same data writes nothing
  const writes = textWrites(page);
  applySnapshot(page, poll(CHECKED_PLANS, CHECKS));
  assert.equal(textWrites(page), writes);
});

// ---- a wrong cruise altitude (vzdv-work#119) ----

const FAA_ORDER = {
  cite: "FAA JO 7110.65 4-5-2", page: null, name: "FAA JO 7110.65, 4-5-2; TBL 4-5-1", link: "https://example.com/faa.html#4-5-2",
};
const WRONG_ALTITUDE = {
  level: "invalid", checked: 3, findings: [{ level: "invalid", wants: "Wrong altitude for direction" }],
  wrong_altitude: { level: "invalid", instead: ["FL340", "FL360"] }, sources: [FAA_ORDER],
};
const altitudeOf = (page, key) => field(planRow(page, key), "altitude");

test("a list and the card mark a wrong altitude, and the card has those to file instead (vzdv-work#119 AC5)", () => {
  const checks = {
    ...CHECKS, TST1: { ...CHECKS.TST1, findings: [...CHECKS.TST1.findings, ...WRONG_ALTITUDE.findings],
      wrong_altitude: WRONG_ALTITUDE.wrong_altitude, sources: [DEN_ATCT, FAA_ORDER] },
    TST4: WRONG_ALTITUDE, TST5: { ...WRONG_ALTITUDE, checked: 0, reason: CHECKS.TST5.reason },
  };
  const { page, dialog } = checkedOverview(CHECKED_PLANS, checks);
  for (const key of ["TST1", "TST4", "TST5"]) {
    assert.deepEqual(marksOf(altitudeOf(page, key)), [["invalid", "350"]], key);
    assert.equal(altitudeOf(page, key).textContent, "350", key);
  }
  // its route is Invalid with no name marked
  assert.deepEqual(marksOf(routeOf(page, "TST4")), [["invalid", " Invalid"]]);
  assert.equal(routeOf(page, "TST4").textContent, " Invalid TOMSN6 TOMSN J10");
  for (const key of ["TST2", "TST3", "TST6"]) assert.equal(altitudeOf(page, key).children.length, 0, key);

  openCard(page, dialog, "TST4");
  assert.deepEqual(marksOf(field(dialog, "altitude")), [["invalid", "350"]]);
  assert.deepEqual(cardLines(dialog), ["Invalid Wrong altitude for direction", "Suggested altitude: FL340 or FL360", "FAA JO 7110.65 4-5-2"]);
  openCard(page, dialog, "TST1");
  assert.deepEqual(cardLines(dialog), ["Invalid No West RNAV SID", "Invalid Wrong altitude for direction",
    "Suggested: BAYLR6 TEHRU DVC J60 HEC", "Suggested altitude: FL340 or FL360",
    "DEN ATCT 2-1-2.a.(1), page 23 · FAA JO 7110.65 4-5-2"]);
  openCard(page, dialog, "TST5");
  assert.deepEqual(cardLines(dialog).slice(0, 3), ["Invalid Wrong altitude for direction", CHECKS.TST5.reason, "Suggested altitude: FL340 or FL360"]);
  openCard(page, dialog, "TST2");
  assert.equal(field(dialog, "altitude").textContent, "350");
  assert.deepEqual(marksOf(field(dialog, "altitude")), []);

  // the same data again writes nothing
  openCard(page, dialog, "TST4");
  let writes = textWrites(page);
  applySnapshot(page, poll(CHECKED_PLANS, checks));
  assert.equal(textWrites(page), writes);
  // the plan is amended: the mark goes, in the list and the open card, and comes back
  const amended = CHECKED_PLANS.map((plan) => (plan.key === "TST4" ? { ...plan, altitude: "340" } : plan));
  applySnapshot(page, poll(amended, CHECKS));
  for (const cell of [altitudeOf(page, "TST4"), field(dialog, "altitude")]) {
    assert.equal(cell.textContent, "340");
    assert.deepEqual(marksOf(cell), []);
  }
  applySnapshot(page, poll(CHECKED_PLANS, checks));
  // only the check changes: the rules are another state's, the plan is the same
  applySnapshot(page, poll(CHECKED_PLANS, CHECKS));
  assert.equal(altitudeOf(page, "TST4").textContent, "350");
  assert.deepEqual(marksOf(altitudeOf(page, "TST4")), []);
  // the Warning of an advised rule is the card's alone
  const warned = { ...WRONG_ALTITUDE, level: "warning", findings: [], wrong_altitude: { level: "warning", instead: ["11000"] } };
  applySnapshot(page, poll(CHECKED_PLANS, { ...CHECKS, TST4: warned }));
  assert.deepEqual(marksOf(altitudeOf(page, "TST4")), []);
  assert.deepEqual(marksOf(field(dialog, "altitude")), [["warning", "350"]]);
});

test("a check with an altitude that can't be read is left out, and the plan stays (vzdv-work#119)", () => {
  for (const wrong of ["FL340", { level: "invalid" }, { level: "checked", instead: ["FL340"] }, { level: "invalid", instead: [34000] }]) {
    const { page } = checkedOverview(CHECKED_PLANS, { ...CHECKS, TST4: { ...WRONG_ALTITUDE, wrong_altitude: wrong } });
    assert.equal(altitudeOf(page, "TST4").textContent, "350");
    assert.deepEqual(marksOf(routeOf(page, "TST4")), []);
    assert.deepEqual(marksOf(routeOf(page, "TST1"))[0], ["invalid", " Invalid"]);
  }
});

test("in an Invalid row only the names an Invalid or a Preferred route is about are marked (vzdv-work#100 AC1)", () => {
  const route = [
    { text: "AAA", mark: "invalid" }, { text: " " }, { text: "BBB", mark: "preferred_route" }, { text: " " },
    { text: "CCC", mark: "warning" }, { text: " " }, { text: "DDD", mark: "invalid", conflict: true },
  ];
  const plan = listed("TST1", "KDEN", "KASE", ["KDEN"], "AAA BBB CCC DDD");
  const { page, dialog } = checkedOverview([plan], { TST1: { ...CHECKS.TST1, route } });
  assert.deepEqual(marksOf(routeOf(page, "TST1")).slice(1), [["invalid", "AAA"], ["preferred_route", "BBB"]]);
  assert.equal(routeOf(page, "TST1").textContent, " Invalid AAA BBB CCC DDD");
  // the card has them all
  openCard(page, dialog, "TST1");
  assert.deepEqual(marksOf(field(dialog, "route")), [["invalid", "AAA"], ["preferred_route", "BBB"], ["warning", "CCC"], ["conflict", "DDD"]]);
  assert.equal(field(dialog, "route").textContent, "AAA BBB CCC DDD");
  // a finding about no name in particular: the word, then the route
  const unplaced = { ...CHECKS.TST1 };
  delete unplaced.route;
  applySnapshot(page, poll([plan], { TST1: unplaced }));
  assert.equal(routeOf(page, "TST1").textContent, " Invalid AAA BBB CCC DDD");
  assert.deepEqual(marksOf(routeOf(page, "TST1")), [["invalid", " Invalid"]]);
});

test("a route that now meets the rule loses its highlight at the next poll, without a reload (vzdv-work#100 AC5)", async () => {
  const { page, dialog } = checkedOverview();
  const row = planRow(page, "TST1");
  // opened from the word, not from the callsign
  bubble(field(row, "flag"), "click");
  assert.equal(dialog.open, true);
  assert.equal(card(dialog).callsign, "TST1");
  assert.equal(invalidCount(page), "1 Invalid");
  const amended = CHECKED_PLANS.map((plan) => (plan.key === "TST1" ? { ...plan, route: "BAYLR6 TEHRU DVC J60 HEC" } : plan));
  await pollOnce(page, poll(amended, { ...CHECKS, TST1: { level: "checked", checked: 3 } }));
  assert.equal(planRow(page, "TST1"), row);
  assert.equal(routeOf(page, "TST1").textContent, "BAYLR6 TEHRU DVC J60 HEC");
  assert.deepEqual(marksOf(routeOf(page, "TST1")), []);
  assert.equal(invalidCount(page), null);
  // the other rows are as they were, and the open card follows
  assert.deepEqual(marksOf(routeOf(page, "TST2")).length, 2);
  assert.equal(dialog.open, true);
  assert.deepEqual(cardLines(dialog), ["Checked against 3 rules"]);
  assert.deepEqual(marksOf(field(dialog, "route")), []);
  // the word it was opened from is gone: the focus is on the row's callsign
  DOCUMENT.activeElement = null;
  dialog.close();
  assert.equal(DOCUMENT.activeElement, field(row, "callsign"));
  // and back again
  await pollOnce(page, poll(CHECKED_PLANS, CHECKS));
  assert.deepEqual(marksOf(routeOf(page, "TST1")), [["invalid", " Invalid"], ["invalid", "DVC"]]);
});

test("the card says what is wrong, then the route to file, then the document (vzdv-work#100 AC4, AC9, AC10)", () => {
  const { page, dialog } = checkedOverview();
  openCard(page, dialog, "TST1");
  assert.equal(field(dialog, "check").hidden, false);
  assert.deepEqual(cardLines(dialog), [
    "Invalid No West RNAV SID", "Suggested: BAYLR6 TEHRU DVC J60 HEC", "DEN ATCT 2-1-2.a.(1), page 23",
  ]);
  const result = field(dialog, "check_result");
  const byClass = (name) => descendants(result).filter((node) => node.className.split(" ").includes(name));
  // what differs is green, in one piece
  assert.deepEqual(byClass("ids-rv-fix").map((node) => node.textContent), ["BAYLR6 TEHRU"]);
  const [link] = result.querySelectorAll("[href]");
  assert.equal(link.textContent, DEN_ATCT.cite);
  assert.equal(link.getAttribute("href"), DEN_ATCT.link);
  assert.equal(link.getAttribute("title"), DEN_ATCT.name);
  assert.equal(field(dialog, "check_link").getAttribute("href"), "/ids/routes?flight=TST1");

  // off the preferred route: the whole route can be copied, and only the statement is cited
  openCard(page, dialog, "TST2");
  assert.deepEqual(cardLines(dialog), [
    "Preferred route Not ZDV's preferred route", "Suggested: CONNR8 CONNR MMARY MMARY1", "ZDV preferred routes",
  ]);
  assert.equal(result.querySelectorAll("[data-copy]")[0].getAttribute("data-copy"), "CONNR8 CONNR MMARY MMARY1");
  assert.equal(result.querySelectorAll("[href]").length, 0);

  // a Warning, no list marks it (AC4)
  openCard(page, dialog, "TST3");
  assert.deepEqual(cardLines(dialog), ["Warning Should go by YELLO", "No single route: Any route by YELLO.", "TEST 1, page 2"]);
  assert.deepEqual(marksOf(field(dialog, "route")), [["warning", "PLAINS"]]);

  openCard(page, dialog, "TST4");
  assert.deepEqual(cardLines(dialog), ["Checked against 1 rule"]);
  openCard(page, dialog, "TST5");
  assert.deepEqual(cardLines(dialog), ["Could not validate No confirmed rule covers KDEN to KPUB."]);
  assert.equal(field(dialog, "check_link").getAttribute("href"), "/ids/routes?flight=TST5");
  openCard(page, dialog, "TST6");
  assert.deepEqual(cardLines(dialog), ["VFR Not checked."]);
  // no word that calls a route good, nor one that reads as an altitude
  for (const key of Object.keys(CHECKS)) {
    openCard(page, dialog, key);
    assert.doesNotMatch(dialog.textContent, /\b(level|valid|ok|passed)\b/i, key);
  }
});

test("two findings, two rules that disagree, and navigation data that is over, in the card (vzdv-work#100 AC9, AC10)", () => {
  const plan = listed("TST1", "KDEN", "KASE", ["KDEN"], "DBL");
  const both = {
    ...CHECKS.TST2, level: "invalid", findings: [...CHECKS.TST1.findings, ...CHECKS.TST2.findings], sources: [DEN_ATCT, PREFERRED],
    ended_cycle: "2026-12-23",
  };
  const { page, dialog } = checkedOverview([plan], { TST1: both });
  openCard(page, dialog, "TST1");
  assert.deepEqual(cardLines(dialog), [
    "Invalid No West RNAV SID", "Preferred route Not ZDV's preferred route", "Suggested: CONNR8 CONNR MMARY MMARY1",
    "Navigation data is from the cycle that ended 2026-12-23. Revision numbers may be old.",
    "DEN ATCT 2-1-2.a.(1), page 23 · ZDV preferred routes",
  ]);
  // two rules disagree and no other is broken: it could not be validated, and both documents are named
  const disagree = { level: "could_not_validate", reason: "Two rules disagree.", sources: [DEN_ATCT, { ...DEN_ATCT, cite: "D01-ZDV 6.c.(9)", page: 4 }] };
  applySnapshot(page, poll([plan], { TST1: disagree }));
  assert.deepEqual(cardLines(dialog), [
    "Could not validate Two rules disagree.", "DEN ATCT 2-1-2.a.(1), page 23 · D01-ZDV 6.c.(9), page 4",
  ]);
  // a procedure whose number isn't known: no route to copy, and no sign in its place
  const unknown = { ...CHECKS.TST2, suggestion: suggestion("CONNR# CONNR MMARY MMARY#", ["CONNR#", "MMARY#"], false) };
  applySnapshot(page, poll([plan], { TST1: unknown }));
  assert.equal(cardLines(dialog)[1], "Suggested: CONNR CONNR MMARY MMARY revision not known");
  assert.equal(field(dialog, "check_result").querySelectorAll("[data-copy]").length, 0);
});

test("the card's button copies exactly the suggested route and says so for a moment (vzdv-work#100 AC9)", async () => {
  const copied = [];
  let later = null;
  const environment = {
    navigator: { clipboard: { writeText: async (text) => copied.push(text) } },
    setTimeout: (then) => { later = then; return 1; },
    clearTimeout: () => {},
  };
  const { page, dialog } = checkedOverview(CHECKED_PLANS, CHECKS, { environment });
  openCard(page, dialog, "TST1");
  const [button] = field(dialog, "check_result").querySelectorAll("[data-copy]");
  const said = field(dialog, "check_said");
  // a click on its icon
  bubble(button.children[0], "click");
  await settle();
  assert.deepEqual(copied, ["BAYLR6 TEHRU DVC J60 HEC"]);
  assert.equal(button.getAttribute("data-said"), "Copied");
  assert.equal(said.textContent, "Copied: BAYLR6 TEHRU DVC J60 HEC");
  assert.equal(dialog.open, true);
  // a poll with the same data keeps the button, and so the focus on it
  applySnapshot(page, poll(CHECKED_PLANS, CHECKS));
  assert.equal(field(dialog, "check_result").querySelectorAll("[data-copy]")[0], button);
  later();
  assert.equal(button.getAttribute("data-said"), null);
  assert.equal(said.textContent, "");
  // refused by the browser
  environment.navigator.clipboard.writeText = async () => { throw new Error("not allowed"); };
  bubble(button, "click");
  await settle();
  assert.equal(button.getAttribute("data-said"), "Not copied");
});

test("a long suggested route is shown in part and copied whole, and RTE has the whole filed route (vzdv-work#141)", async () => {
  const copied = [];
  const environment = {
    navigator: { clipboard: { writeText: async (text) => copied.push(text) } }, setTimeout: () => 1, clearTimeout: () => {},
  };
  const rest = " DVC J60 HEC J9 AAAAA DCT BBBBB DCT CCCCC DCT DDDDD DCT EEEEE";
  const parts = [
    ...["BAYLR6", "TEHRU"].map((text) => ({ text, changed: true })),
    ...["DVC", "J60", "HEC", "J9", "AAAAA", "…"].map((text) => ({ text, changed: false })),
  ];
  const check = {
    ...CHECKS.TST1, route: [{ text: "ROCKI7", mark: "invalid" }, { text: rest }],
    suggestion: { route: `BAYLR6 TEHRU${rest}`, revision_known: true, parts },
  };
  const { page, dialog } = checkedOverview(
    [listed("TST1", "KDEN", "RJTT", ["KDEN"], `ROCKI7${rest}`)], { TST1: check }, { environment },
  );
  openCard(page, dialog, "TST1");
  assert.equal(field(dialog, "route").textContent, `ROCKI7${rest}`);
  assert.equal(cardLines(dialog)[1], "Suggested: BAYLR6 TEHRU DVC J60 HEC J9 AAAAA …");
  const result = field(dialog, "check_result");
  const marks = descendants(result).filter((node) => node.className === "ids-rv-fix");
  assert.deepEqual(marks.map((mark) => mark.textContent), ["BAYLR6 TEHRU"]);
  bubble(result.querySelectorAll("[data-copy]")[0], "click");
  await settle();
  assert.deepEqual(copied, [`BAYLR6 TEHRU${rest}`]);
});

test("on an airport's page the rows are marked too, and the card links to the flight among that airport's (vzdv-work#100 AC1, AC8)", () => {
  const page = fixture("airport");
  addSection(page, "plans", [...AIRPORT_PLAN_FIELDS, ...HIDE_FIELDS]);
  page.appendChild(new Element({ id: "ids-plans-unknown" }));
  page.appendChild(new Element({ id: "ids-routes-invalid" }));
  addHiding(page);
  setUpPlanSides(page, storage({ [SIDES_STORAGE_KEY]: JSON.stringify({ dep: true, arr: true }) }));
  setUpHiddenPlans(page, storage(), () => T0);
  const plans = [
    planAt("TST1", "KDEN", "KCOS", true, false, "DCT DVC J60 HEC", "350", "1500Z", true),
    planAt("TST5", "KDEN", "KPUB", true, false),
  ];
  applySnapshot(page, detailSnapshot({ ...counts(2, 0), plans }, { checks: CHECKS }));
  const dialog = addCheckedCard(page, plans, CHECKS, { airport: "KDEN" });
  assert.deepEqual(marksOf(routeOf(page, "TST1")), [["invalid", " Invalid"], ["invalid", "DVC"]]);
  assert.match(field(planRow(page, "TST1"), "callsign_cell").className, /ids-fp-local/);
  assert.deepEqual(marksOf(routeOf(page, "TST5")), []);
  assert.equal(invalidCount(page), "1 Invalid");
  openCard(page, dialog, "TST1");
  assert.equal(field(dialog, "check_link").getAttribute("href"), "/ids/routes?airport=KDEN&flight=TST1");
  assert.equal(cardLines(dialog)[0], "Invalid No West RNAV SID");
});

test("the link's number is of the Invalid routes among the plans the list shows (vzdv-work#100 AC8)", () => {
  const invalid = (key, dep, arr) => listed(key, dep, arr, ["KDEN", "KCOS", "KGXY"], "DCT DVC");
  const plans = [invalid("TST1", "KDEN", "KSFO"), invalid("TST2", "KLAX", "KDEN"), invalid("TST3", "KCOS", "KORD"), CHECKED_PLANS[3]];
  const checks = { ...CHECKS, TST2: CHECKS.TST1, TST3: CHECKS.TST1 };
  const { page } = checkedOverview(plans, checks);
  assert.equal(invalidCount(page), "3 Invalid");
  sides(page).arr.change({ checked: false });
  assert.equal(invalidCount(page), "2 Invalid");
  // a hidden plan counts only while it is listed
  hidePlan(page, "TST1");
  assert.equal(invalidCount(page), "1 Invalid");
  page.querySelector("#ids-plans-hidden").change({ checked: true });
  assert.equal(invalidCount(page), "2 Invalid");
  page.querySelector("#ids-plans-hidden").change({ checked: false });
  // the airports of the table's filter: without KCOS, TST3 is not listed
  const row = airportRow(page, "KCOS");
  row.remove();
  sides(page).dep.change({ checked: true });
  assert.equal(invalidCount(page), null);
  // the feed can't be read: no number
  sides(page).arr.change({ checked: true });
  assert.equal(invalidCount(page), "1 Invalid");
  applySnapshot(page, snapshot(list(), { plans: null, checks: {} }));
  assert.equal(invalidCount(page), null);
});

test("a plan without a check, or with one that can't be read, is listed as filed (vzdv-work#100 AC6)", () => {
  for (const check of [
    undefined, null, 7, "invalid", {}, { level: "good" }, { level: "invalid", route: "DCT" }, { level: "invalid", findings: [{}] },
    { level: "invalid", findings: [{ level: "toString", wants: "" }] }, { ...CHECKS.TST1, suggestion: { route: "DVC" } },
  ]) {
    const { page, dialog } = checkedOverview(CHECKED_PLANS, { ...CHECKS, TST1: check });
    const label = JSON.stringify(check);
    assert.equal(routeOf(page, "TST1").textContent, "DCT DVC J60 HEC", label);
    openCard(page, dialog, "TST1");
    assert.equal(field(dialog, "check").hidden, true, label);
    assert.equal(field(dialog, "route").textContent, "DCT DVC J60 HEC", label);
    // the others are marked
    assert.equal(marksOf(routeOf(page, "TST2")).length, 2, label);
  }
  // a server from before the check
  const { page } = checkedOverview(CHECKED_PLANS, null);
  assert.equal(shownPlans(page).length, 6);
  assert.deepEqual(marksOf(page.querySelector("#ids-plans-rows")), []);
});

test("the feed's and the rules' text is set as text in the marks and the card (vzdv-work#100)", () => {
  const evil = "<img src=x onerror=alert(1)>";
  const plan = listed("TST1", "KDEN", "KASE", ["KDEN"], evil);
  const check = {
    level: "invalid", checked: 1, route: [{ text: evil, mark: "invalid" }], findings: [{ level: "invalid", wants: evil }],
    suggestion: { route: evil, revision_known: true, parts: [{ text: evil, changed: true }] },
    sources: [{ cite: evil, page: 1, name: evil, link: null }],
  };
  const { page, dialog } = checkedOverview([plan], { TST1: check });
  assert.deepEqual(marksOf(routeOf(page, "TST1"))[1], ["invalid", evil]);
  openCard(page, dialog, "TST1");
  assert.deepEqual(cardLines(dialog), [`Invalid ${evil}`, `Suggested: ${evil}`, `${evil}, page 1`]);
});

test("an airport's panel on the overview marks its plans, and the word opens the card (vzdv-work#100)", () => {
  const { page, dialog } = checkedOverview();
  const kden = addWidgetPanel(page, "KDEN");
  applySnapshot(page, { ...poll(CHECKED_PLANS, CHECKS), airports: { KDEN: widgetDetail("KDEN") } }, { asked: ["KDEN"] });
  const [first] = widgetRows(kden, "plans");
  assert.deepEqual(marksOf(field(first, "route")), [["invalid", " Invalid"], ["invalid", "DVC"]]);
});

// ---- the tooltip of a marked route (vzdv-work#140) ----

// The overview with the tooltip, in a window of 1000 by 600; every mark is 60 by 20 at 100, 200 and the tooltip 300 by 50.
function tipOverview(plans = CHECKED_PLANS, checks = CHECKS) {
  const listeners = {};
  const listen = (name, callback) => (listeners[name] ??= []).push(callback);
  const copied = [];
  const browser = {
    ...environment(),
    document: {
      addEventListener: listen, documentElement: { clientWidth: 1000, clientHeight: 600 },
      get activeElement() { return DOCUMENT.activeElement; },
    },
    addEventListener: listen,
    navigator: { clipboard: { writeText: async (text) => copied.push(text) } },
  };
  DOCUMENT.activeElement = null;
  const tip = new Element({ id: "ids-plan-tip" });
  Object.assign(tip, { offsetWidth: 300, offsetHeight: 50, open: false });
  tip.showPopover = ({ source }) => {
    assert.equal(tip.open, false);
    Object.assign(tip, { open: true, source });
  };
  tip.hidePopover = () => { tip.open = false; };
  for (const id of ["ids-plan-tip-lines", "ids-plan-tip-said"]) tip.appendChild(new Element({ id }));
  const { page, dialog } = checkedOverview(plans, checks, { environment: browser, tip });
  const fire = (name, event = {}) => {
    for (const callback of listeners[name] ?? []) callback({ target: page, pointerType: "mouse", ...event });
  };
  let under = page;
  const point = (target) => {
    fire("pointerover", { target, relatedTarget: under });
    under = target;
  };
  // a mark of a row: its word, or its first marked name
  const mark = (key, name = false) => {
    const found = name ? routeOf(page, key).querySelectorAll("[data-level]")[1] : field(planRow(page, key), "flag");
    found.getBoundingClientRect = () => ({ left: 100, top: 200, right: 160, bottom: 220 });
    return found;
  };
  // what a browser does with the focus: the events, then where it is
  const focusOn = (target) => {
    const from = DOCUMENT.activeElement;
    if (from) fire("focusout", { target: from, relatedTarget: target });
    DOCUMENT.activeElement = target;
    if (target) fire("focusin", { target, relatedTarget: from });
  };
  const tap = (target) => {
    fire("pointerover", { target, pointerType: "touch" });
    fire("pointerdown", { target, pointerType: "touch" });
    fire("pointerout", { target, pointerType: "touch", relatedTarget: null });
    if (target.getAttribute("data-field") === "flag") focusOn(target);
    bubble(target, "click");
  };
  const said = () => tip.children[0].children.map((line) => line.textContent.replace(/\s+/g, " ").trim());
  return { page, dialog, tip, browser, copied, fire, point, mark, focusOn, tap, said };
}

const TIP_LINES = ["Suggested: BAYLR6 TEHRU DVC J60 HEC", "DEN ATCT 2-1-2.a.(1), page 23"];

test("hovering the word or a marked name shows the suggested route, its change green, and the document (vzdv-work#140 AC1)", async () => {
  const { page, dialog, tip, browser, point, mark, said } = tipOverview();
  for (const name of [false, true]) {
    point(mark("TST1", name));
    // not for a pointer that only passes
    assert.equal(tip.open, false);
    await browser.tick(150);
    assert.equal(tip.open, true);
    assert.deepEqual(said(), TIP_LINES);
    const green = descendants(tip).filter((node) => node.className === "ids-rv-fix");
    assert.deepEqual(green.map((node) => node.textContent), ["BAYLR6 TEHRU"]);
    assert.equal(tip.querySelectorAll("[href]")[0].getAttribute("href"), DEN_ATCT.link);
    // under its mark, and the word is described by it
    assert.deepEqual([tip.style.left, tip.style.top], ["100px", "224px"]);
    assert.equal(tip.source, mark("TST1"));
    assert.equal(mark("TST1").getAttribute("aria-describedby"), "ids-plan-tip-lines");
    point(page);
    await browser.tick(300);
    assert.equal(tip.open, false);
    assert.equal(mark("TST1").getAttribute("aria-describedby"), null);
  }
  point(mark("TST2"));
  await browser.tick(150);
  assert.deepEqual(said(), ["Suggested: CONNR8 CONNR MMARY MMARY1", "ZDV preferred routes"]);
  // a click with the mouse opens the card, as before, and the tooltip makes way
  bubble(mark("TST2"), "click");
  assert.equal(tip.open, false);
  assert.equal(dialog.open, true);
  // the word has no second tooltip
  assert.equal(mark("TST1").getAttribute("title"), null);
});

test("the tooltip stays in the window: over a mark at the bottom, and left of the right edge (vzdv-work#140)", async () => {
  const { tip, browser, point, mark } = tipOverview();
  const word = mark("TST1");
  word.getBoundingClientRect = () => ({ left: 900, top: 570, right: 960, bottom: 590 });
  point(word);
  await browser.tick(150);
  assert.deepEqual([tip.style.left, tip.style.top], ["692px", "516px"]);
});

test("the keyboard's focus opens the tooltip and goes on into it, and Escape closes it (vzdv-work#140 AC1, AC4)", () => {
  const { page, dialog, tip, fire, focusOn, point, mark, said } = tipOverview();
  const word = mark("TST1");
  focusOn(word);
  assert.equal(tip.open, true);
  assert.deepEqual(said(), TIP_LINES);
  // the pointer, elsewhere, doesn't close it
  point(page);
  assert.equal(tip.open, true);
  const [copy] = tip.querySelectorAll("[data-copy]");
  focusOn(copy);
  assert.equal(tip.open, true);
  fire("keydown", { key: "Tab" });
  assert.equal(tip.open, true);
  // the focus is back at the word, which doesn't open it again
  word.focus = () => focusOn(word);
  fire("keydown", { key: "Escape" });
  assert.equal(tip.open, false);
  assert.equal(DOCUMENT.activeElement, word);
  // another row's word, then out of the list
  focusOn(mark("TST2"));
  assert.deepEqual(said()[1], "ZDV preferred routes");
  focusOn(field(planRow(page, "TST2"), "hide"));
  assert.equal(tip.open, false);
  assert.equal(dialog.open, false);
});

test("Tab goes from the word into the tooltip, and Shift+Tab from its first control back (vzdv-work#140 AC1)", () => {
  const { tip, fire, focusOn, mark } = tipOverview();
  const word = mark("TST1");
  focusOn(word);
  const [copy] = tip.querySelectorAll("[data-copy]");
  const [link] = tip.querySelectorAll("[href]");
  for (const node of [word, copy, link]) node.focus = () => focusOn(node);
  // true when the script moved the focus instead of the browser
  const tab = (shiftKey = false) => {
    let moved = false;
    fire("keydown", { key: "Tab", shiftKey, preventDefault: () => { moved = true; } });
    return moved;
  };
  assert.equal(tab(), true);
  assert.equal(DOCUMENT.activeElement, copy);
  assert.equal(tip.open, true);
  // the browser goes on from there, and back to there
  assert.equal(tab(), false);
  focusOn(link);
  assert.equal(tab(), false);
  assert.equal(tab(true), false);
  focusOn(copy);
  assert.equal(tab(true), true);
  assert.equal(DOCUMENT.activeElement, word);
  assert.equal(tip.open, true);
  assert.equal(tab(true), false);
  // closed, the word is as any other
  fire("keydown", { key: "Escape" });
  assert.equal(tab(), false);
});

test("a tap on a mark opens the tooltip and not the card, and a tap elsewhere closes it (vzdv-work#140 AC1)", () => {
  const { page, dialog, tip, fire, tap, mark, said } = tipOverview();
  for (const name of [false, true]) {
    tap(mark("TST1", name));
    assert.equal(tip.open, true);
    assert.deepEqual(said(), TIP_LINES);
    // a second tap closes it, or one elsewhere
    if (name) tap(page);
    else tap(mark("TST1"));
    assert.equal(tip.open, false);
  }
  assert.equal(dialog.open, false);
  // the keyboard still opens the card from the word, also after a tap that became a scroll
  fire("pointerdown", { target: mark("TST1"), pointerType: "touch" });
  fire("keydown", { key: "Enter" });
  bubble(mark("TST1"), "click");
  assert.equal(dialog.open, true);
  dialog.close();
  // and a tap on the callsign
  tap(field(planRow(page, "TST1"), "callsign"));
  assert.equal(dialog.open, true);
});

test("the tooltip stays open while the pointer moves onto it (vzdv-work#140 AC2)", async () => {
  const { page, tip, browser, point, mark, fire } = tipOverview();
  point(mark("TST1"));
  await browser.tick(150);
  // over the gap between them, onto the tooltip and its button
  point(page);
  assert.equal(browser.timers.size, 1);
  point(tip);
  assert.equal(browser.timers.size, 0);
  point(tip.querySelectorAll("[data-copy]")[0]);
  assert.equal(browser.timers.size, 0);
  assert.equal(tip.open, true);
  // off it: going on over the page doesn't put the closing off
  point(page);
  const [closing] = browser.timers.keys();
  point(field(planRow(page, "TST3"), "callsign"));
  assert.deepEqual([...browser.timers.keys()], [closing]);
  await browser.tick(300);
  assert.equal(tip.open, false);
  // out of the window
  point(mark("TST1"));
  await browser.tick(150);
  fire("pointerout", { relatedTarget: null });
  await browser.tick(300);
  assert.equal(tip.open, false);
});

test("Escape closes a tooltip under the pointer, which stays closed until the pointer comes back (vzdv-work#140 AC4)", async () => {
  const { page, tip, browser, point, mark, fire } = tipOverview();
  const word = mark("TST1");
  point(word);
  await browser.tick(150);
  fire("keydown", { key: "Escape" });
  assert.equal(tip.open, false);
  // onto the word's icon
  point(word.children[0]);
  assert.equal(browser.timers.size, 0);
  point(page);
  point(word);
  await browser.tick(150);
  assert.equal(tip.open, true);
});

test("the tooltip's button copies exactly the suggested route, also one shown in part (vzdv-work#140 AC3)", async () => {
  const whole = "BAYLR6 TEHRU DVC J60 HEC J9 AAAAA DCT BBBBB DCT CCCCC";
  const long = {
    ...CHECKS.TST2,
    suggestion: {
      route: whole, revision_known: true,
      parts: [["BAYLR6", true], ["TEHRU", true], ["DVC", false], ["J60", false], ["…", false]].map(([text, changed]) => ({ text, changed })),
    },
  };
  const { tip, browser, copied, point, mark, said } = tipOverview(CHECKED_PLANS, { ...CHECKS, TST2: long });
  const status = tip.children[1];
  for (const [key, route] of [["TST1", "BAYLR6 TEHRU DVC J60 HEC"], ["TST2", whole]]) {
    point(mark(key));
    await browser.tick(150);
    const [button] = tip.querySelectorAll("[data-copy]");
    // a click on its icon
    bubble(button.children[0], "click");
    await settle();
    assert.equal(copied.at(-1), route);
    assert.equal(button.getAttribute("data-said"), "Copied");
    assert.equal(status.textContent, `Copied: ${route}`);
    assert.equal(tip.open, true);
    await browser.tick(1500);
    assert.equal(button.getAttribute("data-said"), null);
  }
  assert.equal(copied.length, 2);
  assert.equal(said()[0], "Suggested: BAYLR6 TEHRU DVC J60 …");
});

test("without a suggested route the tooltip says what is wrong and names the document (vzdv-work#140 AC5)", async () => {
  const none = { ...CHECKS.TST1, suggestion: null };
  const several = { ...none, no_suggestion: "20 SIDs fit" };
  const { tip, browser, point, mark, said } = tipOverview(CHECKED_PLANS, { ...CHECKS, TST1: none, TST2: several });
  point(mark("TST1"));
  await browser.tick(150);
  assert.deepEqual(said(), ["Invalid No West RNAV SID", "DEN ATCT 2-1-2.a.(1), page 23"]);
  assert.equal(tip.querySelectorAll("[data-copy]").length, 0);
  point(mark("TST2"));
  await browser.tick(150);
  assert.deepEqual(said(), ["Invalid No West RNAV SID", "No single route: 20 SIDs fit", "DEN ATCT 2-1-2.a.(1), page 23"]);
});

test("a refresh keeps the tooltip and its button, brings it up to date, and closes it with its mark (vzdv-work#140)", async () => {
  const { page, tip, browser, point, mark, said } = tipOverview();
  point(mark("TST1"));
  await browser.tick(150);
  const [button] = tip.querySelectorAll("[data-copy]");
  applySnapshot(page, poll(CHECKED_PLANS, CHECKS));
  assert.equal(tip.open, true);
  assert.equal(tip.querySelectorAll("[data-copy]")[0], button);
  const other = { ...CHECKS.TST1, suggestion: suggestion("ROCKI7 DVC J60 HEC", ["ROCKI7"]) };
  applySnapshot(page, poll(CHECKED_PLANS, { ...CHECKS, TST1: other }));
  assert.equal(said()[0], "Suggested: ROCKI7 DVC J60 HEC");
  applySnapshot(page, poll(CHECKED_PLANS, { ...CHECKS, TST1: { level: "checked", checked: 3 } }));
  assert.equal(tip.open, false);
  // the flight leaves the feed while the pointer is on its way
  point(page);
  point(mark("TST2"));
  applySnapshot(page, poll(CHECKED_PLANS.filter(({ key }) => key !== "TST2"), CHECKS));
  await browser.tick(150);
  assert.equal(tip.open, false);
});

test("scrolling closes a hovered tooltip, and one with the focus follows its mark while that is seen (vzdv-work#140)", async () => {
  const { page, tip, browser, point, mark, focusOn, fire } = tipOverview();
  const word = mark("TST1");
  point(word);
  await browser.tick(150);
  // a box that doesn't hold the list
  fire("scroll", { target: { contains: () => false } });
  assert.equal(tip.open, true);
  fire("scroll");
  assert.equal(tip.open, false);
  focusOn(word);
  word.getBoundingClientRect = () => ({ left: 100, top: 40, right: 160, bottom: 60 });
  fire("scroll");
  assert.equal(tip.style.top, "64px");
  word.getBoundingClientRect = () => ({ left: 100, top: -30, right: 160, bottom: -10 });
  fire("scroll", { target: page });
  assert.equal(tip.open, false);
});

test("the keyboard's focus on a word out of view: the tooltip waits while the browser scrolls there (vzdv-work#140)", () => {
  const { page, tip, mark, focusOn, fire } = tipOverview();
  const word = mark("TST1");
  const at = (top) => { word.getBoundingClientRect = () => ({ left: 100, top, right: 160, bottom: top + 20 }); };
  at(900);
  focusOn(word);
  for (const top of [900, 750, 590, 300]) {
    at(top);
    fire("scroll", { target: page });
    assert.equal(tip.open, true, `${top}`);
  }
  assert.equal(tip.style.top, "324px");
  // once it was in view, it closes when it leaves
  at(-30);
  fire("scroll", { target: page });
  assert.equal(tip.open, false);
});

// ---- the aircraft in the flight plan lists (vzdv-work#122) ----

test("a list shows each plan's aircraft type and equipment suffix as filed, and follows an amended one (vzdv-work#122 AC1, AC2)", () => {
  const page = hidingOverview(storage());
  const prototype = page.querySelector("#ids-plans-template").content.firstElementChild;
  prototype.appendChild(new Element({ "data-field": "aircraft" }));
  const plan = (key, aircraft_type, equipment_suffix) => ({
    ...listed(key, "KDEN", "KSFO", ["KDEN"]), details: { ...NO_DETAILS, aircraft_type, equipment_suffix },
  });
  const plans = [plan("TST1", "B738", "L"), plan("TST2", "C172", ""), plan("TST3", "", "G"), plan("TST4", "", "")];
  const aircraft = () => plans.map(({ key }) => field(planRow(page, key), "aircraft").textContent);
  applySnapshot(page, snapshot(list(), { plans }));
  assert.deepEqual(aircraft(), ["B738/L", "C172", "/G", "—"]);
  plans[1] = plan("TST2", "C172", "U");
  applySnapshot(page, snapshot(list(), { plans }));
  assert.deepEqual(aircraft(), ["B738/L", "C172/U", "/G", "—"]);
});
