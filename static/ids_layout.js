// The IDS overview's panel layout (vzdv-work#76): where each of the page's five panels sits on a grid
// of 24 columns and 16 px rows, and whether a panel the controller may remove is removed. Pure
// functions on plain data: nothing happens on load. A later story arranges the panels with it (#77)
// and keeps a controller's layout (#79); the server's check of a saved layout uses the same limits.
//
// A layout, format version 1:
//   {"v": 1, "cols": 24, "panels": {"kden": {"x": 0, "y": 0, "w": 24, "h": 23}, ...}}
// x and w in columns, y and h in rows, all whole numbers. A removable panel's entry may carry
// "removed": true (the panel picker, #82); the airport table can never be removed.
(() => {
  const LAYOUT_VERSION = 1;
  const GRID_COLUMNS = 24;
  const MAX_Y = 2000;
  const MAX_H = 500;

  // the five panels, in the page's order (`data-panel` on /ids); the NTML sidebar is not one
  const PANELS = Object.freeze(["kden", "airports", "plans", "charts", "weather"]);
  const REMOVABLE_PANELS = Object.freeze(["kden", "plans", "charts", "weather"]);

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

  // One panel's entry, checked: its place and size within the grid, or, when the entry is no object or one
  // of x, y, w, h is not a finite number, its default place. A "removed" mark stays only on a removable panel
  // and only as `true`.
  function normalizePanel(name, entry) {
    const fallback = { ...DEFAULT_PLACES[name] };
    if (!isObject(entry)) return fallback;
    const values = ["x", "y", "w", "h"].map((key) => entry[key]);
    if (!values.every((value) => typeof value === "number" && Number.isFinite(value))) return fallback;
    const w = clampInteger(entry.w, 1, GRID_COLUMNS);
    const place = {
      x: clampInteger(entry.x, 0, GRID_COLUMNS - w),
      y: clampInteger(entry.y, 0, MAX_Y),
      w,
      h: clampInteger(entry.h, 1, MAX_H),
    };
    if (entry.removed === true && REMOVABLE_PANELS.includes(name)) place.removed = true;
    return place;
  }

  // A layout as it may be used: unknown panels dropped, missing ones at their default place, values
  // clamped into the grid. Anything that is not a version-1 layout of 24 columns gives the default.
  // Never changes `value`.
  function normalizeLayout(value) {
    if (!isObject(value) || value.v !== LAYOUT_VERSION || value.cols !== GRID_COLUMNS) return defaultLayout();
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

  const api = { PANELS, REMOVABLE_PANELS, LAYOUT_VERSION, GRID_COLUMNS, defaultLayout, normalizeLayout, parseLayout };
  if (typeof module !== "undefined" && module.exports) {
    module.exports = api;
  } else {
    window.idsLayout = api;
  }
})();
