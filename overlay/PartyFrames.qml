import QtQuick

// Party frames (daemon/src/party.rs): each member's HP, Light of Protection and your other buffs. Display only.
OverlayWidget {
    id: frames

    required property var client
    title: "Party frames"
    readonly property int perColumn: 5
    readonly property int frameWidth: Math.round(180 * Theme.scale)
    readonly property int iconSize: Math.round(18 * Theme.scale)
    defaultPos: Qt.point(432, Math.round(544 * hud))

    readonly property var members: client.party
    readonly property bool active: members.length > 1

    property double now: Date.now()
    Timer {
        interval: 500
        repeat: true
        triggeredOnStart: true
        running: frames.visible && frames.active
        onTriggered: frames.now = Date.now()
    }

    function fraction(m) {
        return m.hp >= 0 && m.maxHp > 0 ? Math.min(1, m.hp / m.maxHp) : 0;
    }
    function hpText(m) {
        if (m.dead) return "dead";
        if (m.hp < 0) return "HP unknown";
        if (m.maxHp <= 0) return Theme.compact(m.hp);
        return Theme.compact(m.hp) + "  " + (m.maxIsApproximate ? "~" : "") + Math.round(fraction(m) * 100) + "%";
    }
    function timeLeft(endMs, now) {
        if (endMs === null || endMs <= now) return "";
        const s = Math.ceil((endMs - now) / 1000);
        return s < 60 ? String(s) : Math.floor(s / 60) + "m";
    }
    // Some buffs name an icon variant the CDN doesn't have; the skill's own is there.
    function plainIcon(url) {
        return url.replace(/(_SKILL_\d+)_\w+\.png$/, "$1.png");
    }

    component BuffIcon: Rectangle {
        id: buff
        property string icon: ""
        property var endMs: null
        property bool off: false
        width: frames.iconSize
        height: width
        radius: 3
        color: Theme.rowBg
        border.width: off ? 2 : 0
        border.color: Theme.bad
        Image {
            id: image
            property bool plain: false
            readonly property string wanted: buff.icon
            onWantedChanged: plain = false
            anchors.fill: parent
            anchors.margins: 1
            opacity: buff.off ? 0.35 : 1
            smooth: true
            mipmap: true
            source: plain ? frames.plainIcon(wanted) : wanted
            onStatusChanged: if (status === Image.Error && !plain && frames.plainIcon(wanted) !== wanted) Qt.callLater(() => image.plain = true)
        }
        Text {
            anchors.right: parent.right
            anchors.bottom: parent.bottom
            text: frames.timeLeft(buff.endMs, frames.now)
            color: Theme.text
            style: Text.Outline
            styleColor: Qt.rgba(0, 0, 0, 0.85)
            font.pixelSize: Math.round(10 * Theme.scale)
            font.family: Theme.fontFamily
            font.bold: true
            font.features: { "tnum": 1 }
        }
    }

    Panel {
        width: frames.active ? grid.implicitWidth + Theme.pad * 2 : Math.round(260 * Theme.scale)

        // Something to place in Customize while you're alone.
        Text {
            visible: !frames.active
            text: "Party frames: shows while you're in a party"
            color: Theme.dim
            font.pixelSize: Theme.fontSmall
            font.family: Theme.fontFamily
        }

        Grid {
            id: grid
            visible: frames.active
            flow: Grid.TopToBottom
            rows: Math.min(frames.perColumn, Math.max(1, frames.members.length))
            spacing: Math.round(4 * Theme.scale)

            Repeater {
                // By count, so a new HP updates the frames in place.
                model: frames.active ? frames.members.length : 0

                Rectangle {
                    id: frame
                    required property int index
                    readonly property var m: frames.members[index] || ({ name: "", hp: -1, maxHp: 0, buffs: [], protection: "unknown", protectionIcon: null, dead: false, away: false, jobKey: "" })
                    width: frames.frameWidth
                    height: content.implicitHeight + Math.round(8 * Theme.scale)
                    radius: 4
                    color: Theme.rowBg
                    opacity: m.away ? 0.5 : 1

                    Column {
                        id: content
                        x: Math.round(5 * Theme.scale)
                        y: Math.round(4 * Theme.scale)
                        width: parent.width - x * 2
                        spacing: Math.round(3 * Theme.scale)

                        Item {
                            width: parent.width
                            height: Math.round(16 * Theme.scale)
                            Image {
                                id: classIcon
                                anchors.verticalCenter: parent.verticalCenter
                                width: frame.m.jobKey ? Math.round(14 * Theme.scale) : 0
                                height: Math.round(14 * Theme.scale)
                                fillMode: Image.PreserveAspectFit
                                smooth: true
                                mipmap: true
                                source: frame.m.jobKey ? Qt.resolvedUrl("icons/" + frame.m.jobKey + ".png") : ""
                            }
                            Text {
                                anchors.left: classIcon.right
                                anchors.leftMargin: frame.m.jobKey ? Math.round(4 * Theme.scale) : 0
                                anchors.right: awayTag.left
                                anchors.verticalCenter: parent.verticalCenter
                                elide: Text.ElideRight
                                text: frame.m.name || (frame.m.isLocal ? "You" : "Party member")
                                color: frame.m.jobKey ? Theme.jobColor(frame.m.jobKey) : Theme.text
                                font.pixelSize: Theme.fontNormal
                                font.family: Theme.fontFamily
                                font.bold: !!frame.m.isLocal
                            }
                            Text {
                                id: awayTag
                                anchors.right: parent.right
                                anchors.verticalCenter: parent.verticalCenter
                                width: frame.m.away ? implicitWidth : 0
                                visible: frame.m.away
                                text: "away"
                                color: Theme.dim
                                font.pixelSize: Theme.fontSmall
                                font.family: Theme.fontFamily
                            }
                        }

                        Rectangle {
                            width: parent.width
                            height: Math.round(14 * Theme.scale)
                            radius: 3
                            color: frame.m.hp < 0 && !frame.m.dead ? Theme.rowBg : Theme.hpBack
                            Rectangle {
                                width: parent.width * frames.fraction(frame.m)
                                height: parent.height
                                radius: 3
                                color: Theme.hp
                            }
                            Text {
                                anchors.centerIn: parent
                                text: frames.hpText(frame.m)
                                color: frame.m.dead ? Theme.bad : frame.m.hp < 0 ? Theme.dim : Theme.text
                                style: Text.Outline
                                styleColor: Qt.rgba(0, 0, 0, 0.6)
                                font.pixelSize: Theme.fontSmall
                                font.family: Theme.fontFamily
                                font.features: { "tnum": 1 }
                            }
                        }

                        // Always there, so frames don't jump as buffs come and go.
                        Row {
                            width: parent.width
                            height: frames.iconSize
                            spacing: Math.round(3 * Theme.scale)
                            BuffIcon {
                                visible: frame.m.protection !== "unknown"
                                off: frame.m.protection === "off"
                                icon: frame.m.protectionIcon ? frame.m.protectionIcon.icon : ""
                                endMs: frame.m.protectionIcon ? frame.m.protectionIcon.endMs : null
                            }
                            Repeater {
                                model: frame.m.buffs.length
                                BuffIcon {
                                    required property int index
                                    readonly property var b: frame.m.buffs[index] || ({ icon: "", endMs: null })
                                    icon: b.icon
                                    endMs: b.endMs
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
