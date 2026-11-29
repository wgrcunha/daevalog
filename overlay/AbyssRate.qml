import QtQuick

// Abyss points an hour while you fight: the rate, the session's gain, your
// total, and the points limit with the time to reach it at this rate (see
// MeterClient's abyss session). Shows from your first points and goes 5
// minutes after the last.
OverlayWidget {
    id: abyss

    required property var client
    title: "Abyss points"
    defaultPos: Qt.point(24, Math.round((screen ? screen.height : 1440) * 0.52))

    property real now: Date.now()
    Timer {
        interval: 1000
        repeat: true
        running: abyss.client.abyssLastMs > 0
        onTriggered: abyss.now = Date.now()
    }
    readonly property bool recent: client.abyssLastMs > 0 && now - client.abyssLastMs < 5 * 60 * 1000
    readonly property real ms: Math.max(now, client.abyssLastMs) - client.abyssStartMs
    // From the second gain on; the first opens the session, so it isn't timed.
    readonly property real perHour: ms > 0 ? (client.abyssGained - client.abyssFirst) / (ms / 3600000) : 0
    readonly property bool hasLimit: client.abyssLimit > 0 && client.abyssProgress >= 0
    readonly property real left: Math.max(0, client.abyssLimit - client.abyssProgress)

    // Sized by its text, which a wide font can stretch.
    Panel {

        Text {
            text: abyss.recent ? Theme.compact(abyss.perHour) + " AP/hour" : "Abyss points: shows while you earn them"
            color: abyss.recent ? Theme.text : Theme.dim
            font.pixelSize: abyss.recent ? Theme.fontLarge : Theme.fontSmall
            font.family: Theme.fontFamily
            font.bold: abyss.recent
            font.features: { "tnum": 1 }
        }
        Text {
            visible: abyss.recent
            text: "Counting " + Theme.duration(abyss.ms) + "  ·  +" + Theme.compact(abyss.client.abyssGained) + "  ·  " + Theme.compact(abyss.client.abyssBalance) + " total"
            color: Theme.dim
            font.pixelSize: Theme.fontSmall
            font.family: Theme.fontFamily
            font.features: { "tnum": 1 }
        }
        Text {
            visible: abyss.recent && abyss.hasLimit
            text: "Limit " + Theme.compact(abyss.client.abyssProgress) + " / " + Theme.compact(abyss.client.abyssLimit) + "  ·  "
                + (abyss.left <= 0 ? "reached" : "in " + (abyss.perHour > 0 ? "~" + Theme.duration(abyss.left / abyss.perHour * 3600000) : "–"))
            color: abyss.left <= 0 ? Theme.good : Theme.dim
            font.pixelSize: Theme.fontSmall
            font.family: Theme.fontFamily
            font.features: { "tnum": 1 }
        }
    }
}
