(() => {
  // The route validation page (/ids/routes). The server lists every flight, the worst first; this shows those of
  // the chosen tab and airports and counts the airports', again after each refresh by htmx. It also copies a
  // suggested route, and marks the flight whose card on another IDS page the page was opened from.

  // The choice of airports is the one of the overview's table (static/ids_page.js), under the same key in this browser.
  const FILTER_STORAGE_KEY = "vzdv.ids.filter";
  // The dropdown's option for the one airport of the page's address, which is kept only there.
  const ADDRESS_AIRPORT = "airport";
  const FINDINGS = ["invalid", "warning", "preferred_route"];
  // The counts that are only named when there is one.
  const NAMED_WHEN_ANY = ["warning", "vfr"];
  // How long a button says what it did, in milliseconds.
  const SAID_FOR = 1500;
  // A VFR flight plan is only on the tab with all.
  const TABS = {
    findings: (level) => FINDINGS.includes(level),
    could_not_validate: (level) => level === "could_not_validate",
    all: () => true,
  };

  function savedFilter(storage) {
    try {
      const saved = JSON.parse(storage.getItem(FILTER_STORAGE_KEY));
      return {
        traffic: typeof saved?.traffic === "boolean" ? saved.traffic : true,
        set: typeof saved?.set === "string" ? saved.set : "all",
      };
    } catch {
      return { traffic: true, set: "all" };
    }
  }

  function parsed(json, otherwise) {
    try {
      return JSON.parse(json) ?? otherwise;
    } catch {
      return otherwise;
    }
  }

  // The airports whose flights the dropdown lists, null for all, and how the texts name them.
  function chosenAirports(select) {
    const set = select.value;
    if (set === ADDRESS_AIRPORT) return { airports: [select.dataset.airport], where: `to or from ${select.dataset.airport}` };
    if (set === "towered") return { airports: parsed(select.dataset.towered, []), where: "to or from towered airports" };
    const presets = parsed(select.dataset.presets, {});
    if (Object.hasOwn(presets, set)) return { airports: presets[set], where: `to or from the airports of ${set}` };
    return { airports: null, where: "on the IDS lists" };
  }

  const plans = (count) => `${count} flight plan${count === 1 ? "" : "s"}`;

  // What stands in the place of a tab without flights: a line, and what explains it.
  function emptyText({ known, rules, tab, counts, where }) {
    if (!known) return ["Unknown: the VATSIM data feed can't be read right now.", ""];
    if (counts.all === 0) return [`No flight plans ${where}.`, ""];
    const unknown = counts.could_not_validate;
    const checked = counts.all - counts.vfr - unknown;
    if (unknown + checked === 0) return [`No IFR flight plans ${where}.`, "VFR flight plans are not checked."];
    if (tab === "could_not_validate") return ["Each of these IFR flight plans was checked against at least one rule.", ""];
    if (!rules) return ["No findings: no rules loaded.", `${plans(unknown)} ${unknown === 1 ? "is" : "are"} under “Could not validate”.`];
    return [
      "No filed route breaks a confirmed rule right now.",
      `${plans(checked)} ${checked === 1 ? "was" : "were"} checked against at least one rule.`
        + (unknown ? ` ${unknown} could not be validated: see “Could not validate”.` : ""),
    ];
  }

  const isListed = ({ dataset: { dep, arr } }, airports) => !airports || airports.includes(dep) || airports.includes(arr);

  // The flight of the address (vzdv-work#100), by its key; null without one, or when it has left the feed.
  function askedFlight(page) {
    const { flight } = page.dataset;
    const flights = flight ? Array.from(page.querySelectorAll("tbody[data-level]")) : [];
    return flights.find((row) => row.dataset.key === flight) ?? null;
  }

  // Show the flights of the chosen tab and airports, and count the airports'. The typed route is no flight: it
  // stays, whatever is chosen.
  function apply(page) {
    const list = page.querySelector("#ids-rv-list");
    const table = list.querySelector("table");
    const { airports, where } = chosenAirports(page.querySelector("#ids-rv-airports"));
    const tab = page.querySelector('[role="tab"][aria-selected="true"]').dataset.tab;
    const known = table.dataset.known === "true";
    const counts = { all: 0, findings: 0, invalid: 0, warning: 0, preferred_route: 0, checked: 0, could_not_validate: 0, vfr: 0 };
    let shown = 0;
    for (const flight of table.querySelectorAll("tbody[data-level]")) {
      const { level } = flight.dataset;
      const listed = isListed(flight, airports);
      if (listed) {
        counts.all++;
        counts[level]++;
        if (FINDINGS.includes(level)) counts.findings++;
      }
      flight.hidden = !listed || !TABS[tab](level);
      if (!flight.hidden) shown++;
    }
    askedFlight(page)?.setAttribute("aria-current", "true");
    for (const number of page.querySelectorAll("[data-count]")) {
      number.textContent = known ? counts[number.dataset.count] : "?";
    }
    for (const key of NAMED_WHEN_ANY) page.querySelector(`[data-count-part="${key}"]`).hidden = !known || counts[key] === 0;
    page.querySelector("[data-count-noun]").textContent = known && counts.all === 1 ? "flight plan" : "flight plans";
    page.querySelector("[data-count-where]").textContent = where;

    table.hidden = shown === 0 && page.querySelector("#ids-rv-typed").children.length === 0;
    list.querySelector("[data-empty]").hidden = shown > 0;
    const [title, text] = emptyText({ known, rules: page.dataset.rules === "true", tab, counts, where });
    list.querySelector("[data-empty-title]").textContent = title;
    list.querySelector("[data-empty-text]").textContent = text;
    list.querySelector("[data-empty-text]").hidden = !text;
  }

  function setUpTabs(page) {
    const tabs = Array.from(page.querySelectorAll('[role="tab"]'));
    const choose = (chosen) => {
      for (const tab of tabs) {
        tab.setAttribute("aria-selected", String(tab === chosen));
        tab.classList.toggle("active", tab === chosen);
        // the Tab key goes to the chosen one, the arrow keys to the others
        tab.tabIndex = tab === chosen ? 0 : -1;
      }
      page.querySelector("#ids-rv-list").setAttribute("aria-labelledby", chosen.id);
      apply(page);
    };
    tabs.forEach((tab, index) => {
      tab.addEventListener("click", () => choose(tab));
      tab.addEventListener("keydown", (event) => {
        const to = { ArrowLeft: index - 1, ArrowRight: index + 1, Home: 0, End: tabs.length - 1 }[event.key];
        if (to === undefined) return;
        event.preventDefault();
        const next = tabs[(to + tabs.length) % tabs.length];
        next.focus();
        choose(next);
      });
    });
    // the first tab, or the first with the flight of the address
    const level = askedFlight(page)?.dataset.level ?? FINDINGS[0];
    choose(tabs.find((tab) => TABS[tab.dataset.tab](level)));
  }

  // The dropdown starts at the address's airport, else at this browser's choice, else, where that leaves out the
  // address's flight, at all airports. Another choice is kept, and takes the airport out of the address, the form and
  // the link that clears it.
  function setUpAirports(page, { storage, location, history }) {
    const select = page.querySelector("#ids-rv-airports");
    const { airport } = select.dataset;
    if (airport) {
      select.value = ADDRESS_AIRPORT;
    } else {
      const saved = savedFilter(storage).set;
      select.value = saved;
      // a choice no longer offered leaves nothing selected
      if (select.value !== saved) select.value = "all";
      const flight = askedFlight(page);
      if (flight && !isListed(flight, chosenAirports(select).airports)) select.value = "all";
    }
    select.hidden = false;
    select.addEventListener("change", () => {
      const byAddress = select.value === ADDRESS_AIRPORT;
      if (!byAddress) {
        try {
          storage.setItem(FILTER_STORAGE_KEY, JSON.stringify({ ...savedFilter(storage), set: select.value }));
        } catch {
          // not kept, but still applied
        }
      }
      if (airport) {
        const address = new URL(location.href);
        if (byAddress) address.searchParams.set("airport", airport);
        else address.searchParams.delete("airport");
        history.replaceState(history.state, "", address);
        page.querySelector("#ids-rv-form-airport").disabled = !byAddress;
        page.querySelector("#ids-rv-clear")?.setAttribute("href", byAddress ? `/ids/routes?airport=${airport}` : "/ids/routes");
      }
      apply(page);
    });
  }

  function setUpForm(page, window) {
    const button = page.querySelector("#ids-rv-submit");
    const { textContent } = button;
    page.querySelector("#ids-rv-form").addEventListener("submit", () => {
      button.textContent = "Checking…";
    });
    // back on the page as it was left
    window.addEventListener("pageshow", () => {
      button.textContent = textContent;
    });
  }

  // The button in front of a suggested route puts the route on the clipboard and says so, over its row and to a
  // screen reader. The list listens for all of them, so those a refresh brings work too.
  function setUpCopy(page, { clipboard, window }) {
    const said = page.querySelector("#ids-rv-said");
    page.querySelector("#ids-rv-list").addEventListener("click", async (event) => {
      const button = event.target.closest("[data-copy]");
      if (!button) return;
      let done = "Copied";
      try {
        await clipboard.writeText(button.dataset.copy);
      } catch {
        // not allowed, or no clipboard: the route is there to be selected
        done = "Not copied";
      }
      button.dataset.said = done;
      said.textContent = `${done}: ${button.dataset.copy}`;
      window.clearTimeout(button.said);
      button.said = window.setTimeout(() => {
        delete button.dataset.said;
        said.textContent = "";
      }, SAID_FOR);
    });
  }

  // htmx refreshes the list; the flights it brought are shown before they are drawn, and the page stays where it was
  // scrolled to. A refresh that fails changes nothing on the page, so say so, as the other IDS pages do; the next
  // one that works takes the message away.
  function setUpRefresh(page, window) {
    const list = page.querySelector("#ids-rv-list");
    let stopped = false;
    let scrolled = 0;
    const failed = (message) => {
      const warning = page.querySelector("#ids-warning");
      warning.textContent = `${message} Displaying last available data; it may be stale.`;
      warning.hidden = false;
      page.querySelector("#ids-status").className = "text-warning";
    };
    list.addEventListener("htmx:beforeRequest", (event) => {
      if (stopped) event.preventDefault();
    });
    list.addEventListener("htmx:beforeSwap", () => {
      scrolled = window.scrollY;
    });
    list.addEventListener("htmx:afterSwap", () => {
      apply(page);
      if (window.scrollY !== scrolled) window.scrollTo(window.scrollX, scrolled);
    });
    list.addEventListener("htmx:afterRequest", (event) => {
      if (event.detail.successful) return;
      stopped = [401, 403].includes(event.detail.xhr.status);
      failed(stopped
        ? "IDS access or session expired. Sign in or confirm roster access, then reload. Automatic updates stopped."
        : "IDS refresh failed. Retrying automatically.");
    });
  }

  function setUp(page, environment) {
    setUpAirports(page, environment);
    setUpTabs(page);
    setUpForm(page, environment.window);
    setUpCopy(page, environment);
    setUpRefresh(page, environment.window);
    // once all of the page is there: what follows the list makes room to bring its last flights to the middle
    environment.window.addEventListener("DOMContentLoaded", () => askedFlight(page)?.scrollIntoView({ block: "center" }));
  }

  if (typeof module !== "undefined" && module.exports) {
    module.exports = { FILTER_STORAGE_KEY, emptyText, setUp };
  } else {
    let storage = null;
    try {
      storage = window.localStorage;
    } catch {
      // storage blocked: the choice still works, it just isn't kept
    }
    setUp(document.querySelector("#ids-rv-page"), { storage, location: window.location, history: window.history, clipboard: window.navigator.clipboard, window });
  }
})();
