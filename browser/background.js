// Holds the native helper's connection (tools/browser-location-host.py) and passes each
// position on to the open map tabs. An open native port keeps this worker alive.
const HOST = "io.github.xymbol.carscreen";
const tabs = new Set();
let latest = null;
let native = null;

function post(port, message) {
  try {
    port.postMessage(message);
    return true;
  } catch {
    return false;
  }
}

function send(message) {
  for (const port of tabs) if (!post(port, message)) tabs.delete(port);
}

function connect() {
  const port = chrome.runtime.connectNative(HOST);
  native = port;
  port.onMessage.addListener((message) => {
    latest = message.stale ? null : message;
    send(message);
  });
  port.onDisconnect.addListener(() => {
    const why = chrome.runtime.lastError;
    if (why) console.warn("native host:", why.message);
    native = null;
    latest = null;
    send({ stale: true });
    setTimeout(connect, 2000);
  });
}

chrome.runtime.onConnect.addListener((port) => {
  tabs.add(port);
  port.onMessage.addListener((message) => {
    if (message.log && native) post(native, message);
  });
  if (latest) post(port, latest);
  port.onDisconnect.addListener(() => {
    void chrome.runtime.lastError;
    tabs.delete(port);
  });
});

connect();
