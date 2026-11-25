import QtQuick
import QtQuick.Window
import QtQuick.Dialogs
import QtQuick.Effects
import com.imageedit

Window {
    id: renameWin

    width: 640
    height: 470
    minimumWidth: 520
    minimumHeight: 380
    color: "transparent"
    visible: true
    flags: Qt.Window | Qt.FramelessWindowHint | Qt.WindowStaysOnTopHint
    title: "批量重命名 — ImageEdit"

    Bridge {
        id: bridge
    }

    // ---------------- 核心数据状态 ----------------
    // fileList: [ { path, dir, name, stem, ext, is_dir, size, newName, status, error } ]
    property var fileList: []
    property string activeMode: "sort" // "sort" | "prefix" | "suffix" | "regex"

    // 模式参数
    property string sortTemplate: "[name]_@01"
    property int sortStep: 1
    property string prefixText: "pre_"
    property string suffixText: "_tail"
    property string regexPattern: ""
    property string regexReplacement: ""
    property bool regexIgnoreCase: false
    property bool keepExt: true

    // 统计计数
    property int changedCount: 0
    property int conflictCount: 0
    property int invalidCount: 0
    property string toastMessage: ""
    property bool toastSuccess: true
    // bridge.rename_can_undo() 是方法调用，QML 不会自动重新求值；
    // 用显式属性在执行/撤销后刷新，驱动撤销按钮可见性。
    property bool canUndo: false

    // ---------------- 初始化与轮询 ----------------
    Component.onCompleted: {
        canUndo = bridge.rename_can_undo()
        // 读取初始模式
        const initial = bridge.rename_get_initial_mode()
        if (initial && initial.length > 0) {
            activeMode = initial
        }
        applyRegexDefault()
        // 拉取初始文件列表
        const json = bridge.rename_fetch_files()
        loadFilesFromJson(json)
    }

    Timer {
        id: pollTimer
        interval: 300
        repeat: true
        running: true
        onTriggered: {
            const incoming = bridge.rename_poll_incoming()
            if (incoming && incoming.length > 0) {
                loadFilesFromJson(incoming)
            }
        }
    }

    Timer {
        id: toastTimer
        interval: 3500
        onTriggered: toastMessage = ""
    }

    function showToast(msg, isSuccess) {
        toastMessage = msg
        toastSuccess = isSuccess
        toastTimer.restart()
    }

    function loadFilesFromJson(jsonStr) {
        if (!jsonStr || jsonStr === "[]") return
        try {
            const list = JSON.parse(jsonStr)
            const map = {}
            for (let i = 0; i < fileList.length; i++) {
                map[fileList[i].path] = fileList[i]
            }
            const merged = []
            for (let i = 0; i < list.length; i++) {
                const it = list[i]
                if (!map[it.path]) {
                    it.newName = it.name
                    it.status = "unchanged"
                    it.error = ""
                    merged.push(it)
                } else {
                    merged.push(map[it.path])
                }
            }
            fileList = merged
            updatePreview()
        } catch (e) {
            console.error("解析文件列表失败:", e)
        }
    }

    // 手动全局替换: 跳过"整串已被匹配后末尾的零宽重复匹配"。
    // 否则 (.*) + pro_$1 会在末尾多匹配一次空串, 变成 pro_名字pro_。
    // (^、$ 等单侧零宽模式不受影响。)
    function regexReplace(str, re, rep) {
        let out = ""
        let last = 0
        let m
        while ((m = re.exec(str)) !== null) {
            if (m[0] === "" && m.index === last && m.index === str.length) break
            out += str.slice(last, m.index)
            out += rep.replace(/\$(\d+|&)/g, (s, g1) => {
                if (g1 === "&") return m[0]
                const gi = parseInt(g1, 10)
                return gi < m.length && m[gi] !== undefined ? m[gi] : s
            })
            last = m.index + m[0].length
            if (m[0] === "") re.lastIndex = m.index + 1
        }
        return out + str.slice(last)
    }

    // ---------------- 实时重命名求解与冲突检测 ----------------
    function updatePreview() {
        if (!fileList || fileList.length === 0) {
            changedCount = 0
            conflictCount = 0
            invalidCount = 0
            previewModel.clear()
            return
        }

        const illegalRegex = /[\\/:*?"<>|]/
        const targetMap = {} // lower(dir + "/" + newName) -> count
        const updated = []
        let nChanged = 0
        let nConflict = 0
        let nInvalid = 0

        // 1. 先计算出各文件的新名字
        for (let i = 0; i < fileList.length; i++) {
            const item = fileList[i]
            const base = keepExt ? item.stem : item.name
            let trans = base

            if (activeMode === "sort") {
                // 模板 @ 后的数字即起始值(支持负号)，数字位数即补零宽度:
                // "@5" 从 5 开始不补零; "@01" 从 1 开始补零两位; "@-05" 从 -5 开始
                const match = sortTemplate.match(/@(-?)(\d+)/)
                if (match) {
                    const start = parseInt(match[1] + match[2], 10)
                    const padLen = match[2].length
                    const num = start + i * sortStep
                    const numStr = num < 0
                        ? '-' + String(-num).padStart(padLen, '0')
                        : String(num).padStart(padLen, '0')
                    trans = sortTemplate.replace(/@-?\d+/, numStr)
                } else {
                    trans = sortTemplate + String(1 + i * sortStep)
                }
                trans = trans.replace(/\[name\]|\*/g, base)
            } else if (activeMode === "prefix") {
                trans = prefixText + base
            } else if (activeMode === "suffix") {
                trans = base + suffixText
            } else if (activeMode === "regex") {
                if (regexPattern && regexPattern.length > 0) {
                    try {
                        const flags = regexIgnoreCase ? "gi" : "g"
                        const re = new RegExp(regexPattern, flags)
                        trans = regexReplace(base, re, regexReplacement)
                    } catch (e) {
                        // 正则语法错误则保持不变
                    }
                }
            }

            const finalName = keepExt ? (trans + item.ext) : trans
            item.newName = finalName

            const key = (item.dir + "/" + finalName).toLowerCase()
            targetMap[key] = (targetMap[key] || 0) + 1
            updated.push(item)
        }

        // 2. 状态判定与冲突标注
        for (let i = 0; i < updated.length; i++) {
            const item = updated[i]
            const finalName = item.newName
            const key = (item.dir + "/" + finalName).toLowerCase()

            if (!finalName || finalName.trim().length === 0) {
                item.status = "invalid"
                item.error = "文件名为空"
                nInvalid++
            } else if (illegalRegex.test(finalName)) {
                item.status = "invalid"
                item.error = "含非法字符 \\/:*?\"<>|"
                nInvalid++
            } else if (targetMap[key] > 1) {
                item.status = "conflict"
                item.error = "同目录下名称冲突"
                nConflict++
            } else if (finalName === item.name) {
                item.status = "unchanged"
                item.error = ""
            } else {
                item.status = "ok"
                item.error = ""
                nChanged++
            }
        }

        fileList = updated
        changedCount = nChanged
        conflictCount = nConflict
        invalidCount = nInvalid

        // 刷新 ListView model
        previewModel.clear()
        for (let i = 0; i < updated.length; i++) {
            previewModel.append(updated[i])
        }
    }

    ListModel {
        id: previewModel
    }

    // ---------------- 正则模板辅助函数 ----------------
    // 首次进入正则模式且两个输入框都为空时, 填充一个"加前缀"示例模板,
    // 让用户立刻看到正则替换的效果, 再按需修改。
    property bool regexDefaultApplied: false
    function applyRegexDefault() {
        if (activeMode !== "regex" || regexDefaultApplied) {
            return
        }
        if (regexPattern === "" && regexReplacement === "") {
            regexPattern = "(.*)"
            regexReplacement = "pro_$1"
        }
        regexDefaultApplied = true
    }

    // 内置常用模板 + 用户自定义模板(持久化到 %APPDATA%/ImageEdit/rename_templates.json)
    property var tplModel: []
    property var customTpls: []
    function refreshTemplates() {
        const builtins = [
            { name: "加前缀 IMG_", pat: "^", rep: "IMG_", builtin: true },
            { name: "加后缀 _v2", pat: "$", rep: "_v2", builtin: true },
            { name: "删除前缀 IMG_", pat: "^IMG_", rep: "", builtin: true },
            { name: "空格转下划线", pat: "\\s", rep: "_", builtin: true },
            { name: "下划线转空格", pat: "_", rep: " ", builtin: true },
            { name: "去掉末尾序号", pat: "_\\d+$", rep: "", builtin: true },
            { name: "日期去横线", pat: "(\\d{4})-(\\d{2})-(\\d{2})", rep: "$1$2$3", builtin: true }
        ]
        let custom = []
        try {
            custom = JSON.parse(bridge.rename_templates_load())
        } catch (e) {
            custom = []
        }
        if (!Array.isArray(custom)) {
            custom = []
        }
        customTpls = custom
        tplModel = builtins.concat(custom.map(t => ({
            name: t.name, pat: t.pat, rep: t.rep, builtin: false
        })))
    }
    function persistTemplates() {
        bridge.rename_templates_save(JSON.stringify(customTpls))
    }
    function applyTemplate(index) {
        const t = tplModel[index]
        if (!t) {
            return
        }
        regexPattern = t.pat
        regexReplacement = t.rep
        updatePreview()
        tplPopup.visible = false
    }
    function saveCurrentTemplate() {
        const name = tplNameInput.text.trim() || regexPattern
        customTpls.push({ name: name, pat: regexPattern, rep: regexReplacement })
        persistTemplates()
        refreshTemplates()
        tplNameInput.text = ""
    }
    function removeTemplate(index) {
        const t = tplModel[index]
        if (!t || t.builtin) {
            return
        }
        // 自定义模板固定排在内置模板之后, 按偏移直接删除, 避免值匹配歧义
        const pos = index - (tplModel.length - customTpls.length)
        if (pos >= 0 && pos < customTpls.length) {
            customTpls.splice(pos, 1)
        }
        persistTemplates()
        refreshTemplates()
    }

    // ---------------- 界面布局 ----------------
    // 透明窗口上的圆角悬浮面板, 带柔和投影。
    Rectangle {
        id: panel
        anchors.fill: parent
        anchors.margins: 8
        radius: 10
        color: "#1c1d20"
        border.color: "#3a3d44"
        clip: true
        layer.enabled: true
        layer.effect: MultiEffect {
            shadowEnabled: true
            shadowColor: "#66000000"
            shadowBlur: 0.35
            shadowVerticalOffset: 4
        }

    Column {
        anchors.fill: parent

        // 1. 顶部自定义标题栏
        Rectangle {
            id: titleBar
            width: parent.width
            height: 34
            color: "#18191c"

            MouseArea {
                anchors.fill: parent
                onPressed: renameWin.startSystemMove()
            }

            Row {
                anchors.left: parent.left
                anchors.leftMargin: 14
                anchors.verticalCenter: parent.verticalCenter
                spacing: 8

                Text {
                    text: "ImageEdit"
                    color: "#8e9297"
                    font.pixelSize: 12
                    font.bold: true
                    anchors.verticalCenter: parent.verticalCenter
                }
                Text {
                    text: "•"
                    color: "#4e5258"
                    font.pixelSize: 12
                    anchors.verticalCenter: parent.verticalCenter
                }
                Text {
                    text: "批量重命名"
                    color: "#f0f2f5"
                    font.pixelSize: 13
                    font.bold: true
                    anchors.verticalCenter: parent.verticalCenter
                }
            }

            // 右上角关闭按钮
            Rectangle {
                id: closeBtn
                width: 38
                height: 34
                anchors.right: parent.right
                color: closeMouse.containsMouse ? "#e81123" : "transparent"

                Text {
                    anchors.centerIn: parent
                    text: "✕"
                    color: closeMouse.containsMouse ? "#ffffff" : "#9ea2a8"
                    font.pixelSize: 12
                }

                MouseArea {
                    id: closeMouse
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    onClicked: renameWin.close()
                }
            }
        }

        // 2. 模式切换 Tab 栏
        Rectangle {
            width: parent.width
            height: 36
            color: "#202226"

            Row {
                anchors.left: parent.left
                anchors.leftMargin: 14
                anchors.verticalCenter: parent.verticalCenter
                spacing: 6

                Repeater {
                    model: [
                        { id: "sort", label: "数字序列" },
                        { id: "prefix", label: "加前缀" },
                        { id: "suffix", label: "加后缀" },
                        { id: "regex", label: "正则匹配替换命名" }
                    ]

                    delegate: Rectangle {
                        width: tabText.implicitWidth + 24
                        height: 28
                        radius: 5
                        color: activeMode === modelData.id ? "#2979ff" : (tabMouse.containsMouse ? "#2d3036" : "transparent")
                        border.color: activeMode === modelData.id ? "#2979ff" : "#363a40"

                        Text {
                            id: tabText
                            anchors.centerIn: parent
                            text: modelData.label
                            color: activeMode === modelData.id ? "#ffffff" : (tabMouse.containsMouse ? "#d8dce2" : "#9ea2a8")
                            font.pixelSize: 12
                            font.bold: activeMode === modelData.id
                        }

                        MouseArea {
                            id: tabMouse
                            anchors.fill: parent
                            hoverEnabled: true
                            cursorShape: Qt.PointingHandCursor
                            onClicked: {
                                activeMode = modelData.id
                                applyRegexDefault()
                                updatePreview()
                            }
                        }
                    }
                }
            }
        }

        // 3. 参数配置卡片
        Rectangle {
            width: parent.width
            height: optionCol.height + 20
            color: "#24272c"
            border.color: "#2e3238"

            Column {
                id: optionCol
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.top: parent.top
                anchors.margins: 10
                spacing: 10

                // 模式 1: 数字序列
                Row {
                    spacing: 12
                    visible: activeMode === "sort"
                    anchors.left: parent.left
                    anchors.right: parent.right

                    Text {
                        text: "命名模板:"
                        color: "#c2c6cd"
                        font.pixelSize: 12
                        anchors.verticalCenter: parent.verticalCenter
                    }

                    Rectangle {
                        width: 240
                        height: 28
                        color: "#181a1d"
                        radius: 4
                        border.color: sortInput.activeFocus ? "#2979ff" : "#3c4046"

                        TextInput {
                            id: sortInput
                            anchors.fill: parent
                            anchors.margins: 5
                            text: sortTemplate
                            color: "#ffffff"
                            font.pixelSize: 12
                            verticalAlignment: TextInput.AlignVCenter
                            selectByMouse: true
                            onTextChanged: {
                                sortTemplate = text
                                updatePreview()
                            }
                        }
                    }

                    Text {
                        text: "步长:"
                        color: "#c2c6cd"
                        font.pixelSize: 12
                        anchors.verticalCenter: parent.verticalCenter
                    }

                    Rectangle {
                        width: 50
                        height: 28
                        color: "#181a1d"
                        radius: 4
                        border.color: stepInput.activeFocus ? "#2979ff" : "#3c4046"

                        TextInput {
                            id: stepInput
                            anchors.fill: parent
                            anchors.margins: 5
                            text: String(sortStep)
                            color: "#ffffff"
                            font.pixelSize: 12
                            validator: IntValidator { bottom: -999; top: 999 }
                            verticalAlignment: TextInput.AlignVCenter
                            selectByMouse: true
                            onTextChanged: {
                                const v = parseInt(text)
                                if (!isNaN(v)) {
                                    sortStep = v
                                    updatePreview()
                                }
                            }
                        }
                    }

                }

                // 预设模板药丸(独立一行, 避免窄窗口时溢出窗口外)
                Row {
                    spacing: 4
                    visible: activeMode === "sort"
                    Repeater {
                        model: ["[name]_@01", "item_@1", "@001", "file_@0"]
                        delegate: Rectangle {
                            width: pText.implicitWidth + 10
                            height: 22
                            radius: 3
                            color: pMouse.containsMouse ? "#32373f" : "#2a2d33"
                            border.color: "#3d424b"

                            Text {
                                id: pText
                                anchors.centerIn: parent
                                text: modelData
                                color: "#9da3ad"
                                font.pixelSize: 11
                            }

                            MouseArea {
                                id: pMouse
                                anchors.fill: parent
                                hoverEnabled: true
                                cursorShape: Qt.PointingHandCursor
                                onClicked: {
                                    sortInput.text = modelData
                                }
                            }
                        }
                    }
                }

                // 模式 2: 加前缀
                Row {
                    spacing: 12
                    visible: activeMode === "prefix"
                    anchors.left: parent.left
                    anchors.right: parent.right

                    Text {
                        text: "添加前缀内容:"
                        color: "#c2c6cd"
                        font.pixelSize: 12
                        anchors.verticalCenter: parent.verticalCenter
                    }

                    Rectangle {
                        width: 320
                        height: 28
                        color: "#181a1d"
                        radius: 4
                        border.color: prefixInput.activeFocus ? "#2979ff" : "#3c4046"

                        TextInput {
                            id: prefixInput
                            anchors.fill: parent
                            anchors.margins: 5
                            text: prefixText
                            color: "#ffffff"
                            font.pixelSize: 12
                            verticalAlignment: TextInput.AlignVCenter
                            selectByMouse: true
                            onTextChanged: {
                                prefixText = text
                                updatePreview()
                            }
                        }
                    }

                    Text {
                        text: "（新文件名 = 前缀 + 原文件名）"
                        color: "#7a8089"
                        font.pixelSize: 11
                        anchors.verticalCenter: parent.verticalCenter
                    }
                }

                // 模式 3: 加后缀
                Row {
                    spacing: 12
                    visible: activeMode === "suffix"
                    anchors.left: parent.left
                    anchors.right: parent.right

                    Text {
                        text: "添加后缀内容:"
                        color: "#c2c6cd"
                        font.pixelSize: 12
                        anchors.verticalCenter: parent.verticalCenter
                    }

                    Rectangle {
                        width: 320
                        height: 28
                        color: "#181a1d"
                        radius: 4
                        border.color: suffixInput.activeFocus ? "#2979ff" : "#3c4046"

                        TextInput {
                            id: suffixInput
                            anchors.fill: parent
                            anchors.margins: 5
                            text: suffixText
                            color: "#ffffff"
                            font.pixelSize: 12
                            verticalAlignment: TextInput.AlignVCenter
                            selectByMouse: true
                            onTextChanged: {
                                suffixText = text
                                updatePreview()
                            }
                        }
                    }

                    Text {
                        text: "（新文件名 = 原文件名 + 后缀）"
                        color: "#7a8089"
                        font.pixelSize: 11
                        anchors.verticalCenter: parent.verticalCenter
                    }
                }

                // 模式 4: 正则匹配替换(拆成两行, 避免在迷你面板中溢出)
                Column {
                    id: regexCol
                    spacing: 6
                    visible: activeMode === "regex"
                    anchors.left: parent.left
                    anchors.right: parent.right

                    // 第一行: 正则输入 + 常用模板按钮
                    Item {
                        width: parent.width
                        height: 28

                        Text {
                            id: patLabel
                            anchors.left: parent.left
                            anchors.verticalCenter: parent.verticalCenter
                            text: "匹配正则:"
                            color: "#c2c6cd"
                            font.pixelSize: 12
                        }

                        Rectangle {
                            id: tplBtn
                            anchors.right: parent.right
                            anchors.verticalCenter: parent.verticalCenter
                            width: 84
                            height: 26
                            radius: 4
                            color: tplPopup.visible ? "#2979ff" : (tplBtnMouse.containsMouse ? "#2d3036" : "#24272c")
                            border.color: tplPopup.visible ? "#2979ff" : "#3c4046"

                            Text {
                                anchors.centerIn: parent
                                text: "常用模板 ▾"
                                color: tplPopup.visible ? "#ffffff" : "#c2c6cd"
                                font.pixelSize: 11
                            }
                            MouseArea {
                                id: tplBtnMouse
                                anchors.fill: parent
                                hoverEnabled: true
                                cursorShape: Qt.PointingHandCursor
                                onClicked: {
                                    if (!tplPopup.visible) {
                                        refreshTemplates()
                                        // mapToItem 不是可绑定表达式, 每次打开时命令式重算位置
                                        const p = tplBtn.mapToItem(panel, 0, tplBtn.height)
                                        tplPopup.x = Math.max(8, Math.min(p.x, panel.width - tplPopup.width - 8))
                                        tplPopup.y = p.y + 4
                                    }
                                    tplPopup.visible = !tplPopup.visible
                                }
                            }
                        }

                        Rectangle {
                            anchors.left: patLabel.right
                            anchors.leftMargin: 8
                            anchors.right: tplBtn.left
                            anchors.rightMargin: 8
                            anchors.verticalCenter: parent.verticalCenter
                            height: 28
                            color: "#181a1d"
                            radius: 4
                            border.color: regexPatInput.activeFocus ? "#2979ff" : "#3c4046"

                            TextInput {
                                id: regexPatInput
                                anchors.fill: parent
                                anchors.margins: 5
                                text: regexPattern
                                color: "#ffffff"
                                font.pixelSize: 12
                                verticalAlignment: TextInput.AlignVCenter
                                selectByMouse: true
                                onTextChanged: {
                                    regexPattern = text
                                    updatePreview()
                                }
                            }
                        }
                    }

                    // 第二行: 替换输入 + 忽略大小写
                    Item {
                        width: parent.width
                        height: 28

                        Text {
                            id: repLabel
                            anchors.left: parent.left
                            anchors.verticalCenter: parent.verticalCenter
                            text: "替换为:"
                            color: "#c2c6cd"
                            font.pixelSize: 12
                        }

                        MouseArea {
                            id: caseArea
                            anchors.right: parent.right
                            anchors.verticalCenter: parent.verticalCenter
                            width: caseCheck.width + 6 + caseText.implicitWidth
                            height: 24
                            cursorShape: Qt.PointingHandCursor
                            onClicked: {
                                regexIgnoreCase = !regexIgnoreCase
                                updatePreview()
                            }

                            Rectangle {
                                id: caseCheck
                                width: 14
                                height: 14
                                radius: 3
                                color: regexIgnoreCase ? "#2979ff" : "transparent"
                                border.color: regexIgnoreCase ? "#2979ff" : "#4c525b"
                                anchors.verticalCenter: parent.verticalCenter
                                Text {
                                    anchors.centerIn: parent
                                    text: "✓"
                                    color: "#ffffff"
                                    font.pixelSize: 10
                                    visible: regexIgnoreCase
                                }
                            }
                            Text {
                                id: caseText
                                anchors.left: caseCheck.right
                                anchors.leftMargin: 6
                                anchors.verticalCenter: parent.verticalCenter
                                text: "忽略大小写"
                                color: "#b0b5be"
                                font.pixelSize: 12
                            }
                        }

                        Rectangle {
                            anchors.left: repLabel.right
                            anchors.leftMargin: 8
                            anchors.right: caseArea.left
                            anchors.rightMargin: 8
                            anchors.verticalCenter: parent.verticalCenter
                            height: 28
                            color: "#181a1d"
                            radius: 4
                            border.color: regexRepInput.activeFocus ? "#2979ff" : "#3c4046"

                            TextInput {
                                id: regexRepInput
                                anchors.fill: parent
                                anchors.margins: 5
                                text: regexReplacement
                                color: "#ffffff"
                                font.pixelSize: 12
                                verticalAlignment: TextInput.AlignVCenter
                                selectByMouse: true
                                onTextChanged: {
                                    regexReplacement = text
                                    updatePreview()
                                }
                            }
                        }
                    }
                }

                // 底行通用提示与保留扩展名选项
                Row {
                    spacing: 16
                    anchors.left: parent.left
                    anchors.right: parent.right

                    MouseArea {
                        width: extCheck.width + 6 + extText.implicitWidth
                        height: 24
                        cursorShape: Qt.PointingHandCursor
                        anchors.verticalCenter: parent.verticalCenter
                        onClicked: {
                            keepExt = !keepExt
                            updatePreview()
                        }

                        Rectangle {
                            id: extCheck
                            width: 14
                            height: 14
                            radius: 3
                            color: keepExt ? "#2979ff" : "transparent"
                            border.color: keepExt ? "#2979ff" : "#4c525b"
                            anchors.verticalCenter: parent.verticalCenter
                            Text {
                                anchors.centerIn: parent
                                text: "✓"
                                color: "#ffffff"
                                font.pixelSize: 10
                                visible: keepExt
                            }
                        }
                        Text {
                            id: extText
                            anchors.left: extCheck.right
                            anchors.leftMargin: 6
                            anchors.verticalCenter: parent.verticalCenter
                            text: "保留原文件扩展名（推荐）"
                            color: "#b0b5be"
                            font.pixelSize: 12
                        }
                    }

                    Text {
                        visible: activeMode === "sort"
                        text: "说明: 模板@后数字即起始值(可带负号)，位数补零；*或[name]引用原名"
                        color: "#727780"
                        font.pixelSize: 11
                        anchors.verticalCenter: parent.verticalCenter
                    }
                    Text {
                        visible: activeMode === "regex"
                        text: "说明: 替换内容留空表示删除匹配部分，支持 $1 $2 捕获组反向引用"
                        color: "#727780"
                        font.pixelSize: 11
                        anchors.verticalCenter: parent.verticalCenter
                    }
                }
            }
        }

        // 4. 预览列表表头
        Rectangle {
            width: parent.width
            height: 26
            color: "#1c1e22"
            border.color: "#282a2e"

            Row {
                anchors.fill: parent
                anchors.leftMargin: 12
                anchors.rightMargin: 12

                Text {
                    width: 44
                    text: "#"
                    color: "#7e838c"
                    font.pixelSize: 11
                    anchors.verticalCenter: parent.verticalCenter
                }
                Text {
                    width: (parent.width - 44 - 36 - 100) * 0.48
                    text: "原文件名"
                    color: "#7e838c"
                    font.pixelSize: 11
                    anchors.verticalCenter: parent.verticalCenter
                }
                Text {
                    width: 36
                    text: " "
                    anchors.verticalCenter: parent.verticalCenter
                }
                Text {
                    width: (parent.width - 44 - 36 - 100) * 0.52
                    text: "预览新文件名"
                    color: "#7e838c"
                    font.pixelSize: 11
                    anchors.verticalCenter: parent.verticalCenter
                }
                Text {
                    width: 100
                    text: "状态"
                    color: "#7e838c"
                    font.pixelSize: 11
                    horizontalAlignment: Text.AlignRight
                    anchors.verticalCenter: parent.verticalCenter
                }
            }
        }

        // 5. 预览列表主体 (支持拖放)
        Rectangle {
            width: parent.width
            height: parent.height - 34 - 36 - optionCol.height - 20 - 26 - 44
            color: "#17181a"
            clip: true

            DropArea {
                id: dropTarget
                anchors.fill: parent
                onDropped: (drop) => {
                    if (drop.urls && drop.urls.length > 0) {
                        const paths = []
                        for (let i = 0; i < drop.urls.length; i++) {
                            let u = drop.urls[i].toString()
                            if (u.indexOf("file:///") === 0) {
                                u = decodeURIComponent(u.substring(8))
                            }
                            paths.push(u)
                        }
                        const res = bridge.rename_add_paths(JSON.stringify(paths))
                        loadFilesFromJson(res)
                    }
                }
            }

            // 拖拽高亮框
            Rectangle {
                anchors.fill: parent
                anchors.margins: 4
                color: "transparent"
                border.color: "#2979ff"
                border.width: 2
                visible: dropTarget.containsDrag
            }

            // 空列表占位
            Column {
                anchors.centerIn: parent
                spacing: 8
                visible: previewModel.count === 0

                Text {
                    anchors.horizontalCenter: parent.horizontalCenter
                    text: "📁"
                    font.pixelSize: 36
                    color: "#4e525a"
                }
                Text {
                    anchors.horizontalCenter: parent.horizontalCenter
                    text: "拖放文件或文件夹到此处，或点击下方「添加文件」"
                    color: "#727781"
                    font.pixelSize: 13
                }
            }

            ListView {
                id: previewList
                anchors.fill: parent
                model: previewModel
                boundsBehavior: Flickable.StopAtBounds

                delegate: Rectangle {
                    width: previewList.width
                    height: 28
                    color: rowMouse.containsMouse ? "#22252a" : (index % 2 === 0 ? "#17181a" : "#1a1c1e")

                    MouseArea {
                        id: rowMouse
                        anchors.fill: parent
                        hoverEnabled: true
                        acceptedButtons: Qt.RightButton
                        onClicked: (mouse) => {
                            if (mouse.button === Qt.RightButton) {
                                bridge.rename_reveal_file(model.path)
                            }
                        }
                    }

                    Row {
                        anchors.fill: parent
                        anchors.leftMargin: 12
                        anchors.rightMargin: 12

                        Text {
                            width: 44
                            text: String(index + 1)
                            color: "#5b6068"
                            font.pixelSize: 11
                            anchors.verticalCenter: parent.verticalCenter
                        }
                        Text {
                            width: (parent.width - 44 - 36 - 100) * 0.48
                            text: model.name
                            color: "#9da1a8"
                            font.pixelSize: 12
                            elide: Text.ElideMiddle
                            anchors.verticalCenter: parent.verticalCenter
                        }
                        Text {
                            width: 36
                            text: "→"
                            color: "#50545c"
                            font.pixelSize: 12
                            horizontalAlignment: Text.AlignHCenter
                            anchors.verticalCenter: parent.verticalCenter
                        }
                        Text {
                            width: (parent.width - 44 - 36 - 100) * 0.52
                            text: model.newName
                            color: model.status === "ok" ? "#4dabf7" : (model.status === "conflict" ? "#ff6b6b" : "#e0e3e8")
                            font.pixelSize: 12
                            font.bold: model.status === "ok"
                            elide: Text.ElideMiddle
                            anchors.verticalCenter: parent.verticalCenter
                        }

                        // 状态小徽章
                        Item {
                            width: 100
                            height: parent.height
                            anchors.verticalCenter: parent.verticalCenter

                            Rectangle {
                                anchors.right: parent.right
                                anchors.verticalCenter: parent.verticalCenter
                                width: statusText.implicitWidth + 12
                                height: 18
                                radius: 3
                                color: model.status === "ok" ? "#1b382b" : (model.status === "conflict" ? "#441d1d" : (model.status === "invalid" ? "#432812" : "transparent"))

                                Text {
                                    id: statusText
                                    anchors.centerIn: parent
                                    text: model.status === "ok" ? "就绪" : (model.status === "conflict" ? "同名冲突" : (model.status === "invalid" ? model.error : "未改动"))
                                    color: model.status === "ok" ? "#51cf66" : (model.status === "conflict" ? "#ff8787" : (model.status === "invalid" ? "#ffa94d" : "#60646c"))
                                    font.pixelSize: 10
                                }
                            }
                        }
                    }
                }
            }
        }

        // 6. 底部统计与操作栏
        Rectangle {
            width: parent.width
            height: 44
            color: "#18191c"
            border.color: "#282a2e"

            Row {
                anchors.left: parent.left
                anchors.leftMargin: 14
                anchors.verticalCenter: parent.verticalCenter
                spacing: 12

                Text {
                    text: `共 ${fileList.length} 个文件`
                    color: "#9da1a8"
                    font.pixelSize: 12
                    anchors.verticalCenter: parent.verticalCenter
                }
                Text {
                    text: `• ${changedCount} 个将被修改`
                    color: changedCount > 0 ? "#4dabf7" : "#727780"
                    font.pixelSize: 12
                    anchors.verticalCenter: parent.verticalCenter
                }
                Text {
                    visible: conflictCount > 0
                    text: `⚠️ 存在 ${conflictCount} 个名称冲突`
                    color: "#ff6b6b"
                    font.pixelSize: 12
                    font.bold: true
                    anchors.verticalCenter: parent.verticalCenter
                }
            }

            Row {
                anchors.right: parent.right
                anchors.rightMargin: 14
                anchors.verticalCenter: parent.verticalCenter
                spacing: 8

                // 清空
                Rectangle {
                    width: 64
                    height: 30
                    radius: 4
                    color: clrMouse.containsMouse ? "#2f3238" : "#232529"
                    border.color: "#3a3e46"

                    Text {
                        anchors.centerIn: parent
                        text: "清空"
                        color: "#9da1a8"
                        font.pixelSize: 12
                    }
                    MouseArea {
                        id: clrMouse
                        anchors.fill: parent
                        hoverEnabled: true
                        cursorShape: Qt.PointingHandCursor
                        onClicked: {
                            bridge.rename_clear_files()
                            fileList = []
                            updatePreview()
                        }
                    }
                }

                // 添加文件
                Rectangle {
                    width: 76
                    height: 30
                    radius: 4
                    color: addMouse.containsMouse ? "#2f3238" : "#232529"
                    border.color: "#3a3e46"

                    Text {
                        anchors.centerIn: parent
                        text: "添加文件…"
                        color: "#c0c4cc"
                        font.pixelSize: 12
                    }
                    MouseArea {
                        id: addMouse
                        anchors.fill: parent
                        hoverEnabled: true
                        cursorShape: Qt.PointingHandCursor
                        onClicked: fileDialog.open()
                    }
                }

                // 撤销上一次重命名
                Rectangle {
                    visible: canUndo
                    width: 64
                    height: 30
                    radius: 4
                    color: undoMouse.containsMouse ? "#2d3540" : "#202833"
                    border.color: "#354b66"

                    Text {
                        anchors.centerIn: parent
                        text: "撤销"
                        color: "#6aa9ff"
                        font.pixelSize: 12
                    }
                    MouseArea {
                        id: undoMouse
                        anchors.fill: parent
                        hoverEnabled: true
                        cursorShape: Qt.PointingHandCursor
                        onClicked: {
                            const resStr = bridge.rename_undo()
                            try {
                                const res = JSON.parse(resStr)
                                if (res.success > 0) {
                                    showToast(`已成功撤销 ${res.success} 个文件的重命名`, true)
                                    canUndo = bridge.rename_can_undo()
                                    const refreshed = bridge.rename_fetch_files()
                                    loadFilesFromJson(refreshed)
                                } else {
                                    showToast("撤销失败或无改动", false)
                                }
                            } catch (e) {}
                        }
                    }
                }

                // 取消
                Rectangle {
                    width: 64
                    height: 30
                    radius: 4
                    color: cancelMouse.containsMouse ? "#2f3238" : "#232529"
                    border.color: "#3a3e46"

                    Text {
                        anchors.centerIn: parent
                        text: "取消"
                        color: "#9da1a8"
                        font.pixelSize: 12
                    }
                    MouseArea {
                        id: cancelMouse
                        anchors.fill: parent
                        hoverEnabled: true
                        cursorShape: Qt.PointingHandCursor
                        onClicked: renameWin.close()
                    }
                }

                // 开始重命名
                Rectangle {
                    id: applyBtn
                    width: 96
                    height: 30
                    radius: 4
                    property bool canApply: changedCount > 0 && conflictCount === 0 && invalidCount === 0
                    color: canApply ? (applyMouse.containsMouse ? "#3d82f6" : "#2979ff") : "#2b3445"
                    border.color: canApply ? "#3d82f6" : "#323c4e"

                    Text {
                        anchors.centerIn: parent
                        text: "开始重命名"
                        color: applyBtn.canApply ? "#ffffff" : "#6f7b8c"
                        font.pixelSize: 12
                        font.bold: true
                    }
                    MouseArea {
                        id: applyMouse
                        anchors.fill: parent
                        hoverEnabled: true
                        cursorShape: applyBtn.canApply ? Qt.PointingHandCursor : Qt.ArrowCursor
                        onClicked: {
                            if (!applyBtn.canApply) return
                            const pairs = []
                            for (let i = 0; i < fileList.length; i++) {
                                if (fileList[i].status === "ok") {
                                    pairs.push({
                                        old: fileList[i].path,
                                        new: fileList[i].newName
                                    })
                                }
                            }
                            if (pairs.length === 0) return

                            const resStr = bridge.rename_execute(JSON.stringify(pairs))
                            try {
                                const res = JSON.parse(resStr)
                                if (res.success > 0) {
                                    showToast(`成功重命名 ${res.success} 个文件！`, true)
                                    canUndo = true
                                    const refreshed = bridge.rename_fetch_files()
                                    loadFilesFromJson(refreshed)
                                } else if (res.errors && res.errors.length > 0) {
                                    showToast(`重命名失败: ${res.errors[0]}`, false)
                                }
                            } catch (e) {
                                showToast("执行重命名异常", false)
                            }
                        }
                    }
                }
            }
        }
    }

        // 点击空白处关闭模板下拉
        MouseArea {
            anchors.fill: parent
            visible: tplPopup.visible
            onClicked: tplPopup.visible = false
        }

        // 常用正则模板下拉面板
        Rectangle {
            id: tplPopup
            visible: false
            z: 900
            width: 330
            height: tplCol.height + 16
            x: 8
            y: 8
            color: "#24272c"
            border.color: "#3a3d44"
            radius: 8

            Column {
                id: tplCol
                x: 8
                y: 8
                width: parent.width - 16
                spacing: 4

                Text {
                    text: "点击模板填充到输入框"
                    color: "#727780"
                    font.pixelSize: 10
                }

                ListView {
                    width: parent.width
                    height: Math.min(contentHeight, 240)
                    model: tplModel
                    clip: true

                    delegate: Rectangle {
                        width: parent.width
                        height: 30
                        radius: 4
                        color: tplItemMouse.containsMouse ? "#2d3036" : "transparent"

                        MouseArea {
                            id: tplItemMouse
                            anchors.left: parent.left
                            anchors.right: tplDel.left
                            anchors.top: parent.top
                            anchors.bottom: parent.bottom
                            hoverEnabled: true
                            cursorShape: Qt.PointingHandCursor
                            onClicked: renameWin.applyTemplate(index)
                        }

                        Text {
                            id: tplName
                            anchors.left: parent.left
                            anchors.leftMargin: 6
                            anchors.verticalCenter: parent.verticalCenter
                            width: 120
                            text: modelData.name
                            color: "#d8dce2"
                            font.pixelSize: 11
                            elide: Text.ElideRight
                        }
                        Text {
                            anchors.left: tplName.right
                            anchors.leftMargin: 8
                            anchors.right: tplDel.left
                            anchors.rightMargin: 4
                            anchors.verticalCenter: parent.verticalCenter
                            text: (modelData.pat === "" ? "(空)" : modelData.pat) + " → " + (modelData.rep === "" ? "(删除)" : "'" + modelData.rep + "'")
                            color: "#727780"
                            font.pixelSize: 10
                            elide: Text.ElideRight
                        }
                        Item {
                            id: tplDel
                            anchors.right: parent.right
                            anchors.rightMargin: 4
                            anchors.verticalCenter: parent.verticalCenter
                            width: 22
                            height: 24
                            visible: !modelData.builtin
                            z: 2

                            Text {
                                anchors.centerIn: parent
                                text: "✕"
                                color: delMouse.containsMouse ? "#f56c6c" : "#727780"
                                font.pixelSize: 12
                            }
                            MouseArea {
                                id: delMouse
                                anchors.fill: parent
                                hoverEnabled: true
                                cursorShape: Qt.PointingHandCursor
                                onClicked: renameWin.removeTemplate(index)
                            }
                        }
                    }
                }

                Rectangle {
                    width: parent.width
                    height: 1
                    color: "#3a3d44"
                }

                Row {
                    width: parent.width
                    spacing: 6

                    Rectangle {
                        width: parent.width - 64
                        height: 26
                        radius: 4
                        color: "#181a1d"
                        border.color: tplNameInput.activeFocus ? "#2979ff" : "#3c4046"

                        TextInput {
                            id: tplNameInput
                            anchors.fill: parent
                            anchors.margins: 5
                            color: "#ffffff"
                            font.pixelSize: 11
                            verticalAlignment: TextInput.AlignVCenter
                            selectByMouse: true

                            Text {
                                anchors.verticalCenter: parent.verticalCenter
                                visible: tplNameInput.text.length === 0 && !tplNameInput.activeFocus
                                text: "模板名称(可选)"
                                color: "#5a5f68"
                                font.pixelSize: 11
                            }
                        }
                    }
                    Rectangle {
                        width: 58
                        height: 26
                        radius: 4
                        color: saveTplMouse.containsMouse ? "#2b6de8" : "#2979ff"

                        Text {
                            anchors.centerIn: parent
                            text: "保存当前"
                            color: "#ffffff"
                            font.pixelSize: 11
                        }
                        MouseArea {
                            id: saveTplMouse
                            anchors.fill: parent
                            hoverEnabled: true
                            cursorShape: Qt.PointingHandCursor
                            onClicked: renameWin.saveCurrentTemplate()
                        }
                    }
                }
            }
        }
    }

    // ---------------- 浮动 Toast 提示 ----------------
    Rectangle {
        anchors.horizontalCenter: parent.horizontalCenter
        anchors.bottom: parent.bottom
        anchors.bottomMargin: 60
        width: toastText.implicitWidth + 30
        height: 36
        radius: 6
        color: toastSuccess ? "#1e3a2b" : "#451c1c"
        border.color: toastSuccess ? "#2b6a48" : "#802b2b"
        visible: toastMessage.length > 0
        z: 999

        Row {
            anchors.centerIn: parent
            spacing: 8
            Text {
                id: toastText
                text: toastMessage
                color: "#ffffff"
                font.pixelSize: 12
                font.bold: true
                anchors.verticalCenter: parent.verticalCenter
            }
        }
    }

    // ---------------- 对话框 ----------------
    FileDialog {
        id: fileDialog
        title: "选择要重命名的文件"
        fileMode: FileDialog.OpenFiles
        onAccepted: {
            const paths = []
            for (let i = 0; i < selectedFiles.length; i++) {
                let u = selectedFiles[i].toString()
                if (u.indexOf("file:///") === 0) {
                    u = decodeURIComponent(u.substring(8))
                }
                paths.push(u)
            }
            const res = bridge.rename_add_paths(JSON.stringify(paths))
            loadFilesFromJson(res)
            renameWin.requestActivate()
        }
        onRejected: renameWin.requestActivate()
    }
}
