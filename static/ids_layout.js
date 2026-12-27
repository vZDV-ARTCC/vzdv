// The IDS overview's panel layout: where each of the page's panels (the main content's six, the weather warnings
// among them since vzdv-work#108, NTML since vzdv-work#105, and up to four airport widgets since
// vzdv-work#106) sits on a grid of 24 columns and 16 px rows (vzdv-work#76), arranging them (vzdv-work#77)
// and resizing them (vzdv-work#78). From 1200 px
// wide, "Arrange" makes the main content a grid of the vendored library gridstack (static/vendor/), whose
// panels move and resize by mouse, keyboard and touch; "Done" keeps the arrangement, and the page is that
// grid, locked, until "Reset to default" gives today's page back. Narrower, or with nothing saved, the page
// is today's page and the library is never asked for. A layout is kept in the controller's account, so it
// follows them to any device (vzdv-work#79: `PUT` and `DELETE /ids/layout`, whose check of a layout uses the
// same limits; /ids gives the page the account's copy), and in this browser, apart for each controller.
//
// A layout, format version 1:
//   {"v": 1, "cols": 24, "panels": {"warnings": {"x": 0, "y": 0, "w": 24, "h": 12}, "kden": {"x": 0, "y": 12, ...}, ...}}
// x and w in columns, y and h in rows, all whole numbers. A removable panel's entry may carry
// "removed": true (the panel picker, #82); the airport table can never be removed. A panel's height is the
// most it may take: locked, a panel with less content is shorter, and the panels under it move up. The
// document kept (in the browser and in the account) may also hold the controller's own named layouts
// (#81), in the order they were saved: "layouts": [{"name": "Tower", "panels": {...}}, ...], at most 10,
// each name 1 to 40 characters and only ever shown as text.
//
// Docks (vzdv-work#105; the decision record's Decision 3, the design docs/design/ids-layout-docks.md in
// vzdv-work): a panel may be pinned to the left, right, top or bottom edge of the page, "dock": "left" and
// "i": its place there from 0, and keeps x, y, w, h for its place in the grid when it is taken back. In a
// side dock it is as wide as the dock and at most h rows tall, in a top or bottom dock as tall as the dock
// and w columns of 24 wide. "docks": {"left": {"size": 540}} sets a dock's size (px at the sides, rows at the
// top and bottom) when it is not the one it starts with. NTML is a panel, pinned right by default: a layout
// without it (#77 to #82) gets it there. Folded or open is no part of a layout: this browser keeps it for
// each dock.
//
// The weather warnings (vzdv-work#108, the panel "warnings"; "weather" is the weather lookup): a layout saved
// before them has no entry. It gets them at the top, at their default size, and every panel it has in the grid
// moves down by as many rows, so the arrangement under them is as it was. With an entry they stay where it says.
//
// Airport widgets (vzdv-work#106; the decision record's Decision 4): an airport's details as a panel of its own,
// "airport:KASE": {"x": 0, "y": 117, "w": 8, "h": 24}, after the seven, at most four, each airport once. Only the
// airports the page lists may have one (the server refuses others). It moves, resizes and pins like a panel,
// carries no "removed" mark (removing it takes its entry out), and a facility layout chosen keeps it. The page's
// poll asks for their details in its one request: /ids/data?airports=KASE,KEGE.
//
// The functions on plain data (the layout, the browser's copy, packing, the keyboard, the content rule, the
// messages) are what `node --test` checks; the page's own part, at the end, runs only in a browser. This file
// is loaded in the page's head, so that a saved layout hides the panels before the first paint until the
// grid is on.
(() => {
  const LAYOUT_VERSION = 1;
  const GRID_COLUMNS = 24;
  const MAX_Y = 2000;
  const MAX_H = 500;
  // a row's height, and the margin around each panel (so a panel of h rows shows h * 16 - 16 px of content)
  const ROW_HEIGHT = 16;
  const PANEL_MARGIN = 8;

  // the seven panels, in the page's order (`data-panel` on /ids); NTML is one since vzdv-work#105, the weather
  // warnings since vzdv-work#108 (`weather` is the weather lookup)
  const PANELS = Object.freeze(["warnings", "kden", "airports", "plans", "charts", "weather", "ntml"]);
  const REMOVABLE_PANELS = Object.freeze(["warnings", "kden", "plans", "charts", "weather", "ntml"]);
  // what the page calls them (docs/design/ids-layout.md in vzdv-work)
  const PANEL_NAMES = Object.freeze({
    warnings: "Weather warnings",
    kden: "KDEN corridors and gates",
    airports: "Airport table",
    plans: "Flight plans",
    charts: "Charts lookup",
    weather: "Weather lookup",
    ntml: "NTML",
  });

  // each panel's smallest size, in columns and rows (the design's table "Smallest sizes"): a resize stops
  // there, and a saved layout is never smaller, unless a facility layout makes that panel smaller (`floors`)
  const SMALLEST = Object.freeze({
    warnings: Object.freeze({ w: 6, h: 6 }),
    kden: Object.freeze({ w: 12, h: 12 }),
    airports: Object.freeze({ w: 12, h: 18 }),
    plans: Object.freeze({ w: 14, h: 12 }),
    charts: Object.freeze({ w: 6, h: 10 }),
    weather: Object.freeze({ w: 6, h: 10 }),
    ntml: Object.freeze({ w: 6, h: 12 }),
  });

  // The sizes a layout is repaired to at the least (normalizeLayout): each panel's smallest size, or the size
  // a facility layout gives it when that is smaller (vzdv-work#80: the design draws "KDEN focus" with the
  // flight plans 12 columns wide and "Center" with the weather lookup 9 rows tall). So a facility layout, and
  // a layout saved from one, stays as drawn. A controller's own resize still stops at the smallest size, and
  // a panel already smaller cannot be made smaller still (keyResize, the grid's grips).
  let floors = SMALLEST;

  // The floors for the page's facility layouts (facilityLayouts), or the smallest sizes (null).
  function useFloors(next) {
    floors = next ?? SMALLEST;
  }

  // ---- airport widgets (vzdv-work#106; the decision record's Decision 4, the design's "An airport widget") ----

  // An airport's details on the dashboard is a panel of its own, named `airport:KASE` with the identifier
  // `/ids/<airport>` uses: so each airport is there once, and it moves, resizes, pins and is removed like any
  // panel. At most four. The controller adds them, so a layout without one is complete, and removing one takes its
  // entry out of the layout (no "removed" mark). Which airports may have one (the 15 with a procedure) comes with the
  // page; the server refuses any other.
  const WIDGET_PREFIX = "airport:";
  const MAX_WIDGETS = 4;
  const WIDGET_NAME = /^airport:[A-Z0-9]{1,8}$/;
  // to start, and the smallest (the design's "Sizes")
  const WIDGET_START = Object.freeze({ w: 8, h: 24 });
  const WIDGET_SMALLEST = Object.freeze({ w: 6, h: 8 });

  const isWidget = (name) => typeof name === "string" && WIDGET_NAME.test(name);
  const widgetName = (icao) => `${WIDGET_PREFIX}${icao}`;
  const widgetAirport = (name) => name.slice(WIDGET_PREFIX.length);
  // what the page calls a panel: "KASE details" for a widget
  const panelTitle = (name) => PANEL_NAMES[name] ?? `${widgetAirport(name)} details`;
  const isRemovable = (name) => REMOVABLE_PANELS.includes(name) || isWidget(name);
  // a panel's smallest size, and the size a layout is repaired to at the least (`floors`)
  const smallestOf = (name) => SMALLEST[name] ?? WIDGET_SMALLEST;
  const floorOf = (name) => floors[name] ?? WIDGET_SMALLEST;

  // The airport widgets a layout holds, in its order.
  function widgetsOf(layout) {
    return isObject(layout?.panels) ? Object.keys(layout.panels).filter(isWidget) : [];
  }

  // Every panel a layout may hold: the seven, then its airport widgets.
  function namesOf(layout) {
    return [...PANELS, ...widgetsOf(layout)];
  }

  // How far a controller may make the panel `name` at `place` narrower and shorter: its smallest size, or
  // its size now when that is smaller.
  const resizeFloor = (name, place) => ({ w: Math.min(smallestOf(name).w, place.w), h: Math.min(smallestOf(name).h, place.h) });

  // today's page in grid form: the weather warnings at the top (#108), and NTML pinned on the right edge, first,
  // where #83 put its sidebar (its place in the grid, for when it is taken back: column 17, row 1, 8 wide, 30 tall)
  const DEFAULT_PLACES = Object.freeze({
    warnings: Object.freeze({ x: 0, y: 0, w: 24, h: 12 }),
    kden: Object.freeze({ x: 0, y: 12, w: 24, h: 23 }),
    airports: Object.freeze({ x: 0, y: 35, w: 24, h: 44 }),
    plans: Object.freeze({ x: 0, y: 79, w: 24, h: 24 }),
    charts: Object.freeze({ x: 0, y: 103, w: 8, h: 14 }),
    weather: Object.freeze({ x: 8, y: 103, w: 8, h: 14 }),
    ntml: Object.freeze({ x: 16, y: 0, w: 8, h: 30, dock: "right", i: 0 }),
  });

  // ---- the docks (vzdv-work#105) ----

  // the four edges, in the order the keyboard reaches them (top, left, then after the grid right, bottom)
  const DOCKS = Object.freeze(["left", "right", "top", "bottom"]);
  const isSide = (dock) => dock === "left" || dock === "right";
  // a dock holds at most 16 panels: a place in it is 0 to 15
  const MAX_DOCK_INDEX = 15;
  // each kind of dock's size: px at the sides, rows at the top and bottom (the design's table "Sizes"); the
  // size handle's keys change it by `step`
  const DOCK_SIZES = Object.freeze({
    side: Object.freeze({ start: 420, min: 280, max: 640, step: 16 }),
    flat: Object.freeze({ start: 12, min: 6, max: 24, step: 1 }),
  });
  const dockLimits = (dock) => DOCK_SIZES[isSide(dock) ? "side" : "flat"];

  const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
  const hasOwn = (object, key) => Object.prototype.hasOwnProperty.call(object, key);

  // A fresh copy of the default layout, safe to change.
  function defaultLayout() {
    const panels = {};
    for (const name of PANELS) panels[name] = { ...DEFAULT_PLACES[name] };
    return { v: LAYOUT_VERSION, cols: GRID_COLUMNS, panels };
  }

  // A whole number within [min, max]: a fraction rounds to the nearest, a value outside is clamped.
  function clampInteger(value, min, max) {
    return Math.min(max, Math.max(min, Math.round(value)));
  }

  // Whether an entry says where its panel is: x, y, w and h, each a finite number.
  const hasPlace = (entry) =>
    isObject(entry) && ["x", "y", "w", "h"].every((key) => typeof entry[key] === "number" && Number.isFinite(entry[key]));

  // One panel's entry, checked: its place and size within the grid, no smaller than its floor, or,
  // when the entry is no object or one of x, y, w, h is not a finite number, its default place (an airport
  // widget has none: null). A "removed" mark stays only on a panel of the seven that can be removed, and only as
  // `true`.
  function normalizePanel(name, entry) {
    if (!hasPlace(entry)) return isWidget(name) ? null : { ...DEFAULT_PLACES[name] };
    const floor = floorOf(name);
    const w = clampInteger(entry.w, floor.w, GRID_COLUMNS);
    const place = {
      x: clampInteger(entry.x, 0, GRID_COLUMNS - w),
      y: clampInteger(entry.y, 0, MAX_Y),
      w,
      h: clampInteger(entry.h, floor.h, MAX_H),
    };
    if (entry.removed === true && REMOVABLE_PANELS.includes(name)) place.removed = true;
    // pinned (#105): an edge and a place in it, both or neither; a dock that is no edge puts it in the grid
    if (DOCKS.includes(entry.dock) && Number.isInteger(entry.i) && entry.i >= 0 && entry.i <= MAX_DOCK_INDEX) {
      place.dock = entry.dock;
      place.i = entry.i;
    }
    return place;
  }

  // A layout saved before the weather warnings (vzdv-work#108), which `saved` has no entry for: they are at the top
  // (their default place), and each panel `saved` places in the grid, a removed one too, moves down by their rows. A
  // pinned panel stays as it is, and so does one at its default place, which counts them already. Changes `panels`.
  function makeRoomForWarnings(panels, saved) {
    if (hasOwn(saved, "warnings")) return;
    for (const [name, place] of Object.entries(panels)) {
      if (!hasOwn(saved, name) || !hasPlace(saved[name]) || DOCKS.includes(place.dock)) continue;
      place.y = Math.min(MAX_Y, place.y + DEFAULT_PLACES.warnings.h);
    }
  }

  // Each dock's panels numbered 0, 1, 2... in their order (their places, then the page's order): two at one
  // place, or a place left empty, are made whole. Changes `panels`.
  function numberDocks(panels) {
    const all = namesOf({ panels });
    for (const dock of DOCKS) {
      const names = all.filter((name) => panels[name]?.dock === dock);
      names.sort((a, b) => panels[a].i - panels[b].i || all.indexOf(a) - all.indexOf(b));
      names.forEach((name, i) => {
        panels[name].i = i;
      });
    }
    return panels;
  }

  // The docks' sizes kept: a whole number within each dock's limits, only where it is not the size the dock
  // starts with; null when none is.
  function normalizeDocks(value) {
    if (!isObject(value)) return null;
    const docks = {};
    for (const dock of DOCKS) {
      const size = isObject(value[dock]) ? value[dock].size : null;
      if (typeof size !== "number" || !Number.isFinite(size)) continue;
      const limits = dockLimits(dock);
      const kept = clampInteger(size, limits.min, limits.max);
      if (kept !== limits.start) docks[dock] = { size: kept };
    }
    return Object.keys(docks).length ? docks : null;
  }

  // Whether `value` is a layout of this format: version 1, 24 columns, its panels an object.
  function isLayout(value) {
    return isObject(value) && value.v === LAYOUT_VERSION && value.cols === GRID_COLUMNS;
  }

  // A layout as it may be used: unknown panels dropped, missing ones at their default place (NTML pinned
  // right, #105; the weather warnings at the top, the others moved down for them, #108), the airport widgets
  // (#106) after them in their order, at most four, one without a usable place left out, values clamped into the grid, each dock's panels numbered from 0, the docks' sizes within
  // their limits. Anything that is not a version-1 layout of 24 columns gives the default. Never changes
  // `value`.
  function normalizeLayout(value) {
    if (!isLayout(value)) return defaultLayout();
    const saved = isObject(value.panels) ? value.panels : {};
    const panels = {};
    for (const name of PANELS) {
      panels[name] = hasOwn(saved, name) ? normalizePanel(name, saved[name]) : { ...DEFAULT_PLACES[name] };
    }
    let widgets = 0;
    for (const name of Object.keys(saved).filter(isWidget)) {
      if (widgets === MAX_WIDGETS) break;
      const place = normalizePanel(name, saved[name]);
      if (!place) continue;
      panels[name] = place;
      widgets += 1;
    }
    makeRoomForWarnings(panels, saved);
    numberDocks(panels);
    const docks = normalizeDocks(value.docks);
    return docks ? { v: LAYOUT_VERSION, cols: GRID_COLUMNS, panels, docks } : { v: LAYOUT_VERSION, cols: GRID_COLUMNS, panels };
  }

  // A layout's parts an own layout keeps: its panels, and its docks' sizes when it sets any.
  function layoutParts(layout) {
    const { panels, docks } = normalizeLayout(layout);
    return docks ? { panels, docks } : { panels };
  }

  // A layout from its saved text; text that is no JSON gives the default.
  function parseLayout(text) {
    if (typeof text !== "string") return defaultLayout();
    try {
      return normalizeLayout(JSON.parse(text));
    } catch {
      return defaultLayout();
    }
  }

  // ---- the browser's copy (vzdv-work#77) ----

  // The key of a controller's layout in this browser: the format's version and the controller's CID, as
  // the IDS's other choices are kept apart for each controller ("vzdv.ids.columns.<cid>").
  const STORAGE_KEY = "vzdv.ids.layout";

  function storageKey(user) {
    const key = `${STORAGE_KEY}.v${LAYOUT_VERSION}`;
    return user ? `${key}.${user}` : key;
  }

  // The layout kept in `text`, or null when there is none to use: no text, text that is no JSON, or no
  // layout of this format (an older or newer version, other columns). The page is then today's page.
  function savedLayout(text) {
    if (typeof text !== "string" || !text) return null;
    let value;
    try {
      value = JSON.parse(text);
    } catch {
      return null;
    }
    return isLayout(value) && isObject(value.panels) ? normalizeDocument(value) : null;
  }

  // The text a layout is kept as: always the same for the same layout, panels in the page's order, and the
  // controller's own layouts after them when there are any (#81).
  function layoutText(layout) {
    return JSON.stringify(normalizeDocument(layout));
  }

  function isDefaultLayout(layout) {
    return layoutText(layout) === layoutText(defaultLayout());
  }

  // This controller's layout in `storage`, or null (none, unusable, or storage blocked).
  function readLayout(storage, user) {
    try {
      return savedLayout(storage?.getItem(storageKey(user)) ?? null);
    } catch {
      return null;
    }
  }

  // Keep `layout` for this controller; false when the browser keeps nothing.
  function writeLayout(storage, user, layout) {
    try {
      storage.setItem(storageKey(user), layoutText(layout));
      return true;
    } catch {
      return false;
    }
  }

  function clearLayout(storage, user) {
    try {
      storage?.removeItem(storageKey(user));
    } catch {
      // nothing was kept
    }
  }

  // ---- the account's copy (vzdv-work#79; the decision record's 2d: the last save wins) ----

  // Beside the browser's copy, what it is to the account: {"at": <time>} the account's layout saved then
  // (or none), as the page last found or sent it; {"pending": "save"} a save not sent yet; {"pending":
  // "reset"} a reset not sent yet. No mark: this browser never spoke to the account about its layout.
  const SYNC_KEY = "vzdv.ids.layout.sync";

  function syncKey(user) {
    return `${SYNC_KEY}.v${LAYOUT_VERSION}.${user}`;
  }

  function isSync(value) {
    return isObject(value) && (typeof value.at === "string" || value.pending === "save" || value.pending === "reset");
  }

  // This controller's mark in `storage`, or null (none, unusable, or storage blocked).
  function readSync(storage, user) {
    try {
      const value = JSON.parse(storage?.getItem(syncKey(user)) ?? "null");
      return isSync(value) ? value : null;
    } catch {
      return null;
    }
  }

  // Keep the mark, or remove it when `mark` is null.
  function writeSync(storage, user, mark) {
    try {
      if (mark) storage.setItem(syncKey(user), JSON.stringify(mark));
      else storage?.removeItem(syncKey(user));
    } catch {
      // nothing was kept
    }
  }

  // The account's copy as the page has it (its script tag's `data-account`, `data-account-layout` and
  // `data-account-time`): {state: "ok" | "off", layout, at}. "off": the account could not be read.
  function accountCopy(dataset) {
    const state = dataset?.account === "ok" ? "ok" : "off";
    if (state !== "ok") return { state, layout: null, at: "" };
    return { state, layout: savedLayout(dataset.accountLayout ?? ""), at: dataset.accountTime ?? "" };
  }

  // Which copy a page load uses, when the browser holds `local` (or null) and the mark `sync` (or null) and
  // the account `account` (from `accountCopy`). The last save wins: the account's copy, whenever it has
  // one, unless this browser holds a change it could not send yet, which is sent and wins. The answer:
  // `layout` to keep and show (null: today's page), `send` ("save", "reset" or null) and the `sync` mark to
  // keep (null: none).
  function pickLayout({ local, sync, account }) {
    // the account could not be read: this browser's copy, as it is
    if (account?.state !== "ok") return { layout: local, send: null, sync };
    // a change this browser could not send: sent now, and it wins
    if (sync?.pending === "save" && local) return { layout: local, send: "save", sync };
    if (sync?.pending === "reset") return { layout: null, send: "reset", sync };
    // the account's copy, whenever it has one
    if (account.layout) return { layout: account.layout, send: null, sync: { at: account.at } };
    // the account has none. A layout this browser kept before the account kept any is stored in it, once
    if (local && !sync) return { layout: local, send: "save", sync: { pending: "save" } };
    // it had one this browser knew, and was reset on another device: reset here too
    return { layout: null, send: null, sync: null };
  }

  // ---- the controller's own named layouts (vzdv-work#81): in the same document, the same row ----

  const MAX_OWN = 10;
  const MAX_NAME = 40;
  // a tab, a line break and the other control characters (Unicode's Cc, as the server's check)
  const CONTROL = /[\u0000-\u001f\u007f-\u009f]/;

  const NAME_MESSAGES = Object.freeze({
    empty: "Give the layout a name.",
    long: "A name has at most 40 characters.",
    control: "A name cannot hold a tab, a line break or another control character.",
    used: (name) => `You already have a layout named “${name}”.`,
    limit: "You have 10 layouts. Delete one to save another.",
  });

  // A name as it is kept: without the spaces around it.
  const cleanName = (name) => (typeof name === "string" ? name.trim() : "");
  // its length in characters, as a person counts them (an emoji is one)
  const nameLength = (name) => [...name].length;
  // two names are the same whatever their case
  const sameName = (a, b) => a.toLowerCase() === b.toLowerCase();

  // Why `name` cannot name one of the layouts in `own` (as entered: spaces around it do not count), or null.
  // `except`: the name of the layout being renamed, which may keep its own name.
  function nameProblem(name, own, except = null) {
    const clean = cleanName(name);
    if (!clean) return NAME_MESSAGES.empty;
    if (nameLength(clean) > MAX_NAME) return NAME_MESSAGES.long;
    if (CONTROL.test(clean)) return NAME_MESSAGES.control;
    const used = own.find((entry) => entry.name !== except && sameName(entry.name, clean));
    return used ? NAME_MESSAGES.used(used.name) : null;
  }

  // The own layouts kept in a document: each a name, the panels and the docks' sizes, checked as a layout's are; an entry
  // that is no layout, has a name that cannot be kept or one already used, or comes after the tenth, is left
  // out. Never changes `list`.
  function normalizeOwn(list) {
    if (!Array.isArray(list)) return [];
    const own = [];
    for (const entry of list) {
      if (own.length === MAX_OWN) break;
      if (!isObject(entry) || !isObject(entry.panels) || nameProblem(entry.name, own)) continue;
      own.push({ name: cleanName(entry.name), ...layoutParts({ v: LAYOUT_VERSION, cols: GRID_COLUMNS, panels: entry.panels, docks: entry.docks }) });
    }
    return own;
  }

  // A document as it may be kept: the layout (normalizeLayout) and, when there are any, the own layouts.
  function normalizeDocument(value) {
    const layout = normalizeLayout(value);
    const own = isLayout(value) ? normalizeOwn(value.layouts) : [];
    return own.length ? { ...layout, layouts: own } : layout;
  }

  // A document's two parts: the arrangement the page shows (null: today's page) and the own layouts. A
  // document that keeps own layouts and the default arrangement is today's page with those layouts.
  function splitDocument(document) {
    if (!document) return { arrangement: null, own: [] };
    const own = normalizeOwn(document.layouts);
    const arrangement = normalizeLayout(document);
    return { arrangement: own.length && isDefaultLayout(arrangement) ? null : arrangement, own };
  }

  // The document to keep for an arrangement (null: today's page) and own layouts; null when there is nothing.
  function joinDocument(arrangement, own) {
    if (!arrangement && !own.length) return null;
    return normalizeDocument({ ...(arrangement ? normalizeLayout(arrangement) : defaultLayout()), layouts: own });
  }

  // The arrangement an own layout holds, or null when there is none of that name.
  function ownLayout(own, name) {
    const entry = own.find((item) => item.name === name);
    return entry ? normalizeLayout({ v: LAYOUT_VERSION, cols: GRID_COLUMNS, panels: entry.panels, docks: entry.docks }) : null;
  }

  // "Save this arrangement as a layout": `own` with `layout` added under `name` (last), or why not. Each
  // returns {own, problem}: the list as it is now, and null or the message that refused the change.
  function saveOwn(own, name, layout) {
    if (own.length >= MAX_OWN) return { own, problem: NAME_MESSAGES.limit };
    const problem = nameProblem(name, own);
    if (problem) return { own, problem };
    return { own: [...own, { name: cleanName(name), ...layoutParts(layout) }], problem: null };
  }

  function renameOwn(own, from, to) {
    if (!own.some((item) => item.name === from)) return { own, problem: null };
    const problem = nameProblem(to, own, from);
    if (problem) return { own, problem };
    return { own: own.map((item) => (item.name === from ? { ...item, name: cleanName(to) } : item)), problem: null };
  }

  function deleteOwn(own, name) {
    return { own: own.filter((item) => item.name !== name), problem: null };
  }

  // Which of the layouts the menu lists the page shows, to mark it: {kind: "facility" | "own", name}, or
  // null when the arrangement is none of them (a panel was moved by hand). Two alike: the one this browser
  // chose (`chosen`), or else the first listed.
  // A facility layout is compared without the airport widgets (#106), which choosing one keeps; an own layout
  // with them, since it holds them.
  function shownLayout(current, { facility = [], own = [], chosen = null } = {}) {
    if (!current) return null;
    const text = layoutText(normalizeLayout(current));
    const panelsText = layoutText(withoutWidgets(current));
    const listed = [
      ...facility.map((item) => ({ kind: "facility", name: item.name, text: layoutText(withoutWidgets(item.layout)) })),
      ...own.map((item) => ({ kind: "own", name: item.name, text: layoutText(ownLayout(own, item.name)) })),
    ];
    const alike = listed.filter((item) => item.text === (item.kind === "own" ? text : panelsText));
    const pick = alike.find((item) => item.kind === chosen?.kind && item.name === chosen?.name) ?? alike[0];
    return pick ? { kind: pick.kind, name: pick.name } : null;
  }

  // Which listed layout this browser last showed, for each controller (the decision record's 2d: each browser
  // remembers which one it shows): {kind, name}, or null.
  const SHOWN_KEY = "vzdv.ids.layout.shown";

  function shownKey(user) {
    return `${SHOWN_KEY}.v${LAYOUT_VERSION}.${user}`;
  }

  function readShown(storage, user) {
    try {
      const value = JSON.parse(storage?.getItem(shownKey(user)) ?? "null");
      return isObject(value) && (value.kind === "facility" || value.kind === "own") && typeof value.name === "string"
        ? { kind: value.kind, name: value.name }
        : null;
    } catch {
      return null;
    }
  }

  function writeShown(storage, user, shown) {
    try {
      if (shown) storage.setItem(shownKey(user), JSON.stringify({ kind: shown.kind, name: shown.name }));
      else storage?.removeItem(shownKey(user));
    } catch {
      // nothing is kept
    }
  }

  // ---- the facility's layouts (vzdv-work#80): one file in the repo, listed in the Layout menu ----

  // Whether a place is whole numbers within the grid as it is: what the server's check (#79) keeps.
  const isWholePlace = ({ x, y, w, h }) =>
    [x, y, w, h].every(Number.isInteger) && x >= 0 && y >= 0 && y <= MAX_Y && w >= 1 && x + w <= GRID_COLUMNS && h >= 1 && h <= MAX_H;

  // The facility's layouts from the text of the presets file (`/ids` puts it on the script tag as it is):
  // {layouts: [{name, layout}] in the file's order, floors: the sizes they need (useFloors)}. An entry is
  // left out when it has no name that could name an own layout (1 to 40 characters, no control character,
  // not used twice), or no layout of this format (version 1, 24 columns, its panels an object). A layout is
  // repaired by the rules of this module: an unknown panel dropped, a missing one at its default place,
  // values into the grid, the panels packed upward. Text that is no JSON, or holds no list, gives none.
  function facilityLayouts(text) {
    let file = null;
    try {
      file = typeof text === "string" && text ? JSON.parse(text) : null;
    } catch {
      file = null;
    }
    const entries = isObject(file) && Array.isArray(file.layouts) ? file.layouts : [];
    const usable = [];
    for (const entry of entries) {
      if (!isObject(entry) || !isLayout(entry.layout) || !isObject(entry.layout.panels)) continue;
      if (nameProblem(entry.name, usable)) continue;
      usable.push({ name: cleanName(entry.name), layout: entry.layout });
    }
    // a panel's floor: its smallest size, or a smaller size a usable entry gives it in a place that is whole
    // and within the grid as written (a damaged place lowers nothing)
    const limits = {};
    for (const name of PANELS) {
      let { w, h } = SMALLEST[name];
      for (const { layout } of usable) {
        const place = layout.panels[name];
        if (!isObject(place) || !isWholePlace(place)) continue;
        w = Math.min(w, place.w);
        h = Math.min(h, place.h);
      }
      limits[name] = Object.freeze({ w, h });
    }
    const before = floors;
    floors = Object.freeze(limits);
    try {
      return { layouts: usable.map(({ name, layout }) => ({ name, layout: packLayout(layout) })), floors };
    } finally {
      floors = before;
    }
  }

  // Whether the arrangement `current` is the controller's own, which choosing a facility layout replaces
  // (#80: they are asked first): none of the listed layouts (`facility`, `own`), and not the page they
  // started from (`start`) with nothing saved. Its airport widgets (#106) do not count: choosing keeps them.
  function isOwnArrangement(current, { facility = [], own = [], saved = null, start = null } = {}) {
    if (!current || shownLayout(current, { facility, own })) return false;
    return !!saved || layoutText(withoutWidgets(current)) !== layoutText(start ?? defaultLayout());
  }

  // ---- airport widgets in a layout (vzdv-work#106) ----

  // A layout without its airport widgets: the panels a facility layout places.
  function withoutWidgets(layout) {
    const result = normalizeLayout(layout);
    for (const name of widgetsOf(result)) delete result.panels[name];
    return normalizeLayout(result);
  }

  // `layout` without the widgets of airports that are not in `airports` (no longer on the IDS list), which the
  // server would refuse.
  function withListedWidgets(layout, airports) {
    const result = normalizeLayout(layout);
    for (const name of widgetsOf(result)) if (!airports.includes(widgetAirport(name))) delete result.panels[name];
    return normalizeLayout(result);
  }

  // A document as the server keeps it (#106): the arrangement and each own layout without the widgets of airports
  // that are not in `airports`.
  function listedDocument(document, airports) {
    if (!document) return null;
    const own = normalizeOwn(document.layouts).map((entry) => ({
      name: entry.name,
      ...layoutParts(withListedWidgets({ v: LAYOUT_VERSION, cols: GRID_COLUMNS, panels: entry.panels, docks: entry.docks }, airports)),
    }));
    const layout = withListedWidgets(document, airports);
    return own.length ? normalizeDocument({ ...layout, layouts: own }) : layout;
  }

  // "Add airport" (the design's "Adding one"): `icao`'s details at the left, under the grid's last panel, 8 wide and
  // 24 tall. Gives {layout, refused}: refused "unknown" when `icao` is not one of `airports` (those a widget may
  // show), "limit" with four (what the menu says then), "double" when its widget is on the page already; the layout
  // is then the same object.
  function addWidget(layout, icao, airports) {
    const name = widgetName(icao);
    if (!airports.includes(icao) || !isWidget(name)) return { layout, refused: "unknown" };
    if (widgetsOf(layout).length >= MAX_WIDGETS) return { layout, refused: "limit" };
    if (hasOwn(layout.panels, name)) return { layout, refused: "double" };
    const result = normalizeLayout(layout);
    const bottom = Math.max(0, ...gridPanels(result).map((other) => result.panels[other].y + result.panels[other].h));
    result.panels[name] = { x: 0, y: bottom, ...WIDGET_START };
    return { layout: packLayout(result), refused: null };
  }

  // A facility layout chosen keeps the controller's airport widgets (the design's D6: they are not a preset's): a
  // pinned one stays in its dock after the layout's panels there (in the grid when a top or bottom dock has no room
  // for it), one in the grid goes under the layout's last panel, in their order. Widgets the preset holds itself
  // are not taken.
  function withWidgets(preset, current) {
    const result = withoutWidgets(preset);
    const mine = current ? widgetsOf(normalizeLayout(current)) : [];
    if (!mine.length) return result;
    const from = normalizeLayout(current).panels;
    const bottom = Math.max(0, ...gridPanels(result).map((name) => result.panels[name].y + result.panels[name].h));
    const pinned = mine.filter((name) => DOCKS.includes(from[name].dock)).sort((a, b) => from[a].i - from[b].i);
    const loose = mine.filter((name) => !DOCKS.includes(from[name].dock)).sort(byPlace(from));
    pinned.forEach((name, k) => {
      const place = { ...from[name], i: PANELS.length + k };
      result.panels[name] = place;
      if (isSide(place.dock) || flatRoom(result, dockPanels(result, place.dock))) return;
      delete place.dock;
      delete place.i;
      loose.push(name);
    });
    const top = Math.min(...loose.map((name) => from[name].y));
    for (const name of loose) result.panels[name] = { x: from[name].x, y: bottom + from[name].y - top, w: from[name].w, h: from[name].h };
    // in the order the controller added them
    for (const name of mine) {
      const place = result.panels[name];
      delete result.panels[name];
      result.panels[name] = place;
    }
    const tidy = normalizeLayout(result);
    tidyDocks(tidy, namesOf(tidy));
    return packLayout(tidy);
  }

  // `base` with the places of the panels in `places` ({name: {x, y, w, h}}), normalized. A panel the
  // page does not show keeps its entry; a removed mark and a dock stay.
  function layoutWith(base, places) {
    const layout = normalizeLayout(base);
    for (const [name, place] of Object.entries(places)) {
      if (!hasOwn(layout.panels, name)) continue;
      const { removed, dock, i } = layout.panels[name];
      layout.panels[name] = { x: place.x, y: place.y, w: place.w, h: place.h };
      if (removed) layout.panels[name].removed = true;
      if (dock) Object.assign(layout.panels[name], { dock, i });
    }
    return normalizeLayout(layout);
  }

  // ---- packing, as the library does it (panels settle upward, the design's Q1) ----

  const sharesColumns = (a, b) => a.x < b.x + b.w && b.x < a.x + a.w;
  // a panel the panel picker removed (#82): hidden, its entry kept with the mark
  const isRemoved = (layout, name) => layout.panels[name]?.removed === true;
  // a panel pinned to an edge (#105): out of the grid, its grid place kept
  const isDocked = (layout, name) => DOCKS.includes(layout.panels[name]?.dock);
  // out of the grid either way: removed or pinned
  const isAway = (layout, name) => isRemoved(layout, name) || isDocked(layout, name);
  const overlaps = (a, b) => sharesColumns(a, b) && a.y < b.y + b.h && b.y < a.y + a.h;
  // reading order: top to bottom, then left to right
  const byPlace = (places) => (a, b) => places[a].y - places[b].y || places[a].x - places[b].x;

  // The panels in `names` in reading order; a panel pinned to an edge is not in the grid (#105).
  function readingOrder(layout, names = namesOf(layout)) {
    return names.filter((name) => hasOwn(layout.panels, name) && !isDocked(layout, name)).sort(byPlace(layout.panels));
  }

  // The panels the panel picker removed (#82) from the grid. Each keeps its room in the flow with no height: it
  // settles with the others, right under the panel above it, and takes no room, so bringing it back opens its
  // room where it belongs (the design's W2) even after other panels were removed, brought back or moved. A
  // panel pinned to an edge (#105) is in no flow: its place in the grid stays as it was until it is taken
  // back, and the panels there then make room.
  const removedPanels = (layout) => PANELS.filter((name) => isRemoved(layout, name) && !isDocked(layout, name));
  const heightIn = (layout, name) => (isRemoved(layout, name) ? 0 : layout.panels[name].h);

  // `names` and the removed panels in reading order, a removed panel before a panel on the same row: that panel
  // moved up into the removed one's room, so the removed one is above it. Pinned panels are left out.
  function flowOrder(layout, names) {
    const places = layout.panels;
    const all = [...new Set([...names, ...removedPanels(layout)])].filter((name) => hasOwn(places, name) && !isDocked(layout, name));
    return all.sort((a, b) => places[a].y - places[b].y || isRemoved(layout, b) - isRemoved(layout, a) || places[a].x - places[b].x);
  }

  // Each panel of `names`, in reading order, moves up until it meets the top or a panel above it, and so does
  // each removed panel, with no height. The others stay. A new layout; `layout` is not changed.
  function packLayout(layout, names = namesOf(layout)) {
    const result = normalizeLayout(layout);
    const placed = [];
    for (const name of flowOrder(result, names)) {
      const place = result.panels[name];
      place.y = Math.max(0, ...placed.filter((other) => sharesColumns(other, place)).map((other) => other.y + other.h));
      placed.push({ x: place.x, y: place.y, w: place.w, h: heightIn(result, name) });
    }
    return result;
  }

  // `name` put at `to` ({x, y}, and {w, h} for a new size); each panel it lands on moves down below it (and
  // so on, in reading order), then all settle upward. What the library does when a panel is moved or resized
  // by its API (`update`). A removed panel (#82) takes no room: it moves down only when a panel now covers
  // its place (lands across it, or at it when that panel came before it in the flow), and pushes nothing.
  function movePanel(layout, name, to, names = namesOf(layout)) {
    const result = normalizeLayout(layout);
    const order = flowOrder(result, names);
    result.panels[name] = { ...result.panels[name], ...to };
    return settle(result, name, order, names);
  }

  // `name` is at its new place in `result`; `order` is the flow before the change. Each panel it lands on moves
  // down below it, and so on, then all settle upward.
  function settle(result, name, order, names) {
    const places = result.panels;
    const rank = new Map(order.map((n, i) => [n, i]));
    const fixed = [name];
    const covers = (by, other) => {
      const p = places[by];
      const place = places[other];
      if (!sharesColumns(p, place) || place.y >= p.y + p.h) return false;
      return p.y < place.y || (p.y === place.y && (rank.get(by) ?? -1) < (rank.get(other) ?? -1));
    };
    for (const other of flowOrder(result, names).filter((n) => n !== name)) {
      const removed = isRemoved(result, other);
      const hits = removed ? (by) => covers(by, other) : (by) => overlaps(places[by], places[other]);
      for (let hit = fixed.find(hits); hit; hit = fixed.find(hits)) places[other].y = places[hit].y + places[hit].h;
      if (!removed) fixed.push(other);
    }
    return packLayout(result, names);
  }

  // ---- the panel picker (vzdv-work#82): a panel removed keeps its place and size, with a mark ----

  // The panels of `names` the layout shows: those it has and has not marked removed, in the grid or pinned.
  function shownPanels(layout, names = namesOf(layout)) {
    return names.filter((name) => hasOwn(layout.panels, name) && !isRemoved(layout, name));
  }

  // The panels of `names` in the grid: shown and not pinned to an edge.
  function gridPanels(layout, names = namesOf(layout)) {
    return names.filter((name) => hasOwn(layout.panels, name) && !isAway(layout, name));
  }

  // `name` removed: its entry keeps its place and size (and its dock) and gets the mark, and the panels in the
  // grid settle upward into its room (those beside it keep their columns). The airport table cannot be removed.
  // An airport widget (#106) is the controller's own: removed, its entry goes, and it is added again from the list.
  function removePanel(layout, name, names = namesOf(layout)) {
    const result = normalizeLayout(layout);
    if (!isRemovable(name) || !names.includes(name) || !hasOwn(result.panels, name) || isRemoved(result, name)) return result;
    if (isWidget(name)) {
      delete result.panels[name];
      return packLayout(result, gridPanels(result, names));
    }
    result.panels[name].removed = true;
    return packLayout(result, gridPanels(result, names));
  }

  // `name` brought back with the size it had, at the place it had: the panels that moved up into its room
  // move down below it again (the design's W2), then all settle upward, so no two overlap. A pinned panel
  // comes back to its place in its dock.
  function bringBack(layout, name, names = namesOf(layout)) {
    const result = normalizeLayout(layout);
    if (!isRemoved(result, name)) return result;
    if (isDocked(result, name)) {
      delete result.panels[name].removed;
      return result;
    }
    // the flow with it still removed: a removed panel on its row after it is under it once it is back
    const order = flowOrder(result, gridPanels(result, names));
    delete result.panels[name].removed;
    return settle(result, name, order, gridPanels(result, names));
  }

  // The nearest panel over `name` (sharing a column, above it), or under it; null when there is none.
  function neighbour(layout, name, direction, names = namesOf(layout)) {
    const places = layout.panels;
    const self = places[name];
    const others = names.filter((other) => other !== name && hasOwn(places, other) && !isDocked(layout, other) && sharesColumns(places[other], self));
    if (direction === "up") {
      const over = others.filter((other) => places[other].y < self.y);
      over.sort((a, b) => places[b].y + places[b].h - (places[a].y + places[a].h) || places[b].y - places[a].y || places[a].x - places[b].x);
      return over[0] ?? null;
    }
    const under = others.filter((other) => places[other].y > self.y);
    under.sort((a, b) => places[a].y - places[b].y || places[a].x - places[b].x);
    return under[0] ?? null;
  }

  const ARROW_KEYS = Object.freeze(["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"]);

  // One press of an arrow key on a panel's handle in Arrange mode (the design's keyboard table): Left and
  // Right move it one column; Up puts it above the panel over it, Down below the panel under it (one row
  // would fall straight back, panels settling upward). Gives {layout, edge, past}: the new layout (the
  // same object when nothing moves), the edge it is at ("left", "right") when it cannot move sideways, and
  // the panel it moved past (null when there is nothing above or below).
  function keyMove(layout, name, key, names = namesOf(layout)) {
    const self = layout.panels[name];
    if (key === "ArrowLeft" || key === "ArrowRight") {
      const x = self.x + (key === "ArrowLeft" ? -1 : 1);
      if (x < 0) return { layout, edge: "left", past: null };
      if (x + self.w > GRID_COLUMNS) return { layout, edge: "right", past: null };
      return { layout: movePanel(layout, name, { x, y: self.y }, names), edge: null, past: null };
    }
    const direction = key === "ArrowUp" ? "up" : "down";
    const past = neighbour(layout, name, direction, names);
    if (!past) return { layout, edge: null, past: null };
    const other = layout.panels[past];
    const y = direction === "up" ? other.y : other.y + other.h;
    return { layout: movePanel(layout, name, { x: self.x, y }, names), edge: null, past };
  }

  const RESIZE_KEYS = Object.freeze({
    ArrowRight: ["w", 1],
    ArrowLeft: ["w", -1],
    ArrowDown: ["h", 1],
    ArrowUp: ["h", -1],
  });

  // ---- widening into the panels beside (the owner's rework of vzdv-work#77, 2026-12-21) ----

  const sharesRows = (a, b) => a.y < b.y + b.h && b.y < a.y + a.h;
  // a place seen in a mirror: its left edge is its right one
  const mirrored = (place) => ({ ...place, x: GRID_COLUMNS - place.x - place.w });

  // `name` resized to `to` ({w}, {h} or both; its x and y as they were) from `start`, the arrangement as the
  // resize began: a drag of a grip, or Shift and the arrow keys on one panel. Widened into the panels beside it
  // (their rows overlap its rows, and they are past the edge it widened from), each gives up width, its far edge
  // staying put, down to its smallest width (resizeFloor: a panel already narrower gives up nothing). At its
  // smallest it is pushed along when that makes the panels beside it give in turn, and so on (giveWidth). When
  // they cannot give more, the panel beside the widened edge is in the way at the width it had, and moves down
  // below as before, the panels after it back as they were. Then all settle upward (settle, as movePanel). From
  // the start each time, so the panels beside get their width back as it is made narrower again, never more than
  // they had. A new layout; `start` is not changed.
  function resizePanel(start, name, to, names = namesOf(start)) {
    const base = normalizeLayout(start);
    const order = flowOrder(base, names);
    const result = normalizeLayout(base);
    const from = base.panels[name];
    const self = { ...from, w: to.w ?? from.w, h: to.h ?? from.h, x: to.x ?? from.x, y: to.y ?? from.y };
    result.panels[name] = self;
    const others = gridPanels(base, names).filter((other) => other !== name);
    if (self.x + self.w > from.x + from.w) giveWidth(base, result, name, others, false);
    if (self.x < from.x) giveWidth(base, result, name, others, true);
    return settle(result, name, order, names);
  }

  // The panels of `others` beside `name`'s widened edge (the right one, or with `mirror` the left one) give up
  // width in `result`, nearest first, each from its place in `start`. A panel is pushed past its own far edge
  // only to press the panels beside it, which then give; the last of a chain keeps its far edge. A panel beside
  // `name` whose chain cannot give that much stays where it was, with its whole chain.
  function giveWidth(start, result, name, others, mirror) {
    const view = (place) => (mirror ? mirrored(place) : place);
    const from = view(start.panels[name]);
    const self = view(result.panels[name]);
    const nearest = others.map((other) => [other, view(start.panels[other])]).sort((a, b) => a[1].x - b[1].x);
    const stay = new Set();
    for (;;) {
      // each panel that pushes: its rows, its place now, its far edge before, the panel beside `name` its chain
      // starts at, and whether it presses a panel beside it
      const pushers = [{ rows: self, edge: self.x + self.w, was: from.x + from.w, root: null, presses: false }];
      for (const [other, place] of nearest) {
        const pressing = pushers.filter((p) => sharesRows(p.rows, place) && p.was <= place.x && p.edge > place.x);
        if (!pressing.length) continue;
        const by = pressing.reduce((a, b) => (b.edge > a.edge ? b : a));
        const root = by.root ?? other;
        if (stay.has(root)) continue;
        for (const p of pressing) p.presses = true;
        const far = place.x + place.w;
        const w = Math.max(resizeFloor(other, place).w, far - by.edge);
        pushers.push({ name: other, rows: place, x: by.edge, w, edge: by.edge + w, was: far, root, presses: false });
      }
      const over = pushers.find((p) => p.root && ((p.edge > p.was && !p.presses) || p.edge > GRID_COLUMNS));
      if (!over) {
        for (const p of pushers.slice(1)) Object.assign(result.panels[p.name], { x: mirror ? GRID_COLUMNS - p.x - p.w : p.x, w: p.w });
        return;
      }
      stay.add(over.root);
    }
  }

  // One press of Shift and an arrow key on a panel's handle in Arrange mode (the design's keyboard table):
  // Right and Left make it one column wider or narrower, Down and Up one row taller or shorter. Widened, the
  // panels beside it give up width (resizePanel); the panels in the way move down, then all settle upward.
  // `start`: the arrangement as this panel's presses began (the page keeps it while the presses go on), so the
  // panels beside get their width back as it is made narrower again. Gives {layout, limit}: the new layout (the
  // same object when nothing changes), and why it did not change ("smallest width", "largest width", "right
  // edge", "smallest height", "largest height"), else null.
  function keyResize(layout, name, key, names = namesOf(layout), start = layout) {
    const self = layout.panels[name];
    const [side, step] = RESIZE_KEYS[key];
    if (side === "w") {
      const w = self.w + step;
      if (w < resizeFloor(name, self).w) return { layout, limit: "smallest width" };
      if (w > GRID_COLUMNS) return { layout, limit: "largest width" };
      if (self.x + w > GRID_COLUMNS) return { layout, limit: "right edge" };
      return { layout: resizePanel(start, name, { w, h: self.h }, names), limit: null };
    }
    const h = self.h + step;
    if (h < resizeFloor(name, self).h) return { layout, limit: "smallest height" };
    if (h > MAX_H) return { layout, limit: "largest height" };
    return { layout: resizePanel(start, name, { w: self.w, h }, names), limit: null };
  }

  // ---- pinning to an edge (vzdv-work#105; the design docs/design/ids-layout-docks.md in vzdv-work) ----

  // The panels of `names` pinned to `dock`, in their order there; with `all`, the removed ones too.
  function dockPanels(layout, dock, names = namesOf(layout), { all = false } = {}) {
    return names
      .filter((name) => hasOwn(layout.panels, name) && layout.panels[name].dock === dock && (all || !isRemoved(layout, name)))
      .sort((a, b) => layout.panels[a].i - layout.panels[b].i);
  }

  // A dock's size (px at the sides, rows at the top and bottom): the layout's, or the one it starts with.
  function dockSize(layout, dock) {
    return layout.docks?.[dock]?.size ?? dockLimits(dock).start;
  }

  // `layout` with the dock's size `size`, within its limits. A new layout.
  function withDockSize(layout, dock, size) {
    const result = normalizeLayout(layout);
    const docks = { ...(result.docks ?? {}), [dock]: { size } };
    return normalizeLayout({ ...result, docks });
  }

  // The widths at the top or bottom edge: each panel's own (in columns of 24), cut in proportion when they add
  // up to more than 24, never under its floor (#103, finding 3). `widths` and `floors` in the dock's order.
  function flatWidths(widths, floors) {
    const total = widths.reduce((sum, w) => sum + w, 0);
    if (total <= GRID_COLUMNS) return [...widths];
    const cut = widths.map((w, k) => Math.max(floors[k], Math.floor((w * GRID_COLUMNS) / total)));
    while (cut.reduce((sum, w) => sum + w, 0) > GRID_COLUMNS) {
      // the widest that can still give a column, the last of equals
      let widest = -1;
      cut.forEach((w, k) => {
        if (w > floors[k] && (widest < 0 || w >= cut[widest])) widest = k;
      });
      if (widest < 0) break;
      cut[widest] -= 1;
    }
    return cut;
  }

  // Whether the panels `names` fit one row of 24 columns at their smallest widths.
  const flatRoom = (layout, names) => names.reduce((sum, name) => sum + resizeFloor(name, layout.panels[name]).w, 0) <= GRID_COLUMNS;

  // Each dock's panels numbered again after a change, the widths at the top and bottom cut to fit.
  function tidyDocks(result, names) {
    numberDocks(result.panels);
    for (const dock of ["top", "bottom"]) {
      const shown = dockPanels(result, dock, names);
      const widths = flatWidths(
        shown.map((name) => result.panels[name].w),
        shown.map((name) => resizeFloor(name, result.panels[name]).w),
      );
      shown.forEach((name, k) => {
        result.panels[name].w = widths[k];
        result.panels[name].x = Math.min(result.panels[name].x, GRID_COLUMNS - widths[k]);
      });
    }
    return result;
  }

  // `name` pinned to `dock` (#105), at place `at` among the panels the dock shows (null: last), from the grid
  // or another dock (or moved within its own). The grid settles upward into its room. Gives {layout, refused}:
  // refused is "room" when the top or bottom edge cannot fit it at the panels' smallest widths (the layout is
  // then the same object).
  function pinPanel(layout, name, dock, at = null, names = namesOf(layout)) {
    if (!DOCKS.includes(dock) || !hasOwn(layout.panels, name)) return { layout, refused: null };
    const result = normalizeLayout(layout);
    const others = dockPanels(result, dock, names).filter((other) => other !== name);
    if (!isSide(dock) && !flatRoom(result, [...others, name])) return { layout, refused: "room" };
    const before = at === null ? null : (others[Math.max(0, at)] ?? null);
    const place = result.panels[name];
    // between the places of its neighbours: numberDocks makes them whole
    place.dock = dock;
    place.i = before === null ? MAX_DOCK_INDEX + 1 : result.panels[before].i - 0.5;
    tidyDocks(result, names);
    return { layout: packLayout(result, gridPanels(result, names)), refused: null };
  }

  // `name` taken back into the grid (#105): at the place it had there, or at `to` ({x, y}: where it was
  // dropped); the panels it lands on move down, then all settle upward (the design's W2).
  function unpinPanel(layout, name, names = namesOf(layout), to = null) {
    const result = normalizeLayout(layout);
    if (!isDocked(result, name)) return result;
    // the flow with it still away: a panel on its row after it is under it once it is back
    const order = flowOrder(result, gridPanels(result, names));
    const place = result.panels[name];
    delete place.dock;
    delete place.i;
    if (to) {
      place.x = clampInteger(to.x, 0, GRID_COLUMNS - place.w);
      place.y = clampInteger(to.y, 0, MAX_Y);
    }
    numberDocks(result.panels);
    return settle(result, name, order, gridPanels(result, names));
  }

  // The keys of the design's table for a panel in a dock: along the edge they change its place there (Up and
  // Down at the sides, Left and Right at the top and bottom), with Shift its size (height at the sides, width
  // at the top and bottom). Gives {layout, kind, limit, end}: kind "place", "size" or "none" (an arrow that
  // means nothing there); limit why a size did not change; end "first" or "last" when it cannot move further.
  // `start`: the arrangement as this panel's presses began, for a width at the top and bottom (flatResize).
  function dockKey(layout, name, key, shift, names = namesOf(layout), start = layout) {
    const place = layout.panels[name];
    const dock = place.dock;
    const side = isSide(dock);
    const back = side ? "ArrowUp" : "ArrowLeft";
    const on = side ? "ArrowDown" : "ArrowRight";
    if (key !== back && key !== on) return { layout, kind: "none", limit: null, end: null };
    const step = key === on ? 1 : -1;
    if (!shift) {
      const order = dockPanels(layout, dock, names);
      const at = order.indexOf(name) + step;
      if (at < 0) return { layout, kind: "place", limit: null, end: "first" };
      if (at >= order.length) return { layout, kind: "place", limit: null, end: "last" };
      return { layout: pinPanel(layout, name, dock, at, names).layout, kind: "place", limit: null, end: null };
    }
    const result = normalizeLayout(layout);
    const self = result.panels[name];
    if (side) {
      const h = self.h + step;
      if (h < resizeFloor(name, self).h) return { layout, kind: "size", limit: "smallest height", end: null };
      if (h > MAX_H) return { layout, kind: "size", limit: "largest height", end: null };
      self.h = h;
      return { layout: result, kind: "size", limit: null, end: null };
    }
    const w = self.w + step;
    if (w < resizeFloor(name, self).w) return { layout, kind: "size", limit: "smallest width", end: null };
    const next = flatResize(start, name, w, names);
    if (!next) return { layout, kind: "size", limit: "largest width", end: null };
    return { layout: next, kind: "size", limit: null, end: null };
  }

  // `name`, pinned to the top or bottom edge, made `w` columns wide from `start`, the dock as the resize began.
  // The panels there sit in one row of 24, in their order, each with its own width, the room left over at the
  // end. Widened, the panels after it give up width as in the grid (resizePanel): the next one first, its right
  // edge staying put, down to its smallest width; then it is pushed along and the one after it gives; the room at
  // the end is taken last. Made narrower, they get their width back, never more than they had. Gives the new
  // layout, or null when the panels after it at their smallest widths leave no room for `w`.
  function flatResize(start, name, w, names = namesOf(start)) {
    const result = normalizeLayout(start);
    const row = dockPanels(result, result.panels[name].dock, names);
    const at = row.indexOf(name);
    let x = 0;
    const xs = row.map((other) => {
      const left = x;
      x += result.panels[other].w;
      return left;
    });
    const widths = new Map([[name, w]]);
    let edge = xs[at] + w;
    for (let k = at + 1; k < row.length && edge > xs[k]; k++) {
      const place = result.panels[row[k]];
      const given = Math.max(resizeFloor(row[k], place).w, xs[k] + place.w - edge);
      widths.set(row[k], given);
      edge += given;
    }
    if (edge > GRID_COLUMNS && w > result.panels[name].w) return null;
    for (const [other, width] of widths) {
      const place = result.panels[other];
      place.w = width;
      place.x = Math.min(place.x, GRID_COLUMNS - width);
    }
    return result;
  }

  // The most `name`, pinned to the top or bottom edge, can be widened to: the panels after it at their smallest
  // widths, the ones before it as they are.
  function flatLargest(layout, name, names = namesOf(layout)) {
    const row = dockPanels(layout, layout.panels[name].dock, names);
    const at = row.indexOf(name);
    const before = row.slice(0, at).reduce((sum, other) => sum + layout.panels[other].w, 0);
    const after = row.slice(at + 1).reduce((sum, other) => sum + resizeFloor(other, layout.panels[other]).w, 0);
    return GRID_COLUMNS - before - after;
  }

  // A panel's height at the side or width at the top or bottom, set by its grip (a drag) from `start`, the
  // layout as the drag began: within its floor and the room the dock has; at the top and bottom the panels after
  // it give up width (flatResize). A new layout.
  function dockResize(start, name, size, names = namesOf(start)) {
    const result = normalizeLayout(start);
    const self = result.panels[name];
    if (!isDocked(result, name)) return result;
    const floor = resizeFloor(name, self);
    if (isSide(self.dock)) {
      self.h = clampInteger(size, floor.h, MAX_H);
      return result;
    }
    const w = clampInteger(size, floor.w, Math.max(floor.w, flatLargest(result, name, names)));
    return flatResize(result, name, w, names) ?? result;
  }

  // The keys of a dock's size handle: toward the page's middle the dock grows (Right on the left edge, Left
  // on the right one, Down at the top, Up at the bottom), away from it it shrinks, by 16 px or one row; Home
  // and End go to the smallest and the largest. Gives {layout, limit}: limit "smallest" or "largest" when it
  // is there already (the layout is then the same object), null for a key it does not take.
  function dockSizeKey(layout, dock, key) {
    const grow = { left: "ArrowRight", right: "ArrowLeft", top: "ArrowDown", bottom: "ArrowUp" }[dock];
    const shrink = { left: "ArrowLeft", right: "ArrowRight", top: "ArrowUp", bottom: "ArrowDown" }[dock];
    const limits = dockLimits(dock);
    const size = dockSize(layout, dock);
    let next = null;
    if (key === grow) next = size + limits.step;
    else if (key === shrink) next = size - limits.step;
    else if (key === "Home") next = limits.min;
    else if (key === "End") next = limits.max;
    else return { layout, limit: null, taken: false };
    next = Math.min(limits.max, Math.max(limits.min, next));
    if (next === size) return { layout, limit: next === limits.max ? "largest" : "smallest", taken: true };
    return { layout: withDockSize(layout, dock, next), limit: null, taken: true };
  }

  // How the docks are drawn in a window `width` x `height` px (the design's D4, as #104 changed it; nothing of
  // it is saved). `docks`: for each edge {count: panels shown in it, size, folded: by hand}. An empty dock
  // takes no room, except in Arrange mode (a strip to drop on: 72 px at the sides, 48 at the top and
  // bottom); a folded one is a strip of 40 px at the sides, 32 at the top and bottom. The room between the
  // side docks is never under 768 px: the open side docks are drawn narrower in proportion, never under
  // 280 px; if that is not enough one of them folds by itself, the left one unless the controller opened it
  // (`prefer`), and the other is as wide as fits. The top and bottom together take at most half the window's
  // height; beyond that the bottom one folds by itself. Gives for each edge {px, state: "none" | "empty" |
  // "open" | "folded", auto: folded by the window}.
  const MAIN_MIN_PX = 768;
  const DOCK_STRIPS = Object.freeze({ side: { folded: 40, empty: 72 }, flat: { folded: 32, empty: 48 } });
  function drawDocks({ width, height, arranging = false, docks, prefer = "right" }) {
    const out = {};
    for (const dock of DOCKS) {
      const kind = isSide(dock) ? "side" : "flat";
      const { count = 0, size = dockLimits(dock).start, folded = false } = docks?.[dock] ?? {};
      if (!count) out[dock] = { px: arranging ? DOCK_STRIPS[kind].empty : 0, state: arranging ? "empty" : "none", auto: false };
      else if (folded) out[dock] = { px: DOCK_STRIPS[kind].folded, state: "folded", auto: false };
      else out[dock] = { px: kind === "side" ? size : size * ROW_HEIGHT, state: "open", auto: false };
    }
    const sides = ["left", "right"];
    const open = sides.filter((dock) => out[dock].state === "open");
    const fixed = sides.filter((dock) => out[dock].state !== "open").reduce((sum, dock) => sum + out[dock].px, 0);
    const room = width - MAIN_MIN_PX - fixed;
    const want = open.reduce((sum, dock) => sum + out[dock].px, 0);
    const least = DOCK_SIZES.side.min;
    if (open.length && want > room) {
      if (open.length === 2 && room >= 2 * least) {
        const left = Math.max(least, Math.min(room - least, Math.round((out.left.px * room) / want)));
        out.left.px = left;
        out.right.px = room - left;
      } else if (open.length === 2) {
        const keep = prefer === "left" ? "left" : "right";
        const fold = keep === "left" ? "right" : "left";
        out[fold] = { px: DOCK_STRIPS.side.folded, state: "folded", auto: true };
        out[keep].px = Math.max(least, Math.min(out[keep].px, room - DOCK_STRIPS.side.folded));
      } else {
        out[open[0]].px = Math.max(least, Math.min(out[open[0]].px, room));
      }
    }
    if (out.bottom.state === "open" && out.top.px + out.bottom.px > height / 2) {
      out.bottom = { px: DOCK_STRIPS.flat.folded, state: "folded", auto: true };
    }
    return out;
  }

  // ---- folded or open: kept in this browser for each dock, never in a layout (D3) ----

  // One key for each dock and controller; the right dock's is the NTML sidebar's of #83, so a controller who
  // folded NTML finds the right edge folded, and today's page and the grid agree.
  const FOLD_KEY = "vzdv.ids.dock";
  const SIDEBAR_KEY = "vzdv.ids.ntmlSidebar";
  function foldKey(dock, user) {
    const key = dock === "right" ? SIDEBAR_KEY : `${FOLD_KEY}.${dock}.folded`;
    return user ? `${key}.${user}` : key;
  }

  // Each dock folded or not, as this browser keeps it for this controller.
  function readFolded(storage, user) {
    const folded = {};
    for (const dock of DOCKS) {
      try {
        folded[dock] = storage?.getItem(foldKey(dock, user)) === "folded";
      } catch {
        folded[dock] = false;
      }
    }
    return folded;
  }

  function writeFolded(storage, user, dock, folded) {
    try {
      if (folded) storage.setItem(foldKey(dock, user), "folded");
      else storage.removeItem(foldKey(dock, user));
    } catch {
      // not kept, but still applied
    }
  }

  // ---- a panel never taller than its content (the design's size rule, vzdv-work#78) ----

  // The rows a panel of `height` rows takes for content `contentPx` px tall: enough for the content, at
  // most its height, at least one row.
  function contentRows(contentPx, height) {
    const rows = Math.ceil((Math.max(0, contentPx) + 2 * PANEL_MARGIN) / ROW_HEIGHT);
    return Math.max(1, Math.min(height, rows));
  }

  // The most a panel's inner list (the flight plans, the charts) may take, in px: what a panel of `height`
  // rows shows, less the rest of its content (`restPx`); never less than three rows, so a list never
  // vanishes (the whole panel scrolls then).
  function listHeight(height, restPx) {
    return Math.max(3 * ROW_HEIGHT, height * ROW_HEIGHT - 2 * PANEL_MARGIN - Math.max(0, restPx));
  }

  // The layout as the locked page shows it: each panel of `names` `rows[name]` rows tall (contentRows), in
  // the saved layout's order, settled upward. A panel without rows keeps its height. A new layout.
  function fitLayout(layout, rows, names = namesOf(layout)) {
    const result = normalizeLayout(layout);
    for (const name of names) {
      if (Number.isFinite(rows[name])) result.panels[name].h = Math.max(1, Math.min(result.panels[name].h, Math.round(rows[name])));
    }
    // fitted heights may be under the smallest size: placed as given, not normalized again
    const order = readingOrder(result, names);
    const placed = [];
    for (const name of order) {
      const place = result.panels[name];
      place.y = Math.max(0, ...placed.filter((other) => sharesColumns(other, place)).map((other) => other.y + other.h));
      placed.push(place);
    }
    return result;
  }

  // ---- the flight plans' height from before (vzdv-work#72): taken over by the panel on /ids ----

  // #72 kept the list's height in px, for each controller, apart for the overview and an airport's page:
  // {"overview": 300, "airport": 500} under "vzdv.ids.planHeight.<cid>". On /ids the panel's height replaces
  // its handle: the overview's height is read once more, the airport page's is left alone.
  const PLANS_HEIGHT_KEY = "vzdv.ids.planHeight";

  function plansHeightKey(user) {
    return user ? `${PLANS_HEIGHT_KEY}.${user}` : PLANS_HEIGHT_KEY;
  }

  // The overview's list height #72 kept in `storage` for this controller, in whole px, or null.
  function readPlansHeight(storage, user) {
    try {
      const saved = JSON.parse(storage?.getItem(plansHeightKey(user)) ?? "null");
      const height = isObject(saved) ? saved.overview : null;
      return typeof height === "number" && Number.isFinite(height) && height > 0 ? Math.round(height) : null;
    } catch {
      return null;
    }
  }

  // Forget the overview's list height (Reset to default); the airport page's stays.
  function forgetPlansHeight(storage, user) {
    try {
      const key = plansHeightKey(user);
      const saved = JSON.parse(storage.getItem(key) ?? "null");
      if (!isObject(saved) || !hasOwn(saved, "overview")) return;
      delete saved.overview;
      if (Object.keys(saved).length) storage.setItem(key, JSON.stringify(saved));
      else storage.removeItem(key);
    } catch {
      // nothing was kept, or nothing can be changed
    }
  }

  // The Flight plans panel's rows for a list `listPx` px tall under the rest of the panel (`restPx`: its
  // heading, switches and edges), within its smallest size and the grid's.
  function plansRows(restPx, listPx) {
    const rows = Math.ceil((Math.max(0, restPx) + Math.max(0, listPx) + 2 * PANEL_MARGIN) / ROW_HEIGHT);
    return Math.max(SMALLEST.plans.h, Math.min(MAX_H, rows));
  }

  // The grid a controller starts from when nothing is saved: the default, with the Flight plans panel
  // `rows` tall when #72's height is taken over (null: the default's), the panels under it moved to fit.
  function startLayout(rows = null) {
    const layout = defaultLayout();
    if (!Number.isFinite(rows) || rows === layout.panels.plans.h) return layout;
    const { x, y } = layout.panels.plans;
    return movePanel(layout, "plans", { x, y, h: clampInteger(rows, SMALLEST.plans.h, MAX_H) });
  }

  // ---- what the message line says (columns and rows spoken from 1; the saved numbers count from 0) ----

  const placeText = (place) => `column ${place.x + 1}, row ${place.y + 1}`;
  const sizeText = (place) => `${place.w} wide, ${place.h} tall`;

  const MESSAGES = Object.freeze({
    // the hint of #104, which adds pinning
    arrange: "Drag a panel to move it or pin it to an edge, a grip to resize it. Nothing is saved until Done.",
    arrangeTouch: "Press and hold a panel or one of its grips, then drag.",
    keys: "Arrow keys move it, Shift + arrow keys resize it, L R T B pin it to an edge, Esc puts it back, Delete removes it.",
    // the airport table's, which cannot be removed
    keysFixed: "Arrow keys move it, Shift + arrow keys resize it, L R T B pin it to an edge, Esc puts it back.",
    // a panel pinned to an edge (#105)
    keysDocked: "Arrow keys along the edge move it, Shift + arrow keys resize it, L R T B pin it to another edge, G takes it back.",
    saved: "Layout saved",
    savedHere: "Layout saved on this device only",
    notKept: "This browser could not keep the layout.",
    reset: "Layout reset to default",
  });

  // The edges as the messages name them (#105).
  const EDGE_NAMES = Object.freeze({ left: "left edge", right: "right edge", top: "top edge", bottom: "bottom edge" });
  const edgeTitle = (dock) => `${dock[0].toUpperCase()}${dock.slice(1)} edge`;
  // A pinned panel's one size: its height at the sides (its width is the dock's), its width at the top and
  // bottom (its height is the dock's).
  const dockedSizeText = (dock, place) => (isSide(dock) ? `${place.h} tall` : `${place.w} wide`);

  // A panel's handle: its spoken name, and where it is pinned.
  function handleLabel(name, place) {
    if (DOCKS.includes(place.dock)) return `${panelTitle(name)}, pinned to the ${EDGE_NAMES[place.dock]}, ${dockedSizeText(place.dock, place)}`;
    return `${panelTitle(name)}, ${sizeText(place)}`;
  }

  // When a panel's handle gets the focus.
  function focusMessage(name, place) {
    return `${panelTitle(name)}: ${placeText(place)}, ${sizeText(place)}.`;
  }

  // After an arrow key: what `keyMove` gave, and where the panel is now.
  function moveMessage(name, key, result, place) {
    const panel = panelTitle(name);
    if (result.edge) return `${panel} is at the ${result.edge} edge.`;
    if (key === "ArrowLeft" || key === "ArrowRight") return `${panel}: ${placeText(place)}.`;
    const below = key === "ArrowDown";
    if (!result.past) return `Nothing ${below ? "below" : "above"} ${panel}.`;
    return `${panel}: ${placeText(place)}, ${below ? "below" : "above"} ${panelTitle(result.past)}.`;
  }

  // After Shift and an arrow key: what `keyResize` gave, and the panel's size now.
  function resizeMessage(name, result, place) {
    const panel = panelTitle(name);
    if (result.limit === "right edge") return `${panel} is at the right edge.`;
    if (result.limit) return `${panel} is at its ${result.limit}.`;
    return `${panel}: ${sizeText(place)}.`;
  }

  // A panel removed, and one brought back (the panel picker).
  function removedMessage(name) {
    if (isWidget(name)) return `${panelTitle(name)} removed. Add it again from Layout, Airport details.`;
    return `${panelTitle(name)} removed. Bring it back from Layout, Panels.`;
  }

  // An airport widget added (#106), refused, or dropped by "Done" because its airport left the IDS list.
  const addedMessage = (name, place) => `${panelTitle(name)} added: ${placeText(place)}, ${sizeText(place)}.`;
  const WIDGET_MESSAGES = Object.freeze({
    double: (icao) => `${icao} details are on the page already.`,
    limit: () => `${MAX_WIDGETS} of ${MAX_WIDGETS} airports. Remove one to add another.`,
    unknown: (icao) => `${icao} is not an airport with details in the IDS.`,
  });
  const refusedMessage = (icao, refused) => WIDGET_MESSAGES[refused](icao);
  const widgetCountText = (count) => `${count} of ${MAX_WIDGETS} airports${count >= MAX_WIDGETS ? ". Remove one to add another." : ""}`;
  const goneMessage = (names) => names.map((name) => `${panelTitle(name)} removed: ${widgetAirport(name)} is no longer on the IDS list.`).join(" ");

  function backMessage(name, place) {
    return `${panelTitle(name)} is back: ${placeText(place)}, ${sizeText(place)}.`;
  }

  // After Esc: the panel is back where it was when it got the focus.
  function putBackMessage(name, place) {
    return `${panelTitle(name)} put back: ${placeText(place)}, ${sizeText(place)}.`;
  }

  // The controller's own layouts (#81) and a listed layout chosen.
  const ownSavedMessage = (name) => `“${name}” is saved in My layouts.`;
  const renamedMessage = (from, to) => `“${from}” is now “${to}”.`;
  const deletedMessage = (name) => `“${name}” deleted.`;
  const chosenMessage = (name) => `“${name}” is on the page. Done keeps it.`;
  const replaceQuestion = (name) => `Replace your arrangement with “${name}”? To keep yours, save it in My layouts first.`;

  // ---- what the message line says of the docks (#105; the design's keyboard table) ----

  // `name`'s place among `order` (a dock's panels): its number, and the panel before it (below one at the
  // sides, right of one at the top and bottom), else the one after it.
  function dockPlace(name, dock, order) {
    const at = order.indexOf(name);
    const count = `${at + 1} of ${order.length}`;
    const side = isSide(dock);
    if (at > 0) return { count, next: `${side ? "below" : "right of"} ${panelTitle(order[at - 1])}` };
    if (order.length > 1) return { count, next: `${side ? "above" : "left of"} ${panelTitle(order[1])}` };
    return { count, next: "" };
  }

  // After L, R, T, B, the pin menu or a drop on a dock: "Weather lookup pinned to the left edge, 2 of 2, below
  // Charts lookup."
  function pinnedMessage(name, dock, order) {
    const { count, next } = dockPlace(name, dock, order);
    return `${panelTitle(name)} pinned to the ${EDGE_NAMES[dock]}, ${count}${next ? `, ${next}` : ""}.`;
  }

  // After G, "Back into the grid" or a drop on the grid.
  function inGridMessage(name, place) {
    return `${panelTitle(name)} is back in the grid: ${placeText(place)}, ${sizeText(place)}.`;
  }

  // A pinned panel's handle in focus, and its place changed in the dock.
  function dockedFocusMessage(name, dock, order, place) {
    const { count, next } = dockPlace(name, dock, order);
    return `${panelTitle(name)}: ${count} on the ${EDGE_NAMES[dock]}${next ? `, ${next}` : ""}, ${dockedSizeText(dock, place)}.`;
  }

  function dockMoveMessage(name, dock, order, end) {
    if (end) return `${panelTitle(name)} is the ${end} panel on the ${EDGE_NAMES[dock]}.`;
    const { count, next } = dockPlace(name, dock, order);
    return `${panelTitle(name)}: ${count} on the ${EDGE_NAMES[dock]}${next ? `, ${next}` : ""}.`;
  }

  function dockResizeMessage(name, dock, place, limit) {
    if (limit) return `${panelTitle(name)} is at its ${limit}.`;
    return `${panelTitle(name)}: ${dockedSizeText(dock, place)}.`;
  }

  // An arrow that means nothing there (Left and Right at the sides, Up and Down at the top and bottom).
  function pinnedArrowMessage(name, dock) {
    return `${panelTitle(name)} is pinned to the ${EDGE_NAMES[dock]}. G takes it back into the grid.`;
  }

  // The top or bottom edge cannot take it at the panels' smallest widths.
  function noRoomMessage(name, dock) {
    return `No room on the ${EDGE_NAMES[dock]} for ${panelTitle(name)}. Take a panel out of it first.`;
  }

  // A dock's fold control used, and a dock the window folded.
  const foldMessage = (dock, folded) => `${edgeTitle(dock)} ${folded ? "folded" : "open"}.`;
  const autoFoldMessage = (dock) => `The ${EDGE_NAMES[dock]} was folded to keep room for the page.`;

  // A dock's size handle moved by its keys.
  function dockSizeMessage(dock, size, limit) {
    const side = isSide(dock);
    if (limit) return `The ${EDGE_NAMES[dock]} is at its ${side ? (limit === "largest" ? "widest" : "narrowest") : limit === "largest" ? "tallest" : "lowest"}.`;
    return `The ${EDGE_NAMES[dock]}: ${size} ${side ? "px wide" : `row${size === 1 ? "" : "s"} tall`}.`;
  }

  const api = {
    PANELS, REMOVABLE_PANELS, PANEL_NAMES, SMALLEST, LAYOUT_VERSION, GRID_COLUMNS, ROW_HEIGHT, PANEL_MARGIN, ARROW_KEYS, MESSAGES,
    defaultLayout, normalizeLayout, parseLayout,
    storageKey, savedLayout, layoutText, isDefaultLayout, readLayout, writeLayout, clearLayout, layoutWith,
    syncKey, readSync, writeSync, accountCopy, pickLayout,
    readingOrder, packLayout, movePanel, neighbour, keyMove, keyResize, resizePanel, isRemoved, shownPanels, removePanel, bringBack,
    contentRows, listHeight, fitLayout,
    plansHeightKey, readPlansHeight, forgetPlansHeight, plansRows, startLayout,
    handleLabel, focusMessage, moveMessage, resizeMessage, putBackMessage, removedMessage, backMessage,
    MAX_OWN, MAX_NAME, NAME_MESSAGES, nameProblem, normalizeOwn, normalizeDocument, splitDocument, joinDocument,
    ownLayout, saveOwn, renameOwn, deleteOwn, shownLayout, shownKey, readShown, writeShown,
    ownSavedMessage, renamedMessage, deletedMessage, chosenMessage,
    useFloors, resizeFloor, facilityLayouts, isOwnArrangement, replaceQuestion,
    DOCKS, DOCK_SIZES, MAX_DOCK_INDEX, isSide, dockLimits, isDocked, gridPanels, dockPanels, dockSize, withDockSize,
    flatWidths, pinPanel, unpinPanel, dockKey, dockResize, flatResize, flatLargest, dockSizeKey, drawDocks, foldKey, readFolded, writeFolded,
    pinnedMessage, inGridMessage, dockedFocusMessage, dockMoveMessage, dockResizeMessage, pinnedArrowMessage,
    noRoomMessage, foldMessage, autoFoldMessage, dockSizeMessage, EDGE_NAMES,
    WIDGET_PREFIX, MAX_WIDGETS, WIDGET_START, WIDGET_SMALLEST, isWidget, widgetName, widgetAirport, panelTitle, isRemovable,
    widgetsOf, namesOf, withoutWidgets, withListedWidgets, listedDocument, addWidget, withWidgets,
    addedMessage, refusedMessage, widgetCountText, goneMessage,
  };
  if (typeof module !== "undefined" && module.exports) {
    module.exports = api;
    return;
  }
  window.idsLayout = api;

  // ---- the page (a browser only) ----

  const WIDE = "(min-width: 1200px)";
  // the longest the panels wait for the grid on a page load with a saved layout
  const PENDING_MS = 1000;
  const SAVED_MESSAGE_MS = 4000;
  const PENDING_CLASS = "ids-layout-pending";
  const PENDING_NTML_CLASS = "ids-layout-pending-ntml";
  // where the account's copy is saved and removed, and how long a request may take
  const LAYOUT_URL = "/ids/layout";
  const SEND_MS = 10000;

  const script = document.currentScript;
  const user = script?.dataset.user || "";
  let storage = null;
  try {
    storage = window.localStorage;
  } catch {
    // storage blocked: nothing is kept, and nothing saved is read
  }
  const wide = window.matchMedia(WIDE);

  // The facility's layouts (#80), from the file `/ids` puts on the script tag. First: a layout is repaired to
  // the sizes they need, so one chosen from them and saved comes back as it was drawn.
  const { layouts: facility, floors: facilityFloors } = facilityLayouts(script?.dataset.layoutPresets ?? "");
  useFloors(facilityFloors);

  // The layout this page keeps (null: today's page) and the controller's own named layouts (#81), one
  // document chosen on load from the browser's copy and the account's (vzdv-work#79), then changed by "Done",
  // "Reset to default" and the own layouts' save, rename and delete. The browser keeps it too, where it can;
  // with the browser keeping nothing, the account's copy still lays out the page.
  const account = accountCopy(script?.dataset);
  let saved = null;
  let own = [];
  let sync = null;
  let firstSend = null;
  if (user) {
    const choice = pickLayout({ local: readLayout(storage, user), sync: readSync(storage, user), account });
    ({ arrangement: saved, own } = splitDocument(choice.layout));
    sync = choice.sync;
    firstSend = choice.send;
    if (choice.layout) writeLayout(storage, user, choice.layout);
    else clearLayout(storage, user);
    writeSync(storage, user, sync);
  } else {
    ({ arrangement: saved, own } = splitDocument(readLayout(storage, user)));
  }

  // Before the first paint: with a saved layout, the main content's panels stay hidden until the grid is
  // on (CSS on the class), at most PENDING_MS, so the page does not jump from today's layout to the grid.
  let pendingTimer = null;
  function endPending() {
    if (pendingTimer !== null) window.clearTimeout(pendingTimer);
    pendingTimer = null;
    document.documentElement.classList.remove(PENDING_CLASS, PENDING_NTML_CLASS);
  }
  if (wide.matches && saved) {
    document.documentElement.classList.add(PENDING_CLASS);
    // NTML too when the layout does not keep it on the right edge (#105): it would jump from there
    if (saved.panels.ntml?.dock !== "right" || saved.panels.ntml.removed) document.documentElement.classList.add(PENDING_NTML_CLASS);
    pendingTimer = window.setTimeout(endPending, PENDING_MS);
  }

  // The library's two files, asked for once, only when a grid is wanted.
  let library = null;
  function loadLibrary() {
    if (window.GridStack) return Promise.resolve();
    library ??= Promise.all([
      new Promise((resolve, reject) => {
        const link = document.createElement("link");
        link.rel = "stylesheet";
        link.href = script.dataset.gridstackCss;
        link.addEventListener("load", resolve);
        link.addEventListener("error", reject);
        document.head.appendChild(link);
      }),
      new Promise((resolve, reject) => {
        const tag = document.createElement("script");
        tag.src = script.dataset.gridstackJs;
        tag.addEventListener("load", resolve);
        tag.addEventListener("error", reject);
        document.head.appendChild(tag);
      }),
    ]).then(() => {
      if (!window.GridStack) throw new Error("gridstack did not load");
    });
    library.catch(() => {
      // asked for again on the next try
      library = null;
    });
    return library;
  }

  function setUpPage() {
    const page = document.querySelector("#ids-page");
    const bar = page?.querySelector("#ids-layout-bar");
    if (!page || page.dataset.mode !== "overview" || !bar) {
      endPending();
      return;
    }
    const q = (selector) => page.querySelector(selector);
    const head = q(".ids-head");
    const arrangeButton = q("#ids-layout-arrange");
    const menu = q("#ids-layout-menu");
    const menuButton = q("#ids-layout-menu-button");
    const doneButton = q("#ids-layout-done");
    const resetItem = q("#ids-layout-reset");
    const resetAsk = q("#ids-layout-reset-ask");
    const localOnly = q("#ids-layout-local");
    // the facility's layouts in the menu (vzdv-work#80), and the question before one replaces the controller's
    const facilityGroup = q("#ids-layout-facility");
    const facilityList = q("#ids-layout-facility-list");
    const chooseAsk = q("#ids-layout-choose-ask");
    const chooseText = q("#ids-layout-choose-text");
    // the controller's own layouts in the menu (vzdv-work#81)
    const ownList = q("#ids-layout-own-list");
    const saveAsItem = q("#ids-layout-save-as");
    const limitLine = q("#ids-layout-limit");
    const nameBox = q("#ids-layout-name");
    const nameInput = q("#ids-layout-name-input");
    const nameError = q("#ids-layout-name-error");
    const deleteAsk = q("#ids-layout-delete-ask");
    const deleteText = q("#ids-layout-delete-text");
    const resetOwn = q("#ids-layout-reset-own");
    // the panel picker's switches (vzdv-work#82): one for each panel that can be removed, and the airport table's
    const switches = [...page.querySelectorAll("input[data-panel-name]")];
    const fixedSwitch = q("#ids-layout-show-airports");
    const live = q("#ids-layout-live");
    const errorLine = q("#ids-layout-error");
    const coarse = window.matchMedia("(pointer: coarse)");
    // the panels: the main content's six, and NTML beside it (#105)
    const panelElement = (name) => page.querySelector(`[data-panel="${name}"]`);
    // the airport widgets (#106): the menu's part, the airports a widget may show (its list's), the template a
    // widget is made from, and the address the page's poll asks (static/ids_page.js reads it each time)
    const widgetGroup = q("#ids-layout-widgets");
    const widgetList = q("#ids-layout-widget-list");
    const widgetSelect = q("#ids-layout-widget-select");
    const widgetAdd = q("#ids-layout-widget-add");
    const widgetCount = q("#ids-layout-widget-count");
    const widgetRefused = q("#ids-layout-widget-refused");
    const resetWidgets = q("#ids-layout-reset-widgets");
    const widgetTemplate = document.querySelector("#ids-widget-template");
    const airports = widgetSelect ? [...widgetSelect.options].map((option) => option.value) : [];
    const POLL_URL = page.dataset.url;
    let asked = [];
    // a panel's inner list, which follows the panel's height in the grid (the flight plans, the chart list);
    // in the other panels the whole content scrolls
    const LISTS = { plans: "#ids-plans-scroll", charts: "#ids-charts-result" };
    const listOf = (name) => (LISTS[name] ? panelElement(name)?.querySelector(LISTS[name]) : null) ?? null;

    let grid = null;
    let gridElement = null;
    // where the removed panels wait, hidden, not torn down: the page's script keeps their data current, and their
    // content is neither reached by Tab nor read out
    let holder = null;
    let homes = [];
    let items = new Map();
    let names = [];
    let layout = null; // the saved layout the grid shows, with the entries of panels it does not
    let arranging = false;
    let dragging = false;
    let focusSnapshot = null;
    let moveStart = null; // the arrangement when a drag or a resize by the mouse began
    // a grid panel resized by its grip (the mouse, a touch): its name, the arrangement as it began, the panels in the
    // grid then; and a pinned panel's grip being dragged ({cancel}: Esc puts the dock back as the drag began)
    let resizing = null;
    let gripping = null;
    // the presses of Shift and the arrow keys on one panel: its name, the arrangement as they began, and the one
    // they left (layoutText); another key, another panel or any other change starts again
    let keySession = null;
    let messageTimer = null;
    let fitQueued = false;
    let start = null; // the layout this controller started arranging from, when nothing was saved
    // The docks on the four edges (#105): each dock's parts while the page is a grid; folded or open as this
    // browser keeps it; the side dock the controller opened when the window cannot show both (D4); how they
    // were drawn last
    let docks = null;
    let folded = readFolded(storage, user);
    let prefer = "right";
    let drawn = null;
    // while a panel is dragged: the dock under the pointer and its place there ({dock, at}), else null
    let target = null;
    // a pinned panel held by the pointer (#105), and a press that may become one; a grid panel the library drags
    let held = null;
    let gridDrag = null;
    let press = null;
    // the focus put back on a panel's name button after it moved: not a new focus (its Esc keeps its place)
    let refocusing = false;
    // where a panel lands while it is dragged over a dock, and in the grid while a pinned one is
    const placeholder = document.createElement("div");
    placeholder.className = "ids-dock-placeholder";
    placeholder.setAttribute("aria-hidden", "true");
    const landing = document.createElement("div");
    landing.className = "ids-layout-landing";
    landing.setAttribute("aria-hidden", "true");
    // each panel's content changing size (a poll, the switches, a lookup) applies the size rules again, in a task
    // of its own: a change made inside the observer's callback would be one it cannot report in the same frame.
    // A message, not an animation frame: a page in a background tab keeps its panels fitted too
    const observer = "ResizeObserver" in window ? new window.ResizeObserver(() => scheduleFit()) : null;
    const fitChannel = new MessageChannel();
    fitChannel.port1.onmessage = () => fitNow();
    // a save or a reset the account has not got yet: "Saved on this device only" until one reaches it. On
    // load, one the page could not send because the account could not be read
    let unsent = account.state !== "ok" && !!sync?.pending;
    let sends = Promise.resolve();
    let lastSend = 0;
    // the listed layout this browser shows, as it last chose it (the menu marks it when two are alike)
    let chosen = readShown(storage, user);
    // the name field open: {mode: "save"}, or {mode: "rename", name, button}; the layout asked about deleting
    let naming = null;
    let deleting = null;
    // the facility layout asked about: {name, item}
    let choosing = null;

    // The message line: shown while the page is a grid, spoken always (role="status").
    function say(text, { hint = "", forMs = 0 } = {}) {
      if (messageTimer !== null) window.clearTimeout(messageTimer);
      messageTimer = null;
      live.replaceChildren(text);
      // the whole line in its title: where the main content is narrow it is cut with an ellipsis
      live.title = hint ? `${text} ${hint}` : text;
      if (hint) {
        // seen, not spoken: the handle's description says it
        const keys = document.createElement("span");
        keys.setAttribute("aria-hidden", "true");
        keys.textContent = ` ${hint}`;
        live.appendChild(keys);
      }
      if (forMs)
        messageTimer = window.setTimeout(() => {
          live.replaceChildren();
          live.title = "";
        }, forMs);
    }

    const placeOf = (name) => {
      const node = items.get(name).item.gridstackNode;
      return { x: node.x, y: node.y, w: node.w, h: node.h };
    };
    const samePlace = (a, b) => a.x === b.x && a.y === b.y && a.w === b.w && a.h === b.h;
    // the panels in the grid: those the layout neither marks removed nor pins to an edge
    const inGrid = () => (layout ? gridPanels(layout, names) : []);
    // the layout being arranged: the grid's places, and a removed or pinned panel's entry as it is; locked, the
    // saved one (the grid shows it fitted)
    const currentLayout = () => (arranging ? layoutWith(layout, Object.fromEntries(inGrid().map((name) => [name, placeOf(name)]))) : layout);
    const nameOf = (item) => item.getAttribute("gs-id");

    // Today's page: the flight plans list as tall as #72 left it for this controller (its handle is gone from
    // /ids: the panel's height replaces it), the chart list as before.
    function todayLists() {
      const plans = listOf("plans");
      if (plans) {
        const height = readPlansHeight(storage, user);
        plans.style.maxHeight = height ? `${height}px` : "";
      }
      const charts = listOf("charts");
      if (charts) charts.style.maxHeight = "";
    }

    // NTML's own fold control (#83) on today's page; once the page is a grid the right dock's fold replaces it
    // (#105, under the same key), so NTML is open there and gets this browser's state back with today's page.
    function foldSidebar(isFolded) {
      const aside = q("#ids-ntml");
      const toggle = q("#ids-ntml-toggle");
      const content = q("#ids-ntml-content");
      if (!aside || !toggle || !content) return;
      if (isFolded) aside.dataset.folded = "true";
      else delete aside.dataset.folded;
      toggle.setAttribute("aria-expanded", String(!isFolded));
      toggle.setAttribute("title", isFolded ? "Open the NTML sidebar" : "Fold the NTML sidebar");
      content.hidden = isFolded;
    }

    // The grid a controller starts from when nothing is saved: the default, with the Flight plans panel as
    // tall as #72's height makes the list. The rest of the panel is measured with the list open, at the
    // width it has on today's page and in the default grid alike.
    function startFor() {
      const height = readPlansHeight(storage, user);
      const list = listOf("plans");
      const box = list?.closest("details") ?? null;
      if (!height || !list || !box) return startLayout();
      const open = box.open;
      box.open = true;
      const rest = box.offsetHeight - list.offsetHeight;
      box.open = open;
      return startLayout(plansRows(rest, height));
    }

    // The panels in the order Tab reaches them (the design's): the top dock, the left one, the grid in reading
    // order, the right dock, the bottom one; none in a folded dock.
    function tabOrder(current) {
      const docked = (dock) => (drawn?.[dock]?.state === "open" ? dockPanels(current, dock, names) : []);
      return [...docked("top"), ...docked("left"), ...readingOrder(current, gridPanels(current, names)), ...docked("right"), ...docked("bottom")];
    }

    // Each panel's handle says the panel's size and where it is pinned; the grid's items follow reading order,
    // so Tab does too. The focused item never leaves the document (it would lose the focus): the others move
    // around it.
    function refreshItems() {
      const current = currentLayout();
      for (const name of names) {
        const place = current.panels[name];
        const { item, handle, size, icon, pinItems } = items.get(name);
        const dock = isDocked(current, name) ? place.dock : null;
        handle.setAttribute("aria-label", handleLabel(name, place));
        handle.setAttribute("aria-describedby", `ids-layout-keys${dock ? "-docked" : ""}${isRemovable(name) ? "" : "-fixed"}`);
        size.textContent = dock ? dockedSizeText(dock, place) : `${place.w} × ${place.h}`;
        icon.className = `bi ${dock ? "bi-pin-angle-fill" : "bi-arrows-move"} me-1`;
        // a pinned panel's saved height (sides) or width (top, bottom), for the dock's styles
        item.style.setProperty("--w", String(place.w));
        item.style.setProperty("--h", String(place.h));
        for (const [key, button] of pinItems) button.disabled = key === (dock ?? "grid");
      }
      const order = readingOrder(current, inGrid()).map((name) => items.get(name).item);
      const focused = order.find((item) => item.contains(document.activeElement));
      if (!focused) {
        for (const item of order) gridElement.appendChild(item);
        return;
      }
      const at = order.indexOf(focused);
      for (const item of order.slice(0, at)) gridElement.insertBefore(item, focused);
      let after = focused;
      for (const item of order.slice(at + 1)) {
        after.after(item);
        after = item;
      }
    }

    // A pinned panel's menu: the four edges and the grid, each with its key (the design's "By the pin button").
    const PIN_ACTIONS = [
      ["left", "bi-chevron-bar-left", "Pin to the left edge", "L"],
      ["right", "bi-chevron-bar-right", "Pin to the right edge", "R"],
      ["top", "bi-chevron-bar-up", "Pin to the top edge", "T"],
      ["bottom", "bi-chevron-bar-down", "Pin to the bottom edge", "B"],
      ["grid", "bi-grid", "Back into the grid", "G"],
    ];
    const iconElement = (name) => {
      const icon = document.createElement("i");
      icon.className = `bi ${name}`;
      icon.setAttribute("aria-hidden", "true");
      return icon;
    };
    // a press on these is their own, never a drag of the panel around them
    const keepPress = (element) => {
      for (const type of ["mousedown", "pointerdown", "touchstart"]) element.addEventListener(type, (event) => event.stopPropagation(), { passive: true });
    };

    // An airport widget's panel (#106), from the page's template: named for its airport (its heading's id, its
    // link, its charts button), and "Loading KASE…" until the poll answers; an airport no longer on the IDS list
    // says so, without a link.
    function makeWidgetElement(name) {
      const icao = widgetAirport(name);
      const element = widgetTemplate.content.firstElementChild.cloneNode(true);
      const part = (field) => element.querySelector(`[data-field="${field}"]`);
      element.dataset.panel = name;
      element.dataset.widget = icao;
      const title = element.querySelector(".ids-widget-title");
      title.id = `ids-airport-${icao}-title`;
      element.setAttribute("aria-labelledby", title.id);
      element.querySelector(".ids-widget-head").dataset.key = icao;
      const charts = part("charts");
      charts.title = `Show ${icao} charts`;
      charts.setAttribute("aria-label", `Show ${icao} charts`);
      const listed = airports.includes(icao);
      const link = part("link");
      if (listed) {
        link.href = `/ids/${icao}`;
        link.textContent = icao;
      } else {
        link.remove();
        part("plain").textContent = icao;
        part("plain").hidden = false;
        charts.hidden = true;
        element.dataset.gone = "true";
      }
      element.dataset.state = listed ? "loading" : "gone";
      part("state").textContent = listed ? `Loading ${icao}…` : `${icao} is no longer on the IDS list. Remove this panel in Arrange.`;
      part("state").className = listed ? "text-muted small mb-0" : "small mb-0";
      return element;
    }

    function makeItem(name) {
      const item = document.createElement("div");
      item.className = "grid-stack-item ids-layout-item";
      item.setAttribute("gs-id", name);
      const content = document.createElement("div");
      content.className = "grid-stack-item-content ids-layout-content";
      const body = document.createElement("div");
      body.className = "ids-layout-body";
      // a widget's panel is the page's while it is on it; the page's own go back where they came from
      const element = isWidget(name) ? makeWidgetElement(name) : panelElement(name);
      if (!isWidget(name)) homes.push([element, element.parentNode, element.nextSibling]);
      body.appendChild(element);
      content.appendChild(body);
      // the name, in the panel's middle while arranging; the whole panel moves it. A button by its role, not
      // a <button>: the library starts no drag on a press inside a <button> that is not itself the handle
      const tag = document.createElement("span");
      tag.className = "btn-group btn-group-sm ids-layout-tag";
      const handle = document.createElement("span");
      handle.setAttribute("role", "button");
      handle.tabIndex = 0;
      handle.className = "btn btn-secondary ids-layout-handle";
      handle.title = panelTitle(name);
      const icon = iconElement("bi-arrows-move me-1");
      const size = document.createElement("span");
      size.className = "ids-layout-size";
      size.setAttribute("aria-hidden", "true");
      handle.append(icon, panelTitle(name), size);
      tag.appendChild(handle);
      // its middle part pins it to an edge or takes it back (#105): a menu, the way to pin without dragging
      const pinGroup = document.createElement("span");
      pinGroup.className = "btn-group btn-group-sm";
      const pin = document.createElement("button");
      pin.type = "button";
      pin.className = "btn btn-secondary ids-layout-pin";
      pin.dataset.bsToggle = "dropdown";
      pin.setAttribute("aria-expanded", "false");
      pin.setAttribute("aria-haspopup", "menu");
      pin.setAttribute("aria-label", `Pin ${panelTitle(name)} to an edge`);
      pin.title = "Pin to an edge, or take it back into the grid";
      pin.appendChild(iconElement("bi-pin-angle"));
      const pinMenu = document.createElement("div");
      pinMenu.className = "dropdown-menu ids-layout-pinmenu";
      pinMenu.setAttribute("role", "menu");
      const pinItems = new Map();
      for (const [key, iconName, label, letter] of PIN_ACTIONS) {
        if (key === "grid") {
          const line = document.createElement("hr");
          line.className = "dropdown-divider";
          pinMenu.appendChild(line);
        }
        const action = document.createElement("button");
        action.type = "button";
        action.className = "dropdown-item";
        action.setAttribute("role", "menuitem");
        const text = document.createElement("span");
        text.append(iconElement(iconName), label);
        const kbd = document.createElement("kbd");
        kbd.textContent = letter;
        action.append(text, kbd);
        action.addEventListener("click", () => placeNamed(name, key));
        pinItems.set(key, action);
        pinMenu.appendChild(action);
      }
      keepPress(pin);
      keepPress(pinMenu);
      pinGroup.append(pin, pinMenu);
      tag.appendChild(pinGroup);
      // its right part removes the panel (vzdv-work#82); the airport table has none. A <button>, so a press on
      // it starts no drag, and a touch on it is its own (no press-and-hold of the panel around it)
      if (isRemovable(name)) {
        const remove = document.createElement("button");
        remove.type = "button";
        remove.className = "btn btn-secondary ids-layout-remove";
        remove.setAttribute("aria-label", `Remove ${panelTitle(name)}`);
        remove.title = isWidget(name) ? "Remove. Add it again from Layout, Airport details." : "Remove. Bring it back from Layout, Panels.";
        remove.appendChild(iconElement("bi-x-lg"));
        remove.addEventListener("click", () => removeNamed(name, { focusNext: true }));
        remove.addEventListener("touchstart", (event) => event.stopPropagation(), { passive: true });
        tag.appendChild(remove);
      }
      // a pinned tile's one grip (#105): its height at the sides, its width at the top and bottom
      const grips = ["s", "e"].map((axis) => {
        const grip = document.createElement("div");
        grip.className = `ids-dock-grip ids-dock-grip-${axis}`;
        grip.setAttribute("aria-hidden", "true");
        grip.addEventListener("pointerdown", (event) => startGrip(event, name, axis));
        return grip;
      });
      item.append(content, tag, ...grips);
      items.set(name, { item, body, handle, size, icon, pin, pinItems });
      return item;
    }

    // ---- the docks (#105) ----

    // the fold control's chevron points where the dock goes; folded, back
    const FOLD_ICONS = { left: "bi-chevron-bar-left", right: "bi-chevron-bar-right", top: "bi-chevron-bar-up", bottom: "bi-chevron-bar-down" };
    const BACK = { left: "right", right: "left", top: "bottom", bottom: "top" };
    // the docks that stay over the scrolled page, and the scroll padding that keeps what is scrolled to clear of each
    const SCROLL_PADDING = [
      ["top", "scroll-padding-top"],
      ["bottom", "scroll-padding-bottom"],
    ];

    function makeDock(dock) {
      const element = document.createElement("div");
      element.className = `ids-dock ids-dock-${dock}`;
      element.dataset.dock = dock;
      element.setAttribute("role", "region");
      element.setAttribute("aria-label", `Panels pinned to the ${EDGE_NAMES[dock]}`);
      element.hidden = true;
      const fold = document.createElement("button");
      fold.type = "button";
      fold.className = "btn btn-sm btn-link link-body-emphasis p-0 ids-dock-fold";
      fold.setAttribute("aria-expanded", "true");
      const icon = iconElement(FOLD_ICONS[dock]);
      const foldLabel = document.createElement("span");
      foldLabel.className = "visually-hidden";
      foldLabel.textContent = `Panels on the ${EDGE_NAMES[dock]}`;
      fold.append(icon, foldLabel);
      fold.addEventListener("click", () => toggleFold(dock));
      keepPress(fold);
      const panels = document.createElement("div");
      panels.className = "ids-dock-panels";
      // folded: the names of its panels
      const strip = document.createElement("div");
      strip.className = "ids-dock-names";
      // empty, in Arrange mode: a strip to drop a panel on, its label taking no pointer
      const empty = document.createElement("div");
      empty.className = "ids-dock-label";
      empty.setAttribute("aria-hidden", "true");
      const emptyText = document.createElement("span");
      emptyText.textContent = edgeTitle(dock);
      empty.append(iconElement("bi-pin-angle"), emptyText);
      // its size, at its inner edge, in Arrange mode
      const size = document.createElement("div");
      const limits = dockLimits(dock);
      size.className = "ids-dock-size";
      size.tabIndex = 0;
      size.setAttribute("role", "separator");
      size.setAttribute("aria-orientation", isSide(dock) ? "vertical" : "horizontal");
      size.setAttribute("aria-label", `${isSide(dock) ? "Width" : "Height"} of the ${EDGE_NAMES[dock]}`);
      size.setAttribute("aria-valuemin", String(limits.min));
      size.setAttribute("aria-valuemax", String(limits.max));
      size.addEventListener("pointerdown", (event) => startDockSize(event, dock));
      size.addEventListener("keydown", (event) => dockSizeKeys(event, dock));
      element.append(fold, panels, strip, empty, size);
      // a held touch (#105): the page does not scroll, and the touch moves the panel. Only on the docks, so
      // a swipe elsewhere scrolls as it does
      element.addEventListener(
        "touchmove",
        (event) => {
          if (!held?.touch) return;
          event.preventDefault();
          const touch = event.changedTouches[0];
          if (touch) moveHeld(touch.clientX, touch.clientY);
        },
        { passive: false },
      );
      element.addEventListener("touchend", () => {
        if (held?.touch) dropHeld();
      });
      element.addEventListener("touchcancel", () => {
        if (held?.touch) cancelHeld();
      });
      return { element, fold, icon, panels, strip, emptyText, size };
    }

    // The docks as the window and the layout draw them (D4): their size on the body (the page keeps clear of
    // them), empty, open or folded; folded by the window says why, once.
    function renderDocks() {
      if (!grid || !docks) return;
      const before = drawn;
      const counts = Object.fromEntries(DOCKS.map((dock) => [dock, { count: dockPanels(layout, dock, names).length, size: dockSize(layout, dock), folded: folded[dock] }]));
      drawn = drawDocks({ width: window.innerWidth, height: window.innerHeight, arranging, docks: counts, prefer });
      document.body.classList.add("ids-docks");
      for (const dock of DOCKS) {
        const { state, px, auto } = drawn[dock];
        const parts = docks[dock];
        parts.element.hidden = state === "none";
        parts.element.classList.toggle("is-empty", state === "empty");
        parts.element.classList.toggle("is-folded", state === "folded");
        document.body.style.setProperty(`--ids-dock-${dock}`, `${state === "none" ? 0 : px}px`);
        const open = state === "open";
        parts.fold.setAttribute("aria-expanded", String(open));
        const edge = EDGE_NAMES[dock];
        parts.fold.title = open ? `Fold the ${edge}` : auto ? `Folded to keep room for the page. Open the ${edge}` : `Open the ${edge}`;
        parts.icon.className = `bi ${FOLD_ICONS[open ? dock : BACK[dock]]}`;
        parts.strip.replaceChildren(
          ...dockPanels(layout, dock, names).map((name) => {
            const label = document.createElement("span");
            label.textContent = panelTitle(name);
            return label;
          }),
        );
        parts.size.setAttribute("aria-valuenow", String(dockSize(layout, dock)));
        if (auto && before && !before[dock].auto) say(autoFoldMessage(dock));
      }
      // the top and bottom docks stay over the page as it scrolls: what the browser brings into view (a handle
      // reached by Tab, a grip) is kept clear of them
      for (const [dock, property] of SCROLL_PADDING) {
        if (drawn[dock].state === "none") document.documentElement.style.removeProperty(property);
        else document.documentElement.style.setProperty(property, `${drawn[dock].px}px`);
      }
    }

    // A dock folded by hand opens, one folded by the window too (the other side folds instead).
    function openDock(dock) {
      if (folded[dock]) {
        folded[dock] = false;
        writeFolded(storage, user, dock, false);
      }
      if (isSide(dock)) prefer = dock;
    }

    // The fold control: on the locked page and in Arrange mode. Folded or open is kept in this browser only.
    function toggleFold(dock) {
      const now = drawn?.[dock];
      if (!now || held) return;
      if (now.auto) {
        // the window folded it: open by hand, the other side dock folds; the bottom one stays folded
        if (!isSide(dock)) {
          say(autoFoldMessage(dock));
          return;
        }
        prefer = dock;
        renderDocks();
      } else {
        folded[dock] = now.state === "open";
        writeFolded(storage, user, dock, folded[dock]);
        renderDocks();
      }
      fitNow();
      say(foldMessage(dock, drawn[dock].state !== "open"));
    }

    // The dock under the pointer at (x, y), and the place among its panels (without `name`) the pointer is at.
    function dockSpot(name, x, y) {
      for (const dock of DOCKS) {
        const parts = docks[dock];
        if (parts.element.hidden) continue;
        const box = parts.element.getBoundingClientRect();
        if (x < box.left || x >= box.right || y < box.top || y >= box.bottom) continue;
        const others = dockPanels(layout, dock, names).filter((other) => other !== name);
        let at = others.length;
        if (!parts.element.classList.contains("is-folded")) {
          const found = others.findIndex((other) => {
            const place = items.get(other).item.getBoundingClientRect();
            return isSide(dock) ? y < place.top + place.height / 2 : x < place.left + place.width / 2;
          });
          if (found >= 0) at = found;
        }
        return { dock, at };
      }
      return null;
    }

    // The dock under a dragged panel marked: its strip says "Pin to the left edge", or the landing box shows
    // the panel's place among its panels.
    function markTarget(name, spot) {
      if (spot && target && spot.dock === target.dock && spot.at === target.at) return;
      clearTarget();
      if (!spot) return;
      target = spot;
      const parts = docks[spot.dock];
      parts.element.classList.add("is-target");
      parts.emptyText.textContent = `Pin to the ${EDGE_NAMES[spot.dock]}`;
      if (parts.element.classList.contains("is-empty") || parts.element.classList.contains("is-folded")) return;
      const place = layout.panels[name];
      placeholder.style.setProperty("--w", String(place.w));
      placeholder.style.setProperty("--h", String(place.h));
      const others = dockPanels(layout, spot.dock, names).filter((other) => other !== name);
      parts.panels.insertBefore(placeholder, others[spot.at] ? items.get(others[spot.at]).item : null);
    }

    function clearTarget() {
      if (!target) return;
      const parts = docks?.[target.dock];
      if (parts) {
        parts.element.classList.remove("is-target");
        parts.emptyText.textContent = edgeTitle(target.dock);
      }
      placeholder.remove();
      target = null;
    }

    // An item the library let go of, or a held one put down: no place of the grid's or the pointer's left on it.
    function loosen(item) {
      for (const property of ["position", "left", "top", "width", "height", "z-index", "transform"]) item.style.removeProperty(property);
      for (const attribute of [...item.attributes]) {
        if (attribute.name.startsWith("gs-") && attribute.name !== "gs-id") item.removeAttribute(attribute.name);
      }
      item.classList.remove("is-held", "ui-draggable", "ui-resizable", "ui-draggable-disabled", "ui-resizable-disabled", "ui-resizable-autohide");
    }

    // The airport widgets `next` holds (#106): a new one gets its panel, one it no longer holds leaves the page
    // with its panel. Then the poll asks for those there are.
    function syncWidgets(next) {
      const wanted = widgetsOf(next);
      for (const name of names.filter((other) => isWidget(other) && !wanted.includes(other))) {
        const { item, body, pin } = items.get(name);
        if (item.gridstackNode) grid.removeWidget(item, false, false);
        window.bootstrap?.Dropdown.getInstance(pin)?.dispose();
        observer?.unobserve(body);
        item.remove();
        items.delete(name);
      }
      names = [...names.filter((other) => !isWidget(other)), ...wanted];
      for (const name of wanted) {
        if (items.has(name)) continue;
        makeItem(name);
        observer?.observe(items.get(name).body);
      }
    }

    // The poll's address (Decision 4, option A): `/ids/data?airports=KASE,KEGE` for the widgets of airports on the
    // IDS list, exactly the page's own address with none. An airport new to it is asked for at once, not with
    // the next poll (static/ids_page.js listens for "ids:refresh").
    function askForWidgets() {
      const icaos = (layout ? widgetsOf(layout) : []).map(widgetAirport).filter((icao) => airports.includes(icao));
      page.dataset.url = icaos.length ? `${POLL_URL}?airports=${icaos.join(",")}` : POLL_URL;
      const fresh = icaos.some((icao) => !asked.includes(icao));
      asked = icaos;
      if (fresh) page.dispatchEvent(new CustomEvent("ids:refresh"));
    }

    // The page shows `next`: each panel in the grid at its place, in its dock in its order, or removed (in
    // the holder). Pin, take back, remove, bring back, a listed layout chosen and Esc all come here, and an
    // airport widget added (#106).
    function applyLayout(next) {
      const wanted = normalizeLayout(next);
      clearTarget();
      // first: the library sends its change event when the batch ends, and the page then reads the panels of
      // the arrangement wanted
      layout = wanted;
      grid.batchUpdate();
      syncWidgets(wanted);
      for (const name of names) {
        const { item } = items.get(name);
        if (item.gridstackNode && isAway(wanted, name)) {
          // the library lets go of it (its grips too); the element and the panel in it stay
          grid.removeWidget(item, false, false);
          loosen(item);
        }
      }
      for (const name of names) {
        const { item } = items.get(name);
        if (isRemoved(wanted, name) && item.parentNode !== holder) holder.appendChild(item);
      }
      for (const dock of DOCKS) {
        const box = docks[dock].panels;
        dockPanels(wanted, dock, names).forEach((name, at) => {
          const { item } = items.get(name);
          if (box.children[at] !== item) box.insertBefore(item, box.children[at] ?? null);
        });
      }
      for (const name of gridPanels(wanted, names)) {
        const { item } = items.get(name);
        if (item.gridstackNode) continue;
        loosen(item);
        const { x, y, w, h } = wanted.panels[name];
        const floor = resizeFloor(name, { w, h });
        gridElement.appendChild(item);
        grid.makeWidget(item, { id: name, x, y, w, h, minW: floor.w, minH: floor.h });
      }
      grid.batchUpdate(false);
      show(wanted);
      holdGripsAlone();
      showSwitches();
      renderWidgets();
      askForWidgets();
      renderDocks();
      fitNow();
    }

    // The keyboard back on a panel's name button after it moved, without a new focus message.
    function focusHandle(name) {
      const { handle } = items.get(name);
      refocusing = true;
      try {
        handle.focus({ preventScroll: true });
      } finally {
        refocusing = false;
      }
    }

    // Pin `name` to `to` (an edge) or take it back into the grid ("grid"): its menu, L R T B and G.
    function placeNamed(name, to) {
      if (!arranging || dragging || held || !items.has(name)) return;
      const current = currentLayout();
      if (isRemoved(current, name)) return;
      if (to === "grid") {
        if (!isDocked(current, name)) return;
        applyLayout(unpinPanel(current, name, names));
        focusHandle(name);
        say(inGridMessage(name, placeOf(name)));
        return;
      }
      if (current.panels[name].dock === to) {
        say(pinnedMessage(name, to, dockPanels(current, to, names)));
        return;
      }
      const result = pinPanel(current, name, to, null, names);
      if (result.refused) {
        say(noRoomMessage(name, to));
        return;
      }
      openDock(to);
      applyLayout(result.layout);
      focusHandle(name);
      say(pinnedMessage(name, to, dockPanels(layout, to, names)));
    }

    // A panel put back by Esc: where it was when its name button got the focus.
    function putBackText(name) {
      const place = layout.panels[name];
      if (!isDocked(layout, name)) return putBackMessage(name, placeOf(name));
      const { count } = dockPlace(name, place.dock, dockPanels(layout, place.dock, names));
      return `${panelTitle(name)} put back: ${count} on the ${EDGE_NAMES[place.dock]}.`;
    }

    // ---- dragging (the grid's panels by the library, pinned ones by the page) ----

    // While a panel is dragged or resized: the columns show, and the grid keeps its height, so a page that
    // got shorter does not scroll under the pointer and run the panel away (the decision record's finding 3).
    function startMoving(event, element) {
      moveStart = currentLayout();
      dragging = true;
      keySession = null;
      gridDrag = event?.type === "dragstart" ? nameOf(element) : null;
      resizing = event?.type === "resizestart" ? { name: nameOf(element), start: moveStart, names: inGrid() } : null;
      gridElement.style.setProperty("--ids-layout-hold", `${gridElement.offsetHeight}px`);
      gridElement.classList.add("ids-layout-moving", "ids-layout-hold");
    }

    // A grid panel dragged (Q1's default, the pointer decides): over a dock it is pinned there on release, and
    // the grid's own landing box hides. The pointer is followed here: the library tells of a drag only when the
    // panel's place in the grid changes, and over a dock it is held at the grid's edge.
    function dragOver(x, y) {
      if (!gridDrag || !Number.isFinite(x) || !Number.isFinite(y)) return;
      const spot = dockSpot(gridDrag, x, y);
      markTarget(gridDrag, spot);
      gridElement.classList.toggle("ids-layout-to-dock", !!spot);
    }

    function stopMoving(event, element) {
      const spot = event?.type === "dragstop" ? target : null;
      gridDrag = null;
      clearTarget();
      dragging = false;
      gridElement.classList.remove("ids-layout-moving", "ids-layout-hold", "ids-layout-to-dock");
      // the grid's height follows its panels again
      grid.batchUpdate();
      grid.batchUpdate(false);
      const name = nameOf(element);
      if (spot && moveStart && items.has(name)) {
        // released over a dock: pinned there, from the arrangement before the drag, once the library has
        // finished its drop (a microtask: after its handler, before anything else)
        const from = moveStart;
        moveStart = null;
        dragging = true;
        queueMicrotask(() => {
          dragging = false;
          if (!grid) return;
          const result = pinPanel(from, name, spot.dock, spot.at, names);
          if (!result.refused) openDock(spot.dock);
          applyLayout(result.layout);
          focusHandle(name);
          say(result.refused ? noRoomMessage(name, spot.dock) : pinnedMessage(name, spot.dock, dockPanels(layout, spot.dock, names)));
        });
        return;
      }
      // a resize: the arrangement is the one its steps gave (holdResizes), a removed panel's place too
      if (resizing && items.has(name)) {
        const { w, h } = placeOf(name);
        const resized = resizePanel(resizing.start, name, { w, h }, resizing.names);
        layout = layoutWith(resized, Object.fromEntries(inGrid().map((n) => [n, placeOf(n)])));
      } else if (moveStart && items.has(name) && removedPanels(moveStart).length) {
        // a removed panel's place follows the move as our own packing gives it (the library does not know it)
        const moved = movePanel(moveStart, name, placeOf(name), inGrid());
        layout = layoutWith(moved, Object.fromEntries(inGrid().map((n) => [n, placeOf(n)])));
      }
      resizing = null;
      moveStart = null;
      holdFloors();
      const handle = element.querySelector(".ids-layout-handle");
      refreshItems();
      // after a drag, the keyboard is on the panel moved (its handle's focus says where it is)
      if (document.activeElement === handle) announceFocus(handle);
      else handle.focus({ preventScroll: true });
      fitNow();
    }

    // A pinned panel held: with the mouse once it moved 4 px, on a touch screen after a press of 450 ms (a
    // swipe before that scrolls the dock). It follows the pointer; the dock under it shows where it lands, and
    // anywhere else the grid's landing box does.
    const HOLD_MS = 450;
    function startHeld(from, x, y) {
      window.clearTimeout(from.timer);
      press = null;
      const { item } = items.get(from.name);
      const box = item.getBoundingClientRect();
      held = { name: from.name, id: from.id, touch: from.touch, from: currentLayout(), dx: from.x - box.left, dy: from.y - box.top, to: null };
      dragging = true;
      window.bootstrap?.Dropdown.getInstance(items.get(from.name).pin)?.hide();
      item.closest(".ids-dock")?.classList.add("is-source");
      item.style.width = `${box.width}px`;
      item.style.height = `${box.height}px`;
      item.classList.add("is-held");
      gridElement.classList.add("ids-layout-moving");
      moveHeld(x, y);
    }

    function moveHeld(x, y) {
      const { item } = items.get(held.name);
      item.style.left = `${x - held.dx}px`;
      item.style.top = `${y - held.dy}px`;
      const spot = dockSpot(held.name, x, y);
      markTarget(held.name, spot);
      if (spot) {
        landing.remove();
        held.to = null;
        return;
      }
      // in the grid: centred under the pointer, at the size it had there
      const box = gridElement.getBoundingClientRect();
      const column = box.width / GRID_COLUMNS;
      const place = held.from.panels[held.name];
      const x0 = Math.max(0, Math.min(GRID_COLUMNS - place.w, Math.round((x - box.left) / column - place.w / 2)));
      const y0 = Math.max(0, Math.round((y - box.top) / ROW_HEIGHT - Math.min(place.h, 30) / 2));
      held.to = { x: x0, y: y0 };
      landing.style.left = `${x0 * column + PANEL_MARGIN}px`;
      landing.style.top = `${y0 * ROW_HEIGHT + PANEL_MARGIN}px`;
      landing.style.width = `${place.w * column - 2 * PANEL_MARGIN}px`;
      landing.style.height = `${place.h * ROW_HEIGHT - 2 * PANEL_MARGIN}px`;
      if (landing.parentNode !== gridElement) gridElement.appendChild(landing);
    }

    // The held panel let go of: its place in the dock or the grid kept by the layout, not by its styles.
    function endHeld() {
      const was = held;
      const { item } = items.get(was.name);
      clearTarget();
      landing.remove();
      item.closest(".ids-dock")?.classList.remove("is-source");
      gridElement?.classList.remove("ids-layout-moving");
      for (const property of ["position", "left", "top", "width", "height"]) item.style.removeProperty(property);
      item.classList.remove("is-held");
      held = null;
      dragging = false;
      return was;
    }

    function dropHeld() {
      const spot = target;
      const was = endHeld();
      if (spot) {
        const result = pinPanel(was.from, was.name, spot.dock, spot.at, names);
        if (!result.refused) openDock(spot.dock);
        applyLayout(result.layout);
        focusHandle(was.name);
        say(result.refused ? noRoomMessage(was.name, spot.dock) : pinnedMessage(was.name, spot.dock, dockPanels(layout, spot.dock, names)));
        return;
      }
      applyLayout(unpinPanel(was.from, was.name, names, was.to));
      focusHandle(was.name);
      say(inGridMessage(was.name, placeOf(was.name)));
    }

    // Esc, or the browser took the touch: back where it was picked up.
    function cancelHeld() {
      const was = endHeld();
      applyLayout(was.from);
      focusHandle(was.name);
      say(putBackText(was.name));
    }

    function cancelPress() {
      if (press) window.clearTimeout(press.timer);
      press = null;
    }

    // A pinned tile's grip: its height at the sides, its width (in 24 columns of the dock) at the top and bottom.
    function startGrip(event, name, axis) {
      if (!arranging || dragging || held || event.button > 0) return;
      const current = currentLayout();
      if (!isDocked(current, name)) return;
      event.preventDefault();
      event.stopPropagation();
      const grip = event.currentTarget;
      grip.setPointerCapture?.(event.pointerId);
      grip.classList.add("is-dragging");
      dragging = true;
      keySession = null;
      const { item } = items.get(name);
      const dock = current.panels[name].dock;
      // each size from the layout as the drag began: the panels after it at the top and bottom give up width,
      // and get it back (dockResize)
      const move = (moved) => {
        const box = item.getBoundingClientRect();
        const width = docks[dock].panels.getBoundingClientRect().width;
        const size = axis === "s" ? Math.round((moved.clientY - box.top) / ROW_HEIGHT) : Math.round(((moved.clientX - box.left) / width) * GRID_COLUMNS);
        const next = dockResize(current, name, size, names);
        if (layoutText(next) !== layoutText(layout)) {
          layout = next;
          refreshItems();
        }
      };
      const end = () => {
        grip.removeEventListener("pointermove", move);
        grip.removeEventListener("pointerup", stop);
        grip.removeEventListener("pointercancel", stop);
        grip.classList.remove("is-dragging");
        gripping = null;
        dragging = false;
        fitNow();
      };
      const stop = () => {
        end();
        say(dockResizeMessage(name, dock, layout.panels[name], null));
      };
      // Esc: every panel there as it was
      gripping = {
        cancel: () => {
          grip.releasePointerCapture?.(event.pointerId);
          layout = current;
          refreshItems();
          end();
          say(putBackText(name));
        },
      };
      grip.addEventListener("pointermove", move);
      grip.addEventListener("pointerup", stop);
      grip.addEventListener("pointercancel", stop);
    }

    // A dock's size handle by the pointer: 280 to 640 px at the sides, 6 to 24 rows at the top and bottom.
    function startDockSize(event, dock) {
      if (!arranging || dragging || held || event.button > 0) return;
      event.preventDefault();
      const handle = event.currentTarget;
      handle.setPointerCapture?.(event.pointerId);
      handle.classList.add("is-dragging");
      handle.focus({ preventScroll: true });
      dragging = true;
      const limits = dockLimits(dock);
      const move = (moved) => {
        const box = docks[dock].element.getBoundingClientRect();
        const sizes = {
          left: moved.clientX - box.left,
          right: box.right - moved.clientX,
          top: (moved.clientY - box.top) / ROW_HEIGHT,
          bottom: (box.bottom - moved.clientY) / ROW_HEIGHT,
        };
        const size = Math.round(Math.min(limits.max, Math.max(limits.min, sizes[dock])));
        if (size === dockSize(layout, dock)) return;
        layout = withDockSize(layout, dock, size);
        renderDocks();
      };
      const stop = () => {
        handle.removeEventListener("pointermove", move);
        handle.removeEventListener("pointerup", stop);
        handle.removeEventListener("pointercancel", stop);
        handle.classList.remove("is-dragging");
        dragging = false;
        fitNow();
        say(dockSizeMessage(dock, dockSize(layout, dock), null));
      };
      handle.addEventListener("pointermove", move);
      handle.addEventListener("pointerup", stop);
      handle.addEventListener("pointercancel", stop);
    }

    // Its keys: toward the page's middle it grows, away it shrinks, Home and End go to the limits.
    function dockSizeKeys(event, dock) {
      if (!arranging || dragging || held || event.altKey || event.ctrlKey || event.metaKey) return;
      const result = dockSizeKey(layout, dock, event.key);
      if (!result.taken) return;
      event.preventDefault();
      if (result.layout !== layout) {
        layout = result.layout;
        renderDocks();
        fitNow();
      }
      say(dockSizeMessage(dock, dockSize(layout, dock), result.limit));
    }

    // The page as a grid of `start`, locked: the panels' own nodes move into it (never copied), so the
    // page's script keeps updating them. The docks around it, in the order Tab reaches them.
    function build(start) {
      layout = normalizeLayout(start);
      // the panels the page has, and the airport widgets the layout holds (#106), made here
      names = [...PANELS.filter((name) => panelElement(name)), ...(widgetTemplate ? widgetsOf(layout) : [])];
      gridElement = document.createElement("div");
      gridElement.className = "grid-stack ids-layout-grid";
      holder = document.createElement("div");
      holder.className = "ids-layout-removed";
      holder.hidden = true;
      docks = Object.fromEntries(DOCKS.map((dock) => [dock, makeDock(dock)]));
      folded = readFolded(storage, user);
      drawn = null;
      for (const name of names) makeItem(name);
      for (const name of readingOrder(layout, gridPanels(layout, names))) gridElement.appendChild(items.get(name).item);
      for (const name of names) if (isRemoved(layout, name)) holder.appendChild(items.get(name).item);
      for (const dock of DOCKS) for (const name of dockPanels(layout, dock, names)) docks[dock].panels.appendChild(items.get(name).item);
      for (const name of gridPanels(layout, names)) {
        const { item } = items.get(name);
        for (const key of ["x", "y", "w", "h"]) item.setAttribute(`gs-${key}`, String(layout.panels[name][key]));
      }
      head.after(docks.top.element, docks.left.element, gridElement, docks.right.element, docks.bottom.element, holder);
      page.classList.add("ids-layout-on");
      // NTML's own fold is the right dock's now (#105)
      foldSidebar(false);
      grid = window.GridStack.init({
        column: GRID_COLUMNS,
        cellHeight: ROW_HEIGHT,
        margin: PANEL_MARGIN,
        // panels settle upward (the design's Q1), and the others move out of the way at once
        float: false,
        animate: false,
        staticGrid: true,
        // the grips: the right edge, the bottom edge and the corner between them, always shown in Arrange
        // mode; none on the left or the top, where a panel is moved instead
        resizable: { handles: "e, s, se" },
        alwaysShowResizeHandle: true,
        // the whole panel is the handle, its name button too (makeItem)
        draggable: { handle: ".ids-layout-item" },
        acceptWidgets: false,
        removable: false,
      }, gridElement);
      holdResizes(grid.engine);
      grid.on("dragstart resizestart", startMoving);
      grid.on("dragstop resizestop", stopMoving);
      // while a panel is resized its list follows its height
      grid.on("resize", (event, element) => fitList(nameOf(element), element.gridstackNode.h));
      grid.on("change", () => {
        if (!dragging) refreshItems();
      });
      for (const { body } of items.values()) observer?.observe(body);
      renderDocks();
      refreshItems();
      fitNow();
      askForWidgets();
    }

    // Today's page again: the panels back where they came from, in the same order; NTML's fold as this browser
    // keeps it.
    function teardown() {
      if (!grid) return;
      if (held) endHeld();
      gridDrag = null;
      resizing = null;
      gripping = null;
      keySession = null;
      cancelPress();
      clearTarget();
      observer?.disconnect();
      for (const { pin } of items.values()) window.bootstrap?.Dropdown.getInstance(pin)?.dispose();
      grid.destroy(false);
      for (const [element, parent, next] of homes.reverse()) parent.insertBefore(element, next);
      gridElement.remove();
      holder.remove();
      for (const dock of DOCKS) {
        docks[dock].element.remove();
        document.body.style.removeProperty(`--ids-dock-${dock}`);
      }
      document.body.classList.remove("ids-docks");
      if (!document.body.classList.length) document.body.removeAttribute("class");
      if (!document.body.getAttribute("style")) document.body.removeAttribute("style");
      for (const [, property] of SCROLL_PADDING) document.documentElement.style.removeProperty(property);
      if (!document.documentElement.getAttribute("style")) document.documentElement.removeAttribute("style");
      page.classList.remove("ids-layout-on", "ids-layout-arranging");
      if (!page.classList.length) page.removeAttribute("class");
      foldSidebar(readFolded(storage, user).right);
      grid = null;
      gridElement = null;
      holder = null;
      docks = null;
      drawn = null;
      homes = [];
      items = new Map();
      names = [];
      layout = null;
      dragging = false;
      start = null;
      todayLists();
      // the airport widgets went with the grid (#106): the poll asks what it asked before them
      page.dataset.url = POLL_URL;
      asked = [];
    }

    // A grid panel's grip dragged (the mouse, a touch): each size the library takes is put from the arrangement as
    // the resize began (resizePanel), so the panels beside it give up width, its far edge put, down to their
    // smallest widths, and get it back as it is made narrower again. The library asks its engine for each step
    // (moveNodeCheck); this one engine's method is replaced, and does as before for anything but a resize. Esc
    // (the library's restoreInitial) puts every panel back where the resize began.
    function holdResizes(engine) {
      const libraryCheck = engine.moveNodeCheck;
      engine.moveNodeCheck = function (node, to) {
        if (!resizing || !to.resizing || node.id !== resizing.name) return libraryCheck.call(this, node, to);
        const from = resizing.start.panels[resizing.name];
        const w = Math.max(node.minW || 1, Math.min(to.w ?? node.w, GRID_COLUMNS - from.x));
        const h = Math.max(node.minH || 1, Math.min(to.h ?? node.h, MAX_H));
        if (w === node.w && h === node.h) return false;
        const next = resizePanel(resizing.start, resizing.name, { w, h }, resizing.names);
        for (const other of this.nodes) {
          const place = next.panels[other.id];
          if (!place || samePlace(other, place)) continue;
          Object.assign(other, { x: place.x, y: place.y, w: place.w, h: place.h });
          other._dirty = true;
        }
        this._notify();
        return true;
      };
    }

    // How far the grips may make each panel narrower and shorter, from its size now (resizeFloor). The library
    // reads it when a resize starts.
    function holdFloors() {
      for (const name of inGrid()) {
        const node = items.get(name).item.gridstackNode;
        const floor = resizeFloor(name, node);
        node.minW = floor.w;
        node.minH = floor.h;
      }
    }

    // The places `next` gives the grid's panels, on the grid as it is. Our own packing gives what the library
    // gives, so it moves nothing further; a panel the library still put elsewhere is put again (at most twice
    // more). In Arrange mode a resize stops at each panel's smallest size; locked, a panel may be shorter (the
    // content rule).
    function show(next) {
      const shown = gridPanels(next, names);
      for (let pass = 0; pass < 3; pass++) {
        grid.batchUpdate();
        for (const name of readingOrder(next, shown)) {
          const { x, y, w, h } = next.panels[name];
          const smallest = arranging ? resizeFloor(name, next.panels[name]) : { w: 0, h: 0 };
          grid.update(items.get(name).item, { x, y, w, h, minW: smallest.w, minH: smallest.h });
        }
        grid.batchUpdate(false);
        if (shown.every((name) => samePlace(placeOf(name), next.panels[name]))) break;
      }
      refreshItems();
    }

    // A panel's inner list follows the panel's height: `height` rows less the rest of its content.
    function fitList(name, height) {
      const list = listOf(name);
      if (!list || !items.has(name)) return;
      const rest = items.get(name).body.offsetHeight - list.offsetHeight;
      list.style.maxHeight = `${listHeight(height, rest)}px`;
    }

    // A pinned panel's list: as tall as its saved height lets it at the sides (the last panel there: what is
    // left of the dock), as the dock is tall at the top and bottom.
    function fitDocked(current) {
      for (const dock of DOCKS) {
        if (drawn?.[dock]?.state !== "open") continue;
        const pinned = dockPanels(current, dock, names);
        pinned.forEach((name, at) => {
          if (!listOf(name)) return;
          if (!isSide(dock)) {
            fitList(name, dockSize(current, dock));
            return;
          }
          if (at < pinned.length - 1) {
            fitList(name, current.panels[name].h);
            return;
          }
          const room = docks[dock].panels.clientHeight - pinned.slice(0, at).reduce((sum, other) => sum + items.get(other).item.offsetHeight, 0);
          fitList(name, Math.max(1, Math.floor(room / ROW_HEIGHT)));
        });
      }
    }

    function scheduleFit() {
      if (!grid || fitQueued) return;
      fitQueued = true;
      fitChannel.port2.postMessage(null);
    }

    // The design's two size rules: in Arrange mode a panel is drawn at its saved size, so what is resized is
    // what is saved; locked, a panel is never taller than its content, and grows again up to its saved height
    // when its content does (the panels under it move up and down with it). Nothing moves during a drag.
    function fitNow() {
      fitQueued = false;
      if (!grid || dragging) return;
      const current = currentLayout();
      const shown = inGrid();
      for (const name of shown) fitList(name, current.panels[name].h);
      fitDocked(current);
      if (arranging) return;
      const rows = Object.fromEntries(shown.map((name) => [name, contentRows(items.get(name).body.offsetHeight, current.panels[name].h)]));
      const next = fitLayout(current, rows, shown);
      if (shown.some((name) => !samePlace(placeOf(name), next.panels[name]))) show(next);
    }

    function setArranging(on) {
      arranging = on;
      grid?.setStatic(!on);
      page.classList.toggle("ids-layout-arranging", on);
      // the panels' own controls are out of reach while arranging; their data still updates
      for (const { body } of items.values()) body.inert = on;
      arrangeButton.hidden = on;
      menu.hidden = !on;
      doneButton.hidden = !on;
      if (!on) {
        closeMenu();
        for (const { pin } of items.values()) window.bootstrap?.Dropdown.getInstance(pin)?.hide();
      }
      focusSnapshot = null;
      if (!grid) return;
      // each panel at its saved size while arranging, fitted to its content once locked; the empty docks are
      // strips to drop on while arranging only
      if (on) {
        show(layout);
        holdGripsAlone();
        showSwitches();
      }
      renderDocks();
      fitNow();
    }

    // The Panels list says which panels the arrangement shows; a panel the page does not have is not listed.
    function showSwitches() {
      const current = layout ? currentLayout() : null;
      for (const input of switches) {
        const name = input.dataset.panelName;
        input.closest("[data-panel-switch]").hidden = !names.includes(name);
        input.checked = !current || !isRemoved(current, name);
      }
    }

    // "Airport details" (#106): the widgets on the page, each with a remove button; the airports, one already on
    // the page marked so and disabled; "1 of 4 airports". With four the list is disabled, and "Add airport" says
    // why when it is pressed (aria-disabled: it keeps the focus and its reason). An airport the list holds stays
    // chosen after it is added, so adding it again is refused with its message.
    function renderWidgets() {
      if (!widgetGroup || !widgetSelect) return;
      const mine = layout ? widgetsOf(currentLayout()) : [];
      widgetList.replaceChildren(
        ...mine.map((name) => {
          const row = document.createElement("span");
          row.className = "d-flex align-items-center justify-content-between ps-3 pe-2 ids-layout-widget-row";
          const label = document.createElement("span");
          label.textContent = panelTitle(name);
          const remove = iconButton("bi-x-lg", `Remove ${panelTitle(name)}`, "Remove", () => removeFromMenu(name));
          row.append(label, remove);
          return row;
        }),
      );
      for (const option of widgetSelect.options) {
        const on = mine.includes(widgetName(option.value));
        option.disabled = on;
        option.textContent = on ? `${option.value} (on the page)` : option.value;
      }
      const full = mine.length >= MAX_WIDGETS;
      widgetSelect.disabled = full;
      widgetAdd.setAttribute("aria-disabled", String(full));
      widgetAdd.classList.toggle("ids-layout-unavailable", full);
      widgetCount.textContent = widgetCountText(mine.length);
      showRefused(null);
    }

    // A refusal under the list, where the menu hides the message line; the count line says the limit already.
    function showRefused(message) {
      if (!widgetRefused) return;
      widgetRefused.textContent = message ?? "";
      widgetRefused.hidden = !message;
    }

    // "Add airport": the chosen airport's widget at the left under the grid's last panel; the menu closes, the page
    // scrolls to it and its name button has the focus. Refused: the message line says why, and the menu stays.
    function addFromMenu() {
      if (!arranging || dragging || held) return;
      const icao = widgetSelect.value;
      const result = addWidget(currentLayout(), icao, airports);
      if (result.refused) {
        say(refusedMessage(icao, result.refused));
        showRefused(result.refused === "limit" ? null : refusedMessage(icao, result.refused));
        return;
      }
      closeMenu();
      applyLayout(result.layout);
      const name = widgetName(icao);
      items.get(name).item.scrollIntoView({ block: "nearest" });
      focusHandle(name);
      focusSnapshot = null;
      say(addedMessage(name, placeOf(name)));
    }

    // A widget removed from the menu's list: the keyboard goes on to the next one's remove button, else the list.
    function removeFromMenu(name) {
      const at = widgetsOf(currentLayout()).indexOf(name);
      removeNamed(name);
      renderWidgets();
      (widgetList.querySelectorAll("button")[at] ?? widgetSelect).focus();
    }

    // Remove a panel while arranging (its ×, Delete on its name button, or its switch): it is hidden with its
    // place and size kept, and the panels under it move up; a pinned one leaves its dock. From its × or Delete
    // the keyboard goes on to the next panel's name button, or to "Layout" when none is after it.
    function removeNamed(name, { focusNext = false } = {}) {
      if (!arranging || dragging || held || !items.has(name)) return;
      const current = currentLayout();
      if (!isRemovable(name) || isRemoved(current, name)) return;
      const order = tabOrder(current);
      const next = order[order.indexOf(name) + 1] ?? null;
      applyLayout(removePanel(current, name, names));
      if (focusNext) (next ? items.get(next).handle : menuButton).focus({ preventScroll: !next });
      focusSnapshot = null;
      // a widget whose airport left the IDS list cannot be added again
      say(isWidget(name) && !airports.includes(widgetAirport(name)) ? `${panelTitle(name)} removed.` : removedMessage(name));
    }

    // Bring a removed panel back while arranging (its switch): the size it had, at the place it had (a pinned
    // one in its dock); the panels that moved up into its room move down again. Its data is the latest (the page
    // kept it current).
    function bringBackNamed(name) {
      if (!arranging || dragging || held || !items.has(name)) return;
      const current = currentLayout();
      if (!isRemoved(current, name)) return;
      applyLayout(bringBack(current, name, names));
      focusSnapshot = null;
      const place = layout.panels[name];
      if (isDocked(layout, name)) {
        const { count } = dockPlace(name, place.dock, dockPanels(layout, place.dock, names));
        say(`${panelTitle(name)} is back: pinned to the ${EDGE_NAMES[place.dock]}, ${count}.`);
      } else {
        say(backMessage(name, placeOf(name)));
      }
    }

    // A touch on a grip is the grip's alone. The panel around it is the drag handle too, so each would start
    // the library's press-and-hold of its own, and the library cancels only one of the two on a swipe: the
    // other would start a resize 0.3 s into it. The grips are made anew each time Arrange mode starts.
    function holdGripsAlone() {
      for (const grip of gridElement.querySelectorAll(":scope > .ids-layout-item > .ui-resizable-handle")) {
        if (grip.hasAttribute("data-ids-grip")) continue;
        grip.setAttribute("data-ids-grip", "");
        grip.addEventListener("touchstart", (event) => event.stopPropagation(), { passive: true });
      }
    }

    function closeMenu() {
      stopAsking();
      if (menuButton.classList.contains("show")) window.bootstrap?.Dropdown.getOrCreateInstance(menuButton).hide();
    }

    function askReset(asking) {
      resetItem.hidden = asking;
      resetAsk.hidden = !asking;
      // a reset keeps the controller's own layouts (#81), and says so when there are any; it removes the airport
      // widgets (#106), and says so when there are any
      resetOwn.hidden = !own.length;
      if (resetWidgets) resetWidgets.hidden = !(layout && widgetsOf(currentLayout()).length);
    }

    // Every question and field of the menu closed: the reset's, a delete's, a replace's, the name field.
    function stopAsking() {
      askReset(false);
      stopDeleting();
      stopChoosing();
      stopNaming();
    }

    // The facility's layouts, listed once: they come with the page. None usable: the part is not shown.
    function renderFacility() {
      facilityList.replaceChildren(...facility.map(({ name }) => listItem("facility", name)));
      facilityGroup.hidden = !facility.length;
    }

    // Choosing a facility layout when the arrangement is the controller's own asks first, in place under it.
    function askChoose(name, item) {
      stopAsking();
      choosing = { name, item };
      chooseText.textContent = replaceQuestion(name);
      item.after(chooseAsk);
      chooseAsk.hidden = false;
      q("#ids-layout-choose-keep").focus();
    }

    function stopChoosing({ focus = false } = {}) {
      if (!choosing) return;
      const was = choosing;
      choosing = null;
      chooseAsk.hidden = true;
      facilityList.after(chooseAsk);
      if (focus) was.item.focus();
    }

    // ---- the controller's own layouts in the menu (vzdv-work#81) ----

    // A listed layout's menu item: its name, as text only, and a check when the page shows it.
    function listItem(kind, name) {
      const item = document.createElement("button");
      item.type = "button";
      item.className = kind === "own" ? "dropdown-item flex-grow-1" : "dropdown-item";
      item.setAttribute("role", "menuitemradio");
      item.setAttribute("aria-checked", "false");
      item.dataset.layoutKind = kind;
      item.dataset.layoutName = name;
      item.title = name;
      const check = document.createElement("i");
      check.className = "bi d-inline-block me-1";
      check.setAttribute("aria-hidden", "true");
      item.append(check, name);
      item.addEventListener("click", () => choose(kind, name));
      return item;
    }

    function iconButton(icon, label, title, onClick) {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "btn btn-sm btn-link link-secondary px-1";
      button.setAttribute("aria-label", label);
      button.title = title;
      button.appendChild(iconElement(icon));
      button.addEventListener("click", onClick);
      return button;
    }

    // The own layouts listed again, each with rename and delete; "Save this arrangement as a layout" under
    // them, or at 10 the line that says why not.
    function renderOwn() {
      // the field and the question live in the list only while they are open
      if (ownList.contains(nameBox)) limitLine.after(nameBox);
      if (ownList.contains(deleteAsk)) nameBox.after(deleteAsk);
      ownList.replaceChildren(
        ...own.map(({ name }) => {
          const row = document.createElement("span");
          row.className = "d-flex align-items-center pe-2 ids-layout-own-row";
          const rename = iconButton("bi-pencil", `Rename ${name}`, "Rename", () => startNaming({ mode: "rename", name, button: rename }, row));
          const remove = iconButton("bi-trash", `Delete ${name}`, "Delete", () => askDelete(name, row, remove));
          row.append(listItem("own", name), rename, remove);
          return row;
        }),
      );
      const full = own.length >= MAX_OWN;
      saveAsItem.hidden = full || naming?.mode === "save";
      limitLine.hidden = !full;
      renderMarks();
    }

    // The check on the listed layout the page shows while arranging: none once a panel was moved by hand.
    function renderMarks() {
      const shown = grid && arranging ? shownLayout(currentLayout(), { facility, own, chosen }) : null;
      for (const item of menu.querySelectorAll("[data-layout-kind]")) {
        const on = !!shown && item.dataset.layoutKind === shown.kind && item.dataset.layoutName === shown.name;
        item.setAttribute("aria-checked", String(on));
        item.querySelector(".bi").classList.toggle("bi-check-lg", on);
      }
    }

    function showNameError(message) {
      nameError.textContent = message ?? "";
      nameError.hidden = !message;
      nameInput.classList.toggle("is-invalid", !!message);
      if (message) {
        nameInput.setAttribute("aria-invalid", "true");
        nameInput.setAttribute("aria-describedby", nameError.id);
      } else {
        nameInput.removeAttribute("aria-invalid");
        nameInput.removeAttribute("aria-describedby");
      }
    }

    // The name field, open under "Save this arrangement as a layout" or under the layout being renamed.
    function startNaming(mode, after) {
      stopAsking();
      naming = mode;
      after.after(nameBox);
      nameBox.hidden = false;
      saveAsItem.hidden = own.length >= MAX_OWN || mode.mode === "save";
      nameInput.value = mode.mode === "rename" ? mode.name : "";
      nameInput.setAttribute("aria-label", mode.mode === "rename" ? `New name of ${mode.name}` : "Name of the layout");
      showNameError(null);
      nameInput.focus();
      nameInput.select();
    }

    // The name field closed; with `focus`, the keyboard goes back to what opened it.
    function stopNaming({ focus = false } = {}) {
      if (!naming) return;
      const was = naming;
      naming = null;
      nameBox.hidden = true;
      showNameError(null);
      limitLine.after(nameBox);
      saveAsItem.hidden = own.length >= MAX_OWN;
      if (focus) (was.mode === "rename" && was.button.isConnected ? was.button : saveAsItem.hidden ? menuButton : saveAsItem).focus();
    }

    // The own layouts changed: kept in the browser and sent to the account at once, with the arrangement
    // last saved (an arrangement being made is saved by "Done").
    function keepOwn(before) {
      own = before.own;
      renderOwn();
      keepDocument(before.hadStored);
    }

    function saveName() {
      if (!naming) return;
      const was = naming;
      const result = was.mode === "save" ? saveOwn(own, nameInput.value, currentLayout()) : renameOwn(own, was.name, nameInput.value);
      if (result.problem) {
        showNameError(result.problem);
        say(result.problem);
        nameInput.focus();
        return;
      }
      const name = nameInput.value.trim();
      const hadStored = !!joinDocument(saved, own);
      if (was.mode === "save") {
        chosen = { kind: "own", name };
      } else if (chosen?.kind === "own" && chosen.name === was.name) {
        chosen = { kind: "own", name };
        // this browser shows it: it remembers it by its new name
        if (readShown(storage, user)?.name === was.name) writeShown(storage, user, chosen);
      }
      stopNaming();
      keepOwn({ own: result.own, hadStored });
      say(was.mode === "save" ? ownSavedMessage(name) : renamedMessage(was.name, name));
      menu.querySelector(`[data-layout-kind="own"][data-layout-name="${CSS.escape(name)}"]`)?.focus();
    }

    // A delete asks first, in place under the layout.
    function askDelete(name, row, button) {
      stopAsking();
      deleting = { name, button };
      deleteText.textContent = `Delete “${name}”? It goes from every device you sign in on.`;
      row.after(deleteAsk);
      deleteAsk.hidden = false;
      q("#ids-layout-delete-keep").focus();
    }

    function stopDeleting({ focus = false } = {}) {
      if (!deleting) return;
      const was = deleting;
      deleting = null;
      deleteAsk.hidden = true;
      nameBox.after(deleteAsk);
      if (focus && was.button.isConnected) was.button.focus();
    }

    // The layout on the page stays as it is: only the list changes.
    function deleteNamed() {
      if (!deleting) return;
      const { name } = deleting;
      const hadStored = !!joinDocument(saved, own);
      if (chosen?.kind === "own" && chosen.name === name) chosen = null;
      if (readShown(storage, user)?.kind === "own" && readShown(storage, user).name === name) writeShown(storage, user, null);
      stopDeleting();
      keepOwn({ own: deleteOwn(own, name).own, hadStored });
      say(deletedMessage(name));
      (saveAsItem.hidden ? menuButton : saveAsItem).focus();
    }

    // A listed layout chosen while arranging: shown at once, kept with "Done" (the design: four clicks). A
    // facility layout asks first when it would replace the controller's own arrangement (#80).
    function choose(kind, name, { asked = false } = {}) {
      if (!arranging || dragging || held) return;
      const next = kind === "own" ? ownLayout(own, name) : facility.find((item) => item.name === name)?.layout;
      if (!next) return;
      if (kind === "facility" && !asked && isOwnArrangement(currentLayout(), { facility, own, saved, start })) {
        askChoose(name, menu.querySelector(`[data-layout-kind="facility"][data-layout-name="${CSS.escape(name)}"]`));
        return;
      }
      stopAsking();
      chosen = { kind, name };
      // panels it removes leave the grid with their places kept, panels it shows come back, each at its place
      // and size, pinned ones in their docks. A facility layout keeps the airport widgets (#106, D6); an own
      // layout holds its own
      applyLayout(kind === "facility" ? withWidgets(next, currentLayout()) : next);
      focusSnapshot = null;
      renderMarks();
      say(chosenMessage(name));
    }

    function announceFocus(handle) {
      const name = nameOf(handle.closest(".ids-layout-item"));
      focusSnapshot = currentLayout();
      keySession = null;
      const place = focusSnapshot.panels[name];
      if (isDocked(focusSnapshot, name)) {
        say(dockedFocusMessage(name, place.dock, dockPanels(focusSnapshot, place.dock, names), place), { hint: MESSAGES.keysDocked });
        return;
      }
      say(focusMessage(name, place), { hint: isRemovable(name) ? MESSAGES.keys : MESSAGES.keysFixed });
    }

    async function arrange() {
      errorLine.hidden = true;
      try {
        await loadLibrary();
      } catch {
        errorLine.hidden = false;
        return;
      }
      if (!wide.matches || arranging) return;
      // the first press: the page becomes the Default grid (with #72's list height, if any)
      if (!grid) {
        if (!saved) start = startFor();
        build(saved ?? start);
      }
      setArranging(true);
      say(coarse.matches ? MESSAGES.arrangeTouch : MESSAGES.arrange);
      menuButton.focus();
    }

    // Send the layout kept now ("save") or its removal ("reset") to the account, one after the other, in the
    // order they were made. Until the account has it the browser's mark says it is not sent, so a page load
    // sends it if this one cannot. True when the account has it.
    function sendToAccount(what) {
      // no account (no one signed in): the browser's copy is all there is
      if (!user) return Promise.resolve(true);
      const id = ++lastSend;
      // without the widgets of airports no longer on the IDS list (#106), which the server refuses
      const body = what === "save" ? layoutText(listedDocument(joinDocument(saved, own), airports)) : undefined;
      sync = { pending: what };
      writeSync(storage, user, sync);
      const send = async () => {
        try {
          const response = await window.fetch(LAYOUT_URL, {
            method: what === "save" ? "PUT" : "DELETE",
            headers: what === "save" ? { "Content-Type": "application/json" } : {},
            body,
            credentials: "same-origin",
            signal: window.AbortSignal?.timeout?.(SEND_MS),
          });
          if (!response.ok) return null;
          return what === "save" ? { at: String((await response.json())?.updated_at ?? "") } : { at: "" };
        } catch {
          return null;
        }
      };
      const result = sends.then(send).then((mark) => {
        // a later change was made meanwhile: its own answer says where things stand
        if (id !== lastSend) return !!mark;
        unsent = !mark;
        if (mark) {
          sync = what === "save" ? mark : null;
          writeSync(storage, user, sync);
        }
        showUnsent();
        return !!mark;
      });
      sends = result;
      return result;
    }

    function showUnsent() {
      if (localOnly) localOnly.hidden = !unsent;
    }

    // Keep the document as it is now, the saved arrangement and the own layouts, in the browser and in the
    // account; with nothing left in it, remove it (from the account too when it held something before).
    function keepDocument(hadStored) {
      const kept = joinDocument(saved, own);
      if (kept) return { kept: writeLayout(storage, user, kept), sent: sendToAccount("save") };
      clearLayout(storage, user);
      return { kept: true, sent: hadStored ? sendToAccount("reset") : Promise.resolve(true) };
    }

    async function done() {
      if (!arranging || dragging || held) return;
      // the widgets of airports no longer on the IDS list (#106) go: the server would refuse them
      const gone = widgetsOf(currentLayout()).filter((name) => !airports.includes(widgetAirport(name)));
      if (gone.length) applyLayout(withListedWidgets(currentLayout(), airports));
      const next = currentLayout();
      // the layout this controller starts from, unchanged, is today's page, not a grid; so is the default
      // when own layouts are kept (their document holds the default for today's page)
      const unchanged = layoutText(next) === layoutText(start ?? startFor()) || (own.length > 0 && isDefaultLayout(next));
      const hadStored = !!joinDocument(saved, own);
      layout = next;
      // this browser remembers which listed layout it shows, if any
      chosen = shownLayout(next, { facility, own, chosen });
      writeShown(storage, user, chosen);
      setArranging(false);
      arrangeButton.focus();
      if (unchanged) {
        saved = null;
        teardown();
      } else {
        saved = next;
      }
      // a layout the account kept goes when nothing is left, as with "Reset to default"
      const { kept, sent } = keepDocument(hadStored);
      const reached = await sent;
      // arranging again meanwhile: its own message stands
      if (arranging) return;
      let message = MESSAGES.saved;
      if (!reached) message = kept ? MESSAGES.savedHere : MESSAGES.notKept;
      say(gone.length ? `${message}. ${goneMessage(gone)}` : message, { forMs: SAVED_MESSAGE_MS });
    }

    function resetToDefault() {
      saved = null;
      chosen = null;
      prefer = "right";
      writeShown(storage, user, null);
      // the list's height from #72 goes too: the default sizes, on today's page as in the grid
      forgetPlansHeight(storage, user);
      if (arranging) setArranging(false);
      teardown();
      todayLists();
      start = null;
      say(MESSAGES.reset);
      arrangeButton.focus();
      // every device: the account forgets the layout too, and keeps the own layouts (#81)
      keepDocument(true);
    }

    // A saved layout, on load or when the window is wide again: the grid, locked.
    function showSaved() {
      if (!saved) {
        endPending();
        return;
      }
      loadLibrary()
        .then(() => {
          if (wide.matches && !grid) build(saved);
        })
        .catch(() => {
          // the library could not be loaded: today's page, locked
        })
        .finally(endPending);
    }

    arrangeButton.addEventListener("click", arrange);
    doneButton.addEventListener("click", done);
    resetItem.addEventListener("click", () => {
      askReset(true);
      q("#ids-layout-reset-keep").focus();
    });
    q("#ids-layout-reset-keep").addEventListener("click", () => {
      askReset(false);
      resetItem.focus();
    });
    q("#ids-layout-reset-confirm").addEventListener("click", resetToDefault);
    menuButton.addEventListener("hidden.bs.dropdown", stopAsking);
    menuButton.addEventListener("show.bs.dropdown", () => {
      showSwitches();
      renderWidgets();
      renderOwn();
    });
    // the airport widgets (#106)
    widgetAdd?.addEventListener("click", addFromMenu);
    widgetSelect?.addEventListener("change", () => showRefused(null));
    // the controller's own layouts (#81)
    saveAsItem.addEventListener("click", () => startNaming({ mode: "save" }, saveAsItem));
    q("#ids-layout-name-save").addEventListener("click", saveName);
    q("#ids-layout-name-cancel").addEventListener("click", () => stopNaming({ focus: true }));
    nameInput.addEventListener("keydown", (event) => {
      if (event.key !== "Enter") return;
      event.preventDefault();
      saveName();
    });
    // Escape in the name field closes the field, not the menu. Bootstrap takes the dropdown's keys on the
    // document as they come down (capture), before the field sees them, so this listens above it: the window.
    window.addEventListener(
      "keydown",
      (event) => {
        if (event.key !== "Escape" || event.target !== nameInput || !naming) return;
        event.preventDefault();
        event.stopPropagation();
        stopNaming({ focus: true });
      },
      true,
    );
    // Escape while a panel is dragged: a held pinned panel goes back where it was picked up; a grid panel over
    // a dock is not pinned (the library puts it back)
    window.addEventListener(
      "keydown",
      (event) => {
        if (event.key !== "Escape") return;
        if (held) {
          event.preventDefault();
          event.stopPropagation();
          cancelHeld();
        } else if (gripping) {
          event.preventDefault();
          event.stopPropagation();
          gripping.cancel();
        } else if (dragging && target) {
          clearTarget();
          gridElement?.classList.remove("ids-layout-to-dock");
        }
      },
      true,
    );
    nameInput.addEventListener("input", () => showNameError(null));
    q("#ids-layout-delete-confirm").addEventListener("click", deleteNamed);
    // the facility's layouts (#80)
    q("#ids-layout-choose-confirm").addEventListener("click", () => {
      const { name, item } = choosing;
      choose("facility", name, { asked: true });
      item.focus();
    });
    q("#ids-layout-choose-keep").addEventListener("click", () => stopChoosing({ focus: true }));
    q("#ids-layout-delete-keep").addEventListener("click", () => stopDeleting({ focus: true }));
    for (const input of switches) {
      input.addEventListener("change", () => {
        const name = input.dataset.panelName;
        if (input.checked) bringBackNamed(name);
        else removeNamed(name);
        showSwitches();
      });
    }
    // the airport table's switch stays on
    fixedSwitch?.addEventListener("click", (event) => event.preventDefault());

    // The handles: their focus says where the panel is; the arrow keys move it (along its edge when pinned),
    // Shift and the arrow keys resize it, L R T B pin it, G takes it back, Esc puts it back. The docks are
    // in the page, around the grid.
    page.addEventListener("focusin", (event) => {
      const handle = event.target.closest?.(".ids-layout-handle");
      if (handle && arranging && !refocusing) announceFocus(handle);
    });
    const PIN_KEYS = { l: "left", r: "right", t: "top", b: "bottom", g: "grid" };
    // Shift and an arrow key on `name`: the presses go on from where the last one left the arrangement, or start
    // again from it (keySession)
    const keyStart = (name, current) => (keySession?.name === name && keySession.left === layoutText(current) ? keySession : { name, start: current });
    const keyLeft = (session) => {
      keySession = { ...session, left: layoutText(currentLayout()) };
    };
    page.addEventListener("keydown", (event) => {
      const handle = event.target.closest?.(".ids-layout-handle");
      if (!handle || !arranging || dragging || held || event.altKey || event.ctrlKey || event.metaKey) return;
      const name = nameOf(handle.closest(".ids-layout-item"));
      const current = currentLayout();
      // any other key than Shift and an arrow (Shift itself comes down first) starts the presses again
      if (event.key !== "Shift" && !(ARROW_KEYS.includes(event.key) && event.shiftKey)) keySession = null;
      const pinTo = event.key.length === 1 ? PIN_KEYS[event.key.toLowerCase()] : undefined;
      if (pinTo) {
        event.preventDefault();
        placeNamed(name, pinTo);
      } else if (event.key === "Delete" && !event.shiftKey) {
        event.preventDefault();
        removeNamed(name, { focusNext: true });
      } else if (ARROW_KEYS.includes(event.key) && isDocked(current, name)) {
        event.preventDefault();
        const dock = current.panels[name].dock;
        const session = event.shiftKey ? keyStart(name, current) : null;
        const result = dockKey(current, name, event.key, event.shiftKey, names, session?.start ?? current);
        if (result.kind === "none") {
          say(pinnedArrowMessage(name, dock));
        } else if (result.kind === "place") {
          if (result.layout !== current) {
            applyLayout(result.layout);
            focusHandle(name);
          }
          say(dockMoveMessage(name, dock, dockPanels(layout, dock, names), result.end));
        } else {
          if (result.layout !== current) {
            layout = result.layout;
            refreshItems();
            fitNow();
          }
          keyLeft(session);
          say(dockResizeMessage(name, dock, layout.panels[name], result.limit));
        }
      } else if (ARROW_KEYS.includes(event.key)) {
        event.preventDefault();
        const shown = inGrid();
        // the arrangement is the result's: the places shown, and a removed panel's place that the move pushed
        if (event.shiftKey) {
          const session = keyStart(name, current);
          const result = keyResize(current, name, event.key, shown, session.start);
          if (result.layout !== current) {
            layout = result.layout;
            show(result.layout);
          }
          keyLeft(session);
          say(resizeMessage(name, result, placeOf(name)));
        } else {
          const result = keyMove(current, name, event.key, shown);
          if (result.layout !== current) {
            layout = result.layout;
            show(result.layout);
          }
          say(moveMessage(name, event.key, result, placeOf(name)));
        }
        fitNow();
      } else if (event.key === "Escape" && focusSnapshot && !event.shiftKey) {
        event.preventDefault();
        const snapshot = focusSnapshot;
        applyLayout(snapshot);
        focusSnapshot = snapshot;
        focusHandle(name);
        say(putBackText(name));
      }
    });
    // a click on a handle (a press without a drag) gives it the focus, as a drag does
    page.addEventListener("click", (event) => {
      const handle = event.target.closest?.(".ids-layout-handle");
      if (handle && arranging && document.activeElement !== handle) handle.focus({ preventScroll: true });
    });

    // A pinned panel held by the pointer (#105): the mouse after a move of 4 px, a touch after a press of 450 ms.
    page.addEventListener("pointerdown", (event) => {
      if (!arranging || dragging || held || event.button > 0 || !event.isPrimary) return;
      const item = event.target.closest?.(".ids-dock .ids-layout-item");
      if (!item || event.target.closest(".ids-layout-tag button, .dropdown-menu, .ids-dock-grip")) return;
      cancelPress();
      press = { name: nameOf(item), id: event.pointerId, x: event.clientX, y: event.clientY, touch: event.pointerType === "touch", timer: null };
      if (press.touch) {
        const was = press;
        press.timer = window.setTimeout(() => {
          if (press === was) startHeld(was, was.x, was.y);
        }, HOLD_MS);
      }
    });
    window.addEventListener("pointermove", (event) => {
      if (gridDrag) {
        dragOver(event.clientX, event.clientY);
        return;
      }
      if (held) {
        if (event.pointerId === held.id && !held.touch) moveHeld(event.clientX, event.clientY);
        return;
      }
      if (!press || event.pointerId !== press.id) return;
      const far = Math.hypot(event.clientX - press.x, event.clientY - press.y);
      // a touch that moves before the press is held is a scroll of the dock
      if (press.touch) {
        if (far > 8) cancelPress();
      } else if (far >= 4) {
        startHeld(press, event.clientX, event.clientY);
      }
    });
    window.addEventListener("pointerup", (event) => {
      if (held && event.pointerId === held.id && !held.touch) dropHeld();
      else if (press && event.pointerId === press.id) cancelPress();
    });
    window.addEventListener("pointercancel", (event) => {
      if (held && event.pointerId === held.id && !held.touch) cancelHeld();
      else if (press && event.pointerId === press.id) cancelPress();
    });
    // the library's drag by touch (its own touch handling: no pointer events may come)
    window.addEventListener(
      "touchmove",
      (event) => {
        const touch = event.touches[0];
        if (gridDrag && touch) dragOver(touch.clientX, touch.clientY);
      },
      { passive: true },
    );
    // a press held on a touch screen opens no menu of the browser's
    page.addEventListener("contextmenu", (event) => {
      if (press?.touch || held) event.preventDefault();
    });

    // Narrower than 1200 px: today's page (an arrangement not saved is dropped); wide again: the saved grid.
    // Between, the docks follow the window (D4).
    wide.addEventListener("change", () => {
      if (wide.matches) {
        showSaved();
      } else {
        if (arranging) setArranging(false);
        teardown();
      }
    });
    window.addEventListener("resize", () => {
      if (!grid) return;
      renderDocks();
      scheduleFit();
    });

    renderFacility();
    bar.hidden = false;
    todayLists();
    if (wide.matches) showSaved();
    else endPending();
    showUnsent();
    // a change this browser could not send before, or a layout it kept before the account kept any
    if (firstSend) sendToAccount(firstSend);

    // what the browser checks read: the saved layout, and the places the grid shows
    api.state = () => ({
      gridded: !!grid,
      arranging,
      dragging,
      held: held?.name ?? null,
      layout: grid ? currentLayout() : null,
      saved,
      sync,
      unsent,
      shown: grid ? Object.fromEntries(inGrid().map((name) => [name, placeOf(name)])) : null,
      removed: grid ? names.filter((name) => isRemoved(currentLayout(), name)) : null,
      widgets: grid ? widgetsOf(currentLayout()) : [],
      pollUrl: page.dataset.url,
      docks: grid ? Object.fromEntries(DOCKS.map((dock) => [dock, dockPanels(currentLayout(), dock, names)])) : null,
      sizes: grid ? Object.fromEntries(DOCKS.map((dock) => [dock, dockSize(layout, dock)])) : null,
      drawn,
      folded: { ...folded },
      prefer,
      facility: facility.map((item) => item.name),
      own: own.map((item) => item.name),
      marked: grid && arranging ? shownLayout(currentLayout(), { facility, own, chosen }) : null,
      chosen,
    });
  }

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", setUpPage);
  else setUpPage();
})();
