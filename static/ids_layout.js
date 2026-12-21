// The IDS overview's panel layout: where each of the page's five panels sits on a grid of 24 columns and
// 16 px rows (vzdv-work#76), and arranging them (vzdv-work#77). From 1200 px wide, "Arrange" makes the main
// content a grid of the vendored library gridstack (static/vendor/), whose panels move by mouse, keyboard
// and touch; "Done" keeps the arrangement in this browser, apart for each controller, and the page is that
// grid, locked, until "Reset to default" gives today's page back. Narrower, or with nothing saved, the
// page is today's page and the library is never asked for. A later story keeps a layout per account (#79);
// the server's check of a saved layout uses the same limits.
//
// A layout, format version 1:
//   {"v": 1, "cols": 24, "panels": {"kden": {"x": 0, "y": 0, "w": 24, "h": 23}, ...}}
// x and w in columns, y and h in rows, all whole numbers. A removable panel's entry may carry
// "removed": true (the panel picker, #82); the airport table can never be removed.
//
// The functions on plain data (the layout, the browser's copy, packing, the keyboard, the messages) are
// what `node --test` checks; the page's own part, at the end, runs only in a browser. This file is loaded
// in the page's head, so that a saved layout hides the panels before the first paint until the grid is on.
(() => {
  const LAYOUT_VERSION = 1;
  const GRID_COLUMNS = 24;
  const MAX_Y = 2000;
  const MAX_H = 500;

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
    return isLayout(value) && isObject(value.panels) ? normalizeLayout(value) : null;
  }

  // The text a layout is kept as: always the same for the same layout, panels in the page's order.
  function layoutText(layout) {
    return JSON.stringify(normalizeLayout(layout));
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
  const overlaps = (a, b) => sharesColumns(a, b) && a.y < b.y + b.h && b.y < a.y + a.h;
  // reading order: top to bottom, then left to right
  const byPlace = (places) => (a, b) => places[a].y - places[b].y || places[a].x - places[b].x;

  // The panels in `names` in reading order.
  function readingOrder(layout, names = PANELS) {
    return names.filter((name) => hasOwn(layout.panels, name)).sort(byPlace(layout.panels));
  }

  // Each panel of `names`, in reading order, moves up until it meets the top or a panel above it. The others
  // stay. A new layout; `layout` is not changed.
  function packLayout(layout, names = PANELS) {
    const result = normalizeLayout(layout);
    const placed = [];
    for (const name of readingOrder(result, names)) {
      const place = result.panels[name];
      place.y = Math.max(0, ...placed.filter((other) => sharesColumns(other, place)).map((other) => other.y + other.h));
      placed.push(place);
    }
    return result;
  }

  // `name` put at `to` ({x, y}); each panel it lands on moves down below it (and so on, in reading order),
  // then all settle upward. What the library does when a panel is moved by its API (`update`).
  function movePanel(layout, name, to, names = PANELS) {
    const result = normalizeLayout(layout);
    const places = result.panels;
    places[name] = { ...places[name], x: to.x, y: to.y };
    const fixed = [places[name]];
    for (const other of readingOrder(result, names.filter((n) => n !== name))) {
      const place = places[other];
      for (let hit = fixed.find((p) => overlaps(p, place)); hit; hit = fixed.find((p) => overlaps(p, place))) {
        place.y = hit.y + hit.h;
      }
      fixed.push(place);
    }
    return packLayout(result, names);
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

  // ---- what the message line says (columns and rows spoken from 1; the saved numbers count from 0) ----

  const placeText = (place) => `column ${place.x + 1}, row ${place.y + 1}`;
  const sizeText = (place) => `${place.w} wide, ${place.h} tall`;

  const MESSAGES = Object.freeze({
    arrange: "Drag a panel to move it. Nothing is saved until Done.",
    arrangeTouch: "Press and hold a panel, then drag.",
    keys: "Arrow keys move it, Esc puts it back.",
    saved: "Layout saved",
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

  // After Esc: the panel is back where it was when it got the focus.
  function putBackMessage(name, place) {
    return `${PANEL_NAMES[name]} put back: ${placeText(place)}, ${sizeText(place)}.`;
  }

  const api = {
    PANELS, REMOVABLE_PANELS, PANEL_NAMES, LAYOUT_VERSION, GRID_COLUMNS, ARROW_KEYS, MESSAGES,
    defaultLayout, normalizeLayout, parseLayout,
    storageKey, savedLayout, layoutText, isDefaultLayout, readLayout, writeLayout, clearLayout, layoutWith,
    readingOrder, packLayout, movePanel, neighbour, keyMove,
    handleLabel, focusMessage, moveMessage, putBackMessage,
  };
  if (typeof module !== "undefined" && module.exports) {
    module.exports = api;
    return;
  }
  window.idsLayout = api;

  // ---- the page (a browser only) ----

  const WIDE = "(min-width: 1200px)";
  const ROW_HEIGHT = 16;
  // around each panel, so the grid takes 8 px past the main content on each side (its CSS)
  const PANEL_MARGIN = 8;
  // the longest the panels wait for the grid on a page load with a saved layout
  const PENDING_MS = 1000;
  const SAVED_MESSAGE_MS = 4000;
  const PENDING_CLASS = "ids-layout-pending";

  const script = document.currentScript;
  const user = script?.dataset.user || "";
  let storage = null;
  try {
    storage = window.localStorage;
  } catch {
    // storage blocked: nothing is kept, and nothing saved is read
  }
  const wide = window.matchMedia(WIDE);

  // Before the first paint: with a saved layout, the main content's panels stay hidden until the grid is
  // on (CSS on the class), at most PENDING_MS, so the page does not jump from today's layout to the grid.
  let pendingTimer = null;
  function endPending() {
    if (pendingTimer !== null) window.clearTimeout(pendingTimer);
    pendingTimer = null;
    document.documentElement.classList.remove(PENDING_CLASS);
  }
  if (wide.matches && readLayout(storage, user)) {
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
    const live = q("#ids-layout-live");
    const errorLine = q("#ids-layout-error");
    const coarse = window.matchMedia("(pointer: coarse)");
    const panelElement = (name) => main.querySelector(`[data-panel="${name}"]`);

    let grid = null;
    let gridElement = null;
    let homes = [];
    let items = new Map();
    let names = [];
    let layout = null; // the layout the grid shows, with the entries of panels it does not
    let arranging = false;
    let dragging = false;
    let focusSnapshot = null;
    let messageTimer = null;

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
    const currentLayout = () => layoutWith(layout, Object.fromEntries(names.map((name) => [name, placeOf(name)])));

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
      const order = readingOrder(current, names).map((name) => items.get(name).item);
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
      handle.setAttribute("aria-describedby", "ids-layout-keys");
      const icon = document.createElement("i");
      icon.className = "bi bi-arrows-move me-1";
      icon.setAttribute("aria-hidden", "true");
      const size = document.createElement("span");
      size.className = "ids-layout-size";
      size.setAttribute("aria-hidden", "true");
      handle.append(icon, PANEL_NAMES[name], size);
      tag.appendChild(handle);
      item.append(content, tag);
      items.set(name, { item, body, handle, size });
      return item;
    }

    // The page as a grid of `start`, locked: the panels' own nodes move into it (never copied), so the
    // page's script keeps updating them.
    function build(start) {
      layout = normalizeLayout(start);
      names = PANELS.filter((name) => panelElement(name));
      gridElement = document.createElement("div");
      gridElement.className = "grid-stack ids-layout-grid";
      for (const name of readingOrder(layout, names)) gridElement.appendChild(makeItem(name, layout.panels[name]));
      head.after(gridElement);
      page.classList.add("ids-layout-on");
      grid = window.GridStack.init({
        column: GRID_COLUMNS,
        cellHeight: ROW_HEIGHT,
        margin: PANEL_MARGIN,
        // panels settle upward (the design's Q1), and the others move out of the way at once
        float: false,
        animate: false,
        staticGrid: true,
        // resizing comes with vzdv-work#78
        disableResize: true,
        // the whole panel is the handle, its name button too (makeItem)
        draggable: { handle: ".ids-layout-item" },
        acceptWidgets: false,
        removable: false,
      }, gridElement);
      grid.on("dragstart", () => {
        dragging = true;
        gridElement.classList.add("ids-layout-moving");
      });
      grid.on("dragstop", (event, element) => {
        dragging = false;
        gridElement.classList.remove("ids-layout-moving");
        const handle = element.querySelector(".ids-layout-handle");
        refreshItems();
        // after a drag, the keyboard is on the panel moved (its handle's focus says where it is)
        if (document.activeElement === handle) announceFocus(handle);
        else handle.focus({ preventScroll: true });
      });
      grid.on("change", () => {
        if (!dragging) refreshItems();
      });
      refreshItems();
    }

    // Today's page again: the panels back where they came from, in the same order.
    function teardown() {
      if (!grid) return;
      grid.destroy(false);
      for (const [element, parent, next] of homes.reverse()) parent.insertBefore(element, next);
      gridElement.remove();
      page.classList.remove("ids-layout-on", "ids-layout-arranging");
      if (!page.classList.length) page.removeAttribute("class");
      grid = null;
      gridElement = null;
      homes = [];
      items = new Map();
      names = [];
      layout = null;
      dragging = false;
    }

    // The layout `next` on the grid as it is: our own packing gives what the library gives, so it moves
    // nothing further.
    function show(next) {
      grid.batchUpdate();
      for (const name of names) {
        const { x, y, w, h } = next.panels[name];
        grid.update(items.get(name).item, { x, y, w, h });
      }
      grid.batchUpdate(false);
      refreshItems();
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
    }

    function closeMenu() {
      askReset(false);
      if (menuButton.classList.contains("show")) window.bootstrap?.Dropdown.getOrCreateInstance(menuButton).hide();
    }

    function askReset(asking) {
      resetItem.hidden = asking;
      resetAsk.hidden = !asking;
    }

    function announceFocus(handle) {
      const name = handle.closest(".ids-layout-item").getAttribute("gs-id");
      focusSnapshot = currentLayout();
      say(focusMessage(name, focusSnapshot.panels[name]), { hint: MESSAGES.keys });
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
      // the first press: the page becomes the Default grid
      if (!grid) build(readLayout(storage, user) ?? defaultLayout());
      setArranging(true);
      say(coarse.matches ? MESSAGES.arrangeTouch : MESSAGES.arrange);
      menuButton.focus();
    }

    function done() {
      if (!arranging) return;
      const next = currentLayout();
      setArranging(false);
      // the Default layout unchanged is today's page, not a grid
      let kept = true;
      if (isDefaultLayout(next)) {
        clearLayout(storage, user);
        teardown();
      } else {
        kept = writeLayout(storage, user, next);
        layout = next;
      }
      say(kept ? MESSAGES.saved : MESSAGES.notKept, { forMs: SAVED_MESSAGE_MS });
      arrangeButton.focus();
    }

    function resetToDefault() {
      clearLayout(storage, user);
      if (arranging) setArranging(false);
      teardown();
      say(MESSAGES.reset);
      arrangeButton.focus();
    }

    // A saved layout, on load or when the window is wide again: the grid, locked.
    function showSaved() {
      const saved = readLayout(storage, user);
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
    menuButton.addEventListener("hidden.bs.dropdown", () => askReset(false));

    // The handles: their focus says where the panel is; the arrow keys move it, Esc puts it back.
    main.addEventListener("focusin", (event) => {
      const handle = event.target.closest?.(".ids-layout-handle");
      if (handle && arranging) announceFocus(handle);
    });
    main.addEventListener("keydown", (event) => {
      const handle = event.target.closest?.(".ids-layout-handle");
      if (!handle || !arranging || dragging || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
      const name = handle.closest(".ids-layout-item").getAttribute("gs-id");
      if (ARROW_KEYS.includes(event.key)) {
        event.preventDefault();
        const current = currentLayout();
        const result = keyMove(current, name, event.key, names);
        if (result.layout !== current) show(result.layout);
        say(moveMessage(name, event.key, result, placeOf(name)));
      } else if (event.key === "Escape" && focusSnapshot) {
        event.preventDefault();
        show(focusSnapshot);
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

    bar.hidden = false;
    if (wide.matches) showSaved();
    else endPending();

    // what the browser checks read
    api.state = () => ({ gridded: !!grid, arranging, dragging, layout: grid ? currentLayout() : null });
  }

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", setUpPage);
  else setUpPage();
})();
