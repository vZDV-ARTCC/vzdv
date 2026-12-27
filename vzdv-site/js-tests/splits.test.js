// static/splits.js runs as a page script, so it is loaded here as one: in a vm context,
// with stubs for the page, Leaflet, Bootstrap and fetch. The HTML it hands to Leaflet
// (tooltips and sector labels) and to the legend is what the browser would parse.
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const SOURCE = fs.readFileSync(path.join(__dirname, "../../static/splits.js"), "utf8");
const XSS = "<img src=x onerror=alert(1)>";
const XSS_TEXT = "&lt;img src=x onerror=alert(1)&gt;";

class FakeElement {
  constructor() {
    this.textContent = "";
    this.innerHTML = "";
    this.value = "";
    this.options = [];
    this.children = [];
    this.classList = { toggle() {} };
  }

  addEventListener() {}

  appendChild(child) {
    this.children.push(child);
    return child;
  }
}

/// The page with this server config and URL query; what it gave Leaflet once loaded.
async function loadPage({ splits = {}, frequencies = {}, currentSplit = "", search = "" }) {
  const shown = { tooltips: [], labels: [], errors: [], fits: 0, sizeChecks: 0 };
  const elements = {};
  for (const id of ["split-select", "btn-high", "btn-low", "copy-link", "band-toggle-col", "legend", "split-map"]) {
    elements[id] = new FakeElement();
  }
  const json = (id, value) => {
    elements[id] = new FakeElement();
    elements[id].textContent = JSON.stringify(value);
  };
  json("splits-config", { frequencies, areas: {}, splits });
  json("geojson-url", "/static/zdv.geojson");
  json("current-split", currentSplit);

  const geojson = {
    features: [{ properties: { id: 5, alt_lo: 270, alt_hi: 600 } }],
  };
  const view = { zoom: 6, center: "LatLng(39, -105)" };
  const map = {
    setView: () => map,
    on() {},
    removeLayer() {},
    getZoom: () => view.zoom,
    getCenter: () => view.center,
    invalidateSize: () => shown.sizeChecks++,
    fitBounds() {
      shown.fits++;
      view.zoom = 7;
    },
  };
  let resized;
  class ResizeObserver {
    constructor(callback) {
      resized = callback;
    }

    observe(element) {
      assert.equal(element, elements["split-map"]);
    }
  }
  const L = {
    map: () => map,
    tileLayer: () => ({ addTo() {} }),
    control: () => ({ addTo() {} }),
    geoJSON(data, options) {
      const polygons = data.features.filter(options.filter).map((feature) => {
        const polygon = {
          feature,
          getCenter: () => [39, -105],
          bindTooltip: (html) => shown.tooltips.push(html),
        };
        options.style(feature);
        options.onEachFeature(feature, polygon);
        return polygon;
      });
      return { addTo() {}, eachLayer: (fn) => polygons.forEach(fn) };
    },
    layerGroup: () => ({ addLayer() {}, addTo() {} }),
    marker: (latlng, options) => options,
    divIcon: (options) => {
      shown.labels.push(options.html);
      return options;
    },
    featureGroup: () => ({ getBounds: () => ({ pad: () => null }) }),
  };

  const context = vm.createContext({
    CARTO_KEY: "",
    L,
    bootstrap: { Modal: class {} },
    document: {
      getElementById: (id) => elements[id] ?? null,
      createElement: () => new FakeElement(),
    },
    window: { location: { search, href: `https://example.test/airspace/splits${search}` } },
    fetch: async () => ({ json: async () => geojson }),
    requestAnimationFrame() {},
    ResizeObserver,
    console: { error: (...args) => shown.errors.push(args.join(" ")) },
    URL,
    URLSearchParams,
    atob,
    btoa,
  });
  vm.runInContext(SOURCE, context, { filename: "static/splits.js" });
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(shown.errors, [], "the page logged an error");
  return { shown, elements, context, view, resize: () => resized() };
}

/// `?split=custom&config=` for this custom split, as the page's own links write it.
function customSplitQuery(split) {
  const config = Buffer.from(JSON.stringify(split)).toString("base64");
  return `?${new URLSearchParams({ split: "custom", config })}`;
}

test("a custom split's controller from the URL reaches the map as text, not HTML", async () => {
  const { shown } = await loadPage({
    search: customSplitQuery({ high: { [XSS]: [5] }, low: {} }),
  });
  assert.equal(shown.tooltips.length, 1);
  assert.equal(shown.labels.length, 1);
  const html = [...shown.tooltips, ...shown.labels];
  assert.deepEqual(
    html.filter((h) => h.includes("<img")),
    [],
    "raw HTML from the URL in the tooltip or sector label",
  );
  for (const h of html) {
    assert.ok(h.includes(XSS_TEXT), `the controller is missing: ${h}`);
  }
});

test("a controller and frequency show the same text as before", async () => {
  const { shown } = await loadPage({
    splits: { WEST: { high: { 17: [5] }, low: {} } },
    frequencies: { 17: { name: "Denver Center", freq: 132.0 } },
    currentSplit: "WEST",
  });
  assert.deepEqual(shown.tooltips, [
    "<strong>Sector 5</strong><br>Controller: 17<br>Denver Center 132.000",
  ]);
  assert.deepEqual(shown.labels, [
    '<div class="sector-label-content" style="text-align:center;line-height:1.1"><div>17</div><div class="sector-label-name"><small>Denver Center</small></div><div class="sector-label-frequency"><small>132.000</small></div></div>',
  ]);
});

test("a frequency name is printed as text", async () => {
  const { shown } = await loadPage({
    splits: { WEST: { high: { 17: [5] }, low: {} } },
    frequencies: { 17: { name: "A&B <i>", freq: 132.0 } },
    currentSplit: "WEST",
  });
  for (const html of [...shown.tooltips, ...shown.labels]) {
    assert.ok(html.includes("A&amp;B &lt;i&gt;"), html);
  }
});

test("the legend prints controllers as text", async () => {
  const { context, elements } = await loadPage({
    frequencies: { 17: { name: "Denver Center", freq: 132.0 } },
  });
  context.buildLegend([XSS, "17"]);
  const items = elements.legend.children[1].children.map((item) => item.innerHTML);
  assert.ok(!items[0].includes("<img"), `raw HTML in the legend: ${items[0]}`);
  assert.ok(items[0].endsWith(`Controller ${XSS_TEXT}`), items[0]);
  assert.ok(items[1].endsWith("17 — Denver Center 132.000"), items[1]);
});

test("a new size of the map redraws it and keeps all sectors in view, until the user moves it", async () => {
  const { shown, view, resize } = await loadPage({
    splits: { WEST: { high: { 17: [5] }, low: {} } },
    currentSplit: "WEST",
  });
  assert.equal(shown.fits, 1);

  resize();
  assert.equal(shown.sizeChecks, 1);
  assert.equal(shown.fits, 2, "the sectors were not fitted to the new size");

  view.zoom = 9;
  resize();
  assert.equal(shown.sizeChecks, 2);
  assert.equal(shown.fits, 2, "the user's own view was replaced");
});
