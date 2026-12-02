import QtQuick

// 单选项行：空心圆 / 选中实心点，与 CheckRow 同一套尺寸与配色。
Item {
    id: rr

    property string label
    property bool checked: false
    property bool active: true
    signal toggled()

    width: 16 + 8 + rrLabel.implicitWidth
    height: 20

    Rectangle {
        id: ring
        x: 0
        anchors.verticalCenter: parent.verticalCenter
        width: 16
        height: 16
        radius: 8
        color: "transparent"
        border.width: rr.checked ? 2 : 1
        border.color: rr.checked ? "#6aa9ff"
                      : (rrHover.containsMouse && rr.active ? "#8f96a3" : "#5a6069")
        opacity: rr.active ? 1.0 : 0.35

        Rectangle {
            anchors.centerIn: parent
            width: 8
            height: 8
            radius: 4
            visible: rr.checked
            color: "#6aa9ff"
        }
    }
    Text {
        id: rrLabel
        x: 24
        anchors.verticalCenter: parent.verticalCenter
        text: rr.label
        color: rr.checked ? "#e9eaec" : "#b8bcc0"
        font.pixelSize: 12
        opacity: rr.active ? 1.0 : 0.35
    }
    MouseArea {
        id: rrHover
        anchors.fill: parent
        hoverEnabled: true
        enabled: rr.active
        cursorShape: Qt.PointingHandCursor
        onClicked: rr.toggled()
    }
}
