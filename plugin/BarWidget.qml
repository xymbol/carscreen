import QtQuick
import Quickshell
import Quickshell.Io
import qs.Commons
import qs.Commons as Commons
import qs.Ui

// Car screen status in the bar. It is a client of the carscreen daemon's control socket
// (libs/control/SPEC.md): it keeps the daemon's latest state for itself and the popup, and
// sends the popup's commands. With no daemon it says whether carscreen is not installed (the
// widget alone, from `omarchy plugin add`) or not running.
BarWidget {
  id: root
  moduleName: "io.github.xymbol.carscreen"

  Commons.Translations { id: strings; directory: Qt.resolvedUrl("i18n") }
  readonly property var tr: strings

  readonly property string socketPath: (Quickshell.env("XDG_RUNTIME_DIR") || ("/run/user/" + Quickshell.env("UID"))) + "/carscreen/control.sock"

  // The daemon's latest state (the spec's `state` event), or null while it is not running.
  property var snap: null
  property int nextId: 1
  // The last command the daemon refused, shown in the popup.
  property string lastError: ""

  // Whether carscreen itself is on this computer (its user service exists); checked while the
  // daemon cannot be reached. True until known, so a slow check never shows "not installed".
  property bool installed: true
  readonly property string projectUrl: "https://github.com/xymbol/carscreen"

  readonly property string sessionState: snap ? String(snap.session.state) : "down"
  // What the bar shows: the session state, with "off" split by the auto-connect switch.
  readonly property string carState: {
    if (!snap) return installed ? "down" : "missing"
    var s = sessionState
    if (s === "off") return snap.auto_connect ? "waiting" : "off"
    return (s in icons) ? s : "busy"
  }

  // Material Design Icons from the Nerd Font: md-car_off, md-car, md-car_connected.
  readonly property var icons: ({
    "missing": "\u{F0E1C}",
    "down": "\u{F0E1C}",
    "off": "\u{F0E1C}",
    "waiting": "\u{F010B}",
    "found": "\u{F010B}",
    "connecting": "\u{F010B}",
    "on_screen": "\u{F010D}",
    "borrowed": "\u{F010B}",
    "stopping": "\u{F010B}",
    "error": "\u{F0E1C}",
    "busy": "\u{F010B}"
  })

  function label(s) { return strings.t("state." + s) }

  function send(obj) {
    if (!control.connected) return false
    obj.id = root.nextId++
    control.write(JSON.stringify(obj) + "\n")
    control.flush()
    return true
  }

  function receive(line) {
    var msg = null
    try { msg = JSON.parse(line) } catch (e) { return }
    if (!msg || typeof msg !== "object") return
    if (msg.event === "state" && msg.session && Array.isArray(msg.cars)) {
      root.snap = msg
    } else if (msg.event === "reply" && msg.ok === false && msg.cmd !== "hello") {
      root.lastError = msg.error && typeof msg.error.message === "string" ? msg.error.message : ""
    } else if (msg.event === "reply" && msg.ok === true) {
      root.lastError = ""
    }
  }

  Socket {
    id: control
    path: root.socketPath
    parser: SplitParser { onRead: function(data) { root.receive(data) } }
    onConnectionStateChanged: {
      if (connected) {
        root.send({ cmd: "hello", client: "bar", role: "user" })
      } else {
        root.snap = null
      }
    }
  }

  function startDaemon() { if (root.bar) root.bar.run("systemctl --user start carscreen.service") }
  function openProject() { if (root.bar) root.bar.run("xdg-open " + root.projectUrl) }

  Process {
    id: installCheck
    command: ["systemctl", "--user", "cat", "carscreen.service"]
    stdout: StdioCollector {}
    stderr: StdioCollector {}
    onExited: function(code) { root.installed = code === 0 }
  }
  Timer {
    interval: 15000
    running: !control.connected
    repeat: true
    triggeredOnStart: true
    onTriggered: if (!installCheck.running) installCheck.running = true
  }

  // Look for the daemon every 3 s while it is not there.
  Timer {
    interval: 3000
    running: !control.connected
    repeat: true
    triggeredOnStart: true
    onTriggered: control.connected = true
  }

  // The popup (Panel.qml), loaded once and handed the bar and this widget.
  function injectPanel() {
    var target = panelLoader.item
    if (!target) return
    if ("bar" in target) target.bar = root.bar
    if ("settings" in target) target.settings = root.settings
    if ("anchorItem" in target) target.anchorItem = button
    if ("hostWidget" in target) target.hostWidget = root
  }
  function togglePanel() { if (panelLoader.item) panelLoader.item.toggle() }

  // Shape contract for the bar's popout routing.
  readonly property bool opened: panelLoader.item ? panelLoader.item.opened === true : false
  readonly property bool popoutSwitchClosing: panelLoader.item ? panelLoader.item.popoutSwitchClosing === true : false
  function open() { if (panelLoader.item) panelLoader.item.open() }
  function close() { if (panelLoader.item) panelLoader.item.close() }
  function closeForPopoutSwitch() { if (panelLoader.item) panelLoader.item.closeForPopoutSwitch() }

  onBarChanged: injectPanel()
  onSettingsChanged: injectPanel()

  Loader {
    id: panelLoader
    active: true
    source: Qt.resolvedUrl("Panel.qml")
    visible: false
    onLoaded: { root.injectPanel(); Qt.callLater(root.injectPanel) }
  }

  IpcHandler {
    target: "io.github.xymbol.carscreen"
    function toggle(): void { root.togglePanel() }
    function open(): void { root.open() }
    function close(): void { root.close() }
  }

  implicitWidth: button.implicitWidth
  implicitHeight: button.implicitHeight

  WidgetButton {
    id: button
    anchors.fill: parent
    bar: root.bar
    text: root.icons[root.carState]
    active: root.carState === "error"
    dimmed: root.carState === "down" || root.carState === "off"
    tooltipText: strings.t("tooltip").arg(root.label(root.carState))
      + (root.snap && root.snap.session.detail ? "\n" + root.snap.session.detail : "")
    onPressed: function(b) { if (b === Qt.LeftButton) root.togglePanel() }
  }
}
