const test = require("node:test");
const assert = require("node:assert/strict");
const { FILTER_STORAGE_KEY, emptyText, setUp } = require("../../static/ids_routes.js");
const overview = require("../../static/ids_page.js");

// An element with what the script uses of one. `data-` attributes are its dataset, as in a browser.
class Element {
  constructor(tag, attributes = {}, children = []) {
    Object.assign(this, { tag, attributes: { ...attributes }, children, dataset: {}, listeners: {}, classes: new Set() });
    for (const [name, value] of Object.entries(attributes)) {
      if (name.startsWith("data-")) this.dataset[name.slice(5).replace(/-(.)/g, (_, letter) => letter.toUpperCase())] = value;
    }
    this.id = attributes.id ?? "";
    this.hidden = false;
    this.disabled = false;
    this.text = "";
    this.classList = { toggle: (name, on) => (on ? this.classes.add(name) : this.classes.delete(name)) };
  }

  get textContent() {
    return this.text;
  }

  set textContent(value) {
    this.text = String(value);
  }

  // a select has only the values of its options
  get value() {
    return this.chosen ?? "";
  }

  set value(value) {
    this.chosen = this.options.includes(value) ? value : "";
  }

  setAttribute(name, value) {
    this.attributes[name] = value;
  }

  // `tag`, `#id`, `[name]`, `[name="value"]` and these together
  matches(selector) {
    const [, tag, id, rest] = selector.match(/^([a-z]*)(?:#([\w-]+))?((?:\[[^\]]+\])*)$/) ?? assert.fail(selector);
    const wanted = [...rest.matchAll(/\[([\w-]+)(?:="([^"]*)")?\]/g)];
    return (!tag || tag === this.tag) && (!id || id === this.id)
      && wanted.every(([, name, value]) => (value === undefined ? name in this.attributes : this.attributes[name] === value));
  }

  querySelectorAll(selector) {
    return this.children.flatMap((child) => [...(child.matches(selector) ? [child] : []), ...child.querySelectorAll(selector)]);
  }

  querySelector(selector) {
    return this.querySelectorAll(selector)[0] ?? null;
  }

  addEventListener(name, listener) {
    (this.listeners[name] ??= []).push(listener);
  }

  dispatch(name, event = {}) {
    const sent = { prevented: false, preventDefault() { this.prevented = true; }, ...event };
    for (const listener of this.listeners[name] ?? []) listener(sent);
    return sent;
  }

  focus() {
    Element.focused = this;
  }
}

const element = (tag, attributes, children) => new Element(tag, attributes, children);

const FLIGHTS = [
  { key: "TST101", dep: "KDEN", arr: "", level: "invalid" },
  { key: "TST102", dep: "", arr: "KDEN", level: "warning" },
  { key: "TST103", dep: "KASE", arr: "KDEN", level: "preferred_route" },
  { key: "TST104", dep: "KCOS", arr: "", level: "checked" },
  { key: "TST105", dep: "KGXY", arr: "", level: "could_not_validate" },
];

// What the server puts in the list, on the page and again at a refresh.
function table(flights, typed) {
  const rows = (flights ?? []).map(({ key, dep, arr, level }) =>
    element("tbody", { "data-key": key, "data-dep": dep, "data-arr": arr, "data-level": level }));
  return [
    element("table", { "data-known": String(flights !== null) }, [
      element("tbody", { id: "ids-rv-typed" }, typed ? [element("tr")] : []),
      ...rows,
    ]),
    element("div", { "data-empty": "" }, [element("p", { "data-empty-title": "" }), element("p", { "data-empty-text": "" })]),
  ];
}

function fixture({ flights = FLIGHTS, typed = false, airport = "", saved, rules = true, wide = true, address, blocked = false } = {}) {
  const store = new Map(saved === undefined ? [] : [[FILTER_STORAGE_KEY, saved]]);
  const storage = { getItem: (key) => store.get(key) ?? null, setItem: (key, value) => store.set(key, value) };
  const window = element("window");
  window.matchMedia = (query) => ({ matches: query === "(min-width: 768px)" && wide });
  const location = { href: address ?? `https://example.com/ids/routes${airport ? `?airport=${airport}` : ""}` };
  const history = { state: { kept: true }, replaceState: (state, _, url) => { location.href = String(url); history.state = state; } };

  const select = element("select", {
    id: "ids-rv-airports", "data-airport": airport,
    "data-presets": JSON.stringify({ D01: ["KDEN", "KAPA"], COS: ["KCOS"], GJT: ["KGJT"] }),
    "data-towered": JSON.stringify(["KDEN", "KCOS", "KASE"]),
  });
  select.options = [...(airport ? ["airport"] : []), "all", "towered", "D01", "COS", "GJT"];
  select.hidden = true;
  const count = (key) => element("span", { "data-count": key });
  const tabs = ["findings", "could_not_validate", "all"].map((key) => element("button",
    { role: "tab", id: `ids-rv-tab-${key}`, "data-tab": key, "aria-selected": String(key === "all") }, [count(key)]));
  const button = element("button", { id: "ids-rv-submit" });
  button.textContent = "Check route";
  const page = element("div", { id: "ids-rv-page", "data-rules": String(rules) }, [
    element("p", { id: "ids-status" }), element("p", { id: "ids-warning" }),
    ...["all", "invalid", "warning", "preferred_route", "checked", "could_not_validate"].map(count),
    element("span", { "data-count-noun": "" }), element("span", { "data-count-where": "" }),
    select,
    element("details", { id: "ids-rv-check" }),
    element("form", { id: "ids-rv-form" }, [
      button, element("input", { id: "ids-rv-form-airport" }), element("a", { id: "ids-rv-clear" }),
    ]),
    ...tabs,
    element("div", { id: "ids-rv-list" }, table(flights, typed)),
  ]);
  // with storage blocked the page has none
  setUp(page, { storage: blocked ? null : storage, location, history, window });
  const find = (selector) => page.querySelector(selector);
  return {
    page, select, storage, location, history, window, tabs, button, find,
    choose(set) {
      select.value = set;
      select.dispatch("change");
    },
    // htmx puts the answer in the list, keeping the typed route's block
    refresh(flights) {
      const list = find("#ids-rv-list");
      const kept = find("#ids-rv-typed").children;
      list.children = table(flights, false);
      find("#ids-rv-typed").children = kept;
      list.dispatch("htmx:afterSwap");
    },
    shown: () => page.querySelectorAll("tbody[data-level]").filter((row) => !row.hidden).map((row) => row.dataset.key),
    number: (key) => page.querySelectorAll(`[data-count="${key}"]`).map((number) => number.textContent),
    saved: () => JSON.parse(store.get(FILTER_STORAGE_KEY) ?? "null"),
    empty: () => (find("[data-empty]").hidden ? null
      : [find("[data-empty-title]"), find("[data-empty-text]")].filter((line) => !line.hidden).map((line) => line.textContent)),
  };
}

const ALL = FLIGHTS.map((flight) => flight.key);

test("starts at the flights with a finding, with the count of every level", () => {
  const page = fixture();
  assert.deepEqual(page.shown(), ["TST101", "TST102", "TST103"]);
  assert.equal(page.empty(), null);
  assert.deepEqual(page.tabs.map((tab) => tab.attributes["aria-selected"]), ["true", "false", "false"]);
  assert.deepEqual(page.number("findings"), ["3"]);
  assert.deepEqual(page.number("could_not_validate"), ["1", "1"]);
  assert.deepEqual(page.number("all"), ["5", "5"]);
  assert.deepEqual(["invalid", "warning", "preferred_route", "checked"].map((key) => page.number(key)[0]), ["1", "1", "1", "1"]);
  assert.equal(page.find("[data-count-where]").textContent, "on the IDS lists");
});

test("a tab is chosen by a click and with the arrow keys, Home and End", () => {
  const page = fixture();
  const [findings, unknown, all] = page.tabs;
  const chosen = (tab) => {
    assert.deepEqual(page.tabs.map((each) => each.attributes["aria-selected"]), page.tabs.map((each) => String(each === tab)));
    assert.deepEqual(page.tabs.map((each) => each.tabIndex), page.tabs.map((each) => (each === tab ? 0 : -1)));
    assert.deepEqual(page.tabs.map((each) => each.classes.has("active")), page.tabs.map((each) => each === tab));
    assert.equal(page.find("#ids-rv-list").attributes["aria-labelledby"], tab.id);
  };
  chosen(findings);
  unknown.dispatch("click");
  chosen(unknown);
  assert.deepEqual(page.shown(), ["TST105"]);
  for (const [from, key, to] of [
    [unknown, "ArrowRight", all], [all, "ArrowRight", findings], [findings, "ArrowLeft", all], [all, "ArrowLeft", unknown],
    [unknown, "Home", findings], [findings, "End", all],
  ]) {
    assert.ok(from.dispatch("keydown", { key }).prevented, key);
    chosen(to);
    assert.equal(Element.focused, to);
  }
  assert.deepEqual(page.shown(), ALL);
  // the other keys stay the browser's
  assert.ok(!all.dispatch("keydown", { key: "Tab" }).prevented);
  chosen(all);
});

test("lists and counts the flights of the airports chosen on the overview, at either end", () => {
  assert.equal(FILTER_STORAGE_KEY, overview.FILTER_STORAGE_KEY);
  const page = fixture({ saved: JSON.stringify({ traffic: false, set: "D01" }) });
  assert.equal(page.select.value, "D01");
  assert.equal(page.select.hidden, false);
  assert.deepEqual(page.shown(), ["TST101", "TST102", "TST103"]);
  assert.deepEqual(page.number("all"), ["3", "3"]);
  assert.deepEqual(page.number("could_not_validate"), ["0", "0"]);
  assert.equal(page.find("[data-count-where]").textContent, "to or from the airports of D01");
  // nothing is written until something is chosen
  assert.deepEqual(page.saved(), { traffic: false, set: "D01" });
});

test("a choice here is the overview's at its next load, with its other switch as it was", () => {
  const page = fixture({ saved: JSON.stringify({ traffic: false, set: "all" }) });
  page.choose("towered");
  assert.deepEqual(page.saved(), { traffic: false, set: "towered" });
  assert.deepEqual(page.number("all"), ["4", "4"]);
  assert.equal(page.find("[data-count-where]").textContent, "to or from towered airports");
  page.choose("COS");
  assert.deepEqual(page.number("all"), ["1", "1"]);
  assert.equal(page.find("[data-count-noun]").textContent, "flight plan");
  // the overview's defaults where it kept nothing
  const first = fixture();
  first.choose("COS");
  assert.deepEqual(first.saved(), { traffic: true, set: "COS" });
  assert.equal(first.location.href, "https://example.com/ids/routes");
});

test("a kept choice that is broken or no longer offered is all airports", () => {
  for (const saved of ["{", "null", "7", '{"set":3}', '{"traffic":true,"set":"XYZ"}', '{"set":"airport"}']) {
    const page = fixture({ saved });
    assert.equal(page.select.value, "all", saved);
    assert.deepEqual(page.number("all"), ["5", "5"], saved);
  }
  // storage blocked: the choice still works
  const page = fixture();
  page.storage.setItem = page.storage.getItem = () => { throw new Error("blocked"); };
  page.choose("COS");
  assert.deepEqual(page.number("all"), ["1", "1"]);
});

test("the airport of the address comes before the kept choice and is never kept", () => {
  const saved = JSON.stringify({ traffic: true, set: "COS" });
  const address = "https://example.com/ids/routes?departure=KDEN&route=DVC+J60&airport=KASE";
  const page = fixture({ airport: "KASE", saved, address });
  assert.equal(page.select.value, "airport");
  assert.deepEqual(page.shown(), ["TST103"]);
  assert.equal(page.find("[data-count-where]").textContent, "to or from KASE");
  assert.deepEqual(page.saved(), { traffic: true, set: "COS" });
  assert.equal(page.location.href, address);

  // another choice takes it out of the address, the form and the link that clears it
  page.choose("D01");
  assert.deepEqual(page.saved(), { traffic: true, set: "D01" });
  assert.equal(page.location.href, "https://example.com/ids/routes?departure=KDEN&route=DVC+J60");
  assert.deepEqual(page.history.state, { kept: true });
  assert.equal(page.find("#ids-rv-form-airport").disabled, true);
  assert.equal(page.find("#ids-rv-clear").attributes.href, "/ids/routes");
  assert.deepEqual(page.number("all"), ["3", "3"]);

  // and chosen again it is back, and still not kept
  page.choose("airport");
  assert.equal(page.location.href, "https://example.com/ids/routes?departure=KDEN&route=DVC+J60&airport=KASE");
  assert.equal(page.find("#ids-rv-form-airport").disabled, false);
  assert.equal(page.find("#ids-rv-clear").attributes.href, "/ids/routes?airport=KASE");
  assert.deepEqual(page.saved(), { traffic: true, set: "D01" });
  assert.deepEqual(page.shown(), ["TST103"]);
});

test("one airport, the airports of a TRACON or all, with and without storage; a typed route is under each", () => {
  const flights = [
    { key: "TST201", dep: "KDEN", arr: "", level: "invalid" },
    { key: "TST202", dep: "KCOS", arr: "", level: "invalid" },
    { key: "TST203", dep: "KGJT", arr: "KDEN", level: "invalid" },
    { key: "TST204", dep: "", arr: "KGJT", level: "invalid" },
  ];
  const typed = (page) => page.find("#ids-rv-typed").children.length === 1 && !page.find("table").hidden;
  const all = flights.map((flight) => flight.key);
  for (const blocked of [false, true]) {
    // from the link on KDEN's page, and with the dropdown all of them again
    const page = fixture({ flights, typed: true, airport: "KDEN", blocked });
    assert.deepEqual(page.shown(), ["TST201", "TST203"]);
    assert.ok(typed(page));
    for (const [set, shown] of [["all", all], ["D01", ["TST201", "TST203"]], ["COS", ["TST202"]], ["GJT", ["TST203", "TST204"]], ["all", all]]) {
      page.choose(set);
      assert.deepEqual(page.shown(), shown, set);
      assert.deepEqual(page.number("all"), [String(shown.length), String(shown.length)]);
      assert.ok(typed(page));
      assert.equal(page.saved()?.set, blocked ? undefined : set);
    }
    // and from the button on /ids, with the choice made there
    const next = fixture({ flights, saved: JSON.stringify({ traffic: true, set: "D01" }), blocked });
    assert.equal(next.select.value, blocked ? "all" : "D01");
    assert.deepEqual(next.shown(), blocked ? all : ["TST201", "TST203"]);
  }
});

test("a refresh keeps the tab, the airports and the typed route, and counts anew", () => {
  const page = fixture({ typed: true });
  page.choose("COS");
  page.tabs[2].dispatch("click");
  assert.deepEqual(page.shown(), ["TST104"]);
  page.refresh([
    { key: "TST106", dep: "KCOS", arr: "KDEN", level: "invalid" },
    { key: "TST101", dep: "KDEN", arr: "", level: "invalid" },
    { key: "TST104", dep: "KCOS", arr: "", level: "could_not_validate" },
  ]);
  assert.deepEqual(page.shown(), ["TST106", "TST104"]);
  assert.deepEqual(page.number("all"), ["2", "2"]);
  assert.deepEqual(page.number("findings"), ["1"]);
  assert.equal(page.tabs[2].attributes["aria-selected"], "true");
  assert.equal(page.find("#ids-rv-typed").children.length, 1);
  assert.equal(page.find("[data-count-where]").textContent, "to or from the airports of COS");
});

test("a typed route shows on every tab and for all airports, and counts as no flight", () => {
  const page = fixture({ typed: true, flights: [FLIGHTS[4]] });
  assert.equal(page.find("table").hidden, false);
  assert.deepEqual(page.shown(), []);
  assert.deepEqual(page.number("all"), ["1", "1"]);
  // with the line about the tab without flights
  assert.equal(page.empty()[0], "No filed route breaks a confirmed rule right now.");
  page.choose("GJT");
  assert.equal(page.find("table").hidden, false);
  assert.deepEqual(page.empty(), ["No flight plans to or from the airports of GJT."]);
  assert.equal(fixture({ flights: [FLIGHTS[4]] }).find("table").hidden, true);
});

test("a tab without flights says why", () => {
  assert.deepEqual(fixture({ flights: [] }).empty(), ["No flight plans on the IDS lists."]);
  assert.deepEqual(fixture({ flights: [], airport: "KASE" }).empty(), ["No flight plans to or from KASE."]);
  const page = fixture({ flights: [FLIGHTS[3], FLIGHTS[3], FLIGHTS[4]] });
  assert.deepEqual(page.empty(), [
    "No filed route breaks a confirmed rule right now.",
    "2 flight plans were checked against at least one rule. 1 could not be validated: see “Could not validate”.",
  ]);
  const checked = fixture({ flights: [FLIGHTS[3]] });
  assert.deepEqual(checked.empty()[1], "1 flight plan was checked against at least one rule.");
  checked.tabs[1].dispatch("click");
  assert.deepEqual(checked.empty(), ["Each of these flight plans was checked against at least one rule."]);
  const counts = { all: 23, could_not_validate: 23 };
  assert.deepEqual(emptyText({ known: true, rules: false, tab: "findings", counts, where: "on the IDS lists" }), [
    "No findings: no rules loaded.", "All 23 flight plans are under “Could not validate”.",
  ]);
  assert.equal(fixture({ rules: false, flights: [FLIGHTS[4]] }).empty()[1], "The flight plan is under “Could not validate”.");
});

test("without the feed every number is unknown, on each tab, until a refresh has it", () => {
  const page = fixture({ flights: null });
  for (const tab of page.tabs) {
    tab.dispatch("click");
    assert.deepEqual(page.empty(), ["Unknown: the VATSIM data feed can't be read right now."]);
  }
  for (const key of ["all", "invalid", "findings", "could_not_validate"]) assert.ok(page.number(key).every((number) => number === "?"), key);
  page.refresh(FLIGHTS);
  assert.equal(page.empty(), null);
  assert.deepEqual(page.number("all"), ["5", "5"]);
});

test("a refresh that fails says so, and one without access is the last", () => {
  const page = fixture();
  const list = page.find("#ids-rv-list");
  const answered = (status) => list.dispatch("htmx:afterRequest", { detail: { successful: status === 200, xhr: { status } } });
  answered(200);
  assert.equal(page.find("#ids-warning").textContent, "");
  answered(0);
  assert.equal(page.find("#ids-warning").textContent, "IDS refresh failed. Retrying automatically. Displaying last available data; it may be stale.");
  assert.equal(page.find("#ids-warning").hidden, false);
  assert.equal(page.find("#ids-status").className, "text-warning");
  assert.ok(!list.dispatch("htmx:beforeRequest").prevented);
  answered(403);
  assert.match(page.find("#ids-warning").textContent, /^IDS access or session expired\. .* Automatic updates stopped\. /);
  assert.ok(list.dispatch("htmx:beforeRequest").prevented);
  assert.deepEqual(page.shown(), ["TST101", "TST102", "TST103"]);
});

test("the form is open where there is room, and its button says that the check runs", () => {
  assert.equal(fixture({ wide: false }).find("#ids-rv-check").open, undefined);
  const page = fixture();
  assert.equal(page.find("#ids-rv-check").open, true);
  page.find("#ids-rv-form").dispatch("submit");
  assert.equal(page.button.textContent, "Checking…");
  page.window.dispatch("pageshow");
  assert.equal(page.button.textContent, "Check route");
});
