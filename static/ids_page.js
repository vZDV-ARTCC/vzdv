(() => {
  const POLL_INTERVAL = 30000;
  const REQUEST_TIMEOUT = 15000;

  const SOURCE_BADGES = {
    atis: { text: "ATIS", className: "badge text-bg-success ms-1", title: "From the online ATIS" },
    matched: { text: "MATCH", className: "badge text-bg-info ms-1", title: "" },
    weather: { text: "EST", className: "badge text-bg-secondary ms-1", title: "Estimated from the current wind and SOP rules" },
  };

  const CONDITION_BADGES = {
    VFR: "badge rounded-pill text-bg-success",
    MVFR: "badge rounded-pill text-bg-info",
    IFR: "badge rounded-pill text-bg-danger",
    LIFR: "badge rounded-pill",
  };

  function setText(element, value) {
    const text = String(value ?? "");
    if (element.textContent !== text) element.textContent = text;
  }

  function setHidden(element, hidden) {
    if (element.hidden !== hidden) element.hidden = hidden;
  }

  function setClass(element, className) {
    if (element.className !== className) element.className = className;
  }

  function setAttribute(element, name, value) {
    if (element.getAttribute(name) !== value) element.setAttribute(name, value);
  }

  function field(row, name) {
    return row.querySelector(`[data-field="${name}"]`);
  }

  // Show text in an element, hiding it when there's nothing to show.
  function setOptionalText(element, text) {
    setText(element, text || "");
    setHidden(element, !text);
  }

  function zulu(timestamp) {
    const date = new Date(timestamp);
    const pad = (value) => String(value).padStart(2, "0");
    return `${pad(date.getUTCHours())}:${pad(date.getUTCMinutes())}:${pad(date.getUTCSeconds())}Z`;
  }

  function updateSourceBadge(element, source, matchIcao) {
    const known = Object.hasOwn(SOURCE_BADGES, source);
    const badge = known ? SOURCE_BADGES[source] : null;
    setText(element, known ? badge.text : "");
    setClass(element, known ? badge.className : "badge ms-1");
    setAttribute(element, "title", !known ? "" : source === "matched" ? `Matched to ${matchIcao}'s flow` : badge.title);
    setHidden(element, !known);
  }

  function updateConditions(element, conditions) {
    const known = Object.hasOwn(CONDITION_BADGES, conditions);
    setText(element, known ? conditions : "—");
    setClass(element, known ? CONDITION_BADGES[conditions] : "text-muted");
    const background = conditions === "LIFR" ? "purple" : "";
    if (element.style.backgroundColor !== background) element.style.backgroundColor = background;
  }

  // Render a METAR, highlighting its below-VFR ceilings and visibilities.
  function updateMetar(element, parts, placeholder) {
    const text = parts.map((part) => part.text).join("");
    if (!text) return setText(element, placeholder);
    if (element.textContent === text) return;
    const document = element.ownerDocument;
    element.replaceChildren(...parts.map((part) => {
      if (!Object.hasOwn(CONDITION_BADGES, part.conditions)) return document.createTextNode(part.text);
      const span = document.createElement("span");
      span.className = `metar-${part.conditions.toLowerCase()}`;
      span.title = part.conditions;
      span.textContent = part.text;
      return span;
    }));
  }

  // A flight plan count, "?" while the VATSIM data feed can't be read.
  function updateCount(element, value) {
    const unknown = value === null;
    setText(element, unknown ? "?" : value);
    setClass(element, value ? "" : "text-muted");
    setAttribute(element, "title", unknown ? "Unknown: the VATSIM data feed can't be read" : "");
  }

  function updateOverviewRow(row, data) {
    // for the list's filter
    row.dataset.traffic = String(data.has_traffic);
    row.dataset.towered = String(data.towered);
    const link = field(row, "airport-link");
    setText(link, data.icao);
    setAttribute(link, "href", `/ids/${encodeURIComponent(data.icao)}`);
    const charts = field(row, "charts");
    setAttribute(charts, "title", `Show ${data.icao} charts`);
    setAttribute(charts, "aria-label", `Show ${data.icao} charts`);

    for (const key of ["dep_rwys", "arr_rwys", "wind", "altimeter"]) {
      const element = field(row, key);
      setText(element, data[key] || "—");
      setClass(element, data[key] ? "" : "text-muted");
    }
    const metar = field(row, "raw_metar");
    updateMetar(metar, data.metar_parts, "—");
    setClass(metar, data.metar_parts.length ? "font-monospace small" : "text-muted");
    // the table only marks runways from an online ATIS
    updateSourceBadge(field(row, "dep_source"), data.dep_source === "atis" ? "atis" : null, null);
    updateSourceBadge(field(row, "arr_source"), data.arr_source === "atis" ? "atis" : null, null);
    setText(field(row, "atis_info"), data.atis_info);
    // three columns on wide screens, and one line under the airport on narrower ones
    for (const key of ["departures", "arrivals", "total"]) {
      updateCount(field(row, key), data[key]);
      updateCount(field(row, `fp_${key}`), data[key]);
    }

    setHidden(field(row, "split"), !data.is_split);
    setText(field(row, "dep_name"), data.is_split ? `DEP: ${data.dep_name || "—"}` : "");
    setText(field(row, "arr_name"), data.is_split ? `ARR: ${data.arr_name || "—"}` : "");
    setHidden(field(row, "flow_name"), data.is_split);
    // airports without a procedure say their runways are estimated from the wind
    setText(field(row, "flow_name"), data.is_split ? "" : data.estimate_note || data.dep_name || "—");
    setClass(field(row, "flow_name"), data.estimate_note ? "text-muted fst-italic" : "");
    setOptionalText(field(row, "suggestion"), data.suggestion && `Suggested: ${data.suggestion}`);
    setOptionalText(field(row, "issue"), data.issue);

    updateConditions(field(row, "conditions"), data.conditions);
  }

  // The NTML panel's rows.
  function updateNtmlLeg(row, data) {
    setAttribute(row, "title", data.raw);
    const status = field(row, "status");
    setText(status, data.status_label);
    setClass(status, data.status === "upcoming" ? "text-muted" : "fw-semibold");
    for (const key of ["destination", "fixes", "restriction", "window", "pair"]) setText(field(row, key), data[key]);
  }

  function updateNtmlConfig(row, data) {
    setAttribute(row, "title", data.raw);
    for (const key of ["airport", "text", "time"]) setText(field(row, key), data[key]);
    setHidden(field(row, "stale"), !data.stale);
  }

  function updateNtmlNote(row, data) {
    setAttribute(row, "title", data.raw);
    setText(field(row, "time"), data.time);
    setText(field(row, "text"), data.text);
  }

  // A weather warning's row (vzdv-work#108). Its text as issued is set as text only; a row that is open stays open.
  function updateWarningRow(row, data) {
    for (const key of ["title", "altitude", "until", "raw_text"]) setText(field(row, key), data[key]);
    setHidden(field(row, "near"), data.zdv !== "near");
  }

  function updateGates(element, gates) {
    setText(element, gates.length ? gates.join(" ") : "No gates assigned");
    setClass(element, gates.length ? "" : "text-muted");
  }

  function updateDepartureRow(row, data) {
    setText(field(row, "direction"), data.direction);
    setText(field(row, "rwy"), data.rwy);
    updateGates(field(row, "gates"), data.gates);
  }

  function updateArrivalRow(row, data) {
    setText(field(row, "gate"), data.gate);
    setText(field(row, "rwy"), data.rwy);
    setText(field(row, "stars"), data.stars.join(" "));
  }

  // The half of a converging arrival flow whose gates the arrival table shows; split airports only.
  function updateArrVariant(page, variant) {
    const element = page.querySelector("#ids-arr-variant");
    if (element) setOptionalText(element, variant && `Half for this weather: ${variant}`);
  }

  // KDEN on the overview: the line with its flows, or that it has none, over the gate tables
  // (the "dep" and "arr" sections, as on /ids/KDEN). Hidden while KDEN has no procedure.
  function updateGatePanel(page, gates) {
    const panel = page.querySelector("#ids-kden");
    if (!panel) return;
    setHidden(panel, !gates);
    if (!gates) return;
    const element = (id) => page.querySelector(`#ids-kden-${id}`);
    setText(element("dep-name"), gates.dep_name || "—");
    setText(element("arr-name"), gates.arr_name || "—");
    const noFlow = !gates.dep_name && !gates.arr_name;
    setHidden(element("none"), !noFlow);
    setHidden(element("body"), noFlow);
    updateArrVariant(page, gates.arr_variant);
  }

  function updateAtisRow(row, data) {
    setText(field(row, "label"), data.label);
    setText(field(row, "letter"), data.letter);
    setText(field(row, "preset"), data.preset);
    setText(field(row, "received"), `Received ${data.received} (${data.age})`);
    setOptionalText(field(row, "airport_conditions"), data.airport_conditions);
    setOptionalText(field(row, "notams"), data.notams);
    setOptionalText(field(row, "text_atis"), data.text_atis);
  }

  // ---- the route check of a flight plan (vzdv-work#100) ----
  // Each level the server gives: its word, its badge's class and its icon, as ids/_routes.jinja writes them. The lists
  // mark a route of LISTED_LEVELS and nothing else; the card shows them all.
  const CHECK_LEVELS = {
    invalid: ["Invalid", "text-bg-danger", "bi-x-octagon-fill"],
    warning: ["Warning", "text-bg-warning", "bi-exclamation-triangle-fill"],
    preferred_route: ["Preferred route", "text-bg-info", "bi-signpost-2-fill"],
    could_not_validate: ["Could not validate", "ids-rv-outline", "bi-question-circle"],
    vfr: ["VFR", "ids-rv-vfr", null],
    checked: null,
  };
  const LISTED_LEVELS = ["invalid", "preferred_route"];

  // An element with `attributes` around `nodes`; one that is a string becomes text.
  function make(document, tag, attributes, ...nodes) {
    const element = document.createElement(tag);
    for (const [name, value] of Object.entries(attributes)) {
      if (name === "class") element.className = value;
      else element.setAttribute(name, value);
    }
    element.replaceChildren(...nodes.map((node) => (typeof node === "string" ? document.createTextNode(node) : node)));
    return element;
  }

  const icon = (document, name) => make(document, "i", { class: `bi ${name}`, "aria-hidden": "true" });

  // The pieces of a filed route, each marked with its own level or, where two rules disagree about it, with that. In a
  // list only the marks of LISTED_LEVELS are left.
  function routePieces(data, listed) {
    const parts = data.check?.route.length ? data.check.route : [{ text: data.route || "—" }];
    return parts.map(({ text, mark, conflict }) => {
      const level = mark && conflict ? "conflict" : mark;
      return { text, level: listed && !LISTED_LEVELS.includes(level) ? undefined : level };
    });
  }

  const routeNodes = (document, pieces) => pieces.map(({ text, level }) => (level
    ? make(document, "mark", { class: "ids-rv-mark", "data-level": level }, text) : document.createTextNode(text)));

  // A plan's route in a list: as filed, and where it is Invalid or not the preferred one, that word before it, a button
  // that opens the plan's card, and the names it is about marked. What already stands there stays. The word and the
  // marked names open the tooltip (setUpPlanTip), so the word has no title of its own.
  function updateRoute(cell, data) {
    setClass(cell, data.route ? "font-monospace" : "font-monospace text-muted");
    const level = data.check?.level;
    if (!LISTED_LEVELS.includes(level)) {
      setText(cell, data.route || "—");
      return;
    }
    const [word, badge, sign] = CHECK_LEVELS[level];
    const pieces = routePieces(data, true);
    const marks = [[level, ` ${word}`], ...pieces.filter((piece) => piece.level).map((piece) => [piece.level, piece.text])];
    const shown = Array.from(cell.querySelectorAll("[data-level]"), (mark) => [mark.getAttribute("data-level"), mark.textContent]);
    const text = ` ${word} ${pieces.map((piece) => piece.text).join("")}`;
    if (cell.textContent === text && JSON.stringify(shown) === JSON.stringify(marks)) return;
    const document = cell.ownerDocument;
    const flag = make(document, "button", {
      type: "button", "data-field": "flag", "data-level": level, class: `ids-rv-flag badge ${badge}`,
      "aria-haspopup": "dialog",
    }, icon(document, sign), ` ${word}`);
    cell.replaceChildren(flag, document.createTextNode(" "), ...routeNodes(document, pieces));
  }

  // A plan's filed altitude, marked where the route check says it is wrong (vzdv-work#119): in the lists and the card. In
  // a list the mark opens the tooltip, as the names marked in the route do. What already stands there stays.
  function updateAltitude(cell, data, listed) {
    const altitude = data?.altitude || "—";
    const level = data?.check?.wrong_altitude?.level;
    const [mark] = cell.querySelectorAll("[data-level]");
    if (level && (!listed || LISTED_LEVELS.includes(level))) {
      if (mark?.getAttribute("data-level") === level && mark.textContent === altitude) return;
      cell.replaceChildren(...routeNodes(cell.ownerDocument, [{ text: altitude, level }]));
    } else if (mark) {
      cell.replaceChildren(cell.ownerDocument.createTextNode(altitude));
    } else {
      setText(cell, altitude);
    }
  }

  // An aircraft's type and FAA equipment suffix as filed, "B738/L", without what wasn't (vzdv-work#122): "B738", "/L"
  // or a dash.
  function aircraftText({ aircraft_type: type, equipment_suffix: suffix }) {
    return `${type}${suffix && `/${suffix}`}` || "—";
  }

  // A flight plan: callsign, aircraft, departure with its EOBT ("1530Z"), arrival, filed altitude and route, "—" where
  // one is empty. An airport's panel on the overview has no place for the aircraft.
  function updatePlanRow(row, data) {
    const aircraft = field(row, "aircraft");
    if (aircraft) setText(aircraft, aircraftText(data.details));
    for (const key of ["callsign", "departure", "eobt", "arrival"]) setText(field(row, key), data[key] || "—");
    updateAltitude(field(row, "altitude"), data, true);
    updateRoute(field(row, "route"), data);
  }

  // A plan's side, on both pages (vzdv-work#70, #85): the callsign takes its colour, the counts'
  // ids-fp-dep or ids-fp-arr (one that departs and arrives is departing), and says the side in its
  // title and, hidden, to a screen reader; neither side, none of them. A local flight, both ends
  // among the ZDV airports (the server's `local`), is purple instead, ids-fp-local, "Local: departing".
  function markPlanSide(row, departs, arrives, thereAndBack, local) {
    const both = thereAndBack ? "Departing and arriving (there and back)" : "Departing and arriving";
    const plain = departs ? (arrives ? both : "Departing") : arrives ? "Arriving" : "";
    const side = plain && local ? `Local: ${plain.toLowerCase()}` : plain;
    const sideClass = !plain ? "" : local ? " ids-fp-local" : departs ? " ids-fp-dep" : " ids-fp-arr";
    const cell = field(row, "callsign_cell");
    setClass(cell, cell.className.replace(/ ?\bids-fp-(dep|arr|local)\b/g, "") + sideClass);
    setAttribute(cell, "title", side);
    setText(field(row, "side_text"), side && ` ${side.toLowerCase()}`);
  }

  // On an airport's page: whether it departs or arrives there, both for one there and back.
  // `data-dep` and `data-arr` are set when it does, for the Departure and Arrival switches.
  function updateAirportPlanRow(row, data) {
    updatePlanRow(row, data);
    markPlanSide(row, data.departs, data.arrives, true, data.local);
    row.dataset.dep = data.departs ? "true" : "";
    row.dataset.arr = data.arrives ? "true" : "";
  }

  // In the overview's list: the IDS identifiers of the airports it departs and arrives at
  // (empty for one that isn't an IDS airport), for the table's filters, the switches and its side,
  // and whether it is local, for its colour.
  function updateListedPlanRow(row, data) {
    updatePlanRow(row, data);
    row.dataset.dep = data.dep_airport ?? "";
    row.dataset.arr = data.arr_airport ?? "";
    row.dataset.local = data.local ? "true" : "";
  }

  function updateDetailSummary(page, detail) {
    const element = (id) => page.querySelector(`#ids-${id}`);
    for (const side of ["dep", "arr"]) {
      setText(element(`${side}-name`), detail[`${side}_name`] || "—");
      setText(element(`${side}-rwys`), detail[`${side}_rwys`] || "—");
      updateSourceBadge(element(`${side}-source`), detail[`${side}_source`], detail.match_icao);
    }
    setHidden(element("suggestion"), !detail.suggestion);
    setText(element("suggested-flow"), detail.suggestion ? `Suggested: ${detail.suggestion}` : "");
    setClass(element("suggested-flow"), detail.suggestion_differs ? "badge text-wrap text-start text-bg-warning" : "badge text-wrap text-start text-bg-info");
    updateArrVariant(page, detail.arr_variant);
    setOptionalText(element("issue"), detail.issue);
    updateFlightPlans(page, detail);
    updateWeather(page, detail);
  }

  // An airport's flight plan counts on its page.
  function updateFlightPlans(page, detail) {
    const element = (id) => page.querySelector(`#ids-fp-${id}`);
    for (const key of ["departures", "arrivals", "total"]) updateCount(element(key), detail[key]);
    setHidden(element("unknown"), detail.total !== null);
    showPlansKnown(page, detail.plans);
  }

  // The list of the flight plans is unknown (null) while the VATSIM data feed can't be read,
  // like the counts: it says so instead of saying there are none.
  function showPlansKnown(page, plans) {
    const list = page.querySelector("#ids-plans");
    if (list) list.dataset.known = String(Array.isArray(plans));
    const unknown = page.querySelector("#ids-plans-unknown");
    if (!unknown) return;
    setHidden(unknown, Array.isArray(plans));
    if (!Array.isArray(plans)) setHidden(page.querySelector("#ids-plans-empty"), true);
    filterPlans(page);
  }

  function updateWeather(page, detail) {
    const element = (id) => page.querySelector(`#ids-${id}`);
    updateConditions(element("conditions"), detail.conditions);
    setText(element("weather"), [detail.wind, detail.altimeter].filter(Boolean).join(" · ") || "No METAR");
    updateMetar(element("metar"), detail.metar_parts, "");
    setHidden(element("metar"), !detail.metar_parts.length);
  }

  // The page of an airport without a procedure: the runway the wind favors, and the weather.
  function updateEstimate(page, estimate) {
    const element = (id) => page.querySelector(`#ids-${id}`);
    const runway = estimate.runway;
    setHidden(element("est"), !runway);
    setText(element("est-rwy"), runway?.runway);
    setText(element("est-wind"), runway?.wind);
    setText(element("est-basis"), runway?.basis);
    // a light wind has no reason: the line shows the wind alone
    setHidden(element("est-reason"), !runway?.basis);
    setHidden(element("est-end"), !runway?.along);
    setText(element("est-along"), runway?.along);
    setText(element("est-crosswind"), runway?.crosswind);
    setText(element("est-heading"), runway?.heading);
    setText(element("est-source"), runway?.heading_source);
    setOptionalText(element("est-none"), runway ? "" : estimate.estimate_note);
    updateFlightPlans(page, estimate);
    updateWeather(page, estimate);
  }

  const isString = (value) => typeof value === "string";
  const nullableString = (value) => value === null || isString(value);
  const stringArray = (value) => Array.isArray(value) && value.every(isString);
  const metarParts = (value) => Array.isArray(value) &&
    value.every((part) => !!part && isString(part.text) && nullableString(part.conditions));
  const nullableCount = (value) => value === null || (Number.isInteger(value) && value >= 0);
  const COUNT_FIELDS = ["departures", "arrivals", "total"];

  // The rest of a flight plan, for its card (vzdv-work#71); "" where the plan has no value.
  const PLAN_DETAIL_FIELDS = ["flight_rules", "aircraft_type", "equipment_suffix", "equipment_codes", "alternate",
    "cruise_tas", "departure_time", "enroute_time", "fuel_time", "remarks", "beacon_code"];
  const PLAN_DETAILS = { strings: PLAN_DETAIL_FIELDS };

  const FLOW_FIELDS = ["dep_name", "arr_name", "arr_variant", "dep_source", "arr_source", "match_icao", "suggestion",
    "conditions", "wind", "altimeter", "raw_metar", "issue"];
  const SHAPES = {
    airport: {
      strings: ["icao", "dep_rwys", "arr_rwys", "atis_info"],
      nullable: [...FLOW_FIELDS, "estimate_note"],
      booleans: ["is_split", "towered", "has_traffic"],
      metar: ["metar_parts"],
      counts: COUNT_FIELDS,
    },
    estimate: {
      strings: ["icao", "name", "location", "estimate_note"],
      nullable: ["conditions", "wind", "altimeter", "raw_metar"],
      booleans: ["towered", "has_traffic"],
      metar: ["metar_parts"],
      counts: COUNT_FIELDS,
    },
    runway: { strings: ["runway", "wind"], nullable: ["basis", "along", "crosswind", "heading", "heading_source"] },
    detail: {
      strings: ["icao", "dep_rwys", "arr_rwys"], nullable: FLOW_FIELDS, booleans: ["is_split", "suggestion_differs"],
      metar: ["metar_parts"], counts: COUNT_FIELDS,
    },
    dep: { strings: ["corridor", "direction", "rwy"], arrays: ["gates"] },
    arr: { strings: ["key", "gate", "rwy"], arrays: ["stars"] },
    atis: { strings: ["atis_type", "label", "letter", "preset", "received", "age", "airport_conditions", "notams", "text_atis"] },
    ntml: { strings: ["last_message", "read_as_notes"] },
    ntmlLeg: { strings: ["key", "status", "status_label", "destination", "fixes", "restriction", "window", "pair", "raw"] },
    ntmlConfig: { strings: ["key", "airport", "text", "time", "raw"], booleans: ["stale"] },
    ntmlNote: { strings: ["key", "time", "text", "raw"] },
    warnings: { strings: ["state"], nullable: ["message"] },
    warning: { strings: ["key", "title", "altitude", "until", "raw_text", "zdv"] },
    gates: { strings: ["icao"], nullable: ["dep_name", "arr_name", "arr_variant"] },
    plan: {
      strings: ["key", "callsign", "departure", "eobt", "route", "arrival", "altitude"], booleans: ["departs", "arrives", "local", "prefile"],
      objects: { details: PLAN_DETAILS },
    },
    listedPlan: {
      strings: ["key", "callsign", "departure", "eobt", "route", "arrival", "altitude"], nullable: ["dep_airport", "arr_airport"],
      booleans: ["local", "prefile"], objects: { details: PLAN_DETAILS },
    },
  };

  function matchesShape(value, shape) {
    return !!value && typeof value === "object" &&
      (shape.strings || []).every((key) => isString(value[key])) &&
      (shape.nullable || []).every((key) => nullableString(value[key])) &&
      (shape.booleans || []).every((key) => typeof value[key] === "boolean") &&
      (shape.arrays || []).every((key) => stringArray(value[key])) &&
      (shape.metar || []).every((key) => metarParts(value[key])) &&
      (shape.counts || []).every((key) => nullableCount(value[key])) &&
      Object.entries(shape.objects || {}).every(([key, inner]) => matchesShape(value[key], inner));
  }

  // What the route check says of a flight plan, its lists there where the server left them out as empty; null without
  // one, or for one that can't be read: that plan is shown as if it was not checked, and the others as they are.
  const CHECK_LISTS = {
    route: { strings: ["text"] }, findings: { strings: ["level", "wants"] }, sources: { strings: ["cite", "name"] },
  };
  const SUGGESTION = { strings: ["route"], booleans: ["revision_known"] };
  const SUGGESTED_PART = { strings: ["text"], booleans: ["changed"] };
  const isListOf = (value, shape) => Array.isArray(value) && value.every((item) => matchesShape(item, shape));
  function readableCheck(value) {
    if (!value || !Object.hasOwn(CHECK_LEVELS, value.level)) return null;
    const check = { checked: 0, route: [], findings: [], sources: [], suggestion: null, wrong_altitude: null, ...value };
    const { suggestion, wrong_altitude: wrong } = check;
    const isBroken = ({ level }) => Object.hasOwn(CHECK_LEVELS, level) && CHECK_LEVELS[level];
    const isReadable = Object.entries(CHECK_LISTS).every(([name, shape]) => isListOf(check[name], shape)) &&
      check.findings.every(isBroken) &&
      (wrong === null || (matchesShape(wrong, { strings: ["level"], arrays: ["instead"] }) && isBroken(wrong))) &&
      (suggestion === null || (matchesShape(suggestion, SUGGESTION) && isListOf(suggestion.parts, SUGGESTED_PART)));
    return isReadable ? check : null;
  }

  // The flight plans of a page's data, each with its `check` from the data's `checks`, by the plan's key.
  function withChecks(plans, checks) {
    if (!Array.isArray(plans)) return plans;
    const checkOf = (key) => (checks && Object.hasOwn(checks, key) ? readableCheck(checks[key]) : null);
    return plans.map((plan) => ({ ...plan, check: checkOf(plan?.key) }));
  }

  // A split airport's corridor and gate tables: the same sections on its page (from `detail`) and,
  // for KDEN, on the overview (from `kden_gates`; no rows while it's null).
  const gateSections = (gates) => [
    { name: "dep", rows: (data) => gates(data).dep_rows, key: "corridor", shape: SHAPES.dep, update: updateDepartureRow },
    // one row per gate and runway; not sortable, so its rows follow the data's order
    { name: "arr", rows: (data) => gates(data).arr_rows, key: "key", shape: SHAPES.arr, update: updateArrivalRow, ordered: true },
  ];
  const NO_GATES = { dep_rows: [], arr_rows: [] };

  // The table of an airport's flight plans on its page, in the data's order (by EOBT).
  function airportPlans(key) {
    return { name: "plans", rows: (data) => withChecks(data[key].plans ?? [], data.checks), key: "key", shape: SHAPES.plan, update: updateAirportPlanRow, ordered: true };
  }

  // Keyed, reconciled lists on each page. Elements are found by id:
  // `#ids-{name}-rows`, `-template`, and optionally `-table`, `-empty`, and `-section`
  // (the list with its heading, hidden while there are no rows).
  const SECTIONS = {
    overview: [
      { name: "airports", rows: (data) => data.rows, key: "icao", shape: SHAPES.airport, update: updateOverviewRow },
      // the NTML panel, when the feed is on
      { name: "ntml-legs", rows: (data) => data.ntml?.legs ?? [], key: "key", shape: SHAPES.ntmlLeg, update: updateNtmlLeg },
      { name: "ntml-configs", rows: (data) => data.ntml?.configs ?? [], key: "key", shape: SHAPES.ntmlConfig, update: updateNtmlConfig },
      { name: "ntml-notes", rows: (data) => data.ntml?.notes ?? [], key: "key", shape: SHAPES.ntmlNote, update: updateNtmlNote },
      ...gateSections((data) => data.kden_gates ?? NO_GATES),
      // every flight plan once, in the data's order (by EOBT); the table's filters choose which are shown
      { name: "plans", rows: (data) => withChecks(data.plans ?? [], data.checks), key: "key", shape: SHAPES.listedPlan, update: updateListedPlanRow, ordered: true },
    ],
    airport: [
      ...gateSections((data) => data.detail),
      { name: "atis", rows: (data) => data.detail.atis, key: "atis_type", shape: SHAPES.atis, update: updateAtisRow },
      airportPlans("detail"),
    ],
    estimate: [airportPlans("estimate")],
  };

  // Rows are matched by key and updated in place; new rows go last, so a table the
  // user has sorted keeps its order. With `ordered`, rows are in the data's order:
  // only those out of it are moved, as a moved row loses the keyboard's focus.
  function reconcileRows(body, rows, key, createRow, updateRow, ordered = false) {
    const existing = new Map(Array.from(body.children, (row) => [row.dataset.key, row]));
    for (const data of rows) {
      const id = data[key];
      let row = existing.get(id);
      if (row) {
        existing.delete(id);
        updateRow(row, data);
      } else {
        row = createRow();
        row.dataset.key = id;
        updateRow(row, data);
        body.appendChild(row);
      }
    }
    for (const row of existing.values()) row.remove();
    if (ordered && rows.some((data, index) => body.children[index]?.dataset.key !== data[key])) {
      const byKey = new Map(Array.from(body.children, (row) => [row.dataset.key, row]));
      rows.forEach((data, index) => {
        const row = byKey.get(data[key]);
        if (body.children[index] !== row) body.insertBefore(row, body.children[index]);
      });
    }
  }

  // ---- airport widgets on the overview (vzdv-work#106; the decision record's Decision 4, option A) ----
  // A widget (`[data-widget]`, made by static/ids_layout.js from the page's #ids-widget-template) shows an airport's
  // details from the poll's `airports`, which the page asks for with `?airports=` in its `data-url` (static/ids_layout.js
  // sets it), and the airport's flight plans from the poll's own `plans`, less those hidden in the list. Its lists
  // are `[data-rows]`, their rows' templates `[data-row]`. A widget whose data cannot be read says so, and the page and
  // the other widgets go on.
  const WIDGET_SECTIONS = [
    { name: "dep", rows: (detail) => detail.dep_rows, key: "corridor", shape: SHAPES.dep, update: updateDepartureRow },
    { name: "arr", rows: (detail) => detail.arr_rows, key: "key", shape: SHAPES.arr, update: updateArrivalRow, ordered: true },
    { name: "atis", rows: (detail) => detail.atis, key: "atis_type", shape: SHAPES.atis, update: updateAtisRow },
  ];
  const WIDGET_STATES = {
    loading: (icao) => `Loading ${icao}…`,
    nodata: (icao) => `No data for ${icao} right now. It is asked for again with the next update.`,
    gone: (icao) => `${icao} is no longer on the IDS list. Remove this panel in Arrange.`,
  };
  const FEED_UNKNOWN = "Unknown: the VATSIM data feed can't be read right now.";

  // The element under `root` whose attribute `name` is `value`.
  const withAttribute = (root, name, value) => root.querySelectorAll(`[${name}="${value}"]`)[0] ?? null;

  // The airports a poll's address asks details for: `?airports=KASE,KEGE`.
  function askedAirports(url) {
    const query = String(url ?? "").split("?")[1] ?? "";
    for (const part of query.split("&")) {
      const [name, value = ""] = part.split("=");
      if (name === "airports") return decodeURIComponent(value).split(",").filter(Boolean);
    }
    return [];
  }

  // Whether an airport's details can be shown: an airport page's detail, of this airport, with lists of rows.
  function readableWidget(detail, icao) {
    if (!matchesShape(detail, SHAPES.detail) || detail.icao !== icao) return false;
    return WIDGET_SECTIONS.every((section) => {
      const rows = section.rows(detail);
      const keys = new Set();
      return Array.isArray(rows) && rows.every((row) => {
        const fine = matchesShape(row, section.shape) && !!row[section.key] && !keys.has(row[section.key]);
        keys.add(row[section.key]);
        return fine;
      });
    });
  }

  // A widget's line instead of its details: just added (`loading`), its data could not be read (`nodata`), its
  // airport is no longer on the IDS list (`gone`).
  function showWidgetState(widget, state) {
    widget.dataset.state = state;
    const line = field(widget, "state");
    setText(line, WIDGET_STATES[state](widget.dataset.widget));
    setClass(line, state === "loading" ? "text-muted small mb-0" : "small mb-0");
    setHidden(line, false);
    setHidden(field(widget, "body"), true);
  }

  // A widget's details, updated in place.
  function updateWidget(widget, detail, plans) {
    widget.dataset.state = "shown";
    setHidden(field(widget, "state"), true);
    setHidden(field(widget, "body"), false);
    updateConditions(field(widget, "conditions"), detail.conditions);
    setText(field(widget, "wind"), detail.wind);
    setText(field(widget, "altimeter"), detail.altimeter);
    for (const key of ["departures", "arrivals"]) updateCount(field(widget, key), detail[key]);
    for (const side of ["dep", "arr"]) {
      setText(field(widget, `${side}_rwys`), detail[`${side}_rwys`] || "—");
      updateSourceBadge(field(widget, `${side}_source`), detail[`${side}_source`], detail.match_icao);
      setText(field(widget, `${side}_name`), detail[`${side}_name`] || "—");
    }
    setOptionalText(field(widget, "issue"), detail.issue);
    setHidden(field(widget, "suggestion"), !detail.suggestion);
    setText(field(widget, "suggested_flow"), detail.suggestion ? `Suggested: ${detail.suggestion}` : "");
    setClass(field(widget, "suggested_flow"), detail.suggestion_differs ? "badge text-wrap text-start text-bg-warning" : "badge text-wrap text-start text-bg-info");
    const metar = field(widget, "metar");
    updateMetar(metar, detail.metar_parts, "No METAR");
    setClass(metar, detail.metar_parts.length ? "font-monospace small mb-2" : "text-muted small mb-2");
    // a split airport's corridor and gate tables, as on its page (the template has them when the list has one)
    const gates = field(widget, "gates");
    for (const section of WIDGET_SECTIONS) {
      const rows = withAttribute(widget, "data-rows", section.name);
      if (!rows) continue;
      const template = withAttribute(widget, "data-row", section.name);
      reconcileRows(rows, section.rows(detail), section.key, () => template.content.firstElementChild.cloneNode(true),
        section.update, section.ordered);
    }
    if (gates) {
      setHidden(gates, !detail.is_split);
      setHidden(field(widget, "dep_table"), detail.dep_rows.length === 0);
      setHidden(field(widget, "arr_part"), detail.arr_rows.length === 0);
      setOptionalText(field(widget, "arr_variant"), detail.arr_variant && `Half for this weather: ${detail.arr_variant}`);
    }
    setHidden(field(widget, "atis_empty"), detail.atis.length > 0);
    updateWidgetPlans(widget, plans);
  }

  // A widget's flight plans: the poll's plans that depart or arrive at its airport, in their order (by EOBT), the
  // callsign in its side's colour there; none known while the VATSIM data feed can't be read.
  function updateWidgetPlans(widget, plans) {
    const icao = widget.dataset.widget;
    const known = Array.isArray(plans);
    widget.dataset.plansKnown = String(known);
    const own = known ? plans.filter((plan) => plan.dep_airport === icao || plan.arr_airport === icao) : [];
    const template = withAttribute(widget, "data-row", "plans");
    reconcileRows(withAttribute(widget, "data-rows", "plans"), own, "key", () => template.content.firstElementChild.cloneNode(true),
      (row, plan) => {
        updatePlanRow(row, plan);
        markPlanSide(row, plan.dep_airport === icao, plan.arr_airport === icao, true, plan.local);
      }, true);
  }

  // The plans hidden in the list (vzdv-work#56) are left out of the widgets too; a widget that lists none says why.
  function filterWidgetPlans(page) {
    const widgets = page.querySelectorAll("[data-widget]");
    if (!widgets.length) return;
    const hiding = hidingStates.get(page);
    const marks = hiding ? readHiddenPlans(hiding) : new Map();
    for (const widget of widgets) {
      if (widget.dataset.state !== "shown") continue;
      const icao = widget.dataset.widget;
      const rows = withAttribute(widget, "data-rows", "plans").children;
      let shown = 0;
      for (const row of rows) {
        const hidden = marks.has(planKey(row));
        setHidden(row, hidden);
        if (!hidden) shown++;
      }
      const known = widget.dataset.plansKnown === "true";
      const why = !known ? FEED_UNKNOWN : rows.length ? `The flight plans for ${icao} are hidden in the list.` : `No flight plans for ${icao}.`;
      setOptionalText(field(widget, "plans_empty"), shown ? "" : why);
    }
  }

  // Each widget from a poll's answer to the address that asked for `asked`: its details, or that they cannot be read.
  // A widget added after that question was asked waits for the next answer; one whose airport left the list says so.
  function updateWidgets(page, data, asked) {
    const airports = data.airports !== null && typeof data.airports === "object" ? data.airports : {};
    for (const widget of page.querySelectorAll("[data-widget]")) {
      const icao = widget.dataset.widget;
      if (widget.dataset.gone === "true") {
        showWidgetState(widget, "gone");
        continue;
      }
      if (!asked.includes(icao)) continue;
      const detail = Object.hasOwn(airports, icao) ? airports[icao] : null;
      if (readableWidget(detail, icao)) updateWidget(widget, detail, withChecks(data.plans, data.checks));
      else showWidgetState(widget, "nodata");
    }
    filterWidgetPlans(page);
  }

  // A poll that failed: a widget still waiting for its first data says it has none; the others keep theirs, as the
  // rest of the page does, under the page's warning.
  function failWidgets(page, asked) {
    for (const widget of page.querySelectorAll("[data-widget]")) {
      if (widget.dataset.state === "loading" && asked.includes(widget.dataset.widget)) showWidgetState(widget, "nodata");
    }
  }

  // ---- weather warnings on the overview (vzdv-work#108) ----

  // The panel's words, order and state are the server's; the page adds the "new" mark: a warning this browser
  // has not shown before has it for NEW_WARNING_MS. The browser keeps, for each controller, when it first showed
  // each warning, {key: time}: identifiers only. A key is forgotten once its warning is no longer listed and was
  // first shown more than WARNING_KEPT_MS ago, so a short gap in the source marks nothing twice.
  const WARNINGS_STORAGE_KEY = "vzdv.ids.warnings";
  const NEW_WARNING_MS = 10 * 60 * 1000;
  const WARNING_KEPT_MS = 24 * 60 * 60 * 1000;
  const WARNING_STATES = ["ok", "stale", "unavailable"];
  const NO_WARNINGS = Object.freeze({ state: "unavailable", message: "Weather warnings unavailable", warnings: [] });
  const warningMarks = new WeakMap();

  // The list a refresh carries, or, when it is missing or damaged, that there is none: only this panel then says so,
  // and the rest of the page is updated.
  function readableWarnings(value) {
    if (!matchesShape(value, SHAPES.warnings) || !WARNING_STATES.includes(value.state) || !Array.isArray(value.warnings)) return NO_WARNINGS;
    const rows = value.warnings;
    const keys = new Set(rows.map((row) => row?.key));
    return keys.size === rows.length && rows.every((row) => matchesShape(row, SHAPES.warning) && row.key) ? value : NO_WARNINGS;
  }

  function updateWarnings(page, value) {
    const panel = page.querySelector("#ids-warnings");
    if (!panel) return;
    const { state, message, warnings } = readableWarnings(value);
    const line = page.querySelector("#ids-warnings-message");
    setOptionalText(line, message);
    setClass(line, state === "ok" ? "text-muted" : "text-warning");
    const template = page.querySelector("#ids-warnings-template");
    reconcileRows(page.querySelector("#ids-warnings-rows"), warnings, "key",
      () => template.content.firstElementChild.cloneNode(true), updateWarningRow, true);
    panel.dataset.state = state;
    markNewWarnings(page);
  }

  // Which of the warnings listed (`keys`) are new at `now`, and what to keep: `kept` is {key: when first shown}, or
  // null when this browser never showed a list. Then none is new: they are kept as shown before.
  function newWarnings(kept, keys, now) {
    const marks = {};
    for (const [key, at] of Object.entries(kept ?? {})) {
      if (keys.includes(key) || now - at <= WARNING_KEPT_MS) marks[key] = at;
    }
    for (const key of keys) {
      if (!Object.hasOwn(marks, key)) marks[key] = kept ? now : now - NEW_WARNING_MS;
    }
    const fresh = keys.filter((key) => marks[key] <= now && now - marks[key] < NEW_WARNING_MS);
    return { marks, fresh };
  }

  function warningsStorageKey(page) {
    const user = page.querySelector("#ids-warnings")?.getAttribute("data-user");
    return user ? `${WARNINGS_STORAGE_KEY}.${user}` : WARNINGS_STORAGE_KEY;
  }

  // The marks kept, read each time, so two pages open in this browser agree; null when there are none (or none that
  // can be read: a first visit). Without storage, or once it refused a write, they are kept in the page only.
  function readWarningMarks(state) {
    if (!state.storage) return state.memory;
    try {
      const saved = JSON.parse(state.storage.getItem(state.key));
      if (saved === null || typeof saved !== "object" || Array.isArray(saved)) return null;
      return Object.fromEntries(Object.entries(saved).filter(([key, at]) => key && Number.isFinite(at)));
    } catch {
      return null;
    }
  }

  function writeWarningMarks(state, marks) {
    state.memory = marks;
    if (!state.storage) return;
    try {
      const text = JSON.stringify(marks);
      if (state.storage.getItem(state.key) !== text) state.storage.setItem(state.key, text);
    } catch {
      // not kept across a reload, but still applied
      state.storage = null;
    }
  }

  // Mark the listed rows that are new, and look again when the first of the marks ends. An unavailable list is not
  // one this browser was shown: it changes nothing kept.
  function markNewWarnings(page) {
    const state = warningMarks.get(page);
    if (!state || page.querySelector("#ids-warnings").dataset.state === "unavailable") return;
    const rows = Array.from(page.querySelector("#ids-warnings-rows").children);
    const now = state.now();
    const { marks, fresh } = newWarnings(readWarningMarks(state), rows.map((row) => row.dataset.key), now);
    writeWarningMarks(state, marks);
    for (const row of rows) setHidden(field(row, "new"), !fresh.includes(row.dataset.key));
    if (state.timer !== null) state.environment.clearTimeout(state.timer);
    state.timer = fresh.length === 0 ? null
      : state.environment.setTimeout(() => markNewWarnings(page), Math.min(...fresh.map((key) => marks[key])) + NEW_WARNING_MS - now);
  }

  function setUpWarnings(page, storage, { now = () => Date.now(), environment = globalThis } = {}) {
    if (!page.querySelector("#ids-warnings")) return;
    warningMarks.set(page, { storage, key: warningsStorageKey(page), memory: null, now, environment, timer: null });
    // the list the page came with
    markNewWarnings(page);
  }

  function validateSnapshot(data, mode) {
    if (!data || !isString(data.updated_at) || !Number.isFinite(Date.parse(data.updated_at)) ||
        !nullableString(data.warning) || !Object.hasOwn(SECTIONS, mode)) {
      throw new Error("Invalid IDS snapshot");
    }
    if (mode === "airport" && !matchesShape(data.detail, SHAPES.detail)) {
      throw new Error("Invalid IDS detail");
    }
    if (mode === "estimate" && !(matchesShape(data.estimate, SHAPES.estimate) &&
        (data.estimate.runway === null || matchesShape(data.estimate.runway, SHAPES.runway)))) {
      throw new Error("Invalid IDS estimate");
    }
    if (mode === "overview" && data.ntml != null && !matchesShape(data.ntml, SHAPES.ntml)) {
      throw new Error("Invalid NTML panel");
    }
    // null when KDEN has no procedure
    if (mode === "overview" && data.kden_gates != null && !matchesShape(data.kden_gates, SHAPES.gates)) {
      throw new Error("Invalid KDEN gates");
    }
    for (const section of SECTIONS[mode]) {
      const rows = section.rows(data);
      if (!Array.isArray(rows)) throw new Error("Invalid IDS rows");
      const keys = new Set();
      for (const row of rows) {
        if (!matchesShape(row, section.shape) || !row[section.key] || keys.has(row[section.key])) {
          throw new Error("Invalid IDS row");
        }
        keys.add(row[section.key]);
      }
    }
  }

  // `asked`: the airports the poll's address asked details for (vzdv-work#106); by default those it carries.
  function applySnapshot(page, data, { asked = null } = {}) {
    const mode = page.dataset.mode;
    validateSnapshot(data, mode);
    for (const section of SECTIONS[mode]) {
      const body = page.querySelector(`#ids-${section.name}-rows`);
      if (!body) continue;
      const rows = section.rows(data);
      const template = page.querySelector(`#ids-${section.name}-template`);
      reconcileRows(body, rows, section.key,
        () => template.content.firstElementChild.cloneNode(true), section.update, section.ordered);
      const table = page.querySelector(`#ids-${section.name}-table`);
      if (table) setHidden(table, rows.length === 0);
      const empty = page.querySelector(`#ids-${section.name}-empty`);
      if (empty) setHidden(empty, rows.length !== 0);
      const wrapper = page.querySelector(`#ids-${section.name}-section`);
      if (wrapper) setHidden(wrapper, rows.length === 0);
    }
    if (mode === "airport") updateDetailSummary(page, data.detail);
    if (mode === "estimate") updateEstimate(page, data.estimate);
    if (mode === "overview") {
      const plans = page.querySelector("#ids-plans");
      if (plans) plans.dataset.known = String(Array.isArray(data.plans));
      sortAirports(page);
      applyFilters(page);
      applyColumns(page);
      updateGatePanel(page, data.kden_gates);
      if (data.ntml) {
        const last = page.querySelector("#ids-ntml-last");
        if (last) setText(last, data.ntml.last_message);
        const notes = page.querySelector("#ids-ntml-read-as-notes");
        if (notes) setText(notes, data.ntml.read_as_notes);
      }
      updateWarnings(page, data.weather_warnings);
      const carried = data.airports !== null && typeof data.airports === "object" ? Object.keys(data.airports) : [];
      updateWidgets(page, data, asked ?? carried);
    }
    const card = planCards.get(page);
    if (card) {
      keepCardPlans(card, PLAN_LISTS[mode](data), data.checks);
      if (card.dialog.open) fillPlanCard(card);
      card.tip?.refresh();
    }
    const timestamp = page.querySelector("#ids-updated");
    setText(timestamp, zulu(data.updated_at));
    setAttribute(timestamp, "datetime", data.updated_at);
  }

  // The overview's sort: a column heading sorts the table by it, and a second
  // click reverses it. It starts as the template says (Total, highest first)
  // and is kept through every refresh, not across a reload. Empty cells and
  // unknown counts go last, and ties go by airport code. The airports in
  // ALWAYS_LISTED are pinned to the top, in its order, whatever the sort.
  const cellText = (row, name) => {
    const text = (field(row, name)?.textContent ?? "").trim();
    return text === "" || text === "—" ? null : text;
  };
  const cellCount = (row, name) => {
    const value = Number.parseInt(field(row, name)?.textContent ?? "", 10);
    return Number.isNaN(value) ? null : value;
  };
  const textColumn = (name) => ({ value: (row) => cellText(row, name) });
  const countColumn = (name) => ({ numeric: true, value: (row) => cellCount(row, name) });
  const SORT_COLUMNS = {
    icao: { value: (row) => row.dataset.key || null },
    departures: countColumn("departures"),
    arrivals: countColumn("arrivals"),
    total: countColumn("total"),
    dep_rwys: textColumn("dep_rwys"),
    arr_rwys: textColumn("arr_rwys"),
    // a split flow's DEP and ARR, or a combined flow's name or estimate note
    flow: { value: (row) => cellText(row, "split") ?? cellText(row, "flow_name") },
    atis_info: textColumn("atis_info"),
    conditions: textColumn("conditions"),
    wind: textColumn("wind"),
    altimeter: textColumn("altimeter"),
    raw_metar: textColumn("raw_metar"),
  };

  function compareSorted(a, b, numeric, direction) {
    if (a.value === null || b.value === null) {
      if (a.value !== b.value) return a.value === null ? 1 : -1;
    } else {
      const order = numeric ? a.value - b.value : a.value.localeCompare(b.value, "en", { numeric: true });
      if (order !== 0) return direction * order;
    }
    return a.key < b.key ? -1 : a.key > b.key ? 1 : 0;
  }

  // Put the rows in the table's chosen order, the pinned airports first, moving
  // only the rows from the first one out of place: a pinned row already at the
  // top is never moved.
  function sortAirports(page) {
    const table = page.querySelector("#ids-airports-table");
    const body = page.querySelector("#ids-airports-rows");
    if (!body) return;
    const key = table?.dataset.sortKey;
    // a table without a sort keeps the order it has, but for the pinned airports
    const column = Object.hasOwn(SORT_COLUMNS, key) ? SORT_COLUMNS[key] : null;
    const direction = table?.dataset.sortDir === "asc" ? 1 : -1;
    const rows = Array.from(body.children);
    const sorted = !column ? rows : rows
      .map((row) => ({ row, key: row.dataset.key ?? "", value: column.value(row) }))
      .sort((a, b) => compareSorted(a, b, column.numeric, direction))
      .map((entry) => entry.row);
    const pinned = ALWAYS_LISTED.flatMap((icao) => sorted.filter((row) => row.dataset.key === icao));
    const order = [...pinned, ...sorted.filter((row) => !pinned.includes(row))];
    const first = order.findIndex((row, index) => row !== rows[index]);
    if (first !== -1) {
      for (const row of order.slice(first)) body.appendChild(row);
    }
    if (!column) return;
    for (const name of Object.keys(SORT_COLUMNS)) {
      const state = name !== key ? "none" : direction === 1 ? "ascending" : "descending";
      const heading = page.querySelector(`#ids-sort-${name}`);
      if (heading) setAttribute(heading, "aria-sort", state);
      // the counts' buttons under "Airport" on narrower screens
      const compact = page.querySelector(`#ids-sort-${name}-compact`);
      if (compact) setAttribute(compact, "data-sorted", state);
    }
  }

  // A click on a column heading: sort by it, or reverse the sort it already gives.
  function chooseSort(page, key) {
    const table = page.querySelector("#ids-airports-table");
    if (!table || !Object.hasOwn(SORT_COLUMNS, key)) return;
    if (table.dataset.sortKey === key) {
      table.dataset.sortDir = table.dataset.sortDir === "asc" ? "desc" : "asc";
    } else {
      table.dataset.sortKey = key;
      // counts start with the most, text from A
      table.dataset.sortDir = SORT_COLUMNS[key].numeric ? "desc" : "asc";
    }
    sortAirports(page);
  }

  function setUpSort(page) {
    const head = page.querySelector("#ids-airports-head");
    if (!head) return;
    head.addEventListener("click", (event) => {
      const button = event.target.closest?.("[data-sort]");
      if (button) chooseSort(page, button.dataset.sort);
    });
    sortAirports(page);
  }

  // The list's filter: a switch for airports with flight plans and a set of
  // airports, combined. The choice is kept in this browser only; until one is
  // saved, the switch starts on, listing only airports with flight plans and
  // those in ALWAYS_LISTED.
  const FILTER_STORAGE_KEY = "vzdv.ids.filter";
  const DEFAULT_FILTER = { traffic: true, set: "all" };

  function filterControls(page) {
    const filters = page.querySelector("#ids-filters");
    const traffic = page.querySelector("#ids-filter-traffic");
    const set = page.querySelector("#ids-filter-set");
    if (!filters || !traffic || !set) return null;
    let presets = {};
    try {
      presets = JSON.parse(filters.dataset.presets || "{}") || {};
    } catch {
      presets = {};
    }
    return { traffic, set, presets };
  }

  // Airports listed even while the flight-plan switch hides those without one,
  // and pinned to the top of the table in this order, whatever the sort
  // (vzdv-work#51); the set of airports still applies to them. Adding an
  // airport is a one-line change here.
  const ALWAYS_LISTED = ["KDEN"];

  function rowShown(row, filter, presets) {
    if (filter.traffic && row.dataset.traffic !== "true" && !ALWAYS_LISTED.includes(row.dataset.key)) return false;
    if (filter.set === "towered") return row.dataset.towered === "true";
    if (Object.hasOwn(presets, filter.set)) return presets[filter.set].includes(row.dataset.key);
    return true;
  }

  // Hide the rows the filter leaves out, or say that it leaves out every one.
  function applyFilters(page) {
    const controls = filterControls(page);
    const body = page.querySelector("#ids-airports-rows");
    if (!controls || !body) return filterPlans(page);
    const filter = { traffic: controls.traffic.checked, set: controls.set.value };
    let shown = 0;
    for (const row of body.children) {
      const show = rowShown(row, filter, controls.presets);
      setHidden(row, !show);
      if (show) shown++;
    }
    setHidden(page.querySelector("#ids-airports-table"), shown === 0);
    setHidden(page.querySelector("#ids-filter-empty"), body.children.length === 0 || shown > 0);
    filterPlans(page);
  }

  // The flight plan lists' Departure and Arrival switches (vzdv-work#50): a plan is listed when
  // its side at an airport shown matches a switch that is on, so one from an airport back to it
  // by either. The choice is kept in this browser for both lists; until one is saved, only
  // departures. A page without the switches lists both sides.
  const SIDES_STORAGE_KEY = "vzdv.ids.planSides";
  const DEFAULT_SIDES = { dep: true, arr: false };

  function sideControls(page) {
    const dep = page.querySelector("#ids-plans-dep");
    const arr = page.querySelector("#ids-plans-arr");
    return dep && arr ? { dep, arr } : null;
  }

  function chosenSides(page) {
    const controls = sideControls(page);
    return controls ? { dep: controls.dep.checked, arr: controls.arr.checked } : { dep: true, arr: true };
  }

  function sidesMessage(sides) {
    if (sides.dep) return "No departing flight plans. Turn on Arrival to see arriving ones.";
    if (sides.arr) return "No arriving flight plans. Turn on Departure to see departing ones.";
    return "Departure and Arrival are both off: turn one on to list flight plans.";
  }

  // The flight plans shown, and their number beside "Show all flight plans". On the overview,
  // those departing or arriving at an airport the table shows after its filters, each once; on
  // an airport's page, its own. On both, only the sides the switches choose, and not the plans
  // hidden with their button unless "Show hidden flight plans" is on. On the overview, each takes
  // its side at the airports shown (vzdv-work#85): one between two of them departs, as one there
  // and back does. The link to the route validation page says how many of those shown are Invalid
  // (vzdv-work#100).
  function filterPlans(page) {
    filterWidgetPlans(page);
    const list = page.querySelector("#ids-plans");
    const body = page.querySelector("#ids-plans-rows");
    if (!list || !body) return;
    const airports = page.querySelector("#ids-airports-rows");
    let listed = null;
    if (airports) {
      listed = new Set();
      for (const row of airports.children) {
        if (!row.hidden) listed.add(row.dataset.key);
      }
    }
    // on an airport's page, `data-dep` and `data-arr` are only set for its own side
    const at = (ident) => !!ident && (!listed || listed.has(ident));
    const sides = chosenSides(page);
    const known = list.dataset.known !== "false";
    const hiding = hidingStates.get(page);
    const marks = hiding ? readHiddenPlans(hiding) : new Map();
    const showHidden = page.querySelector("#ids-plans-hidden");
    const now = hiding?.now();
    let seen = false;
    let shown = 0;
    let invalid = 0;
    let touching = 0;
    // listed by the switches, and of those, hidden
    let onSide = 0;
    let hidden = 0;
    for (const row of body.children) {
      const departs = at(row.dataset.dep);
      const arrives = at(row.dataset.arr);
      if (listed) markPlanSide(row, departs, arrives, row.dataset.dep === row.dataset.arr, row.dataset.local === "true");
      const key = planKey(row);
      const isHidden = marks.has(key);
      // still in the feed: its mark is kept another day (noted once an hour, not on every poll)
      if (isHidden && known && now - marks.get(key) >= HIDDEN_PLAN_SEEN_EVERY) {
        marks.set(key, now);
        seen = true;
      }
      const side = (sides.dep && departs) || (sides.arr && arrives);
      const show = side && (!isHidden || !!showHidden?.checked);
      setHidden(row, !show);
      markPlanRow(row, isHidden);
      if (departs || arrives) touching++;
      if (side) onSide++;
      if (side && isHidden) hidden++;
      if (show) shown++;
      if (show && field(row, "flag")?.getAttribute("data-level") === "invalid") invalid++;
    }
    // only on a change, so pages open side by side don't answer each other's writes forever
    if (hiding && known && (seen || marks.size > MAX_HIDDEN_PLANS ||
        Array.from(marks.values()).some((last) => now - last >= HIDDEN_PLAN_TTL))) {
      writeHiddenPlans(hiding, marks);
    }
    const off = !sides.dep && !sides.arr;
    const set = (id, update) => {
      const element = page.querySelector(`#ids-plans-${id}`);
      if (element) update(element);
    };
    // with none hidden here, the switch is off and can't be turned on
    if (showHidden) {
      if (!hidden && showHidden.checked) showHidden.checked = false;
      if (showHidden.disabled !== !hidden) showHidden.disabled = !hidden;
    }
    set("hidden-count", (count) => setText(count, hidden));
    set("count", (count) => setText(count, known ? shown : "?"));
    set("table", (table) => setHidden(table, !known || shown === 0));
    // none at all, none of the sides chosen, or all of those hidden: each says so in its own words
    set("empty", (empty) => setHidden(empty, !known || off || touching > 0));
    set("none", (none) => {
      setText(none, onSide ? "Every flight plan here is hidden. Turn on Show hidden flight plans to see them." : sidesMessage(sides));
      setHidden(none, !known || shown > 0 || (!off && touching === 0));
    });
    set("unknown", (unknown) => setHidden(unknown, known));
    const invalidCount = page.querySelector("#ids-routes-invalid");
    if (invalidCount) setOptionalText(invalidCount, known && invalid ? `${invalid} Invalid` : "");
  }

  function savedSides(storage) {
    try {
      const saved = JSON.parse(storage.getItem(SIDES_STORAGE_KEY));
      return {
        dep: typeof saved?.dep === "boolean" ? saved.dep : DEFAULT_SIDES.dep,
        arr: typeof saved?.arr === "boolean" ? saved.arr : DEFAULT_SIDES.arr,
      };
    } catch {
      return { ...DEFAULT_SIDES };
    }
  }

  // Restore this browser's choice of sides, apply it, and keep each change.
  function setUpPlanSides(page, storage) {
    const controls = sideControls(page);
    if (!controls) return;
    const saved = savedSides(storage);
    controls.dep.checked = saved.dep;
    controls.arr.checked = saved.arr;
    const changed = () => {
      try {
        storage.setItem(SIDES_STORAGE_KEY, JSON.stringify(chosenSides(page)));
      } catch {
        // not kept, but still applied
      }
      filterPlans(page);
    };
    controls.dep.addEventListener("change", changed);
    controls.arr.addEventListener("change", changed);
    filterPlans(page);
  }

  // Hidden flight plans (vzdv-work#56): a row's button hides its flight plan from both lists in
  // this browser, until it is unhidden; "Show hidden flight plans" lists them again, dimmed, each
  // with Unhide. That switch is not kept: on each load, hidden plans are hidden. A plan is hidden
  // by its callsign, departure and destination, so a new flight plan under the same callsign is
  // not. The marks are saved as { key: when last seen }: a mark is kept while its plan is in the
  // feed, forgotten a day after it was last seen (to the hour), and at most MAX_HIDDEN_PLANS are
  // kept, the most recently seen.
  const HIDDEN_PLANS_STORAGE_KEY = "vzdv.ids.hiddenPlans";
  const HIDDEN_PLAN_TTL = 24 * 60 * 60 * 1000;
  const HIDDEN_PLAN_SEEN_EVERY = 60 * 60 * 1000;
  const MAX_HIDDEN_PLANS = 200;
  const hidingStates = new WeakMap();

  const planKey = (row) => ["callsign", "departure", "arrival"]
    .map((name) => (field(row, name)?.textContent ?? "").trim()).join(" ");

  // The saved marks, read each time, so two pages open in this browser don't undo each other.
  // Without storage, or once it refused a write, they're kept in the page only.
  function readHiddenPlans(state) {
    let saved = state.memory;
    if (state.storage) {
      try {
        saved = JSON.parse(state.storage.getItem(HIDDEN_PLANS_STORAGE_KEY));
      } catch {
        // unreadable: nothing hidden, and the next change replaces it
        saved = null;
      }
    }
    const marks = new Map();
    if (saved && typeof saved === "object" && !Array.isArray(saved)) {
      for (const [key, seen] of Object.entries(saved)) {
        if (key && Number.isFinite(seen)) marks.set(key, seen);
      }
    }
    return marks;
  }

  // Keep the marks seen in the last day, at most MAX_HIDDEN_PLANS, the most recently seen.
  function writeHiddenPlans(state, marks) {
    const now = state.now();
    const kept = Array.from(marks).filter(([, seen]) => now - seen < HIDDEN_PLAN_TTL)
      .sort((a, b) => b[1] - a[1]).slice(0, MAX_HIDDEN_PLANS);
    state.memory = Object.fromEntries(kept);
    if (!state.storage) return;
    try {
      if (kept.length) state.storage.setItem(HIDDEN_PLANS_STORAGE_KEY, JSON.stringify(state.memory));
      else state.storage.removeItem(HIDDEN_PLANS_STORAGE_KEY);
    } catch {
      // not kept across a reload, but still applied
      state.storage = null;
    }
  }

  // A hidden plan's row, while the switch lists it: dimmed, with Unhide instead of Hide.
  function markPlanRow(row, hidden) {
    const value = hidden ? "true" : "";
    if ((row.dataset.hiddenPlan ?? "") !== value) row.dataset.hiddenPlan = value;
    const button = field(row, "hide");
    if (!button) return;
    const action = hidden ? "Unhide" : "Hide";
    setAttribute(button, "title", `${action} flight plan`);
    setAttribute(button, "aria-label", `${action} flight plan ${(field(row, "callsign")?.textContent ?? "").trim()}`.trim());
    const icon = field(row, "hide_icon");
    if (icon) setClass(icon, hidden ? "bi bi-eye" : "bi bi-eye-slash");
    const text = field(row, "hide_text");
    if (text) setHidden(text, !hidden);
  }

  // Restore this browser's hidden plans, apply them, and keep each hide and unhide.
  function setUpHiddenPlans(page, storage, now = () => Date.now()) {
    const body = page.querySelector("#ids-plans-rows");
    if (!body) return;
    const state = { storage, memory: {}, now };
    hidingStates.set(page, state);
    // off on each load, also where the browser restores a form's state
    const showHidden = page.querySelector("#ids-plans-hidden");
    if (showHidden) showHidden.checked = false;
    page.addEventListener("click", (event) => {
      let row = event.target.closest?.('[data-field="hide"]');
      while (row && row.parentNode !== body) row = row.parentNode;
      if (!row) return;
      const key = planKey(row);
      const marks = readHiddenPlans(state);
      if (marks.has(key)) marks.delete(key);
      else marks.set(key, now());
      writeHiddenPlans(state, marks);
      filterPlans(page);
      // gone from the list: keep the keyboard in it, on the next row's button, else the switch
      if (row.hidden) {
        const rows = Array.from(body.children);
        const index = rows.indexOf(row);
        const next = [...rows.slice(index + 1), ...rows.slice(0, index).reverse()].find((other) => !other.hidden);
        (next ? field(next, "hide") : page.querySelector("#ids-plans-hidden"))?.focus?.();
      }
    });
    showHidden?.addEventListener("change", () => filterPlans(page));
    // hidden or unhidden on another page open in this browser
    page.ownerDocument.defaultView?.addEventListener("storage", (event) => {
      if (event.key === HIDDEN_PLANS_STORAGE_KEY) filterPlans(page);
    });
    filterPlans(page);
  }

  // The flight-plan card (vzdv-work#71): a callsign in either list of flight plans opens a dialog with
  // the rest of its plan, as filed, and "—" for a field without a value. It shows the page's latest data
  // for the plan: the page's own (#ids-plans-data) until the first refresh, then each refresh's, updated
  // in place while it is open. A plan that has left the feed keeps the data last shown, and the card
  // says so. Escape, a click outside it, or its close button closes it, and the callsign that opened it
  // has the focus again. The dialog is modal: while it is open, the rest of the page is inert.
  // The word before a marked route opens it too (vzdv-work#100), and the focus then goes to that row's
  // callsign, which stays when a poll takes the word away.
  // the filed altitude as the table writes it, in hundreds of feet ("350", "095")
  const PLAN_CARD_FIELDS = ["callsign", "departure", "arrival"];
  // how long the copy button says what it did, in milliseconds
  const SAID_FOR = 1500;
  // a refresh's flight plans, null while the feed can't be read
  const PLAN_LISTS = {
    overview: (data) => data.plans, airport: (data) => data.detail.plans, estimate: (data) => data.estimate.plans,
  };
  const planCards = new WeakMap();

  function keepCardPlans(card, plans, checks) {
    if (Array.isArray(plans)) card.plans = new Map(withChecks(plans, checks).map((plan) => [plan.key, plan]));
  }

  // The words of the route check, a line each (vzdv-work#100): what is wrong, what to file instead, and the rules'
  // documents, which open at the page. The words are the route validation page's (ids/_routes.jinja).
  const checkLines = (document, check) =>
    [...resultLines(document, check), ...suggestionLines(document, check), ...sourceLines(document, check)];

  const line = (document, ...nodes) => make(document, "p", {}, ...nodes);
  const muted = (document, text) => make(document, "span", { class: "text-body-secondary" }, text);

  function resultLines(document, { level, checked, findings, reason }) {
    const badge = (level) => {
      const [word, className, sign] = CHECK_LEVELS[level];
      return make(document, "span", { class: `badge ids-rv-level ${className}` }, ...(sign ? [icon(document, sign), ` ${word}`] : [word]));
    };
    const lines = findings.map((finding) => line(document, badge(finding.level), ` ${finding.wants}`));
    if (level === "checked") {
      const text = ` Checked against ${checked} rule${checked === 1 ? "" : "s"}`;
      lines.push(line(document, make(document, "span", { class: "ids-rv-checked" }, icon(document, "bi-check2"), text)));
    } else if (!findings.length) {
      lines.push(line(document, badge(level), level === "vfr" ? " Not checked." : ` ${reason ?? ""}`));
    } else if (reason) {
      lines.push(line(document, reason));
    }
    return lines;
  }

  // The route to file instead, and the altitude (vzdv-work#119).
  function suggestionLines(document, { suggestion, no_suggestion: noSuggestion, ended_cycle: endedCycle, wrong_altitude: wrong }) {
    const lines = [];
    if (suggestion) {
      const copy = make(document, "button", {
        type: "button", class: "ids-rv-copy btn btn-link btn-sm link-secondary p-0 me-1 align-baseline",
        "data-copy": suggestion.route, title: "Copy the suggested route", "aria-label": "Copy the suggested route",
      }, icon(document, "bi-copy"));
      // neighbouring changed parts share one mark
      const runs = [];
      for (const { text, changed } of suggestion.parts) {
        // a SID or STAR whose number isn't known is written CONNR# in the data
        const name = suggestion.revision_known ? text : text.replace(/#$/, "");
        const last = runs.at(-1);
        if (last?.changed === changed) last.text += ` ${name}`;
        else runs.push({ text: name, changed });
      }
      const route = runs.flatMap(({ text, changed }, index) => [
        ...(index ? [" "] : []), changed ? make(document, "ins", { class: "ids-rv-fix" }, text) : text,
      ]);
      lines.push(line(document, muted(document, "Suggested:"), " ", ...(suggestion.revision_known ? [copy] : []),
        make(document, "span", { class: "font-monospace" }, ...route),
        ...(suggestion.revision_known ? [] : [" ", muted(document, "revision not known")])));
      if (endedCycle) {
        lines.push(make(document, "p", { class: "text-warning" },
          `Navigation data is from the cycle that ended ${endedCycle}. Revision numbers may be old.`));
      }
    } else if (noSuggestion) {
      lines.push(line(document, muted(document, "No single route:"), ` ${noSuggestion}`));
    }
    if (wrong) {
      lines.push(line(document, muted(document, "Suggested altitude:"), " ",
        make(document, "ins", { class: "ids-rv-fix" }, wrong.instead.join(" or "))));
    }
    return lines;
  }

  function sourceLines(document, { sources }) {
    if (!sources.length) return [];
    return [line(document, ...sources.flatMap(({ cite, page, name, link }, index) => [
      ...(index ? [" ", muted(document, "·"), " "] : []),
      link ? make(document, "a", { href: link, title: name, target: "_blank", rel: "noopener" }, cite)
        : make(document, "span", { title: name }, cite),
      ...(page ? [`, page ${page}`] : []),
    ]))];
  }

  // The card's altitude and route, marked, and its part "Route check", the last two written anew only when the check or
  // the route changed, so a poll takes no focus or selection there. A plan without a check has no such part.
  function fillPlanCheck(card, plan) {
    const { dialog } = card;
    updateAltitude(field(dialog, "altitude"), plan, false);
    const drawn = JSON.stringify([plan?.key, plan?.route, plan?.check]);
    if (card.drawn === drawn) return;
    card.drawn = drawn;
    const route = field(dialog, "route");
    const { ownerDocument: document } = route;
    const check = plan?.check;
    if (check?.route.length) route.replaceChildren(...routeNodes(document, routePieces(plan, false)));
    else setText(route, plan?.route || "—");
    const part = field(dialog, "check");
    if (!part) return;
    setHidden(part, !check);
    field(dialog, "check_result").replaceChildren(...(check ? checkLines(document, check) : []));
    const link = field(dialog, "check_link");
    const airport = link.getAttribute("data-airport");
    const query = new URLSearchParams({ ...(airport && { airport }), flight: plan?.key ?? "" });
    setAttribute(link, "href", `/ids/routes?${query}`);
  }

  // The button before the suggested route puts the route on the clipboard and says so, over the route and to a screen
  // reader (in `said`), as on the route validation page (static/ids_routes.js).
  async function copySuggested(card, button, said, environment) {
    const route = button.getAttribute("data-copy");
    let done = "Copied";
    try {
      await environment.navigator.clipboard.writeText(route);
    } catch {
      // not allowed, or no clipboard: the route is there to be selected
      done = "Not copied";
    }
    button.setAttribute("data-said", done);
    setText(said, `${done}: ${route}`);
    environment.clearTimeout(card.said);
    card.said = environment.setTimeout(() => {
      button.removeAttribute("data-said");
      setText(said, "");
    }, SAID_FOR);
  }

  function fillPlanCard(card, opening = false) {
    const plan = card.plans.get(card.key);
    setHidden(field(card.dialog, "gone"), !!plan);
    if (!plan && !opening) return;
    const text = (value) => (isString(value) && value) || "—";
    for (const key of PLAN_CARD_FIELDS) setText(field(card.dialog, key), text(plan?.[key]));
    for (const key of PLAN_DETAIL_FIELDS) setText(field(card.dialog, key), text(plan?.details?.[key]));
    fillPlanCheck(card, plan);
    // AID, CRC's name for the callsign, in the first box of its Flight Plan Editor's layout
    setText(field(card.dialog, "aid"), text(plan?.callsign));
    setText(field(card.dialog, "status"), !plan ? "" : plan.prefile ? "Prefile" : "Connected pilot");
  }

  // The tooltip of a marked route in a list of flight plans (vzdv-work#140): the suggested route with its copy button and
  // the document, or without a suggested route what is wrong and the document, all as the card writes them. It opens under
  // the word before the route or a marked name when the pointer rests there, at the word when the keyboard's focus comes
  // to it, and on a touch screen at a tap on either, which then doesn't open the card. It stays while the pointer is on
  // it, and Tab goes on from the word into it and from it to the row's next control (`source`). Leaving both, Escape, a
  // tap elsewhere, opening the card or scrolling the list away closes it, and so does a refresh that takes its mark away.
  // One for the page.
  // how long the pointer rests on a mark before it opens, and has left before it closes, in milliseconds
  const TIP_OPENS_AFTER = 150;
  const TIP_CLOSES_AFTER = 300;
  // from its mark and from the window's edge, in pixels
  const TIP_GAP = 4;
  const TIP_EDGE = 8;

  function setUpPlanTip(page, card, rowOf, environment) {
    const box = page.querySelector("#ids-plan-tip");
    if (!box) return null;
    const lines = box.querySelector("#ids-plan-tip-lines");
    const said = box.querySelector("#ids-plan-tip-said");
    const { document } = environment;
    // the mark it is open at, null while it is closed: `anchor` (the word or a name), its row and that row's word, and
    // whether it has been in view since (`seen`)
    let open = null;
    // whether the keyboard's focus keeps it open
    let held = false;
    let drawn = null;
    // what follows soon from the pointer's coming or leaving, and whether that is closing
    let timer = null;
    let closing = false;
    // from a finger's touch to its click: the word whose tooltip was open then
    let touch = null;
    // while Escape gives the focus back to the word
    let quiet = false;

    const isInside = (node) => !!node?.closest?.("#ids-plan-tip");

    function markAt(node) {
      const anchor = node?.closest?.("[data-level]");
      const row = anchor && rowOf(anchor);
      const flag = row && field(row, "flag");
      return flag ? { anchor, row, flag } : null;
    }

    const checkAt = ({ row }) => card.plans.get(row.dataset.key)?.check;

    function draw(check) {
      const written = JSON.stringify(check);
      if (drawn === written) return;
      drawn = written;
      lines.replaceChildren(...(check.suggestion ? [] : resultLines(lines.ownerDocument, check)),
        ...suggestionLines(lines.ownerDocument, check), ...sourceLines(lines.ownerDocument, check));
    }

    // Under its mark, or over it where there is no room below, and inside the window.
    function place() {
      const mark = open.anchor.getBoundingClientRect();
      const { clientWidth, clientHeight } = document.documentElement;
      const left = Math.max(TIP_EDGE, Math.min(mark.left, clientWidth - box.offsetWidth - TIP_EDGE));
      const below = mark.bottom + TIP_GAP;
      const above = Math.max(TIP_EDGE, mark.top - TIP_GAP - box.offsetHeight);
      box.style.left = `${left}px`;
      box.style.top = `${below + box.offsetHeight + TIP_EDGE <= clientHeight ? below : above}px`;
    }

    function isInView() {
      const mark = open.anchor.getBoundingClientRect();
      const list = open.anchor.closest("#ids-plans-scroll")?.getBoundingClientRect() ?? mark;
      return mark.bottom > Math.max(list.top, 0) && mark.top < Math.min(list.bottom, document.documentElement.clientHeight);
    }

    function stay() {
      environment.clearTimeout(timer);
      closing = false;
    }

    function close() {
      stay();
      if (!open) return;
      open.flag.removeAttribute("aria-describedby");
      open = null;
      held = false;
      drawn = null;
      box.hidePopover();
    }

    function show(mark) {
      stay();
      if (open?.flag === mark.flag) return;
      close();
      const check = checkAt(mark);
      // a refresh may have taken the mark away since the pointer came
      if (!check || field(mark.row, "flag") !== mark.flag) return;
      open = mark;
      setText(said, "");
      draw(check);
      mark.flag.setAttribute("aria-describedby", "ids-plan-tip-lines");
      box.showPopover({ source: mark.flag });
      place();
      open.seen = isInView();
    }

    function arrive(mark) {
      stay();
      timer = environment.setTimeout(() => show(mark), TIP_OPENS_AFTER);
    }

    // The pointer is on neither. Going on over the page doesn't put the closing off.
    function leave() {
      if (closing) return;
      stay();
      if (!open || held) return;
      closing = true;
      timer = environment.setTimeout(close, TIP_CLOSES_AFTER);
    }

    // After a refresh: what it says now, or closed when its mark, row or finding is gone.
    function refresh() {
      if (!open) return;
      const { row, flag } = open;
      const check = checkAt(open);
      if (!check || !row.parentNode || row.hidden || field(row, "flag") !== flag) {
        close();
        return;
      }
      draw(check);
      if (held) place();
    }

    // Whether a click is a finger's on a mark: it opens the tooltip there, or closes it, instead of the card.
    function tapped(target) {
      const mark = touch && markAt(target);
      if (!mark) return false;
      const wasOpen = touch.flag === mark.flag;
      touch = null;
      if (wasOpen) close();
      else show(mark);
      held = false;
      return true;
    }

    document.addEventListener("pointerover", ({ target, relatedTarget, pointerType }) => {
      if (pointerType === "touch") return;
      const mark = markAt(target);
      if (isInside(target) || (mark && mark.flag === open?.flag)) stay();
      else if (!mark) leave();
      // not again for what is inside the mark, so it stays closed after Escape
      else if (mark.anchor !== markAt(relatedTarget)?.anchor) arrive(mark);
    });
    // out of the window
    document.addEventListener("pointerout", ({ relatedTarget, pointerType }) => {
      if (!relatedTarget && pointerType !== "touch") leave();
    });
    document.addEventListener("pointerdown", ({ target, pointerType }) => {
      touch = pointerType === "touch" ? { flag: open?.flag } : null;
      if (isInside(target)) held = false;
      else if (open && markAt(target)?.flag !== open.flag) close();
    });
    document.addEventListener("focusin", ({ target }) => {
      const mark = target.closest?.('[data-field="flag"]') ? markAt(target) : null;
      if (!mark || quiet) return;
      show(mark);
      held = !!open;
    });
    document.addEventListener("focusout", ({ relatedTarget }) => {
      if (held && relatedTarget !== open.flag && !isInside(relatedTarget)) close();
    });
    document.addEventListener("keydown", (event) => {
      const { key, shiftKey } = event;
      touch = null;
      if (key === "Tab" && open) {
        // the two steps that Chromium doesn't take by itself: from the word into it, and from its first control back
        const [first] = [...box.querySelectorAll("[data-copy]"), ...box.querySelectorAll("[href]")];
        const [from, to] = shiftKey ? [first, open.flag] : [open.flag, first];
        if (!to || document.activeElement !== from) return;
        event.preventDefault();
        held = true;
        to.focus();
      }
      if (key !== "Escape") return;
      const flag = isInside(document.activeElement) ? open?.flag : null;
      close();
      quiet = true;
      flag?.focus();
      quiet = false;
    });
    // the list, a panel or the page scrolls, or the window changes: with the focus it follows its mark while that is in
    // view, and waits for one that the browser is still scrolling into view
    function moved({ target }) {
      if (!open || target.contains?.(open.anchor) === false) return;
      if (held && isInView()) {
        open.seen = true;
        place();
      } else if (!held || open.seen) close();
    }
    document.addEventListener("scroll", moved, true);
    environment.addEventListener("resize", moved);
    box.addEventListener("click", ({ target }) => {
      const copy = target.closest?.("[data-copy]");
      if (copy) copySuggested(card, copy, said, environment);
    });
    return { close, refresh, tapped };
  }

  function setUpPlanCard(page, environment = globalThis) {
    const dialog = page.querySelector("#ids-plan-card");
    const body = page.querySelector("#ids-plans-rows");
    if (!dialog || !body) return;
    const card = { dialog, plans: new Map(), key: null, opener: null, drawn: null, said: null, tip: null };
    planCards.set(page, card);
    const ownData = (id) => JSON.parse(page.querySelector(`#ids-${id}-data`)?.textContent ?? "null");
    try {
      keepCardPlans(card, ownData("plans"), ownData("checks"));
    } catch {
      // unreadable: the card has the plans from the first refresh on
    }
    // the flight plan's row that an element is in: in the list, or in an airport widget's (vzdv-work#106)
    function rowOf(element) {
      let row = element;
      while (row && row.parentNode !== body) row = row.parentNode;
      return row ?? element?.closest?.('[data-widget] [data-rows="plans"] > [data-key]') ?? null;
    }
    card.tip = setUpPlanTip(page, card, rowOf, environment);
    page.addEventListener("click", (event) => {
      if (card.tip?.tapped(event.target)) return;
      const row = rowOf(event.target.closest?.('[data-field="callsign"]') ?? event.target.closest?.('[data-field="flag"]'));
      if (!row) return;
      card.tip?.close();
      card.key = row.dataset.key;
      card.opener = field(row, "callsign");
      fillPlanCard(card, true);
      if (!dialog.open) dialog.showModal();
    });
    // a click on the backdrop is a click on the dialog itself, which its content fills
    dialog.addEventListener("click", (event) => {
      if (event.target === dialog || event.target.closest?.("[data-card-close]")) dialog.close();
      const copy = event.target.closest?.("[data-copy]");
      if (copy) copySuggested(card, copy, field(dialog, "check_said"), environment);
    });
    dialog.addEventListener("close", () => {
      const opener = card.opener;
      card.key = null;
      card.opener = null;
      opener?.focus?.();
    });
  }

  // The flight plans box's height (vzdv-work#72): the handle under it is dragged, or moved with the
  // arrow keys, Home (the minimum) and End (the whole list), and a double click on it goes back to
  // the default. The height is the box's max-height, so the box is never taller than its list: when
  // plans come and go, or the switches and hide buttons change the rows, it shows the whole list up
  // to the chosen height, and keeps that height. The choice is kept in this browser, for each
  // controller, apart for the overview's list and an airport's page.
  const PLANS_HEIGHT_STORAGE_KEY = "vzdv.ids.planHeight";
  // the minimum when three rows can't be measured, and an arrow key's step
  const MIN_PLANS_HEIGHT = 96;
  const PLANS_HEIGHT_STEP = 32;

  // A height from the minimum to the whole list. The minimum wins over a list shorter than it,
  // which the box still shows whole: the height is only its limit.
  function clampPlansHeight(height, min, max) {
    return Math.max(Math.min(height, max), min);
  }

  // About three rows: the heading and the first three rows listed, as laid out now.
  function plansMinHeight(page) {
    const rows = Array.from(page.querySelector("#ids-plans-rows")?.children ?? []).filter((row) => !row.hidden).slice(0, 3);
    const head = page.querySelector("#ids-plans-table")?.tHead?.offsetHeight || 0;
    const height = rows.reduce((sum, row) => sum + (row.offsetHeight || 0), head);
    return rows.length === 3 && height > 0 ? height : MIN_PLANS_HEIGHT;
  }

  function plansHeightKey(handle) {
    const user = handle.getAttribute("data-user");
    return user ? `${PLANS_HEIGHT_STORAGE_KEY}.${user}` : PLANS_HEIGHT_STORAGE_KEY;
  }

  // The saved heights, { overview, airport } in pixels; anything else is left out.
  function savedPlansHeights(storage, key) {
    try {
      const saved = JSON.parse(storage.getItem(key));
      if (!saved || typeof saved !== "object" || Array.isArray(saved)) return {};
      return Object.fromEntries(Object.entries(saved).filter(([, height]) => Number.isFinite(height) && height > 0));
    } catch {
      return {};
    }
  }

  // Restore this controller's height for the box, and keep each change.
  function setUpPlansResize(page, storage) {
    const box = page.querySelector("#ids-plans-scroll");
    const handle = page.querySelector("#ids-plans-resize");
    if (!box || !handle) return;
    const which = handle.getAttribute("data-plans-box") || page.dataset.mode;
    const key = plansHeightKey(handle);
    // measured on each use: the list changes with polls, switches and hide buttons
    const limits = () => ({ min: plansMinHeight(page), max: box.scrollHeight });
    // for screen readers: 0 at the minimum, 100 with the whole list in view
    const describe = ({ min, max } = limits()) => {
      const now = max > min ? Math.round(((box.offsetHeight - min) / (max - min)) * 100) : 100;
      handle.setAttribute("aria-valuenow", String(Math.max(0, Math.min(100, now))));
    };
    const show = (height, bounds) => {
      box.style.maxHeight = height === null ? "" : `${Math.round(height)}px`;
      describe(bounds);
    };
    const keep = (height) => {
      const heights = savedPlansHeights(storage, key);
      if (height === null) delete heights[which];
      else heights[which] = Math.round(height);
      try {
        if (Object.keys(heights).length) storage.setItem(key, JSON.stringify(heights));
        else storage.removeItem(key);
      } catch {
        // not kept, but still applied
      }
    };
    const choose = (height, bounds = limits()) => {
      const chosen = clampPlansHeight(height, bounds.min, bounds.max);
      show(chosen, bounds);
      return chosen;
    };

    let drag = null;
    handle.addEventListener("pointerdown", (event) => {
      if (event.button !== 0) return;
      // no text selection, and on a touch screen no scrolling (with touch-action: none)
      event.preventDefault();
      drag = { pointer: event.pointerId, y: event.clientY, height: box.offsetHeight, bounds: limits(), chosen: null };
      handle.setPointerCapture?.(event.pointerId);
    });
    handle.addEventListener("pointermove", (event) => {
      if (drag?.pointer !== event.pointerId) return;
      drag.chosen = choose(drag.height + event.clientY - drag.y, drag.bounds);
    });
    const drop = (event) => {
      if (drag?.pointer !== event.pointerId) return;
      if (drag.chosen !== null) keep(drag.chosen);
      drag = null;
    };
    handle.addEventListener("pointerup", drop);
    handle.addEventListener("pointercancel", drop);
    handle.addEventListener("dblclick", () => {
      show(null);
      keep(null);
    });
    handle.addEventListener("keydown", (event) => {
      const bounds = limits();
      const now = box.offsetHeight;
      const steps = { ArrowUp: now - PLANS_HEIGHT_STEP, ArrowDown: now + PLANS_HEIGHT_STEP, Home: bounds.min, End: bounds.max };
      const to = steps[event.key];
      if (to === undefined) return;
      event.preventDefault();
      keep(choose(to, bounds));
    });
    handle.addEventListener("focus", () => describe());

    const saved = savedPlansHeights(storage, key)[which];
    show(saved ?? null);
  }

  function savedFilter(storage) {
    try {
      const saved = JSON.parse(storage.getItem(FILTER_STORAGE_KEY));
      return {
        traffic: typeof saved?.traffic === "boolean" ? saved.traffic : DEFAULT_FILTER.traffic,
        set: typeof saved?.set === "string" ? saved.set : DEFAULT_FILTER.set,
      };
    } catch {
      return { ...DEFAULT_FILTER };
    }
  }

  // Restore this browser's choice, apply it, and keep each change.
  function setUpFilters(page, storage) {
    const controls = filterControls(page);
    if (!controls) return;
    const saved = savedFilter(storage);
    controls.traffic.checked = saved.traffic;
    controls.set.value = saved.set;
    // a choice no longer offered leaves nothing selected
    if (controls.set.value !== saved.set) controls.set.value = "all";
    const changed = () => {
      try {
        storage.setItem(FILTER_STORAGE_KEY, JSON.stringify({ traffic: controls.traffic.checked, set: controls.set.value }));
      } catch {
        // not kept, but still applied
      }
      applyFilters(page);
    };
    controls.traffic.addEventListener("change", changed);
    controls.set.addEventListener("change", changed);
    applyFilters(page);
  }

  // The table's columns: a controller can hide any but the airport's, from the Columns
  // menu. Headings and cells name their column (`data-column`); a hidden column's are
  // `hidden`, in the rows and in the template new rows are made from, and the table
  // lists them in `data-hidden-columns`. The choice is kept in this browser, apart for
  // each controller.
  const COLUMNS_STORAGE_KEY = "vzdv.ids.columns";

  // The columns, as the headings list them.
  function tableColumns(page) {
    const head = page.querySelector("#ids-airports-head");
    return Array.from(head?.querySelectorAll("[data-column-label]") ?? [], (heading) => ({
      key: heading.getAttribute("data-column"),
      label: heading.getAttribute("data-column-label"),
      fixed: heading.getAttribute("data-column-fixed") === "true",
    }));
  }

  function hiddenColumns(page) {
    const table = page.querySelector("#ids-airports-table");
    return new Set((table?.dataset.hiddenColumns ?? "").split(" ").filter(Boolean));
  }

  // Hide the chosen columns, and show the choice in the Columns menu.
  function applyColumns(page) {
    const table = page.querySelector("#ids-airports-table");
    if (!table) return;
    const hidden = hiddenColumns(page);
    const template = page.querySelector("#ids-airports-template");
    for (const root of [table, template?.content]) {
      for (const element of root?.querySelectorAll("[data-column]") ?? []) {
        setHidden(element, hidden.has(element.getAttribute("data-column")));
      }
    }
    const count = page.querySelector("#ids-columns-count");
    if (count) setText(count, hidden.size ? ` · ${hidden.size} hidden` : "");
    for (const box of page.querySelectorAll("[data-column-toggle]")) {
      const checked = !hidden.has(box.getAttribute("data-column-toggle"));
      if (box.checked !== checked) box.checked = checked;
    }
    const showAll = page.querySelector("#ids-columns-show-all");
    if (showAll && showAll.disabled !== (hidden.size === 0)) showAll.disabled = hidden.size === 0;
  }

  function columnsStorageKey(page) {
    const user = page.querySelector("#ids-columns")?.getAttribute("data-user");
    return user ? `${COLUMNS_STORAGE_KEY}.${user}` : COLUMNS_STORAGE_KEY;
  }

  // The saved choice, without columns the table no longer has or can't hide.
  function savedColumns(storage, key, columns) {
    try {
      const saved = JSON.parse(storage.getItem(key));
      if (!Array.isArray(saved)) return [];
      return columns.filter((column) => !column.fixed && saved.includes(column.key)).map((column) => column.key);
    } catch {
      return [];
    }
  }

  // Restore this controller's choice, fill the Columns menu, and keep each change.
  function setUpColumns(page, storage) {
    const table = page.querySelector("#ids-airports-table");
    const list = page.querySelector("#ids-columns-list");
    if (!table || !list) return;
    const document = list.ownerDocument;
    const columns = tableColumns(page);
    const key = columnsStorageKey(page);
    table.dataset.hiddenColumns = savedColumns(storage, key, columns).join(" ");

    for (const column of columns) {
      const item = document.createElement("div");
      item.className = "form-check text-nowrap";
      const box = document.createElement("input");
      box.className = "form-check-input";
      box.setAttribute("type", "checkbox");
      box.setAttribute("id", `ids-column-${column.key}`);
      box.setAttribute("data-column-toggle", column.key);
      box.checked = true;
      // a row is never anonymous
      box.disabled = column.fixed;
      const label = document.createElement("label");
      label.className = "form-check-label";
      label.setAttribute("for", `ids-column-${column.key}`);
      label.textContent = column.fixed ? `${column.label} (always shown)` : column.label;
      item.appendChild(box);
      item.appendChild(label);
      list.appendChild(item);
    }

    const choose = (hidden) => {
      const keys = columns.filter((column) => !column.fixed && hidden.has(column.key)).map((column) => column.key);
      table.dataset.hiddenColumns = keys.join(" ");
      try {
        if (keys.length) storage.setItem(key, JSON.stringify(keys));
        else storage.removeItem(key);
      } catch {
        // not kept, but still applied
      }
      applyColumns(page);
    };
    page.addEventListener("change", (event) => {
      const box = event.target.closest?.("[data-column-toggle]");
      if (!box) return;
      const hidden = hiddenColumns(page);
      if (box.checked) hidden.delete(box.getAttribute("data-column-toggle"));
      else hidden.add(box.getAttribute("data-column-toggle"));
      choose(hidden);
    });
    page.addEventListener("click", (event) => {
      if (event.target.closest?.("#ids-columns-show-all")) choose(new Set());
    });
    applyColumns(page);
  }

  // The NTML sidebar (vzdv-work#83): its button folds it to a strip at the screen's edge and opens
  // it again. It is open by default; folded is kept in this browser, apart for each controller.
  const SIDEBAR_STORAGE_KEY = "vzdv.ids.ntmlSidebar";

  function sidebarStorageKey(sidebar) {
    const user = sidebar.getAttribute("data-user");
    return user ? `${SIDEBAR_STORAGE_KEY}.${user}` : SIDEBAR_STORAGE_KEY;
  }

  function foldSidebar(sidebar, toggle, content, folded) {
    if (folded) sidebar.dataset.folded = "true";
    else delete sidebar.dataset.folded;
    toggle.setAttribute("aria-expanded", String(!folded));
    toggle.setAttribute("title", folded ? "Open the NTML sidebar" : "Fold the NTML sidebar");
    content.hidden = folded;
  }

  function setUpSidebar(page, storage) {
    const sidebar = page.querySelector("#ids-ntml");
    const toggle = page.querySelector("#ids-ntml-toggle");
    const content = page.querySelector("#ids-ntml-content");
    if (!sidebar || !toggle || !content) return;
    const key = sidebarStorageKey(sidebar);
    let folded = false;
    try {
      folded = storage?.getItem(key) === "folded";
    } catch {
      // storage blocked: open, as by default
    }
    foldSidebar(sidebar, toggle, content, folded);
    toggle.addEventListener("click", () => {
      // from the sidebar as it is: NTML's panel in the right dock folds and opens it too, under the same key
      // (static/ids_layout.js, vzdv-work#105)
      folded = !("folded" in sidebar.dataset);
      foldSidebar(sidebar, toggle, content, folded);
      try {
        if (folded) storage.setItem(key, "folded");
        else storage.removeItem(key);
      } catch {
        // not kept, but still applied
      }
    });
  }

  function startPolling(page, environment = globalThis) {
    const document = page.ownerDocument;
    let timer = null;
    let controller = null;
    let running = false;
    let stopped = false;
    // a refresh asked for while one runs (an airport widget added, vzdv-work#106): it follows at once
    let again = false;
    let serverWarning = page.dataset.warning || "";

    function showWarning(failure = "") {
      const message = [serverWarning, failure].filter(Boolean).join(" ");
      setText(page.querySelector("#ids-warning"), message ? `${message} Displaying last available data; it may be stale.` : "");
      setHidden(page.querySelector("#ids-warning"), !message);
      setClass(page.querySelector("#ids-status"), message ? "text-warning" : "text-muted");
    }

    function clearTimer() {
      if (timer !== null) environment.clearTimeout(timer);
      timer = null;
    }

    function schedule() {
      clearTimer();
      if (!stopped && !document.hidden) timer = environment.setTimeout(refresh, POLL_INTERVAL);
    }

    async function refresh() {
      if (stopped || running || document.hidden) return;
      clearTimer();
      running = true;
      controller = new environment.AbortController();
      // the address is read each time: static/ids_layout.js adds the airport widgets' airports to it
      const url = page.dataset.url;
      const asked = askedAirports(url);
      try {
        const deadline = new Promise((resolve, reject) => {
          timer = environment.setTimeout(() => {
            reject(new Error("IDS request timed out"));
            controller.abort();
          }, REQUEST_TIMEOUT);
        });
        const request = async () => {
          const response = await environment.fetch(url, {
            headers: { Accept: "application/json" },
            credentials: "same-origin",
            cache: "no-store",
            signal: controller.signal,
          });
          if (response.status === 401 || response.status === 403) return { accessDenied: true };
          if (!response.ok) throw new Error(`IDS request failed: ${response.status}`);
          return { data: await response.json() };
        };
        const result = await Promise.race([request(), deadline]);
        if (stopped) return;
        if (result.accessDenied) {
          stopped = true;
          document.removeEventListener("visibilitychange", visibilityChanged);
          showWarning("IDS access or session expired. Sign in or confirm roster access, then reload. Automatic updates stopped.");
        } else {
          applySnapshot(page, result.data, { asked });
          serverWarning = result.data.warning || "";
          showWarning();
        }
      } catch (error) {
        if (!stopped) {
          showWarning("IDS refresh failed. Retrying automatically.");
          failWidgets(page, asked);
        }
      } finally {
        clearTimer();
        controller = null;
        running = false;
        if (again && !stopped) {
          again = false;
          refresh();
        } else {
          schedule();
        }
      }
    }

    // At once, not with the next poll: after the one running, if one is.
    function refreshSoon() {
      if (running) again = true;
      else refresh();
    }

    function visibilityChanged() {
      if (document.hidden) {
        if (!running) clearTimer();
      } else {
        refresh();
      }
    }

    function stop() {
      stopped = true;
      clearTimer();
      if (controller) controller.abort();
      document.removeEventListener("visibilitychange", visibilityChanged);
    }

    document.addEventListener("visibilitychange", visibilityChanged);
    // static/ids_layout.js asks for one when an airport widget is added or shown (vzdv-work#106)
    page.addEventListener("ids:refresh", refreshSoon);
    schedule();
    return { refresh, refreshSoon, stop };
  }

  if (typeof module !== "undefined" && module.exports) {
    module.exports = {
      setText, updateOverviewRow, updateDepartureRow, reconcileRows, applySnapshot, startPolling, POLL_INTERVAL,
      applyFilters, setUpFilters, FILTER_STORAGE_KEY, ALWAYS_LISTED, sortAirports, chooseSort, setUpSort,
      applyColumns, setUpColumns, COLUMNS_STORAGE_KEY, setUpSidebar, SIDEBAR_STORAGE_KEY, setUpPlanSides, SIDES_STORAGE_KEY,
      setUpHiddenPlans, HIDDEN_PLANS_STORAGE_KEY, HIDDEN_PLAN_TTL, MAX_HIDDEN_PLANS, setUpPlanCard,
      setUpWarnings, newWarnings, WARNINGS_STORAGE_KEY, NEW_WARNING_MS, WARNING_KEPT_MS,
      setUpPlansResize, clampPlansHeight, PLANS_HEIGHT_STORAGE_KEY, MIN_PLANS_HEIGHT, PLANS_HEIGHT_STEP,
    };
  } else {
    const page = document.querySelector("#ids-page");
    if (page) {
      let storage = null;
      try {
        storage = window.localStorage;
      } catch {
        // storage blocked: the filters still work, they just aren't kept
      }
      if (page.dataset.mode === "overview") {
        setUpFilters(page, storage);
        setUpColumns(page, storage);
        setUpSort(page);
        setUpSidebar(page, storage);
        setUpWarnings(page, storage);
      }
      setUpPlanSides(page, storage);
      setUpHiddenPlans(page, storage);
      setUpPlanCard(page);
      setUpPlansResize(page, storage);
      startPolling(page);
    }
  }
})();
