// Kept identical in each Yoga Book widget package.

import QtQuick
import QtQuick.Layouts

import org.kde.kirigami as Kirigami
import org.kde.plasma.components as PlasmaComponents3

ColumnLayout {
    id: rules

    required property var status
    required property string defaultKey
    required property string defaultLabel
    required property string allowText
    required property string blockText
    required property var setCommand
    required property var run

    function normalize(set) {
        return set.split("+").map(name => name.trim()).filter(name => name.length > 0).sort().join(" + ");
    }
    function sets(list) {
        return (list || "").split(",").map(normalize).filter(set => set.length > 0);
    }
    readonly property string current: normalize(status.monitors || "")
    readonly property var allowed: sets(status.allowed_monitor_sets)
    readonly property var blocked: sets(status.blocked_monitor_sets)
    readonly property string currentRule: blocked.includes(current) ? "block"
        : allowed.includes(current) ? "allow" : "default"

    function save(allowed, blocked) {
        run(setCommand("allowed_monitor_sets", allowed.join(", "))
            + " && " + setCommand("blocked_monitor_sets", blocked.join(", ")));
    }
    function setRule(set, rule) {
        save(allowed.filter(s => s !== set).concat(rule === "allow" ? [set] : []),
             blocked.filter(s => s !== set).concat(rule === "block" ? [set] : []));
    }

    spacing: Kirigami.Units.smallSpacing

    PlasmaComponents3.CheckBox {
        text: rules.defaultLabel
        checked: rules.status[rules.defaultKey] === "1"
        onToggled: {
            rules.run(rules.setCommand(rules.defaultKey, checked ? "true" : "false"));
            checked = Qt.binding(() => rules.status[rules.defaultKey] === "1");
        }
    }

    PlasmaComponents3.Label {
        text: rules.current.length > 0 ? i18n("Connected: %1", rules.current) : i18n("No external monitors connected")
        opacity: 0.7
        elide: Text.ElideRight
        Layout.fillWidth: true
    }

    RowLayout {
        visible: rules.current.length > 0
        PlasmaComponents3.Label {
            text: i18n("With these:")
        }
        PlasmaComponents3.ComboBox {
            textRole: "text"
            valueRole: "value"
            model: [
                { value: "default", text: i18n("Use the setting above") },
                { value: "allow", text: rules.allowText },
                { value: "block", text: rules.blockText },
            ]
            currentIndex: Math.max(0, indexOfValue(rules.currentRule))
            onActivated: {
                rules.setRule(rules.current, currentValue);
                currentIndex = Qt.binding(() => Math.max(0, indexOfValue(rules.currentRule)));
            }
        }
    }

    Repeater {
        model: rules.allowed.map(set => ({ set: set, text: rules.allowText }))
            .concat(rules.blocked.map(set => ({ set: set, text: rules.blockText })))
            .filter(entry => entry.set !== rules.current)
        delegate: RowLayout {
            required property var modelData
            PlasmaComponents3.Label {
                text: i18n("%1: %2", modelData.set, modelData.text)
                elide: Text.ElideRight
                Layout.fillWidth: true
                Layout.maximumWidth: Kirigami.Units.gridUnit * 16
            }
            PlasmaComponents3.ToolButton {
                icon.name: "edit-delete-remove"
                display: PlasmaComponents3.AbstractButton.IconOnly
                text: i18n("Forget %1", modelData.set)
                PlasmaComponents3.ToolTip.text: text
                PlasmaComponents3.ToolTip.visible: hovered
                onClicked: rules.setRule(modelData.set, "default")
            }
        }
    }
}
