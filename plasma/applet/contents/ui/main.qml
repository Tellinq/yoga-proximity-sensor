import QtQuick
import QtQuick.Layouts

import org.kde.kirigami as Kirigami
import org.kde.plasma.components as PlasmaComponents3
import org.kde.plasma.core as PlasmaCore
import org.kde.plasma.extras as PlasmaExtras
import org.kde.plasma.plasma5support as Plasma5Support
import org.kde.plasma.plasmoid

PlasmoidItem {
    id: root

    readonly property string bin: '"$HOME/.config/niri/scripts/prox"'
    readonly property string unit: "yoga-prox.service"

    // Handlers restore a control's binding after a click, so a rejected change springs back.
    property var info: ({})
    readonly property bool loaded: info.running !== undefined
    readonly property bool running: info.running === "1"
    readonly property var allowedModes: (info.allowed_modes || "").split(",").filter(m => m.length > 0)
    readonly property var blockedModes: (info.blocked_modes || "").split(",").filter(m => m.length > 0)

    // Saving the checkboxes rewrites both mode lists, dropping hand-written patterns not listed here.
    readonly property var postures: [
        { pattern: "Laptop:Propped", sample: "Laptop:Propped", label: i18n("Laptop, propped up") },
        { pattern: "Laptop:Clamshell", sample: "Laptop:Clamshell", label: i18n("Laptop, flat on a desk") },
        { pattern: "Laptop", sample: "Laptop", label: i18n("Laptop, other") },
        { pattern: "Laptop:ClosingLid", sample: "Laptop:ClosingLid", label: i18n("Lid nearly closed") },
        { pattern: "Laptop:Closed", sample: "Laptop:Closed", label: i18n("Lid closed") },
        { pattern: "Stand", sample: "Stand", label: i18n("Stand") },
        { pattern: "Tent", sample: "Tent", label: i18n("Tent") },
        { pattern: "Book:*", sample: "Book:Left", label: i18n("Book") },
        { pattern: "Tablet:Canvas", sample: "Tablet:Canvas", label: i18n("Canvas") },
        { pattern: "Tablet:Flat:*", sample: "Tablet:Flat:normal", label: i18n("Flat tablet") },
    ]

    // Mirrors prox's is_mode_allowed.
    function matches(mode, patterns) {
        return patterns.some(pattern => new RegExp("^" + pattern.replace(/\*/g, ".*") + "$").test(mode));
    }
    function modeAllowed(mode) {
        return !matches(mode, blockedModes) && (allowedModes.length === 0 || matches(mode, allowedModes));
    }

    function shellQuote(text) {
        return "'" + String(text).replace(/'/g, "'\\''") + "'";
    }
    function setCommand(key, value) {
        return bin + " set " + shellQuote(key) + " " + shellQuote(value);
    }
    function set(key, value) {
        runner.run(setCommand(key, value));
    }

    function setPosture(pattern, allowed) {
        const chosen = postures.filter(p => p.pattern === pattern ? allowed : modeAllowed(p.sample));
        const others = postures.filter(p => !chosen.includes(p));
        runner.run(setCommand("allowed_modes", chosen.map(p => p.pattern).join(", "))
            + " && " + setCommand("blocked_modes", others.map(p => p.pattern).join(", ")));
    }

    function postureLabel(mode) {
        return !mode || mode === "Unknown" ? i18n("Unknown") : mode.split(":").join(" · ");
    }

    readonly property string headline: {
        if (!running) {
            return i18n("Proximity sensor isn't running");
        }
        switch (info.status) {
        case "disabled": return i18n("Proximity sensor off");
        case "paused": return info.paused_by === "posture" ? i18n("Paused in this posture")
            : i18n("Paused with these monitors");
        case "away": return i18n("Away for %1 s", info.away_for);
        default: return i18n("Watching");
        }
    }
    readonly property string details: {
        const parts = [];
        if (info.distance && info.distance !== "unknown") {
            parts.push(i18n("%1 m away", info.distance));
        }
        if (Number(info.inactive) > 0) {
            parts.push(i18n("no input for %1 s", info.inactive));
        }
        const done = [info.dimmed_now === "1" ? i18n("dimmed") : "",
                      info.screen_off_now === "1" ? i18n("displays off") : "",
                      info.locked_now === "1" ? i18n("locked") : ""].filter(t => t.length > 0);
        return parts.concat(done).join(", ");
    }

    Plasmoid.icon: !running || info.status === "disabled" || info.status === "paused" ? "user-offline"
        : info.status === "away" ? "user-away" : "user-online"
    Plasmoid.status: PlasmaCore.Types.ActiveStatus
    toolTipMainText: headline
    toolTipSubText: running ? details : ""

    Plasma5Support.DataSource {
        id: status
        engine: "executable"
        connectedSources: [root.bin + " status"]
        interval: root.expanded ? 1000 : 3000
        onNewData: (source, data) => {
            const parsed = {};
            for (const line of data.stdout.split("\n")) {
                const at = line.indexOf("=");
                if (at > 0) {
                    parsed[line.slice(0, at)] = line.slice(at + 1);
                }
            }
            root.info = parsed;
        }
        function refresh() {
            for (const source of connectedSources) {
                updateSource(source);
            }
        }
    }

    Plasma5Support.DataSource {
        id: runner
        engine: "executable"
        property string error: ""
        onNewData: (source, data) => {
            disconnectSource(source);
            error = data["exit code"] === 0 ? "" : (data.stderr || data.stdout).trim().replace(/^prox: /, "");
            status.refresh();
        }
        function run(command) {
            connectSource(command);
        }
    }

    component Stage: RowLayout {
        id: stage
        required property string key
        property int minimum: 0
        readonly property bool supported: root.info[key + "_supported"] === "1"
        enabled: root.info.enabled === "1"

        PlasmaComponents3.CheckBox {
            enabled: stage.supported
            checked: stage.supported && root.info[stage.key] === "1"
            onToggled: {
                root.set(stage.key, checked ? "true" : "false");
                checked = Qt.binding(() => stage.supported && root.info[stage.key] === "1");
            }
        }
        PlasmaComponents3.SpinBox {
            visible: stage.supported
            enabled: root.info[stage.key] === "1"
            from: stage.minimum
            to: 3600
            value: Number(root.info[stage.key + "_after"] || 0)
            textFromValue: (value) => i18n("%1 s", value)
            valueFromText: (text) => parseInt(text)
            onValueModified: {
                root.set(stage.key + "_after", value);
                value = Qt.binding(() => Number(root.info[stage.key + "_after"] || 0));
            }
        }
        PlasmaComponents3.Label {
            visible: !stage.supported
            text: i18n("Not supported here")
            opacity: 0.7
        }
    }

    fullRepresentation: PlasmaExtras.Representation {
        Layout.minimumWidth: Kirigami.Units.gridUnit * 20
        Layout.minimumHeight: heading.implicitHeight + content.implicitHeight + Kirigami.Units.largeSpacing * 2
        Layout.preferredHeight: Layout.minimumHeight
        Layout.maximumWidth: Kirigami.Units.gridUnit * 30
        collapseMarginsHint: true

        header: PlasmaExtras.PlasmoidHeading {
            id: heading
            RowLayout {
                anchors.fill: parent
                Kirigami.Icon {
                    source: Plasmoid.icon
                    Layout.preferredWidth: Kirigami.Units.iconSizes.medium
                    Layout.preferredHeight: Kirigami.Units.iconSizes.medium
                }
                ColumnLayout {
                    spacing: 0
                    Layout.fillWidth: true
                    Kirigami.Heading {
                        level: 2
                        text: root.headline
                        Layout.fillWidth: true
                        elide: Text.ElideRight
                    }
                    PlasmaComponents3.Label {
                        visible: text.length > 0
                        text: root.running ? root.details : ""
                        opacity: 0.7
                        Layout.fillWidth: true
                        elide: Text.ElideRight
                    }
                }
                PlasmaComponents3.Switch {
                    visible: root.running
                    checked: root.info.enabled === "1"
                    onToggled: {
                        root.set("enabled", checked ? "true" : "false");
                        checked = Qt.binding(() => root.info.enabled === "1");
                    }
                }
            }
        }

        PlasmaExtras.PlaceholderMessage {
            anchors.centerIn: parent
            width: parent.width - Kirigami.Units.gridUnit * 2
            visible: root.loaded && !root.running
            iconName: "user-offline"
            text: i18n("The proximity sensor daemon isn't running")
            helpfulAction: Kirigami.Action {
                icon.name: "media-playback-start"
                text: i18n("Start")
                onTriggered: runner.run("systemctl --user start " + root.unit)
            }
        }

        ColumnLayout {
            id: content
            visible: root.running
            anchors.fill: parent
            anchors.margins: Kirigami.Units.largeSpacing
            spacing: Kirigami.Units.smallSpacing

            Kirigami.FormLayout {
                Layout.fillWidth: true

                PlasmaComponents3.Label {
                    Kirigami.FormData.label: i18n("Posture:")
                    text: root.info.mode_allowed === "1" ? root.postureLabel(root.info.mode)
                        : i18n("%1 (paused)", root.postureLabel(root.info.mode))
                }

                Kirigami.Separator {
                    Kirigami.FormData.isSection: true
                    Kirigami.FormData.label: i18n("When you walk away")
                }

                PlasmaComponents3.SpinBox {
                    Kirigami.FormData.label: i18n("Start the timer after no input for:")
                    enabled: root.info.enabled === "1"
                    from: 1
                    to: 3600
                    value: Number(root.info.idle_delay || 5)
                    textFromValue: (value) => i18n("%1 s", value)
                    valueFromText: (text) => parseInt(text)
                    onValueModified: {
                        root.set("idle_delay", value);
                        value = Qt.binding(() => Number(root.info.idle_delay || 5));
                    }
                }
                Stage {
                    Kirigami.FormData.label: i18n("Dim the displays after:")
                    key: "dim"
                }
                Stage {
                    Kirigami.FormData.label: i18n("Turn the displays off after:")
                    key: "screen_off"
                    minimum: root.info.dim === "1" && root.info.dim_supported === "1" ? Number(root.info.dim_after || 0) : 0
                }
                Stage {
                    Kirigami.FormData.label: i18n("Lock after:")
                    key: "lock"
                }

                Kirigami.Separator {
                    Kirigami.FormData.isSection: true
                    Kirigami.FormData.label: i18n("Run in these postures")
                }

                Repeater {
                    model: root.postures
                    delegate: PlasmaComponents3.CheckBox {
                        required property var modelData
                        text: modelData.label
                        enabled: root.info.enabled === "1"
                        checked: root.modeAllowed(modelData.sample)
                        onToggled: {
                            root.setPosture(modelData.pattern, checked);
                            checked = Qt.binding(() => root.modeAllowed(modelData.sample));
                        }
                    }
                }

                Kirigami.Separator {
                    Kirigami.FormData.isSection: true
                    Kirigami.FormData.label: i18n("Monitors")
                }

                MonitorRules {
                    enabled: root.info.enabled === "1"
                    status: root.info
                    defaultKey: "run_with_external_monitor"
                    defaultLabel: i18n("Run with other monitors connected")
                    allowText: i18n("Run")
                    blockText: i18n("Pause")
                    setCommand: root.setCommand
                    run: command => runner.run(command)
                }
            }

            PlasmaComponents3.Label {
                visible: runner.error.length > 0
                text: runner.error
                color: Kirigami.Theme.negativeTextColor
                elide: Text.ElideRight
                Layout.fillWidth: true
            }

            Item {
                Layout.fillHeight: true
            }
        }
    }
}
