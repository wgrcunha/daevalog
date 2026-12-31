import QtQuick
import Quickshell

// Your Light of Protection is off (Cleric): in an instance, or in a fight
// elsewhere (daemon/src/buffs.rs decides). Stays up until the buff is back or
// it's closed. Turned off on the app's Notifications page.
OverlayWidget {
    id: alert

    required property var client
    title: "Light of Protection alert"
    // Takes clicks while it's up, for its ✕.
    interactive: active
    readonly property int width_: Math.round(380 * Theme.scale)
    defaultPos: Qt.point(Math.round((screen ? screen.width : 2560) / 2 - width_ / 2), Math.round(326 * hud))

    readonly property bool missing: client.protectionMissing
    // Closed with its ✕, until the buff has been back.
    property bool dismissed: false
    property bool testing: false
    readonly property bool due: missing && settings.notifyProtection && !dismissed
    readonly property bool active: due || testing

    function test() {
        testing = true;
        testTimer.restart();
        chime();
    }
    function close() {
        testing = false;
        dismissed = missing;
    }
    function chime() {
        if (settings.protectionSound) Quickshell.execDetached(["sh", "-c", 'pw-play "$0" 2>/dev/null || paplay "$0"', Quickshell.shellDir + "/sounds/cube.wav"]);
    }

    onMissingChanged: if (!missing) dismissed = false
    onDueChanged: if (due) chime()
    Timer {
        id: testTimer
        interval: 10000
        onTriggered: alert.testing = false
    }

    Panel {
        width: alert.width_
        border.color: alert.active ? Qt.alpha(Theme.bad, 0.7) : Theme.panelEdge

        // Something to place in Customize while there's no alert.
        Text {
            visible: !alert.active
            text: "The Light of Protection alert shows here"
            color: Theme.dim
            font.pixelSize: Theme.fontSmall
            font.family: Theme.fontFamily
        }

        Row {
            visible: alert.active
            spacing: Theme.pad
            Image {
                id: icon
                width: Math.round(28 * Theme.scale)
                height: width
                anchors.verticalCenter: parent.verticalCenter
                fillMode: Image.PreserveAspectFit
                smooth: true
                mipmap: true
                source: Qt.resolvedUrl("icons/CLERIC.png")
            }
            Column {
                width: alert.width_ - Theme.pad * 4 - icon.width - close.width
                Text {
                    width: parent.width
                    text: "Light of Protection is off"
                    elide: Text.ElideRight
                    color: Theme.text
                    font.pixelSize: Theme.fontLarge
                    font.family: Theme.fontFamily
                    font.bold: true
                }
                Text {
                    width: parent.width
                    text: "Turn it back on"
                    elide: Text.ElideRight
                    color: Theme.dim
                    font.pixelSize: Theme.fontSmall
                    font.family: Theme.fontFamily
                }
            }
            CloseX {
                id: close
                onClicked: alert.close()
            }
        }
    }
}
