import QtQuick
import QtQuick.Window
import QtQuick.Dialogs
import com.imageedit

// 通用菜单 →「导出游戏引擎 Prefab…」。独立顶层窗口，每条文档窗口各带一个，
// 天然拿到自己的 bridge；选项只负责收集，写文件全部在 Rust 工作线程。
Window {
    id: win

    required property var bridge

    property string engineId: "cocos-creator"
    property string engineVersion: "2.4.x"
    property string scope: "all"
    property string fileLayout: "tree"
    property bool pinyin: false
    property bool replaceSpaces: true
    property string spaceReplacement: "-"
    property bool bakeGroups: false
    property string outputDir: ""
    property bool placedOnce: false

    property var info: ({})
    property string blockedCode: ""

    readonly property bool blocked: blockedCode.length > 0
    readonly property var counts: info.counts || ({})
    readonly property var groupCounts: info.groupCounts || ({})
    readonly property int scopeCount: {
        if (scope === "visible")
            return Number(counts.visible || 0)
        if (scope === "selected")
            return Number(counts.selected || 0)
        return Number(counts.all || 0)
    }
    readonly property int scopeGroups: {
        if (scope === "visible")
            return Number(groupCounts.visible || 0)
        if (scope === "selected")
            return Number(groupCounts.selected || 0)
        return Number(groupCounts.all || 0)
    }
    readonly property string scopeLabel: {
        if (scope === "visible") return "只导出可见图层"
        if (scope === "selected") return "只导出选中图层 / 分组"
        return "导出所有图层"
    }
    readonly property bool replacementValid: {
        if (spaceReplacement.length > 3)
            return false
        return !/[<>:"\/\\|?*\x00-\x1f]/.test(spaceReplacement)
    }
    readonly property bool running: bridge.prefabExportRunning
    readonly property bool canExport: !blocked && !running
        && outputDir.length > 0 && scopeCount > 0 && replacementValid
    // 当前文档只有 PSD 合并图（未加载图层栈）时，导出只能拿到一张整图。
    // 窗口下方给出「加载完整 PSD」入口；加载中则显示为不可点的进度按钮。
    readonly property bool fullPsdLoading: bridge.psdLayersPending
    readonly property bool needsFullPsd: bridge.fidelityMode && bridge.hasPsdLayers
    readonly property bool showLoadFull: needsFullPsd || fullPsdLoading

    readonly property var resultObj: {
        try {
            return bridge.prefabExportResult.length > 0
                ? JSON.parse(bridge.prefabExportResult) : ({})
        } catch (e) {
            return ({})
        }
    }
    readonly property string doneDir: String(resultObj.outputDir || "")
    readonly property var warnings: resultObj.warnings || []

    width: 600
    height: 740
    minimumWidth: 540
    minimumHeight: 620
    flags: Qt.Dialog
    modality: Qt.WindowModal
    color: "#1b1c1e"
    title: "导出游戏引擎 Prefab"
    visible: false

    function openDialog() {
        refresh()
        if (!placedOnce) {
            // 独立 Window 不设 x/y 时位置由系统决定，常常不居中。首次打开
            // 居中到当前屏幕；之后保留用户拖到的位置。
            x = Math.round((Screen.width - width) / 2)
            y = Math.round((Screen.height - height) / 2)
            placedOnce = true
        }
        visible = true
        pollTimer.running = true
        requestActivate()
    }

    function closeDialog() {
        if (bridge.prefabExportRunning)
            bridge.cancel_prefab_export()
        pollTimer.running = false
        visible = false
    }

    function refresh() {
        try {
            info = JSON.parse(bridge.prefab_export_info())
        } catch (e) {
            info = ({})
        }
        blockedCode = String(info.blocked || "")
        if (info.defaultDir)
            outputDir = String(info.defaultDir)
    }

    function startExport() {
        if (!canExport)
            return
        const options = {
            engine: engineId,
            version: engineVersion,
            scope: scope,
            outputDir: outputDir,
            fileLayout: fileLayout,
            pinyin: pinyin,
            replaceSpaces: replaceSpaces,
            spaceReplacement: spaceReplacement,
            bakeGroups: bakeGroups
        }
        bridge.start_prefab_export(JSON.stringify(options))
    }

    function browseFolder() {
        folderDialog.open()
    }

    // 下拉面板与输入框同属 Window 的直接子项：必须在**打开瞬间**用
    // mapToItem 取一次坐标。写成 x: box.mapToItem(...) 绑定不会随布局变化
    // 重新求值（方法调用没有属性依赖），面板会永远停在窗口左上角。
    function placeMenu(menu, box) {
        const p = box.mapToItem(win.contentItem, 0, box.height + 2)
        menu.x = Math.max(4, Math.min(p.x, win.contentItem.width - menu.width - 4))
        menu.y = Math.max(4, Math.min(p.y, win.contentItem.height - menu.height - 4))
    }

    function showMenu(menu, box) {
        if (win.running)
            return
        const opening = !menu.visible
        engineMenu.visible = false
        versionMenu.visible = false
        scopeMenu.visible = false
        if (opening) {
            placeMenu(menu, box)
            menu.visible = true
        }
    }

    function localPath(url) {
        let text = String(url)
        if (text.indexOf("file:///") === 0)
            text = text.slice(8)
        else if (text.indexOf("file://") === 0)
            text = text.slice(7)
        try {
            return decodeURIComponent(text)
        } catch (e) {
            return text
        }
    }

    onClosing: (close) => {
        if (bridge.prefabExportRunning)
            bridge.cancel_prefab_export()
        pollTimer.running = false
    }

    Shortcut {
        sequence: "Esc"
        onActivated: win.closeDialog()
    }

    Timer {
        id: pollTimer
        interval: 50
        repeat: true
        running: false
        onTriggered: bridge.poll_prefab_export()
    }

    // 加载完整 PSD 期间 blocked / 图层计数会变，窗口开着就同步刷新一次。
    Connections {
        target: bridge
        function onPsd_layers_ready() {
            if (win.visible)
                win.refresh()
        }
        function onPsdLayersPendingChanged() {
            if (win.visible)
                win.refresh()
        }
        function onFidelityModeChanged() {
            if (win.visible)
                win.refresh()
        }
    }

    FolderDialog {
        id: folderDialog
        title: "选择导出目录"
        onAccepted: win.outputDir = win.localPath(folderDialog.selectedFolder)
    }

    Rectangle {
        anchors.fill: parent
        color: "#1b1c1e"
    }

    // ---- 标题行 ----
    Text {
        id: titleText
        anchors.left: parent.left
        anchors.top: parent.top
        anchors.leftMargin: 20
        anchors.topMargin: 18
        text: "导出游戏引擎 Prefab"
        color: "#e9eaec"
        font.pixelSize: 16
        font.bold: true
    }
    IconButton {
        anchors.right: parent.right
        anchors.top: parent.top
        anchors.rightMargin: 14
        anchors.topMargin: 12
        glyph: "✕"
        tip: "关闭"
        onClicked: win.closeDialog()
    }
    Rectangle {
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.top: titleText.bottom
        anchors.topMargin: 10
        anchors.leftMargin: 20
        anchors.rightMargin: 20
        height: 1
        color: "#3c4043"
    }

    Column {
        id: body
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.top: titleText.bottom
        anchors.topMargin: 24
        anchors.leftMargin: 20
        anchors.rightMargin: 20
        spacing: 8

        // ---- 引擎 / 版本 ----
        Row {
            spacing: 10
            Text {
                width: 72
                anchors.verticalCenter: parent.verticalCenter
                text: "引擎类型"
                color: "#b8bcc0"
                font.pixelSize: 12
            }
            Rectangle {
                id: engineBox
                width: 220
                height: 28
                radius: 4
                color: "#2b2e33"
                border.color: "#3c4043"
                Text {
                    anchors.left: parent.left
                    anchors.leftMargin: 8
                    anchors.verticalCenter: parent.verticalCenter
                    text: "Cocos Creator"
                    color: "#e9eaec"
                    font.pixelSize: 12
                }
                Text {
                    anchors.right: parent.right
                    anchors.rightMargin: 8
                    anchors.verticalCenter: parent.verticalCenter
                    text: "▼"
                    color: "#8b9096"
                    font.pixelSize: 9
                }
                MouseArea {
                    anchors.fill: parent
                    enabled: !win.running
                    cursorShape: Qt.PointingHandCursor
                    onClicked: win.showMenu(engineMenu, engineBox)
                }
            }
        }

        Row {
            spacing: 10
            Text {
                width: 72
                anchors.verticalCenter: parent.verticalCenter
                text: "引擎版本"
                color: "#b8bcc0"
                font.pixelSize: 12
            }
            Rectangle {
                id: versionBox
                width: 220
                height: 28
                radius: 4
                color: "#2b2e33"
                border.color: "#3c4043"
                Text {
                    anchors.left: parent.left
                    anchors.leftMargin: 8
                    anchors.verticalCenter: parent.verticalCenter
                    text: "2.4.x"
                    color: "#e9eaec"
                    font.pixelSize: 12
                }
                Text {
                    anchors.right: parent.right
                    anchors.rightMargin: 8
                    anchors.verticalCenter: parent.verticalCenter
                    text: "▼"
                    color: "#8b9096"
                    font.pixelSize: 9
                }
                MouseArea {
                    anchors.fill: parent
                    enabled: !win.running
                    cursorShape: Qt.PointingHandCursor
                    onClicked: win.showMenu(versionMenu, versionBox)
                }
            }
        }

        Rectangle {
            width: parent.width
            height: 1
            color: "#3c4043"
        }

        // ---- 导出范围（单选下拉） ----
        Row {
            spacing: 10
            Text {
                width: 72
                anchors.verticalCenter: parent.verticalCenter
                text: "导出范围"
                color: "#b8bcc0"
                font.pixelSize: 12
            }
            Rectangle {
                id: scopeBox
                width: 220
                height: 28
                radius: 4
                color: "#2b2e33"
                border.color: "#3c4043"
                Text {
                    anchors.left: parent.left
                    anchors.leftMargin: 8
                    anchors.right: parent.right
                    anchors.rightMargin: 24
                    anchors.verticalCenter: parent.verticalCenter
                    text: win.scopeLabel
                    color: "#e9eaec"
                    font.pixelSize: 12
                    elide: Text.ElideRight
                }
                Text {
                    anchors.right: parent.right
                    anchors.rightMargin: 8
                    anchors.verticalCenter: parent.verticalCenter
                    text: "▼"
                    color: "#8b9096"
                    font.pixelSize: 9
                }
                MouseArea {
                    anchors.fill: parent
                    enabled: !win.running
                    cursorShape: Qt.PointingHandCursor
                    onClicked: win.showMenu(scopeMenu, scopeBox)
                }
            }
        }
        Text {
            x: 24
            text: "将导出 " + win.scopeCount + " 个图层 / " + win.scopeGroups + " 个分组"
            color: win.scopeCount > 0 ? "#8b9096" : "#d08a8a"
            font.pixelSize: 11
        }

        // ---- 文件结构 ----
        Text {
            text: "文件结构"
            color: "#b8bcc0"
            font.pixelSize: 12
        }
        RadioRow {
            label: "分组结构：按分组建子目录"
            checked: win.fileLayout === "tree"
            active: !win.running
            onToggled: win.fileLayout = "tree"
        }
        RadioRow {
            label: "一维结构：全部放进 images/"
            checked: win.fileLayout === "flat"
            active: !win.running
            onToggled: win.fileLayout = "flat"
        }
        Text {
            x: 24
            visible: win.fileLayout === "flat"
            text: "命名示例：分组A-分组B-图层A.png"
            color: "#8b9096"
            font.pixelSize: 11
        }

        // ---- 命名选项 ----
        Text {
            text: "命名选项"
            color: "#b8bcc0"
            font.pixelSize: 12
        }
        CheckRow {
            label: "中文名自动转拼音（按钮 → anniu）"
            checked: win.pinyin
            active: !win.running
            onToggled: win.pinyin = !win.pinyin
        }
        Row {
            spacing: 8
            CheckRow {
                label: "去除图层名空格，替换为"
                checked: win.replaceSpaces
                active: !win.running
                onToggled: win.replaceSpaces = !win.replaceSpaces
            }
            Rectangle {
                width: 64
                height: 24
                radius: 4
                color: win.replaceSpaces ? "#1b1c1e" : "#232528"
                border.color: win.replacementValid ? "#5a6069" : "#c05050"
                TextInput {
                    anchors.fill: parent
                    anchors.leftMargin: 6
                    anchors.rightMargin: 6
                    verticalAlignment: TextInput.AlignVCenter
                    enabled: win.replaceSpaces && !win.running
                    color: win.replaceSpaces ? "#e9eaec" : "#7b8086"
                    font.pixelSize: 12
                    selectByMouse: true
                    text: win.spaceReplacement
                    onTextEdited: win.spaceReplacement = text
                }
            }
            Text {
                anchors.verticalCenter: parent.verticalCenter
                text: win.replacementValid ? "留空 = 删除空格" : "含非法字符或超过 3 字符"
                color: win.replacementValid ? "#8b9096" : "#d08a8a"
                font.pixelSize: 11
            }
        }
        CheckRow {
            label: "额外导出整组烘焙图（每组一张，组名命名）"
            checked: win.bakeGroups
            active: !win.running
            onToggled: win.bakeGroups = !win.bakeGroups
        }

        Text {
            text: "画布 " + Number((info.canvas || {}).width || 0) + " × "
                  + Number((info.canvas || {}).height || 0)
                  + " · 图层 " + Number(info.layerCount || 0)
                  + " · 分组 " + Number(info.groupCount || 0)
            color: "#8b9096"
            font.pixelSize: 11
        }

        Text {
            visible: win.blocked
            width: parent.width
            text: win.blockedCode === "no-document" ? "没有可导出的文档"
                  : (win.blockedCode === "psd-pending"
                     ? "正在加载完整 PSD 图层，完成前无法按图层导出…"
                     : (win.blockedCode === "fidelity-mode"
                        ? "当前显示的是 PSD 合并图，先加载完整 PSD 才能按图层 / 分组导出"
                        : "请先进入分层编辑并等待图层加载完成"))
            color: "#e0c060"
            font.pixelSize: 12
            wrapMode: Text.WrapAnywhere
        }

        // ---- 导出位置 ----
        Row {
            spacing: 8
            Text {
                width: 72
                anchors.verticalCenter: parent.verticalCenter
                text: "导出位置"
                color: "#b8bcc0"
                font.pixelSize: 12
            }
            Rectangle {
                width: body.width - 72 - 72 - 16
                height: 28
                radius: 4
                color: "#1b1c1e"
                border.color: "#5a6069"
                TextInput {
                    anchors.fill: parent
                    anchors.leftMargin: 8
                    anchors.rightMargin: 8
                    verticalAlignment: TextInput.AlignVCenter
                    enabled: !win.running
                    color: "#e9eaec"
                    font.pixelSize: 12
                    selectByMouse: true
                    clip: true
                    text: win.outputDir
                    onTextEdited: win.outputDir = text
                }
            }
            Rectangle {
                width: 64
                height: 28
                radius: 4
                color: browseHover.containsMouse ? "#3d5a80" : "#2b2e33"
                border.color: "#3c4043"
                Text {
                    anchors.centerIn: parent
                    text: "浏览…"
                    color: "#e9eaec"
                    font.pixelSize: 12
                }
                MouseArea {
                    id: browseHover
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    enabled: !win.running
                    onClicked: win.browseFolder()
                }
            }
        }

        // ---- 进度 / 结果 ----
        Column {
            width: parent.width
            spacing: 6
            visible: win.running || bridge.prefabExportMessage.length > 0
            // 失败信息可能是整段 JSON（含路径与 os error），不限宽会直接
            // 画出窗口。固定上限 + 内部滚动，保证任何长度都留在窗口里。
            Rectangle {
                width: parent.width
                height: Math.min(72, msgText.implicitHeight + 10)
                radius: 4
                color: "#232528"
                border.color: win.doneDir.length > 0 ? "#3c5f3c" : "#5a3a3a"
                visible: bridge.prefabExportMessage.length > 0
                clip: true
                Flickable {
                    anchors.fill: parent
                    anchors.margins: 5
                    contentWidth: width
                    contentHeight: msgText.implicitHeight
                    clip: true
                    boundsBehavior: Flickable.StopAtBounds
                    flickableDirection: Flickable.VerticalFlick
                    Text {
                        id: msgText
                        width: parent.width
                        text: bridge.prefabExportMessage
                        color: win.doneDir.length > 0 ? "#8fd18f"
                              : (!win.running && !win.blocked ? "#d08a8a" : "#b8bcc0")
                        font.pixelSize: 12
                        wrapMode: Text.WrapAnywhere
                    }
                }
            }
            Rectangle {
                visible: win.running
                width: parent.width
                height: 4
                radius: 2
                color: "#2b2e33"
                Rectangle {
                    width: parent.width * Math.max(0, Math.min(100, bridge.prefabExportProgress)) / 100
                    height: parent.height
                    radius: 2
                    color: "#6aa9ff"
                }
            }
            Text {
                visible: win.doneDir.length > 0
                width: parent.width
                text: "已导出到：" + win.doneDir
                color: "#b8bcc0"
                font.pixelSize: 11
                wrapMode: Text.WrapAnywhere
            }
            Text {
                visible: win.warnings.length > 0
                width: parent.width
                text: "注意事项（共 " + win.warnings.length + " 条）：\n"
                      + win.warnings.slice(0, 3).map(function (w) { return "· " + w }).join("\n")
                color: "#d0b070"
                font.pixelSize: 11
                wrapMode: Text.WrapAnywhere
            }
            Rectangle {
                visible: win.doneDir.length > 0
                width: 96
                height: 26
                radius: 4
                color: openHover.containsMouse ? "#3d5a80" : "#2b2e33"
                border.color: "#3c4043"
                Text {
                    anchors.centerIn: parent
                    text: "打开目录"
                    color: "#e9eaec"
                    font.pixelSize: 12
                }
                MouseArea {
                    id: openHover
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    onClicked: bridge.reveal_prefab_export_dir()
                }
            }
        }
    }

    // ---- 左下：加载完整 PSD（只有合并图时才有意义） ----
    Rectangle {
        id: loadFullButton
        anchors.left: parent.left
        anchors.bottom: parent.bottom
        anchors.leftMargin: 20
        anchors.bottomMargin: 16
        width: 140
        height: 30
        radius: 4
        visible: win.showLoadFull
        color: !win.needsFullPsd || win.fullPsdLoading ? "#232528"
               : (loadFullHover.containsMouse ? "#3d5a80" : "#2b2e33")
        border.color: win.needsFullPsd && !win.fullPsdLoading
                      ? "#6aa9ff" : "#3c4043"
        opacity: win.fullPsdLoading ? 0.7 : 1.0
        Text {
            anchors.centerIn: parent
            text: win.fullPsdLoading ? "正在加载完整 PSD…" : "加载完整 PSD"
            color: win.needsFullPsd && !win.fullPsdLoading
                   ? "#e9eaec" : "#8b9096"
            font.pixelSize: 12
            font.bold: !win.fullPsdLoading
        }
        MouseArea {
            id: loadFullHover
            anchors.fill: parent
            hoverEnabled: true
            cursorShape: win.needsFullPsd && !win.fullPsdLoading
                         ? Qt.PointingHandCursor : Qt.ArrowCursor
            onClicked: {
                if (win.needsFullPsd && !win.fullPsdLoading)
                    bridge.enter_layered_editing()
            }
        }
    }

    // ---- 底部按钮 ----
    Row {
        anchors.right: parent.right
        anchors.bottom: parent.bottom
        anchors.rightMargin: 20
        anchors.bottomMargin: 16
        spacing: 10

        Rectangle {
            width: 84
            height: 30
            radius: 4
            color: cancelHover.containsMouse ? "#3a3d42" : "#2b2e33"
            border.color: "#3c4043"
            Text {
                anchors.centerIn: parent
                text: win.running ? "取消导出" : "取消"
                color: "#e9eaec"
                font.pixelSize: 12
            }
            MouseArea {
                id: cancelHover
                anchors.fill: parent
                hoverEnabled: true
                cursorShape: Qt.PointingHandCursor
                onClicked: {
                    if (win.running)
                        bridge.cancel_prefab_export()
                    else
                        win.closeDialog()
                }
            }
        }

        Rectangle {
            width: 96
            height: 30
            radius: 4
            color: !win.canExport ? "#2b2e33"
                   : (exportHover.containsMouse ? "#4d77a8" : "#3d5a80")
            border.color: win.canExport ? "#6aa9ff" : "#3c4043"
            opacity: win.canExport ? 1.0 : 0.5
            Text {
                anchors.centerIn: parent
                text: win.running ? "导出中…" : "导出"
                color: "#e9eaec"
                font.pixelSize: 12
                font.bold: true
            }
            MouseArea {
                id: exportHover
                anchors.fill: parent
                hoverEnabled: true
                cursorShape: win.canExport ? Qt.PointingHandCursor : Qt.ArrowCursor
                onClicked: win.startExport()
            }
        }
    }

    // ---- 下拉面板（坐标在打开瞬间由 placeMenu 计算，不能用绑定） ----
    MenuPanel {
        id: engineMenu
        visible: false
        z: 100
        items: [ { l: "Cocos Creator", ok: true,
                   run: function () { win.engineId = "cocos-creator" } } ]
        onActivated: (item) => { item.run(); engineMenu.visible = false }
    }
    MenuPanel {
        id: versionMenu
        visible: false
        z: 100
        items: [ { l: "2.4.x", ok: true,
                   run: function () { win.engineVersion = "2.4.x" } } ]
        onActivated: (item) => { item.run(); versionMenu.visible = false }
    }
    MenuPanel {
        id: scopeMenu
        visible: false
        z: 100
        items: [
            { l: "导出所有图层", ok: true,
              run: function () { win.scope = "all" } },
            { l: "只导出可见图层（隐藏图层不导出）", ok: true,
              run: function () { win.scope = "visible" } },
            { l: "只导出当前选中的图层 / 分组", ok: true,
              run: function () { win.scope = "selected" } }
        ]
        onActivated: (item) => { item.run(); scopeMenu.visible = false }
    }
}
