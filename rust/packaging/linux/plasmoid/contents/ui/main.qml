import QtCore
import QtQuick
import QtQuick.Layouts
import org.kde.plasma.plasmoid
import org.kde.plasma.core as PlasmaCore
import org.kde.kirigami as Kirigami

PlasmoidItem {
    id: root
    preferredRepresentation: compactRepresentation

    property string topLabel: "5H"
    property string topValue: "--"
    property string bottomLabel: "WK"
    property string bottomValue: "--"
    property string spendValue: "$0.00"
    property int runningAgents: 0
    property string tooltipText: "Antigravity Usage Monitor"
    property string accentHex: "#4F8CFF"

    toolTipMainText: "Antigravity Usage Monitor"
    toolTipSubText: tooltipText

    function statusUrl() {
        var runtimeUrl = StandardPaths.writableLocation(StandardPaths.RuntimeLocation);
        var base = runtimeUrl ? runtimeUrl.toString() : "file:///run/user/1000";
        if (base.indexOf("file://") !== 0) {
            base = "file://" + base;
        }
        return base.replace(/\/$/, "") + "/antigravity-usage-monitor/status.json";
    }

    function refreshStatus() {
        var xhr = new XMLHttpRequest();
        xhr.onreadystatechange = function() {
            if (xhr.readyState === XMLHttpRequest.DONE && (xhr.status === 200 || xhr.status === 0)) {
                if (!xhr.responseText || xhr.responseText.length === 0) return;
                try {
                    var data = JSON.parse(xhr.responseText);
                    root.topLabel = data.topLabel || "5H";
                    root.topValue = data.topValue || "--";
                    root.bottomLabel = data.bottomLabel || "WK";
                    root.bottomValue = data.bottomValue || "--";
                    root.spendValue = data.spendValue || "$0.00";
                    root.runningAgents = data.runningAgents || 0;
                    root.tooltipText = data.tooltip || "Antigravity Usage Monitor";
                    if (data.columns && data.columns.length > 0 && data.columns[0].darkHex) {
                        root.accentHex = data.columns[0].darkHex;
                    }
                } catch (e) {}
            }
        };
        try {
            xhr.open("GET", root.statusUrl());
            xhr.send();
        } catch (e) {}
    }

    Timer {
        interval: 3000
        running: true
        repeat: true
        triggeredOnStart: true
        onTriggered: root.refreshStatus()
    }

    compactRepresentation: Item {
        Layout.minimumWidth: rowLayout.implicitWidth + 12
        Layout.preferredWidth: rowLayout.implicitWidth + 12
        Layout.fillHeight: true

        RowLayout {
            id: rowLayout
            anchors.centerIn: parent
            spacing: 6

            Text {
                text: "✦"
                color: "#4F8CFF"
                font.pixelSize: 13
                font.bold: true
            }

            ColumnLayout {
                spacing: 0
                Text {
                    text: root.topLabel + " " + root.topValue + (root.runningAgents > 0 ? " · ●" + root.runningAgents : "")
                    color: root.accentHex
                    font.pixelSize: 10
                    font.bold: true
                    font.family: "monospace"
                }
                Text {
                    text: root.bottomLabel + " " + root.bottomValue + " · " + root.spendValue
                    color: Kirigami.Theme.textColor
                    opacity: 0.82
                    font.pixelSize: 9.5
                    font.family: "monospace"
                }
            }
        }
    }
}
