import QtQuick

// Ranked players on the current target: DPS, damage, share and crit rate, their healing, or both.
OverlayWidget {
    id: meter

    required property var client
    title: "DPS meter"
    // Lifted on short screens so the skills widget still fits under it (556 = gap + its height).
    defaultPos: Qt.point(24, Math.min(Math.round(544 * hud), (screen ? screen.height : 1440) - 556))

    readonly property int width_: Math.round(390 * Theme.scale)
    readonly property string metric: settings.meterMetric
    readonly property bool twoRates: metric === "dpsHps"
    readonly property var ranked: rankBy(client.players, metric)
    readonly property var rows: ranked.slice(0, settings.maxRows)
    readonly property real topAmount: rows.length ? Math.max(1, amount(rows[0], metric)) : 1
    readonly property var localRow: ranked.find(p => p.isLocal)

    function amount(p, metric) { return metric === "hps" ? p.heal : p.damage; }
    // The daemon already ranks by damage.
    function rankBy(players, metric) {
        if (metric !== "hps") return players;
        return players.filter(p => p.heal > 0).sort((a, b) => b.heal - a.heal || a.id - b.id);
    }

    // A click on a row (edit mode, or in game with "Drag widgets in game") shows that player's skills.
    onTapped: (x, y) => {
        const i = Math.floor((y - list.y - Theme.pad) / (Theme.rowHeight + list.spacing));
        if (i >= 0 && i < rows.length) client.focus(rows[i].isLocal ? null : rows[i].id);
    }

    Panel {
        width: meter.width_

        // Header: mode, target, timer
        Item {
            width: meter.width_ - Theme.pad * 2
            height: Math.round(18 * Theme.scale)
            Text {
                anchors.left: parent.left
                anchors.verticalCenter: parent.verticalCenter
                width: parent.width - timer.width - Theme.pad
                elide: Text.ElideRight
                text: {
                    const t = meter.client.target;
                    if (!meter.client.connected) return "Meter daemon not running";
                    return t && t.name ? t.name : modeName(meter.client.state ? meter.client.state.targetMode : "");
                }
                color: Theme.text
                font.pixelSize: Theme.fontNormal
                font.family: Theme.fontFamily
                font.bold: true

                function modeName(m) {
                    return ({ bossTargets: "Boss", lastHitByMe: "My target", mostDamage: "Most damaged",
                              mostRecent: "Most recent", allTargets: "All targets", trainTargets: "Training dummy" })[m] || "Meter";
                }
            }
            Text {
                id: timer
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                text: meter.client.state ? Theme.duration(meter.client.state.battleTimeMs) : "-:--"
                color: Theme.dim
                font.pixelSize: Theme.fontNormal
                font.family: Theme.fontFamily
                font.features: { "tnum": 1 }
            }
        }

        // Party total, the headline number: DPS (or HPS) big, the amount and deaths beside it.
        Item {
            visible: meter.rows.length > 0
            width: meter.width_ - Theme.pad * 2
            height: Math.round(30 * Theme.scale)
            Text {
                id: partyDps
                anchors.left: parent.left
                anchors.verticalCenter: parent.verticalCenter
                text: meter.metric === "damage" ? Theme.compact(meter.client.totalDamage)
                    : Theme.compact(meter.metric === "hps" ? meter.client.totalHps : meter.client.totalDps) + "/s"
                color: Theme.text
                font.pixelSize: Math.round(24 * Theme.scale)
                font.family: Theme.fontFamily
                font.bold: true
                font.features: { "tnum": 1 }
            }
            Text {
                anchors.left: partyDps.right
                anchors.leftMargin: Theme.pad
                anchors.baseline: partyDps.baseline
                id: partyLabel
                text: meter.twoRates ? "DPS" : "party " + ({ damage: "damage", hps: "HPS" }[meter.metric] || "DPS")
                color: Theme.faint
                font.pixelSize: Theme.fontSmall
                font.family: Theme.fontFamily
            }
            Text {
                id: partyHps
                visible: meter.twoRates
                anchors.left: partyLabel.right
                anchors.leftMargin: Theme.pad * 2
                anchors.baseline: partyDps.baseline
                text: Theme.compact(meter.client.totalHps) + "/s"
                color: Theme.text
                font: partyDps.font
            }
            Text {
                visible: meter.twoRates
                anchors.left: partyHps.right
                anchors.leftMargin: Theme.pad
                anchors.baseline: partyDps.baseline
                text: "HPS"
                color: Theme.faint
                font: partyLabel.font
            }
            Text {
                anchors.right: parent.right
                anchors.baseline: partyDps.baseline
                text: {
                    const n = meter.client.totalDeaths;
                    const deaths = n + (n === 1 ? " death" : " deaths");
                    return meter.metric === "damage" || meter.twoRates ? deaths
                         : meter.metric === "hps" ? deaths + "   " + Theme.compact(meter.client.totalHeal) + " healed"
                         : deaths + "   " + Theme.compact(meter.client.totalDamage) + " total";
                }
                color: Theme.dim
                font.pixelSize: Theme.fontSmall
                font.family: Theme.fontFamily
                font.features: { "tnum": 1 }
            }
        }

        MeterHeader {
            metric: meter.metric
            visible: meter.rows.length > 0
            width: meter.width_ - Theme.pad * 2
        }

        Column {
            id: list
            spacing: Math.round(2 * Theme.scale)

            Repeater {
                model: meter.rows
                PlayerBar {
                    metric: meter.metric
                    required property var modelData
                    required property int index
                    width: meter.width_ - Theme.pad * 2
                    player: modelData
                    rank: index + 1
                    fraction: meter.amount(modelData, meter.metric) / meter.topAmount
                    focused: meter.client.state && meter.client.state.skillsOf === modelData.id && !modelData.isLocal
                }
            }

            // You, when you are below the cut.
            PlayerBar {
                metric: meter.metric
                visible: meter.localRow !== undefined && !meter.rows.some(r => r.isLocal)
                width: meter.width_ - Theme.pad * 2
                player: meter.localRow || null
                rank: meter.ranked.indexOf(meter.localRow) + 1
                fraction: meter.localRow ? meter.amount(meter.localRow, meter.metric) / meter.topAmount : 0
            }

            Text {
                visible: meter.metric === "hps" && meter.rows.length > 0
                text: meter.client.overhealCoverage > 0
                    ? "Overheal is an estimate, from " + Theme.percent(meter.client.overhealCoverage, 0) + " of the healing"
                    : "No overheal estimate: nobody healed has a known max HP"
                color: Theme.faint
                font.pixelSize: Theme.fontSmall
                font.family: Theme.fontFamily
            }

            Text {
                visible: meter.rows.length === 0
                text: {
                    const c = meter.client.capture;
                    if (!meter.client.connected) return "Start aion2-meterd (systemctl --user start aion2-meterd)";
                    if (c && c.error) return "Capture error — see the status widget";
                    if (c && !c.gameRunning) return "Waiting for AION 2…";
                    if (c && !c.locked) return "Waiting for game traffic…";
                    return meter.metric === "hps" ? "No healing yet" : "No damage yet";
                }
                color: Theme.faint
                font.pixelSize: Theme.fontSmall
                font.family: Theme.fontFamily
            }
        }
    }
}
