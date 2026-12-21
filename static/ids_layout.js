// The IDS overview's panel layout: where each of the page's five panels sits on a grid of 24 columns and
// 16 px rows (vzdv-work#76), arranging them (vzdv-work#77) and resizing them (vzdv-work#78). From 1200 px
// wide, "Arrange" makes the main content a grid of the vendored library gridstack (static/vendor/), whose
// panels move and resize by mouse, keyboard and touch; "Done" keeps the arrangement, and the page is that
// grid, locked, until "Reset to default" gives today's page back. Narrower, or with nothing saved, the page
// is today's page and the library is never asked for. A layout is kept in the controller's account, so it
// follows them to any device (vzdv-work#79: `PUT` and `DELETE /ids/layout`, whose check of a layout uses the
// same limits; /ids gives the page the account's copy), and in this browser, apart for each controller.
//
// A layout, format version 1:
//   {"v": 1, "cols": 24, "panels": {"kden": {"x": 0, "y": 0, "w": 24, "h": 23}, ...}}
// x and w in columns, y and h in rows, all whole numbers. A removable panel's entry may carry
// "removed": true (the panel picker, #82); the airport table can never be removed. A panel's height is the
// most it may take: locked, a panel with less content is shorter, and the panels under it move up. The
// document kept (in the browser and in the account) may also hold the controller's own named layouts
// (#81), in the order they were saved: "layouts": [{"name": "Tower", "panels": {...}}, ...], at most 10,
// each name 1 to 40 characters and only ever shown as text.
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

  // the five panels, in the page's order (`data-panel` on /ids); the NTML sidebar is not one
  const PANELS = Object.freeze(["kden", "airports", "plans", "charts", "weather"]);
  const REMOVABLE_PANELS = Object.freeze(["kden", "plans", "charts", "weather"]);
  // what the page calls them (docs/design/ids-layout.md in vzdv-work)
  const PANEL_NAMES = Object.freeze({
    kden: "KDEN corridors and gates",
    airports: "Airport table",
    plans: "Flight plans",
    charts: "Charts lookup",
    weather: "Weather lookup",
  });

  // each panel's smallest size, in columns and rows (the design's table "Smallest sizes"): a resize stops
  // there, and a saved layout is never smaller, unless a facility layout makes that panel smaller (`floors`)
  const SMALLEST = Object.freeze({
    kden: Object.freeze({ w: 12, h: 12 }),
    airports: Object.freeze({ w: 12, h: 18 }),
    plans: Object.freeze({ w: 14, h: 12 }),
    charts: Object.freeze({ w: 6, h: 10 }),
    weather: Object.freeze({ w: 6, h: 10 }),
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

  // How far a controller may make the panel `name` at `place` narrower and shorter: its smallest size, or
  // its size now when that is smaller.
  const resizeFloor = (name, place) => ({ w: Math.min(SMALLEST[name].w, place.w), h: Math.min(SMALLEST[name].h, place.h) });

  // today's page in grid form
  const DEFAULT_PLACES = Object.freeze({
    kden: Object.freeze({ x: 0, y: 0, w: 24, h: 23 }),
    airports: Object.freeze({ x: 0, y: 23, w: 24, h: 44 }),
    plans: Object.freeze({ x: 0, y: 67, w: 24, h: 24 }),
    charts: Object.freeze({ x: 0, y: 91, w: 8, h: 14 }),
    weather: Object.freeze({ x: 8, y: 91, w: 8, h: 14 }),
  });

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

  // One panel's entry, checked: its place and size within the grid, no smaller than its floor, or,
  // when the entry is no object or one of x, y, w, h is not a finite number, its default place. A "removed"
  // mark stays only on a removable panel and only as `true`.
  function normalizePanel(name, entry) {
    const fallback = { ...DEFAULT_PLACES[name] };
    if (!isObject(entry)) return fallback;
    const values = ["x", "y", "w", "h"].map((key) => entry[key]);
    if (!values.every((value) => typeof value === "number" && Number.isFinite(value))) return fallback;
    const w = clampInteger(entry.w, floors[name].w, GRID_COLUMNS);
    const place = {
      x: clampInteger(entry.x, 0, GRID_COLUMNS - w),
      y: clampInteger(entry.y, 0, MAX_Y),
      w,
      h: clampInteger(entry.h, floors[name].h, MAX_H),
    };
    if (entry.removed === true && REMOVABLE_PANELS.includes(name)) place.removed = true;
    return place;
  }

  // Whether `value` is a layout of this format: version 1, 24 columns, its panels an object.
  function isLayout(value) {
    return isObject(value) && value.v === LAYOUT_VERSION && value.cols === GRID_COLUMNS;
  }

  // A layout as it may be used: unknown panels dropped, missing ones at their default place, values
  // clamped into the grid. Anything that is not a version-1 layout of 24 columns gives the default.
  // Never changes `value`.
  function normalizeLayout(value) {
    if (!isLayout(value)) return defaultLayout();
    const saved = isObject(value.panels) ? value.panels : {};
    const panels = {};
    for (const name of PANELS) {
      panels[name] = hasOwn(saved, name) ? normalizePanel(name, saved[name]) : { ...DEFAULT_PLACES[name] };
    }
    return { v: LAYOUT_VERSION, cols: GRID_COLUMNS, panels };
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

  // The own layouts kept in a document: each a name and five panels, checked as a layout's are; an entry
  // that is no layout, has a name that cannot be kept or one already used, or comes after the tenth, is left
  // out. Never changes `list`.
  function normalizeOwn(list) {
    if (!Array.isArray(list)) return [];
    const own = [];
    for (const entry of list) {
      if (own.length === MAX_OWN) break;
      if (!isObject(entry) || !isObject(entry.panels) || nameProblem(entry.name, own)) continue;
      const { panels } = normalizeLayout({ v: LAYOUT_VERSION, cols: GRID_COLUMNS, panels: entry.panels });
      own.push({ name: cleanName(entry.name), panels });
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
    return entry ? normalizeLayout({ v: LAYOUT_VERSION, cols: GRID_COLUMNS, panels: entry.panels }) : null;
  }

  // "Save this arrangement as a layout": `own` with `layout` added under `name` (last), or why not. Each
  // returns {own, problem}: the list as it is now, and null or the message that refused the change.
  function saveOwn(own, name, layout) {
    if (own.length >= MAX_OWN) return { own, problem: NAME_MESSAGES.limit };
    const problem = nameProblem(name, own);
    if (problem) return { own, problem };
    return { own: [...own, { name: cleanName(name), panels: normalizeLayout(layout).panels }], problem: null };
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
  function shownLayout(current, { facility = [], own = [], chosen = null } = {}) {
    if (!current) return null;
    const text = layoutText(normalizeLayout(current));
    const listed = [
      ...facility.map((item) => ({ kind: "facility", name: item.name, layout: item.layout })),
      ...own.map((item) => ({ kind: "own", name: item.name, layout: ownLayout(own, item.name) })),
    ];
    const alike = listed.filter((item) => layoutText(item.layout) === text);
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
  // started from (`start`) with nothing saved.
  function isOwnArrangement(current, { facility = [], own = [], saved = null, start = null } = {}) {
    if (!current || shownLayout(current, { facility, own })) return false;
    return !!saved || layoutText(current) !== layoutText(start ?? defaultLayout());
  }

  // `base` with the places of the panels in `places` ({name: {x, y, w, h}}), normalized. A panel the
  // page does not show keeps its entry, and a removed mark stays.
  function layoutWith(base, places) {
    const layout = normalizeLayout(base);
    for (const [name, place] of Object.entries(places)) {
      if (!hasOwn(layout.panels, name)) continue;
      const { removed } = layout.panels[name];
      layout.panels[name] = { x: place.x, y: place.y, w: place.w, h: place.h };
      if (removed) layout.panels[name].removed = true;
    }
    return normalizeLayout(layout);
  }

  // ---- packing, as the library does it (panels settle upward, the design's Q1) ----

  const sharesColumns = (a, b) => a.x < b.x + b.w && b.x < a.x + a.w;
  // a panel the panel picker removed (#82): hidden, its entry kept with the mark
  const isRemoved = (layout, name) => layout.panels[name]?.removed === true;
  const overlaps = (a, b) => sharesColumns(a, b) && a.y < b.y + b.h && b.y < a.y + a.h;
  // reading order: top to bottom, then left to right
  const byPlace = (places) => (a, b) => places[a].y - places[b].y || places[a].x - places[b].x;

  // The panels in `names` in reading order.
  function readingOrder(layout, names = PANELS) {
    return names.filter((name) => hasOwn(layout.panels, name)).sort(byPlace(layout.panels));
  }

  // The panels the panel picker removed (#82). Each keeps its room in the flow with no height: it settles
  // with the others, right under the panel above it, and takes no room, so bringing it back opens its room
  // where it belongs (the design's W2) even after other panels were removed, brought back or moved.
  const removedPanels = (layout) => PANELS.filter((name) => isRemoved(layout, name));
  const heightIn = (layout, name) => (isRemoved(layout, name) ? 0 : layout.panels[name].h);

  // `names` and the removed panels in reading order, a removed panel before a panel on the same row: that panel
  // moved up into the removed one's room, so the removed one is above it.
  function flowOrder(layout, names) {
    const places = layout.panels;
    const all = [...new Set([...names, ...removedPanels(layout)])].filter((name) => hasOwn(places, name));
    return all.sort((a, b) => places[a].y - places[b].y || isRemoved(layout, b) - isRemoved(layout, a) || places[a].x - places[b].x);
  }

  // Each panel of `names`, in reading order, moves up until it meets the top or a panel above it, and so does
  // each removed panel, with no height. The others stay. A new layout; `layout` is not changed.
  function packLayout(layout, names = PANELS) {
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
  function movePanel(layout, name, to, names = PANELS) {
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

  // The panels of `names` the layout shows: those it has and has not marked removed.
  function shownPanels(layout, names = PANELS) {
    return names.filter((name) => hasOwn(layout.panels, name) && !isRemoved(layout, name));
  }

  // `name` removed: its entry keeps its place and size and gets the mark, and the panels shown settle upward
  // into its room (those beside it keep their columns). The airport table cannot be removed.
  function removePanel(layout, name, names = PANELS) {
    const result = normalizeLayout(layout);
    if (!REMOVABLE_PANELS.includes(name) || !names.includes(name) || isRemoved(result, name)) return result;
    result.panels[name].removed = true;
    return packLayout(result, shownPanels(result, names));
  }

  // `name` brought back with the size it had, at the place it had: the panels that moved up into its room
  // move down below it again (the design's W2), then all settle upward, so no two overlap.
  function bringBack(layout, name, names = PANELS) {
    const result = normalizeLayout(layout);
    if (!isRemoved(result, name)) return result;
    // the flow with it still removed: a removed panel on its row after it is under it once it is back
    const order = flowOrder(result, shownPanels(result, names));
    delete result.panels[name].removed;
    return settle(result, name, order, shownPanels(result, names));
  }

  // The nearest panel over `name` (sharing a column, above it), or under it; null when there is none.
  function neighbour(layout, name, direction, names = PANELS) {
    const places = layout.panels;
    const self = places[name];
    const others = names.filter((other) => other !== name && hasOwn(places, other) && sharesColumns(places[other], self));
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
  function keyMove(layout, name, key, names = PANELS) {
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

  // One press of Shift and an arrow key on a panel's handle in Arrange mode (the design's keyboard table):
  // Right and Left make it one column wider or narrower, Down and Up one row taller or shorter; the panels
  // in the way move down, then all settle upward. Gives {layout, limit}: the new layout (the same object
  // when nothing changes), and why it did not change ("smallest width", "largest width", "right edge",
  // "smallest height", "largest height"), else null.
  function keyResize(layout, name, key, names = PANELS) {
    const self = layout.panels[name];
    const [side, step] = RESIZE_KEYS[key];
    if (side === "w") {
      const w = self.w + step;
      if (w < resizeFloor(name, self).w) return { layout, limit: "smallest width" };
      if (w > GRID_COLUMNS) return { layout, limit: "largest width" };
      if (self.x + w > GRID_COLUMNS) return { layout, limit: "right edge" };
      return { layout: movePanel(layout, name, { x: self.x, y: self.y, w }, names), limit: null };
    }
    const h = self.h + step;
    if (h < resizeFloor(name, self).h) return { layout, limit: "smallest height" };
    if (h > MAX_H) return { layout, limit: "largest height" };
    return { layout: movePanel(layout, name, { x: self.x, y: self.y, h }, names), limit: null };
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
  function fitLayout(layout, rows, names = PANELS) {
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
    arrange: "Drag a panel to move it, or its right or bottom edge to resize it. Nothing is saved until Done.",
    arrangeTouch: "Press and hold a panel or one of its grips, then drag.",
    keys: "Arrow keys move it, Shift + arrow keys resize it, Esc puts it back, Delete removes it.",
    // the airport table's, which cannot be removed
    keysFixed: "Arrow keys move it, Shift + arrow keys resize it, Esc puts it back.",
    saved: "Layout saved",
    savedHere: "Layout saved on this device only",
    notKept: "This browser could not keep the layout.",
    reset: "Layout reset to default",
  });

  // A panel's handle: its spoken name.
  function handleLabel(name, place) {
    return `${PANEL_NAMES[name]}, ${sizeText(place)}`;
  }

  // When a panel's handle gets the focus.
  function focusMessage(name, place) {
    return `${PANEL_NAMES[name]}: ${placeText(place)}, ${sizeText(place)}.`;
  }

  // After an arrow key: what `keyMove` gave, and where the panel is now.
  function moveMessage(name, key, result, place) {
    const panel = PANEL_NAMES[name];
    if (result.edge) return `${panel} is at the ${result.edge} edge.`;
    if (key === "ArrowLeft" || key === "ArrowRight") return `${panel}: ${placeText(place)}.`;
    const below = key === "ArrowDown";
    if (!result.past) return `Nothing ${below ? "below" : "above"} ${panel}.`;
    return `${panel}: ${placeText(place)}, ${below ? "below" : "above"} ${PANEL_NAMES[result.past]}.`;
  }

  // After Shift and an arrow key: what `keyResize` gave, and the panel's size now.
  function resizeMessage(name, result, place) {
    const panel = PANEL_NAMES[name];
    if (result.limit === "right edge") return `${panel} is at the right edge.`;
    if (result.limit) return `${panel} is at its ${result.limit}.`;
    return `${panel}: ${sizeText(place)}.`;
  }

  // A panel removed, and one brought back (the panel picker).
  function removedMessage(name) {
    return `${PANEL_NAMES[name]} removed. Bring it back from Layout, Panels.`;
  }

  function backMessage(name, place) {
    return `${PANEL_NAMES[name]} is back: ${placeText(place)}, ${sizeText(place)}.`;
  }

  // After Esc: the panel is back where it was when it got the focus.
  function putBackMessage(name, place) {
    return `${PANEL_NAMES[name]} put back: ${placeText(place)}, ${sizeText(place)}.`;
  }

  // The controller's own layouts (#81) and a listed layout chosen.
  const ownSavedMessage = (name) => `“${name}” is saved in My layouts.`;
  const renamedMessage = (from, to) => `“${from}” is now “${to}”.`;
  const deletedMessage = (name) => `“${name}” deleted.`;
  const chosenMessage = (name) => `“${name}” is on the page. Done keeps it.`;
  const replaceQuestion = (name) => `Replace your arrangement with “${name}”? To keep yours, save it in My layouts first.`;

  const api = {
    PANELS, REMOVABLE_PANELS, PANEL_NAMES, SMALLEST, LAYOUT_VERSION, GRID_COLUMNS, ROW_HEIGHT, PANEL_MARGIN, ARROW_KEYS, MESSAGES,
    defaultLayout, normalizeLayout, parseLayout,
    storageKey, savedLayout, layoutText, isDefaultLayout, readLayout, writeLayout, clearLayout, layoutWith,
    syncKey, readSync, writeSync, accountCopy, pickLayout,
    readingOrder, packLayout, movePanel, neighbour, keyMove, keyResize, isRemoved, shownPanels, removePanel, bringBack,
    contentRows, listHeight, fitLayout,
    plansHeightKey, readPlansHeight, forgetPlansHeight, plansRows, startLayout,
    handleLabel, focusMessage, moveMessage, resizeMessage, putBackMessage, removedMessage, backMessage,
    MAX_OWN, MAX_NAME, NAME_MESSAGES, nameProblem, normalizeOwn, normalizeDocument, splitDocument, joinDocument,
    ownLayout, saveOwn, renameOwn, deleteOwn, shownLayout, shownKey, readShown, writeShown,
    ownSavedMessage, renamedMessage, deletedMessage, chosenMessage,
    useFloors, resizeFloor, facilityLayouts, isOwnArrangement, replaceQuestion,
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
    document.documentElement.classList.remove(PENDING_CLASS);
  }
  if (wide.matches && saved) {
    document.documentElement.classList.add(PENDING_CLASS);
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
    const main = q("#ids-main");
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
    const panelElement = (name) => main.querySelector(`[data-panel="${name}"]`);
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
    let messageTimer = null;
    let fitQueued = false;
    let start = null; // the layout this controller started arranging from, when nothing was saved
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
      if (hint) {
        // seen, not spoken: the handle's description says it
        const keys = document.createElement("span");
        keys.setAttribute("aria-hidden", "true");
        keys.textContent = ` ${hint}`;
        live.appendChild(keys);
      }
      if (forMs) messageTimer = window.setTimeout(() => live.replaceChildren(), forMs);
    }

    const placeOf = (name) => {
      const node = items.get(name).item.gridstackNode;
      return { x: node.x, y: node.y, w: node.w, h: node.h };
    };
    const samePlace = (a, b) => a.x === b.x && a.y === b.y && a.w === b.w && a.h === b.h;
    // the panels in the grid: those the layout does not mark removed
    const inGrid = () => (layout ? shownPanels(layout, names) : []);
    // the layout being arranged: the grid's places, and a removed panel's entry as it was removed; locked, the
    // saved one (the grid shows it fitted)
    const currentLayout = () => (arranging ? layoutWith(layout, Object.fromEntries(inGrid().map((name) => [name, placeOf(name)]))) : layout);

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

    // Each panel's handle says the panel's size; the items follow reading order, so Tab does too. The
    // focused item never leaves the document (it would lose the focus): the others move around it.
    function refreshItems() {
      const current = currentLayout();
      for (const name of names) {
        const place = current.panels[name];
        const { handle, size } = items.get(name);
        handle.setAttribute("aria-label", handleLabel(name, place));
        size.textContent = `${place.w} × ${place.h}`;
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

    function makeItem(name, place) {
      const item = document.createElement("div");
      item.className = "grid-stack-item ids-layout-item";
      item.setAttribute("gs-id", name);
      for (const key of ["x", "y", "w", "h"]) item.setAttribute(`gs-${key}`, String(place[key]));
      const content = document.createElement("div");
      content.className = "grid-stack-item-content ids-layout-content";
      const body = document.createElement("div");
      body.className = "ids-layout-body";
      const element = panelElement(name);
      homes.push([element, element.parentNode, element.nextSibling]);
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
      handle.title = PANEL_NAMES[name];
      handle.setAttribute("aria-describedby", REMOVABLE_PANELS.includes(name) ? "ids-layout-keys" : "ids-layout-keys-fixed");
      const icon = document.createElement("i");
      icon.className = "bi bi-arrows-move me-1";
      icon.setAttribute("aria-hidden", "true");
      const size = document.createElement("span");
      size.className = "ids-layout-size";
      size.setAttribute("aria-hidden", "true");
      handle.append(icon, PANEL_NAMES[name], size);
      tag.appendChild(handle);
      // its right part removes the panel (vzdv-work#82); the airport table has none. A <button>, so a press on
      // it starts no drag, and a touch on it is its own (no press-and-hold of the panel around it)
      if (REMOVABLE_PANELS.includes(name)) {
        const remove = document.createElement("button");
        remove.type = "button";
        remove.className = "btn btn-secondary ids-layout-remove";
        remove.setAttribute("aria-label", `Remove ${PANEL_NAMES[name]}`);
        remove.title = "Remove. Bring it back from Layout, Panels.";
        const x = document.createElement("i");
        x.className = "bi bi-x-lg";
        x.setAttribute("aria-hidden", "true");
        remove.appendChild(x);
        remove.addEventListener("click", () => removeNamed(name, { focusNext: true }));
        remove.addEventListener("touchstart", (event) => event.stopPropagation(), { passive: true });
        tag.appendChild(remove);
      }
      item.append(content, tag);
      items.set(name, { item, body, handle, size });
      return item;
    }

    // While a panel is dragged or resized: the columns show, and the grid keeps its height, so a page that
    // got shorter does not scroll under the pointer and run the panel away (the decision record's finding 3).
    function startMoving() {
      moveStart = currentLayout();
      dragging = true;
      gridElement.style.setProperty("--ids-layout-hold", `${gridElement.offsetHeight}px`);
      gridElement.classList.add("ids-layout-moving", "ids-layout-hold");
    }

    function stopMoving(event, element) {
      dragging = false;
      gridElement.classList.remove("ids-layout-moving", "ids-layout-hold");
      // the grid's height follows its panels again
      grid.batchUpdate();
      grid.batchUpdate(false);
      // a removed panel's place follows the move as our own packing gives it (the library does not know it)
      const name = element.getAttribute("gs-id");
      if (moveStart && items.has(name) && removedPanels(moveStart).length) {
        const moved = movePanel(moveStart, name, placeOf(name), inGrid());
        layout = layoutWith(moved, Object.fromEntries(inGrid().map((n) => [n, placeOf(n)])));
      }
      moveStart = null;
      holdFloors();
      const handle = element.querySelector(".ids-layout-handle");
      refreshItems();
      // after a drag, the keyboard is on the panel moved (its handle's focus says where it is)
      if (document.activeElement === handle) announceFocus(handle);
      else handle.focus({ preventScroll: true });
      fitNow();
    }

    // The page as a grid of `start`, locked: the panels' own nodes move into it (never copied), so the
    // page's script keeps updating them.
    function build(start) {
      layout = normalizeLayout(start);
      names = PANELS.filter((name) => panelElement(name));
      gridElement = document.createElement("div");
      gridElement.className = "grid-stack ids-layout-grid";
      holder = document.createElement("div");
      holder.className = "ids-layout-removed";
      holder.hidden = true;
      for (const name of readingOrder(layout, names)) {
        const item = makeItem(name, layout.panels[name]);
        (isRemoved(layout, name) ? holder : gridElement).appendChild(item);
      }
      head.after(gridElement);
      gridElement.after(holder);
      page.classList.add("ids-layout-on");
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
      grid.on("dragstart resizestart", startMoving);
      grid.on("dragstop resizestop", stopMoving);
      // while a panel is resized its list follows its height
      grid.on("resize", (event, element) => fitList(element.getAttribute("gs-id"), element.gridstackNode.h));
      grid.on("change", () => {
        if (!dragging) refreshItems();
      });
      for (const { body } of items.values()) observer?.observe(body);
      refreshItems();
      fitNow();
    }

    // Today's page again: the panels back where they came from, in the same order.
    function teardown() {
      if (!grid) return;
      observer?.disconnect();
      grid.destroy(false);
      for (const [element, parent, next] of homes.reverse()) parent.insertBefore(element, next);
      gridElement.remove();
      holder.remove();
      page.classList.remove("ids-layout-on", "ids-layout-arranging");
      if (!page.classList.length) page.removeAttribute("class");
      grid = null;
      gridElement = null;
      holder = null;
      homes = [];
      items = new Map();
      names = [];
      layout = null;
      dragging = false;
      start = null;
      todayLists();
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

    // The places `next` on the grid as it is. Our own packing gives what the library gives, so it moves
    // nothing further; a panel the library still put elsewhere is put again (at most twice more). In Arrange
    // mode a resize stops at each panel's smallest size; locked, a panel may be shorter (the content rule).
    function show(next) {
      const shown = shownPanels(next, names);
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
      if (!on) closeMenu();
      focusSnapshot = null;
      if (!grid) return;
      // each panel at its saved size while arranging, fitted to its content once locked
      if (on) {
        show(layout);
        holdGripsAlone();
        showSwitches();
      }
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

    // Remove a panel while arranging (its ×, Delete on its name button, or its switch): it is hidden with its
    // place and size kept, and the panels under it move up. From its × or Delete the keyboard goes on to the
    // next panel's name button, or to "Layout" when none is after it.
    function removeNamed(name, { focusNext = false } = {}) {
      if (!arranging || dragging || !items.has(name)) return;
      const current = currentLayout();
      if (!REMOVABLE_PANELS.includes(name) || isRemoved(current, name)) return;
      const order = readingOrder(current, inGrid());
      const next = order[order.indexOf(name) + 1] ?? null;
      const after = removePanel(current, name, names);
      const { item } = items.get(name);
      // the library lets go of it (its grips too); the element and the panel in it stay
      grid.removeWidget(item, false, false);
      holder.appendChild(item);
      layout = after;
      show(after);
      showSwitches();
      if (focusNext) (next ? items.get(next).handle : menuButton).focus({ preventScroll: !next });
      focusSnapshot = null;
      say(removedMessage(name));
      fitNow();
    }

    // Bring a removed panel back while arranging (its switch): the size it had, at the place it had; the
    // panels that moved up into its room move down again. Its data is the latest (the page kept it current).
    function bringBackNamed(name) {
      if (!arranging || dragging || !items.has(name)) return;
      const current = currentLayout();
      if (!isRemoved(current, name)) return;
      const after = bringBack(current, name, names);
      const { item } = items.get(name);
      const { x, y, w, h } = after.panels[name];
      const floor = resizeFloor(name, { w, h });
      layout = after;
      gridElement.appendChild(item);
      grid.makeWidget(item, { id: name, x, y, w, h, minW: floor.w, minH: floor.h });
      show(after);
      holdGripsAlone();
      showSwitches();
      focusSnapshot = null;
      say(backMessage(name, placeOf(name)));
      fitNow();
    }

    // A listed layout chosen while arranging (#81): the grid shows `next`. Panels it removes leave the grid
    // with their places kept, panels it shows come back, each at its place and size.
    function applyArrangement(next) {
      const target = normalizeLayout(next);
      // first: the library sends its change event when the batch ends, and the page then reads the panels of
      // the arrangement chosen, none of which has left the grid
      layout = target;
      grid.batchUpdate();
      for (const name of names) {
        const { item } = items.get(name);
        if (isRemoved(target, name) && item.parentNode !== holder) {
          grid.removeWidget(item, false, false);
          holder.appendChild(item);
        }
      }
      for (const name of names) {
        const { item } = items.get(name);
        if (!isRemoved(target, name) && item.parentNode === holder) {
          const { x, y, w, h } = target.panels[name];
          const floor = resizeFloor(name, { w, h });
          gridElement.appendChild(item);
          grid.makeWidget(item, { id: name, x, y, w, h, minW: floor.w, minH: floor.h });
        }
      }
      grid.batchUpdate(false);
      show(target);
      holdGripsAlone();
      showSwitches();
      focusSnapshot = null;
      fitNow();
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
      // a reset keeps the controller's own layouts (#81), and says so when there are any
      resetOwn.hidden = !own.length;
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
      const i = document.createElement("i");
      i.className = `bi ${icon}`;
      i.setAttribute("aria-hidden", "true");
      button.appendChild(i);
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
      if (!arranging || dragging) return;
      const next = kind === "own" ? ownLayout(own, name) : facility.find((item) => item.name === name)?.layout;
      if (!next) return;
      if (kind === "facility" && !asked && isOwnArrangement(currentLayout(), { facility, own, saved, start })) {
        askChoose(name, menu.querySelector(`[data-layout-kind="facility"][data-layout-name="${CSS.escape(name)}"]`));
        return;
      }
      stopAsking();
      chosen = { kind, name };
      applyArrangement(next);
      renderMarks();
      say(chosenMessage(name));
    }

    function announceFocus(handle) {
      const name = handle.closest(".ids-layout-item").getAttribute("gs-id");
      focusSnapshot = currentLayout();
      say(focusMessage(name, focusSnapshot.panels[name]), { hint: REMOVABLE_PANELS.includes(name) ? MESSAGES.keys : MESSAGES.keysFixed });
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
      const body = what === "save" ? layoutText(joinDocument(saved, own)) : undefined;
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
      if (!arranging) return;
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
      say(message, { forMs: SAVED_MESSAGE_MS });
    }

    function resetToDefault() {
      saved = null;
      chosen = null;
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
      renderOwn();
    });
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

    // The handles: their focus says where the panel is; the arrow keys move it, Shift and the arrow keys
    // resize it, Esc puts it back.
    main.addEventListener("focusin", (event) => {
      const handle = event.target.closest?.(".ids-layout-handle");
      if (handle && arranging) announceFocus(handle);
    });
    main.addEventListener("keydown", (event) => {
      const handle = event.target.closest?.(".ids-layout-handle");
      if (!handle || !arranging || dragging || event.altKey || event.ctrlKey || event.metaKey) return;
      const name = handle.closest(".ids-layout-item").getAttribute("gs-id");
      if (event.key === "Delete" && !event.shiftKey) {
        event.preventDefault();
        removeNamed(name, { focusNext: true });
      } else if (ARROW_KEYS.includes(event.key)) {
        event.preventDefault();
        const current = currentLayout();
        const shown = inGrid();
        // the arrangement is the result's: the places shown, and a removed panel's place that the move pushed
        if (event.shiftKey) {
          const result = keyResize(current, name, event.key, shown);
          if (result.layout !== current) {
            layout = result.layout;
            show(result.layout);
          }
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
        layout = focusSnapshot;
        show(focusSnapshot);
        fitNow();
        say(putBackMessage(name, placeOf(name)));
      }
    });
    // a click on a handle (a press without a drag) gives it the focus, as a drag does
    main.addEventListener("click", (event) => {
      const handle = event.target.closest?.(".ids-layout-handle");
      if (handle && arranging && document.activeElement !== handle) handle.focus({ preventScroll: true });
    });

    // Narrower than 1200 px: today's page (an arrangement not saved is dropped); wide again: the saved grid.
    wide.addEventListener("change", () => {
      if (wide.matches) {
        showSaved();
      } else {
        if (arranging) setArranging(false);
        teardown();
      }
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
      layout: grid ? currentLayout() : null,
      saved,
      sync,
      unsent,
      shown: grid ? Object.fromEntries(inGrid().map((name) => [name, placeOf(name)])) : null,
      removed: grid ? names.filter((name) => isRemoved(currentLayout(), name)) : null,
      facility: facility.map((item) => item.name),
      own: own.map((item) => item.name),
      marked: grid && arranging ? shownLayout(currentLayout(), { facility, own, chosen }) : null,
      chosen,
    });
  }

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", setUpPage);
  else setUpPage();
})();
