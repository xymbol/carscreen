// Runs beside the page: relays positions from the extension to page.js, which cannot reach the
// extension itself, and notes from page.js back to the extension's log.
let port = null;
window.addEventListener("message", (event) => {
  if (event.source === window && event.data && event.data.carscreenLog && port) {
    try {
      port.postMessage({ log: event.data.carscreenLog });
    } catch {
      port = null;
    }
  }
});

function connect() {
  try {
    port = chrome.runtime.connect();
  } catch {
    // The extension was reloaded or removed: this page's copy is orphaned until it reloads.
    port = null;
    return;
  }
  port.onMessage.addListener((message) => window.postMessage({ carscreen: message }, "*"));
  // The worker may restart; reconnect so positions keep coming.
  port.onDisconnect.addListener(() => {
    void chrome.runtime.lastError;
    port = null;
    window.postMessage({ carscreen: { stale: true } }, "*");
    setTimeout(connect, 1000);
  });
}
connect();
