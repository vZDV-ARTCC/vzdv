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

  // only the element itself: what stands in a button is not in this page
  closest(selector) {
    return this.matches(selector) ? this : null;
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

  scrollIntoView() {
    Element.scrolledTo = this;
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
const VFR = { key: "TST106", dep: "KASE", arr: "", level: "vfr" };

// What the server puts in the list, on the page and again at a refresh.
function table(flights, typed) {
  const rows = (flights ?? []).map(({ key, dep, arr, level, copy }) =>
    element("tbody", { "data-key": key, "data-dep": dep, "data-arr": arr, "data-level": level },
      copy ? [element("button", { "data-copy": copy })] : []));
  return [
    element("table", { "data-known": String(flights !== null) }, [
      element("tbody", { id: "ids-rv-typed" }, typed ? [element("tr")] : []),
      ...rows,
    ]),
    element("div", { "data-empty": "" }, [element("p", { "data-empty-title": "" }), element("p", { "data-empty-text": "" })]),
  ];
}

function fixture({ flights = FLIGHTS, typed = false, airport = "", flight = "", saved, rules = true, address, blocked = false, clipboard } = {}) {
  const store = new Map(saved === undefined ? [] : [[FILTER_STORAGE_KEY, saved]]);
  const storage = { getItem: (key) => store.get(key) ?? null, setItem: (key, value) => store.set(key, value) };
  const window = element("window");
  Object.assign(window, { scrollX: 0, scrollY: 0, timers: new Map() });
  window.scrollTo = (x, y) => Object.assign(window, { scrollX: x, scrollY: y });
  window.setTimeout = (then) => { const id = window.timers.size + 1; window.timers.set(id, then); return id; };
  window.clearTimeout = (id) => window.timers.set(id, null);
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
  const page = element("div", { id: "ids-rv-page", "data-rules": String(rules), "data-flight": flight }, [
    element("p", { id: "ids-status" }), element("p", { id: "ids-warning" }),
    ...["all", "invalid", "preferred_route", "checked", "could_not_validate"].map(count),
    ...["warning", "vfr"].map((key) => element("span", { "data-count-part": key }, [count(key)])),
    element("p", { id: "ids-rv-said" }),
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
  setUp(page, { storage: blocked ? null : storage, location, history, clipboard, window });
  const find = (selector) => page.querySelector(selector);
  return {
    page, select, storage, location, history, window, tabs, button, find,
    choose(set) {
      select.value = set;
      select.dispatch("change");
    },
    // a click on the flight's button, where Enter, the space bar and a tap end too
    async copy(key) {
      const button = find(`tbody[data-key="${key}"]`).children[0];
      find("#ids-rv-list").dispatch("click", { target: button });
      await new Promise(setImmediate);
      return button;
    },
    // the time a button says what it did is over
    later() {
      for (const then of window.timers.values()) then?.();
      window.timers.clear();
    },
    // htmx puts the answer in the list, keeping the typed route's block; `scrolls` is where that leaves the page
    refresh(flights, scrolls = window.scrollY) {
      const list = find("#ids-rv-list");
      list.dispatch("htmx:beforeSwap");
      window.scrollY = scrolls;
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

test("starts at all flight plans, with the count of every level (vzdv-work#122 AC4)", () => {
  const page = fixture();
  assert.deepEqual(page.shown(), ALL);
  assert.equal(page.empty(), null);
  assert.deepEqual(page.tabs.map((tab) => tab.attributes["aria-selected"]), ["false", "false", "true"]);
  assert.deepEqual(page.number("findings"), ["3"]);
  assert.deepEqual(page.number("could_not_validate"), ["1", "1"]);
  assert.deepEqual(page.number("all"), ["5", "5"]);
  assert.deepEqual(["invalid", "warning", "preferred_route", "checked"].map((key) => page.number(key)[0]), ["1", "1", "1", "1"]);
  assert.equal(page.find("[data-count-where]").textContent, "on the IDS lists");
});

test("a VFR flight plan is only on the tab with all, and VFR and Warning are only named when there is one", () => {
  const named = (page) => ["warning", "vfr"].filter((key) => !page.find(`[data-count-part="${key}"]`).hidden);
  const page = fixture({ flights: [...FLIGHTS, VFR] });
  const onTabs = page.tabs.map((tab) => {
    tab.dispatch("click");
    return page.shown().includes("TST106");
  });
  assert.deepEqual(onTabs, [false, false, true]);
  assert.deepEqual(page.number("vfr"), ["1"]);
  assert.deepEqual(named(page), ["warning", "vfr"]);
  // counted for the chosen airports, and anew at a refresh
  page.choose("COS");
  assert.deepEqual(named(page), []);
  page.choose("all");
  page.refresh([VFR]);
  assert.deepEqual(named(page), ["vfr"]);
  page.refresh(null);
  assert.deepEqual(named(page), []);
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
  chosen(all);
  findings.dispatch("click");
  chosen(findings);
  assert.deepEqual(page.shown(), ["TST101", "TST102", "TST103"]);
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
  // one that isn't where the page starts
  page.tabs[1].dispatch("click");
  page.refresh([
    { key: "TST106", dep: "KCOS", arr: "KDEN", level: "invalid" },
    { key: "TST104", dep: "KCOS", arr: "", level: "could_not_validate" },
  ]);
  assert.equal(page.tabs[1].attributes["aria-selected"], "true");
  assert.deepEqual(page.shown(), ["TST104"]);
});

test("a refresh leaves the page where it was scrolled to", () => {
  const page = fixture();
  page.window.scrollTo(3, 640);
  // the browser moved it, because what it held on to is gone
  page.refresh([FLIGHTS[0]], 75);
  assert.deepEqual([page.window.scrollX, page.window.scrollY], [3, 640]);
  // and nothing is scrolled that did not move
  page.window.scrollTo = () => assert.fail("scrolled");
  page.refresh(FLIGHTS);
});

test("the button copies the suggested route and says so for a moment, after a refresh too", async () => {
  const copied = [];
  const flights = [{ ...FLIGHTS[0], copy: "BAYLR6 TEHRU DVC" }, { ...FLIGHTS[1], copy: "CONNR8 CONNR DBL" }];
  const page = fixture({ flights, clipboard: { writeText: async (text) => { copied.push(text); } } });
  const said = () => page.find("#ids-rv-said").textContent;
  const button = await page.copy("TST101");
  assert.deepEqual(copied, ["BAYLR6 TEHRU DVC"]);
  assert.equal(button.dataset.said, "Copied");
  assert.equal(said(), "Copied: BAYLR6 TEHRU DVC");
  page.later();
  assert.ok(!("said" in button.dataset));
  assert.equal(said(), "");

  // the buttons a refresh brought are new ones
  page.refresh(flights);
  const next = await page.copy("TST102");
  assert.deepEqual(copied, ["BAYLR6 TEHRU DVC", "CONNR8 CONNR DBL"]);
  assert.equal(next.dataset.said, "Copied");
  // a click beside a button copies nothing
  page.find("#ids-rv-list").dispatch("click", { target: page.find("table") });
  assert.equal(copied.length, 2);
});

test("a route that can't be copied is not said to be", async () => {
  const flights = [{ ...FLIGHTS[0], copy: "BAYLR6 TEHRU DVC" }];
  const refused = { writeText: async () => { throw new Error("not allowed"); } };
  // the browser refuses, or has no clipboard for a page without https
  for (const clipboard of [refused, undefined]) {
    const page = fixture({ flights, clipboard });
    const button = await page.copy("TST101");
    assert.equal(button.dataset.said, "Not copied");
    assert.equal(page.find("#ids-rv-said").textContent, "Not copied: BAYLR6 TEHRU DVC");
  }
});

test("a typed route shows on every tab and for all airports, and counts as no flight", () => {
  const page = fixture({ typed: true, flights: [FLIGHTS[4]] });
  page.tabs[0].dispatch("click");
  assert.equal(page.find("table").hidden, false);
  assert.deepEqual(page.shown(), []);
  assert.deepEqual(page.number("all"), ["1", "1"]);
  // with the line about the tab without flights
  assert.equal(page.empty()[0], "No filed route breaks a confirmed rule right now.");
  page.choose("GJT");
  assert.equal(page.find("table").hidden, false);
  assert.deepEqual(page.empty(), ["No flight plans to or from the airports of GJT."]);
  const untyped = fixture({ flights: [FLIGHTS[4]] });
  assert.equal(untyped.find("table").hidden, false);
  untyped.tabs[0].dispatch("click");
  assert.equal(untyped.find("table").hidden, true);
});

test("a tab without flights says why", () => {
  assert.deepEqual(fixture({ flights: [] }).empty(), ["No flight plans on the IDS lists."]);
  assert.deepEqual(fixture({ flights: [], airport: "KASE" }).empty(), ["No flight plans to or from KASE."]);
  const withAFinding = (options) => {
    const page = fixture(options);
    page.tabs[0].dispatch("click");
    return page;
  };
  const page = withAFinding({ flights: [FLIGHTS[3], FLIGHTS[3], FLIGHTS[4]] });
  assert.deepEqual(page.empty(), [
    "No filed route breaks a confirmed rule right now.",
    "2 flight plans were checked against at least one rule. 1 could not be validated: see “Could not validate”.",
  ]);
  const checked = withAFinding({ flights: [FLIGHTS[3]] });
  assert.deepEqual(checked.empty()[1], "1 flight plan was checked against at least one rule.");
  checked.tabs[1].dispatch("click");
  assert.deepEqual(checked.empty(), ["Each of these IFR flight plans was checked against at least one rule."]);
  assert.deepEqual(withAFinding({ flights: [VFR] }).empty(), ["No IFR flight plans on the IDS lists.", "VFR flight plans are not checked."]);
  const counts = { all: 25, could_not_validate: 23, vfr: 2 };
  assert.deepEqual(emptyText({ known: true, rules: false, tab: "findings", counts, where: "on the IDS lists" }), [
    "No findings: no rules loaded.", "23 flight plans are under “Could not validate”.",
  ]);
  assert.equal(withAFinding({ rules: false, flights: [FLIGHTS[4]] }).empty()[1], "1 flight plan is under “Could not validate”.");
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
  assert.deepEqual(page.shown(), ALL);
});

test("the form is left closed or open as the server sent it, and its button says that the check runs", () => {
  const page = fixture();
  assert.equal(page.find("#ids-rv-check").open, undefined);
  page.find("#ids-rv-form").dispatch("submit");
  assert.equal(page.button.textContent, "Checking…");
  page.window.dispatch("pageshow");
  assert.equal(page.button.textContent, "Check route");
});

test("opened from a flight's card, it starts at all flight plans with that flight, marked and in view (vzdv-work#100 AC4)", () => {
  const marked = (page) => page.page.querySelectorAll('[aria-current="true"]').map((row) => row.dataset.key);
  const tab = (page) => page.tabs.find((each) => each.attributes["aria-selected"] === "true").dataset.tab;
  for (const flight of [...ALL, VFR.key]) {
    Element.scrolledTo = null;
    const page = fixture({ flights: [...FLIGHTS, VFR], flight });
    assert.equal(tab(page), "all", flight);
    assert.ok(page.shown().includes(flight));
    assert.deepEqual(marked(page), [flight]);
    // not before what follows the list is there, or its last flights stay at the window's edge
    assert.equal(Element.scrolledTo, null);
    page.window.dispatch("DOMContentLoaded");
    assert.equal(Element.scrolledTo.dataset.key, flight);
    // the refresh's row for it is marked too, and the page isn't moved again
    Element.scrolledTo = null;
    page.refresh([...FLIGHTS, VFR]);
    assert.deepEqual(marked(page), [flight]);
    assert.equal(Element.scrolledTo, null);
  }
  // one that left the feed, and none: the page as without
  for (const flight of ["GONE1", ""]) {
    Element.scrolledTo = null;
    const page = fixture({ flight });
    assert.equal(tab(page), "all");
    assert.deepEqual(marked(page), []);
    page.window.dispatch("DOMContentLoaded");
    assert.equal(Element.scrolledTo, null);
  }
});

test("a kept choice of airports that leaves the card's flight out gives way to all, and stays kept (vzdv-work#100 AC4)", () => {
  const saved = JSON.stringify({ traffic: true, set: "COS" });
  const page = fixture({ saved, flight: "TST101" });
  assert.equal(page.select.value, "all");
  assert.ok(page.shown().includes("TST101"));
  assert.deepEqual(page.saved(), { traffic: true, set: "COS" });
  // one it lists: the choice is as kept
  assert.equal(fixture({ saved, flight: "TST104" }).select.value, "COS");
  // from an airport's page, that airport
  const ofAirport = fixture({ saved, airport: "KDEN", flight: "TST101" });
  assert.equal(ofAirport.select.value, "airport");
  assert.deepEqual(ofAirport.shown(), ["TST101", "TST102", "TST103"]);
});
