// Runs in the page: answers navigator.geolocation with the car's position while a fresh fix
// comes from carscreen, and with the browser's own answer otherwise.
(() => {
  const geo = navigator.geolocation;
  if (!geo) return;
  const native = {
    get: geo.getCurrentPosition.bind(geo),
    watch: geo.watchPosition.bind(geo),
    clear: geo.clearWatch.bind(geo),
  };
  const FRESH_MS = 5000;
  let latest = null;
  const watches = new Map();
  let nextId = 1;
  // Desktop Google Maps never watches the position: each tap on "your location" asks once, and
  // answering that request again with later positions changes nothing (2026-11-29).

  const live = () => latest && Date.now() - latest.at < FRESH_MS;

  // What the page asks for, logged by the native host (browser-location.log), to see how a map
  // site uses location.
  const note = (what) => window.postMessage({ carscreenLog: `${location.host} ${what}` }, "*");
  const addListener = window.addEventListener;
  window.addEventListener = function (type, ...rest) {
    if (/orientation/i.test(type)) note(`listens for ${type}`);
    return addListener.call(this, type, ...rest);
  };

  // Same shape as the browser's own objects, so checks like instanceof still pass.
  function position(l) {
    const kmh = l.speed_kmh ?? null;
    const coordinates = {
      latitude: l.lat,
      longitude: l.lon,
      // No accuracy in NMEA: about 5 m per unit of HDOP.
      accuracy: l.hdop != null ? Math.max(5, l.hdop * 5) : 50,
      altitude: l.alt_m ?? null,
      altitudeAccuracy: null,
      heading: kmh != null && kmh > 1 && l.course_deg != null ? l.course_deg : null,
      speed: kmh != null ? kmh / 3.6 : null,
    };
    const coords = Object.create(GeolocationCoordinates.prototype);
    for (const [k, v] of Object.entries(coordinates)) Object.defineProperty(coords, k, { value: v, enumerable: true });
    Object.defineProperty(coords, "toJSON", { value: () => ({ ...coordinates }) });
    const pos = Object.create(GeolocationPosition.prototype);
    Object.defineProperty(pos, "coords", { value: coords, enumerable: true });
    Object.defineProperty(pos, "timestamp", { value: l.at, enumerable: true });
    Object.defineProperty(pos, "toJSON", { value: () => ({ coords: coords.toJSON(), timestamp: l.at }) });
    return pos;
  }

  function useNative(w) {
    if (w.nativeId == null) w.nativeId = native.watch(w.ok, w.err, w.options);
  }
  function useCar(w) {
    if (w.nativeId != null) {
      native.clear(w.nativeId);
      w.nativeId = null;
    }
  }

  window.addEventListener("message", (event) => {
    if (event.source !== window || !event.data || !event.data.carscreen) return;
    const m = event.data.carscreen;
    if (m.stale || !m.fix || m.lat == null || m.lon == null) {
      if (latest) {
        latest = null;
        for (const w of watches.values()) useNative(w);
      }
      return;
    }
    latest = { ...m, at: Date.now() };
    const p = position(latest);
    for (const w of watches.values()) {
      useCar(w);
      try {
        w.ok(p);
      } catch (e) {
        console.error(e);
      }
    }
  });

  geo.getCurrentPosition = function (ok, err, options) {
    note(`getCurrentPosition ${JSON.stringify(options || {})} car=${!!live()}`);
    if (live()) {
      const p = position(latest);
      setTimeout(() => ok(p), 0);
    } else {
      native.get(ok, err, options);
    }
  };
  geo.watchPosition = function (ok, err, options) {
    const id = nextId++;
    note(`watchPosition #${id} ${JSON.stringify(options || {})} car=${!!live()}`);
    const w = { ok, err, options, nativeId: null };
    watches.set(id, w);
    if (live()) {
      const p = position(latest);
      setTimeout(() => ok(p), 0);
    } else {
      useNative(w);
    }
    return id;
  };
  geo.clearWatch = function (id) {
    note(`clearWatch #${id}`);
    const w = watches.get(id);
    if (!w) return;
    useCar(w);
    watches.delete(id);
  };
})();
