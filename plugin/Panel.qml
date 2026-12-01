import QtQuick
import Quickshell
import qs.Commons
import qs.Commons as Commons
import qs.Ui

// Carscreen popup: the "connect to my cars" switch, the session, the known cars and pairing.
// Everything comes from the host widget's copy of the daemon's state, and every button sends
// a command through it (libs/control/SPEC.md).
Panel {
  id: root
  moduleName: "io.github.xymbol.carscreen"
  ipcTarget: "io.github.xymbol.carscreen"
  manageIpc: false

  property var anchorItem: null
  property var hostWidget: null
  readonly property var barIdentity: hostWidget || root

  readonly property string fg: bar && bar.barForeground ? bar.barForeground : Commons.Color.foreground
  readonly property string fontFam: bar && bar.fontFamily ? bar.fontFamily : Style.font.family

  readonly property var tr: hostWidget ? hostWidget.tr : null
  function t(key) { return tr ? tr.t(key) : key }

  readonly property var snap: hostWidget ? hostWidget.snap : null
  readonly property string carState: hostWidget ? hostWidget.carState : "down"
  readonly property string sessionState: hostWidget ? hostWidget.sessionState : "down"
  readonly property var session: snap ? snap.session : null
  readonly property var cars: snap ? snap.cars : []
  readonly property var pairing: snap ? snap.pairing : null
  readonly property bool idle: sessionState === "off" || sessionState === "error"
  readonly property bool pairingActive: !!pairing && ["discoverable", "confirm", "finishing"].indexOf(pairing.state) >= 0

  // Seconds left in a pairing step; ticks only while one is counting down.
  property real clock: Date.now() / 1000
  Timer {
    interval: 1000
    repeat: true
    running: root.opened && !!root.pairing && root.pairing.until !== undefined
    onTriggered: root.clock = Date.now() / 1000
  }
  function remaining() {
    if (!pairing || pairing.until === undefined) return ""
    var s = Math.max(0, Math.round(pairing.until - clock))
    return Math.floor(s / 60) + ":" + ("0" + (s % 60)).slice(-2)
  }

  // Forget asks for a second click within 3 s.
  property string forgetArmed: ""
  Timer { id: forgetDisarm; interval: 3000; onTriggered: root.forgetArmed = "" }
  function forget(id) {
    if (root.forgetArmed === id) {
      root.forgetArmed = ""
      send({ cmd: "forget_car", car: id })
    } else {
      root.forgetArmed = id
      forgetDisarm.restart()
    }
  }

  function send(obj) { if (hostWidget) hostWidget.send(obj) }

  function carLine(car) {
    if (session && session.car && session.car.id === car.id && sessionState !== "off")
      return t("car.connected")
    if (car.last_seen === null || car.last_seen === undefined) return t("car.never")
    var d = new Date(car.last_seen * 1000)
    return t("car.lastSeen").arg(d.toLocaleDateString(Qt.locale(Commons.I18n.formatLocale), Locale.ShortFormat))
  }

  function pairingText() {
    if (!pairing) return ""
    switch (pairing.state) {
    case "discoverable": return t("pair.discoverable").arg(remaining())
    case "confirm": return t("pair.confirm").arg(pairing.car_name || "")
    case "finishing": return t("pair.finishing").arg(pairing.car_name || "")
    case "done": return t("pair.done").arg(pairing.car ? pairing.car.name : "")
    case "failed":
      var r = ["timeout", "rejected", "cancelled"].indexOf(pairing.reason) >= 0 ? pairing.reason : "other"
      return t("pair.failed." + r)
    }
    return ""
  }

  function uplinkText() {
    if (!snap) return ""
    var u = snap.uplink
    if (!u || u.kind === "none") return t("uplink.none")
    return t("uplink.via").arg(u.name || u.interface || u.kind)
  }

  function open() { root.controller.show() }
  function openFromHotkey() { root.open() }
  function close() { root.controller.hide() }
  function toggle() { if (root.opened) root.close(); else root.open() }
  function switchPanel(direction) {
    if (root.bar && typeof root.bar.switchPanelFrom === "function")
      return root.bar.switchPanelFrom(root.barIdentity, direction)
    return false
  }

  component Caption: Text {
    width: parent ? parent.width : implicitWidth
    textFormat: Text.PlainText
    wrapMode: Text.WordWrap
    color: root.fg
    opacity: 0.7
    font.family: root.fontFam
    font.pixelSize: Style.font.caption
  }

  KeyboardPanel {
    id: panel
    anchorItem: root.anchorItem
    owner: root.barIdentity
    bar: root.bar
    open: root.opened
    focusTarget: keyCatcher
    contentWidth: panel.fittedContentWidth(Style.space(340) + panel.verticalContentInset)
    contentHeight: panel.fittedContentHeight(body.implicitHeight)

    PanelKeyCatcher {
      id: keyCatcher
      anchors.fill: parent
      onCloseRequested: root.close()
      onTabRequested: function(direction) { root.switchPanel(direction) }

      Column {
        id: body
        width: parent.width
        spacing: Style.space(10)

        PanelHero {
          width: parent.width
          title: root.t("title")
          meta: root.hostWidget ? root.hostWidget.label(root.carState) : ""
          foreground: root.fg
          fontFamily: root.fontFam
          iconOpacity: ["missing", "down", "off"].indexOf(root.carState) >= 0 ? 0.5 : 1.0
          iconComponent: Component {
            Text {
              textFormat: Text.PlainText
              text: root.hostWidget ? root.hostWidget.icons[root.carState] : ""
              color: root.fg
              font.family: root.fontFam
              font.pixelSize: Style.font.display
            }
          }
          trailingControl: Component {
            ToggleSwitch {
              visible: !!root.snap
              checked: !!root.snap && root.snap.auto_connect === true
              foreground: root.fg
              onToggled: root.send({ cmd: "set_auto_connect", on: !(root.snap && root.snap.auto_connect) })
            }
          }
        }

        Caption {
          text: root.carState === "missing" ? root.t("missing.detail")
            : !root.snap ? root.t("down.detail")
            : (root.snap.session.detail || (root.snap.auto_connect ? root.t("autoConnect.on") : root.t("autoConnect.off")))
        }

        Button {
          visible: root.carState === "missing"
          text: root.t("missing.get")
          iconText: "\u{F03CC}"
          foreground: root.fg; fontFamily: root.fontFam; bordered: true
          onClicked: { root.hostWidget.openProject(); root.close() }
        }

        Button {
          visible: root.carState === "down"
          text: root.t("down.start")
          foreground: root.fg; fontFamily: root.fontFam; bordered: true
          onClicked: root.hostWidget.startDaemon()
        }

        Row {
          spacing: Style.space(6)
          visible: !!root.snap && root.sessionState !== "off" && root.sessionState !== "stopping"
          Button {
            visible: root.sessionState === "borrowed"
            text: root.t("action.takeBack")
            foreground: root.fg; fontFamily: root.fontFam; bordered: true
            onClicked: root.send({ cmd: "take_screen" })
          }
          Button {
            text: root.sessionState === "error" ? root.t("action.clearError") : root.t("action.disconnect")
            foreground: root.fg; fontFamily: root.fontFam; bordered: true
            onClicked: root.send({ cmd: "disconnect" })
          }
        }

        PanelSectionHeader { visible: !!root.snap; text: root.t("cars.header"); foreground: root.fg; fontFamily: root.fontFam }

        Caption { visible: !!root.snap && root.cars.length === 0; text: root.t("cars.empty") }

        Column {
          width: parent.width
          visible: !!root.snap && root.cars.length > 0
          spacing: Style.space(2)
          Repeater {
            model: root.cars
            Item {
              width: parent.width
              height: carButton.implicitHeight
              Button {
                id: carButton
                anchors.left: parent.left
                anchors.right: forgetButton.left
                anchors.rightMargin: Style.space(4)
                leftAlign: true
                text: modelData.name + "  ·  " + root.carLine(modelData)
                tooltipText: root.idle && !root.pairingActive ? root.t("car.connect").arg(modelData.name) : ""
                selected: !!root.session && !!root.session.car && root.session.car.id === modelData.id
                foreground: root.fg
                fontFamily: root.fontFam
                onClicked: if (root.idle && !root.pairingActive) root.send({ cmd: "connect", car: modelData.id })
              }
              PanelActionButton {
                id: forgetButton
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                iconText: "\u{F01B4}"
                tooltipText: (root.forgetArmed === modelData.id ? root.t("car.forgetAgain") : root.t("car.forget")).arg(modelData.name)
                foreground: root.fg
                fontFamily: root.fontFam
                outlined: root.forgetArmed === modelData.id
                onClicked: root.forget(modelData.id)
              }
            }
          }
        }

        Button {
          visible: !!root.snap && !root.pairingActive && root.idle
          text: root.t("pair.start")
          iconText: "\u{F0415}"
          foreground: root.fg; fontFamily: root.fontFam; bordered: true
          onClicked: root.send({ cmd: "pair_start" })
        }

        Column {
          width: parent.width
          visible: !!root.pairing
          spacing: Style.space(6)

          Caption { text: root.pairingText(); opacity: 1.0; font.pixelSize: Style.font.body }

          Text {
            visible: !!root.pairing && root.pairing.state === "confirm"
            textFormat: Text.PlainText
            text: root.pairing && root.pairing.code ? String(root.pairing.code).replace(/^(\d{3})(\d{3})$/, "$1 $2") : ""
            color: root.fg
            font.family: root.fontFam
            font.pixelSize: Style.font.display
            font.bold: true
          }

          Row {
            spacing: Style.space(6)
            Button {
              visible: !!root.pairing && root.pairing.state === "confirm"
              text: root.t("pair.accept")
              foreground: root.fg; fontFamily: root.fontFam; bordered: true
              onClicked: root.send({ cmd: "pair_accept" })
            }
            Button {
              visible: !!root.pairing && root.pairing.state === "confirm"
              text: root.t("pair.reject")
              foreground: root.fg; fontFamily: root.fontFam; bordered: true
              onClicked: root.send({ cmd: "pair_reject" })
            }
            Button {
              visible: root.pairingActive
              text: root.t("pair.cancel")
              foreground: root.fg; fontFamily: root.fontFam; bordered: true
              onClicked: root.send({ cmd: "pair_cancel" })
            }
          }
        }

        Caption { visible: !!root.hostWidget && root.hostWidget.lastError !== ""; text: root.hostWidget ? root.hostWidget.lastError : "" }

        Caption { visible: !!root.snap; text: root.uplinkText(); opacity: 0.5 }
      }
    }
  }
}
