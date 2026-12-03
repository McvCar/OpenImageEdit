import QtQuick
import com.imageedit

// 图层面板（P2 重做）。
//
// 设计要点：
// * 背景、位图图层、矢量标记共用同一个列表 —— 模型直接来自
//   `bridge.layers_json`，行顺序就是 z 序（顶部 = 最上层）。
// * 行高 44：缩略图 34 + 名称 + 一行副信息（尺寸 / 位置 / 类型）。
// * 多选：Ctrl 点击切换、Shift 连选；主选中层仍是 `bridge.selected_layer`，
//   拖动 / 变换只作用于它。批量命令走 `layerSelectionIds` 那套。
// * 命令只放在按钮条和右键菜单里，不绑快捷键。
Item {
    id: layerPanel
    required property var host
    required property var bridge
    required property var toolbar
    required property var statusBar
    anchors.top: toolbar.bottom
    // 二级工具栏（标记栏）是全宽横条、层级也比面板高：它一出现，面板就整体
    // 下移一行，两者上下排开互不重叠。以前是让工具栏在右侧缩进，窗口一窄
    // 按钮行就没地方放、被裁掉半行。
    anchors.topMargin: host.markBarVisible ? host.toolbarHeight : 0
    anchors.right: parent.right
    anchors.bottom: statusBar.top
    // 宽度单一来源在 host。
    width: host.layerPanelWidth
    visible: host.panelVisible
    z: 50
    clip: true

    // 行样式：大号版（44px 行，缩略图 + 副信息）/ 精简版（22px 窄行，
    // PS 风格；设置面板可切换，settings.ini 记忆）。所有行内几何都从
    // compact 派生，滚动定位 / 拖放落点用的 pitch 自动跟着变。
    readonly property bool compact: bridge.layerCompact
    readonly property int rowHeight: compact ? 22 : 44
    readonly property int rowSpacing: compact ? 1 : 3
    // 面板模型保留「被折叠祖先藏住」的行（折叠/展开不重建委托）。这里是
    // 当前真正显示出来的行；拖放落点 / 滚动定位都必须按可见行算，否则
    // 隐藏行的行高会混进 y → 行号换算里。
    // ★行集合用 ListModel 增量同步（不是直接拿 JS 数组当 Repeater model）：
    // 删一层 / 删一个分组只销毁被删的那几行委托，其余行原地复用。用 JS
    // 数组时模型一换 Repeater 会把 200+ 行全部销毁重建，删除时同步卡 0.5s+
    // （用户报的「删除分组图层卡顿」）。ListModel 只存稳定的 key，行内容
    // 仍从 host.layerPanelList[index] 读，保证改名等原地刷新。
    ListModel { id: panelModel }
    property var _panelKeys: []
    property var _panelSigs: []
    function _panelKey(r) {
        return r && r.k === "group" ? "g" + r.gid : "l" + r.id
    }
    // 行的「静态内容」指纹：下标 / 名称 / 缩进 / 祖先链 / 成员数。
    // 只有指纹变了才 set 那一行，删除时其余行完全不动。
    function _panelSig(r) {
        if (!r)
            return ""
        return (r.i !== undefined ? r.i : -1) + "|" + (r.n || "")
            + "|" + (r.d || 0) + "|" + (r.k || "") + "|" + (r.id || 0)
            + "|" + (r.gid || 0) + "|" + (r.cnt || 0)
            + "|" + ((r.anc || []).join(","))
    }
    function syncPanelModel(list) {
        const nextKeys = []
        const nextSigs = []
        const nextRows = []
        for (var i = 0; i < list.length; i++) {
            nextKeys.push(_panelKey(list[i]))
            nextSigs.push(_panelSig(list[i]))
            nextRows.push(list[i])
        }
        // 1) 删掉新列表里没有的行（从后往前：只销毁这些委托）。
        for (var i = _panelKeys.length - 1; i >= 0; i--) {
            if (nextKeys.indexOf(_panelKeys[i]) < 0) {
                panelModel.remove(i, 1)
                _panelKeys.splice(i, 1)
                _panelSigs.splice(i, 1)
            }
        }
        // 2) 逐位对齐：已存在的行搬到正确位置；内容变了才 set；缺的才插入。
        for (var i = 0; i < nextKeys.length; i++) {
            if (_panelKeys[i] === nextKeys[i]) {
                if (_panelSigs[i] !== nextSigs[i]) {
                    panelModel.set(i, { rowData: nextRows[i] })
                    _panelSigs[i] = nextSigs[i]
                }
                continue
            }
            const j = _panelKeys.indexOf(nextKeys[i])
            if (j > i) {
                panelModel.move(j, i, 1)
                _panelKeys.splice(i, 0, _panelKeys.splice(j, 1)[0])
                _panelSigs.splice(i, 0, _panelSigs.splice(j, 1)[0])
            } else {
                panelModel.insert(i, { rowData: nextRows[i] })
                _panelKeys.splice(i, 0, nextKeys[i])
                _panelSigs.splice(i, 0, nextSigs[i])
            }
        }
    }
    Component.onCompleted: {
        syncPanelModel(host.layerPanelList)
        checkDropLog()
    }
    // 每次现算（不在绑定里缓存）：layerPanelList 是原地更新的 JS 数组，
    // 不会发变更通知；绑定属性会读到旧值。只在拖放 / 定位这类低频路径用。
    function visibleRowsNow() {
        const list = host.layerPanelList
        const flags = host.layerFlags
        const out = []
        for (var k = 0; k < list.length; k++) {
            const r = list[k]
            const anc = r ? (r.anc || []) : []
            let hid = false
            for (var a = 0; a < anc.length; a++) {
                const g = flags["g" + anc[a]]
                if (g && g.c === true) { hid = true; break }
            }
            if (!hid)
                out.push(r)
        }
        return out
    }
    // 模型下标 → 可见行下标（前面的隐藏行不计）。
    function visibleIndexOf(modelIndex) {
        const list = host.layerPanelList
        const flags = host.layerFlags
        let v = 0
        for (var k = 0; k < modelIndex && k < list.length; k++) {
            const r = list[k]
            const anc = r ? (r.anc || []) : []
            let hid = false
            for (var a = 0; a < anc.length; a++) {
                const g = flags["g" + anc[a]]
                if (g && g.c === true) { hid = true; break }
            }
            if (!hid)
                v++
        }
        return v
    }
    readonly property int multiCount: bridge.selectedLayerCount
    // PSD 阶段 2：图层后台加载完成前，面板所有命令一律灰掉并给进度提示。
    readonly property bool editLocked: bridge.editingLocked

    // ---- 混合模式下拉（P0）------------------------------------------
    // 选项文字由 core::BlendMode::label 提供，避免 QML 再抄一份 27 项列表。
    readonly property var blendChoices: {
        const arr = []
        const n = bridge.blend_mode_count()
        for (var i = 0; i < n; i++)
            arr.push({ i: i, n: bridge.blend_mode_label(i) })
        return arr
    }
    property bool blendListOpen: false
    // 点组标题行 = 选中整组（「组 = 一个整体」的手势入口）：
    //   * 成员写进 bridge 多选集合 → 画布出**并集包围盒**，拖动 / 缩放 /
    //     旋转都作用于整组（批量路径）；
    //   * 面板只高亮组标题行，成员行不跟着亮 —— 文件夹语义（用户定稿）：
    //     选中资源管理器里的文件夹，不会把里面的文件逐个高亮。
    //
    // ★真值只有一份，在 Rust：`bridge.selectedGroupIds`（整组选中的组，支持
    //   多个）与 `bridge.panelSelectionIds`（需要单独高亮的图层行 = 选择集
    //   去掉「已在选中组之内」的成员）。面板每一行只做一次哈希查表，不再
    //   自己按「成员恰好全选」另算一份 —— 两份真值不同步时就会出现用户报的
    //   「单选分组，子图层全部高亮 / 组和图层同时亮」。
    readonly property var selectedGroupIds: {
        try {
            return JSON.parse(bridge.selectedGroupIds)
        } catch (e) {
            return []
        }
    }
    // 整组选中的分组对象（按 host.groupList 取，带 b / o / pt 属性）。
    readonly property var selectedGroups: {
        const wanted = layerPanel.selectedGroupIds
        const list = host.groupList || []
        const out = []
        for (let w = 0; w < wanted.length; ++w) {
            for (let i = 0; i < list.length; ++i) {
                const g = list[i]
                if (g && g.id === wanted[w]) {
                    out.push(g)
                    break
                }
            }
        }
        return out
    }
    // 组行高亮查表：{ "g<id>": true }。
    readonly property var selGroupSet: {
        const ids = layerPanel.selectedGroupIds
        const out = {}
        for (let i = 0; i < ids.length; ++i)
            out["g" + ids[i]] = true
        return out
    }
    // 多组同时选中时，控件只在各组的值一致时显示具体值，否则显示「—」
    // （改一次 = 写到全部选中的组）。
    readonly property bool groupsBlendSame: {
        const groups = layerPanel.selectedGroups
        if (groups.length < 2)
            return true
        const first = groups[0].b || 0
        for (let i = 1; i < groups.length; ++i) {
            if ((groups[i].b || 0) !== first)
                return false
        }
        return true
    }
    readonly property bool groupsPassAll: {
        const groups = layerPanel.selectedGroups
        if (groups.length === 0)
            return false
        for (let i = 0; i < groups.length; ++i) {
            if (groups[i].pt === false)
                return false
        }
        return true
    }
    // 图层行高亮查表：{ "<layerId>": true }。已整组选中的成员不在其中。
    // 图层行高亮查表：{ "<layerId>": true }。已整组选中的成员不在其中。
    readonly property var panelSelIds: {
        try {
            return JSON.parse(bridge.panelSelectionIds)
        } catch (e) {
            return []
        }
    }
    readonly property var panelSelSet: {
        const ids = layerPanel.panelSelIds
        const out = {}
        for (let i = 0; i < ids.length; ++i)
            out[ids[i]] = true
        return out
    }
    // 「组属性」控件的编辑目标：只选了整组（可以多个）→ 组；什么组都没选
    // → 主选中图层；组与散层混选 → 不明确，控件禁用并说明原因（背景层
    // 不算散层，它可以和整组并存）。
    readonly property bool groupMode: layerPanel.selectedGroups.length > 0
                                      && !layerPanel.mixedSelection
    readonly property bool mixedSelection: {
        if (layerPanel.selectedGroups.length === 0)
            return false
        let baseId = null
        const list = host.layerList || []
        for (let i = 0; i < list.length; i++) {
            if (list[i] && list[i].base === true) {
                baseId = list[i].id
                break
            }
        }
        const ids = layerPanel.panelSelIds
        for (let k = 0; k < ids.length; k++) {
            if (ids[k] !== baseId)
                return true
        }
        return false
    }
    readonly property bool hasBlendTarget: layerPanel.selectedGroups.length > 0
                                           || host.selLayer !== null
    readonly property int currentBlend: {
        if (layerPanel.selectedGroups.length > 0) {
            const g = layerPanel.selectedGroups[0]
            return g && g.b !== undefined ? g.b : 0
        }
        const l = host.selLayer
        return l && l.b !== undefined ? l.b : 0
    }
    // 图层 id 是否是背景层（背景可以和整组并存，不算「散层」）。
    function isBaseId(id) {
        const list = host.layerList || []
        for (let i = 0; i < list.length; i++) {
            const l = list[i]
            if (l && String(l.id) === String(id))
                return l.base === true
        }
        return false
    }
    function currentBlendName() {
        const c = layerPanel.blendChoices[layerPanel.currentBlend]
        return c ? c.n : "正常"
    }
    function closeBlendList() { layerPanel.blendListOpen = false }
    // 某个图层 id 是否在多选集合里（完整成员集合，含已整组选中的成员）。
    function inSelection(id) {
        try {
            return JSON.parse(bridge.layerSelectionIds).indexOf(id) >= 0
        } catch (e) {
            return false
        }
    }
    // 组属性批量写回：只有一个组走原有的单组接口，多个组走批量接口
    // （一条历史）。kind：0 不透明度 / 1 混合模式 / 2 穿透。
    function applyGroupProperty(kind, value) {
        const ids = layerPanel.selectedGroupIds
        if (ids.length === 1) {
            const gid = ids[0]
            if (kind === 0)
                bridge.set_group_opacity(gid, value)
            else if (kind === 1)
                bridge.set_group_blend_mode(gid, value)
            else
                bridge.set_group_pass_through(gid, value !== 0)
            return
        }
        bridge.set_groups_property(JSON.stringify(ids), kind, value)
    }
    // 画布上点选图层 → 列表自动滚到那一行。组焦点的作废由 Rust 负责
    //（`select_layer_ex` 单选时清掉显式组焦点），面板不再自己写一份状态。
    Connections {
        target: bridge
        // ★qproperty `selected_layer` 生成的信号是 `selected_layerChanged`
        //（cxx-qt 不做驼峰转换），写成 onSelectedLayerChanged 时这个回调
        // 根本不会被调用 —— 画布点选后列表不跟着滚就是这么来的。
        function onSelected_layerChanged() {
            const ix = bridge.selected_layer
            if (ix >= 0)
                layerPanel.revealLayerRow(ix)
        }
    }

    // 画布选中图层 → 列表自动滚动到那一行（用户报的 bug：选中后列表不
    // 跟着走，看不到选的是谁）。用行下标反查显示行（组标题行 i=-1）。
    // 拖放落点用：组子树最上面成员的文档索引（z 最高）。用原始 layerList
    // （全量层，含被折叠祖先藏住的成员），按 groups_json 的 mids 匹配。
    function groupTopMemberIndex(gid) {
        let grp = null
        const groups = host.groupList
        for (var k = 0; k < groups.length; k++) {
            if (groups[k].id === gid) {
                grp = groups[k]
                break
            }
        }
        if (!grp)
            return -1
        const mids = grp.mids || []
        const layers = host.layerList
        for (var j = 0; j < layers.length; j++) {
            const l = layers[j]
            // ★跳过影子层（组样式烘焙，syn 标记）：锚点必须是「最上面的真实
            // 成员」。插到影子层上方会让新成员落到前景样式之外（描边/叠加
            // 盖不住它），跟 PS 的渲染顺序对不上。syn 是数字 1，用真值判断。
            if (l.i > 0 && !l.syn && mids.indexOf(l.id) >= 0)
                return l.i
        }
        return -1
    }

    // allowExpand：只有「选中变化」这一次才展开祖先链。延后一帧的重试只
    // 等快照刷新后定位，绝不再展开 —— 否则用户刚收起的分组会被上一次
    // 选中触发的延迟定位当场又展开。
    function revealLayerRow(index, allowExpand) {
        // 面板内部点选不需要 reveal：行本来就在眼前。否则 `select_group`
        // 选中组的 primary 成员会触发 selected_layerChanged → reveal →
        // 展开该组（用户报的「点组行就展开」）。画布点选不受影响。
        if (layerPanel._suppressReveal)
            return
        if (allowExpand === undefined)
            allowExpand = true
        const list = host.layerPanelList
        const row = rowOfLayer(list, index)
        // ★模型保留被折叠祖先藏住的行 —— 「行存在」不再等于「行可见」。
        // 先让 bridge 按文档真实状态展开整条祖先链：已展开时是 no-op
        // （不刷新、不发 JSON），也避开了「同一个 tick 里 QML 快照还没
        // 刷新」导致判定成可见、于是不去展开的问题。
        // 折叠是纯视图状态，不进撤销栈、不动像素。
        let expanded = false
        if (allowExpand)
            expanded = bridge.reveal_layer_groups(index)
        if (!expanded && row >= 0 && !host.isPanelRowHidden(list[row])) {
            layerPanel._revealTries[index] = 0
            applyRevealRow(index, row, list)
            return
        }
        // 目标仍被折叠祖先藏着（快照/绑定下一帧才刷新）：定位延到下一帧。
        if (layerPanel._revealPending === index)
            return
        layerPanel._revealPending = index
        if (layerPanel._revealTries[index] === undefined)
            layerPanel._revealTries[index] = 0
        const tries = ++layerPanel._revealTries[index]
        if (tries > 3)
            return
        Qt.callLater(function() {
            layerPanel._revealPending = -1
            layerPanel.revealLayerRow(index, false)
        })
    }
    property int _revealPending: -1
    property var _revealTries: ({})
    // 面板行点击期间为 true：抑制 selected_layerChanged → reveal 的展开。
    property bool _suppressReveal: false
    // 真正计算并应用滚动位置。行数据已刷新到这里才调用。
    function applyRevealRow(index, row, list) {
        const pitch = layerPanel.rowHeight + layerPanel.rowSpacing
        // row 是模型下标；滚动位置必须按可见行算（模型里含折叠隐藏行）。
        const vrow = layerPanel.visibleIndexOf(row)
        const y0 = vrow * pitch
        const y1 = y0 + layerPanel.rowHeight
        const viewH = listArea.height
        // ★展开组后 Repeater 的 delegate 和 layerColumn.height 要到下一帧
        // 才建好，listArea.contentHeight 此刻可能还是旧值。真实 PSD 有几
        // 百层 / 上百组，用它 clamp 会把滚动位置压回旧范围 —— 用户报的
        // 「定位不准」就是这个。用显示行数估算内容高度，不依赖滞后帧。
        const estH = layerPanel.visibleRowsNow().length * pitch + 8
        const contentH = Math.max(listArea.contentHeight, estH)
        let cy = listArea.contentY
        if (y0 < cy)
            cy = y0 - 4
        else if (y1 > cy + viewH)
            cy = y1 - viewH + 4
        cy = Math.max(0, Math.min(cy, contentH - viewH))
        // 拖动中别抢滚动（会落点错乱）；只在静止时定位。
        if (listArea.interactive)
            listArea.contentY = cy
        if (host.reportReveal)
            host.reportReveal(index, vrow, listArea.contentY, listArea.height)
    }
    function rowOfLayer(list, index) {
        for (var k = 0; k < list.length; k++) {
            const r = list[k]
            if (r && r.i === index)
                return k
        }
        return -1
    }
    // 按钮 hover 时的说明文字（面板里没有原生 tooltip，用一个固定行显示，
    // 免得浮层跑出面板边界）。
    property string hintText: ""
    // 组标题行的内联重命名（-1 = 没有）。折叠态也能改名，所以按组 id
    // 而不是显示行下标来记。
    property int renamingGroupId: -1
    // 拖动图层时悬停到的目标组 id（-1 = 没有）。组行据此高亮，明确提示
    // 「松手会放进这个组」，比只有一条细指示线更醒目。
    property int dropTargetGroupId: -1
    // 兜底：bridge 调用会同步改 layerPanelList，正在拖的 delegate 可能
    // 被当场销毁而跳过 onReleased → 绿线 / 组高亮残留。列表一变就清。
    // 行集合增量同步：删除 / 新增只动对应委托（见 syncPanelModel）。
    Connections {
        target: host
        function onPanelRowsVersionChanged() {
            layerPanel.syncPanelModel(host.layerPanelList)
            if (dropTargetGroupId >= 0)
                dropTargetGroupId = -1
            dropIndicator.visible = false
            layerPanel.checkDropLog()
        }
    }
    // 落点诊断日志通道自检：console.log 在 Windows GUI 下走
    // OutputDebugString，不进 stderr 重定向，所以诊断统一走
    // bridge.dump_panel_rows（原样打印 JSON → stdout 日志可查）。
    property bool _dropLogChecked: false
    function checkDropLog() {
        if (_dropLogChecked)
            return
        _dropLogChecked = true
        bridge.dump_panel_rows(JSON.stringify(
            { d: "drop-log", channel: "ok",
              rows: host.layerPanelList.length }))
    }

    // 点击面板内别处时先提交正在进行的重命名并收起输入框。遍历当前可见
    // 的 delegate，找到仍处于编辑态的那个。QML 里 TextInput 默认不会因
    // 点击 MouseArea 失焦，所以必须显式收口（用户报的「点别处不关闭」）。
    function commitInlineRename() {
        if (host.renamingIndex < 0 && layerPanel.renamingGroupId < 0)
            return
        for (var k = 0; k < layerRepeater.count; k++) {
            const d = layerRepeater.itemAt(k)
            if (d && d.renameField && d.renameField.visible) {
                d.renameField.finishRename(true)
                break
            }
        }
        // 兜底：即便没找到 delegate（行正在重建），也要清掉状态，否则
        // renaming 标志会残留。
        host.renamingIndex = -1
        layerPanel.renamingGroupId = -1
    }

    // ---- 小按钮（面板里到处是这种 26×24 的方形图标键）----
    //
    // 图标用 Canvas 画、不用字体符号：`⇤ ↔ ⇥` 这类符号在 Segoe UI Symbol 里
    // 字宽/基线各不相同，高 DPI 下发虚而且六个对齐键长得几乎一样。
    // `icon` 非空时走矢量路径，`glyph` 仅留给 +/⧉/✕ 这类辨识度够的字符。
    component PanelButton: Rectangle {
        id: btn
        property string glyph: ""
        property string icon: ""
        property string tip: ""
        property bool usable: true
        property bool danger: false
        // 编辑锁是全局的，按钮自身的 usable 只管「本命令当前是否可用」。
        readonly property bool effectiveUsable: usable && !layerPanel.editLocked
        signal activated()
        // 不可用时被点了一下。★默认的写法是给 MouseArea 挂 `enabled: usable`，
        // 结果按钮变灰之后连 hover 都没了：没有说明文字、点下去也毫无反馈，
        // 用户只能得出「这功能用不了」。所以 MouseArea 常开，由这里兜底解释。
        signal blocked()
        width: 26
        height: 24
        radius: 4
        color: !effectiveUsable ? "transparent"
             : (btnMa.containsMouse ? (btn.danger ? "#5d2c30" : "#414852")
                                    : "#2c3137")
        border.width: effectiveUsable ? 1 : 0
        border.color: btn.danger ? "#4d3033" : "#3a4048"
        opacity: effectiveUsable ? 1.0 : 0.35

        Text {
            anchors.centerIn: parent
            visible: btn.icon === ""
            text: btn.glyph
            color: btnMa.containsMouse && btn.effectiveUsable
                   ? (btn.danger ? "#ff9b9b" : "#ffffff") : "#c6ccd3"
            font.pixelSize: 13
            font.family: "Segoe UI Symbol"
        }

        Canvas {
            anchors.centerIn: parent
            width: 16
            height: 16
            visible: btn.icon !== ""
            property string kind: btn.icon
            property color tint: btnMa.containsMouse && btn.effectiveUsable
                                 ? (btn.danger ? "#ff9b9b" : "#ffffff") : "#c6ccd3"
            onKindChanged: requestPaint()
            onTintChanged: requestPaint()
            onPaint: {
                var ctx = getContext("2d")
                ctx.clearRect(0, 0, width, height)
                ctx.fillStyle = tint
                ctx.strokeStyle = tint
                ctx.lineWidth = 1.6
                // 参考线（对齐的那条边/中轴）：贯穿整个图标的细线。
                function railV(x) {
                    ctx.beginPath(); ctx.moveTo(x, 1.2); ctx.lineTo(x, 14.8); ctx.stroke()
                }
                function railH(y) {
                    ctx.beginPath(); ctx.moveTo(1.2, y); ctx.lineTo(14.8, y); ctx.stroke()
                }
                // 两个宽度不同的方块，贴住参考线——Photoshop 同款表达方式。
                function bar(x0, y0, x1, y1) { ctx.fillRect(x0, y0, x1 - x0, y1 - y0) }
                var k = kind
                if (k === "left") {
                    bar(4, 3, 14, 7); bar(4, 9, 10.5, 13); railV(1.6)
                } else if (k === "right") {
                    bar(2, 3, 12, 7); bar(5.5, 9, 12, 13); railV(14.4)
                } else if (k === "hcenter") {
                    bar(4, 3, 12, 7); bar(5.5, 9, 10.5, 13); railV(8)
                } else if (k === "top") {
                    bar(3, 4, 7, 14); bar(9, 4, 13, 10.5); railH(1.6)
                } else if (k === "bottom") {
                    bar(3, 2, 7, 12); bar(9, 5.5, 13, 12); railH(14.4)
                } else if (k === "vcenter") {
                    bar(3, 4, 7, 12); bar(9, 5.5, 13, 10.5); railH(8)
                } else if (k === "spread-h") {
                    bar(2, 2, 5, 14); bar(6.5, 2, 9.5, 14); bar(11, 2, 14, 14)
                } else if (k === "spread-v") {
                    bar(2, 2, 14, 5); bar(2, 6.5, 14, 9.5); bar(2, 11, 14, 14)
                } else if (k === "group" || k === "ungroup") {
                    // 文件夹轮廓；ungroup 再压一道斜杠表示「拆开」。
                    ctx.beginPath()
                    ctx.moveTo(1.5, 4); ctx.lineTo(6, 4); ctx.lineTo(7.5, 6)
                    ctx.lineTo(14.5, 6); ctx.lineTo(14.5, 13)
                    ctx.lineTo(1.5, 13); ctx.closePath(); ctx.stroke()
                    if (k === "group") {
                        railH(9.6)
                    } else {
                        ctx.beginPath()
                        ctx.moveTo(4, 1.5); ctx.lineTo(12, 14.5); ctx.stroke()
                    }
                }
            }
        }

        MouseArea {
            id: btnMa
            anchors.fill: parent
            hoverEnabled: true
            onContainsMouseChanged: {
                if (containsMouse)
                    layerPanel.hintText = btn.tip
                else if (layerPanel.hintText === btn.tip)
                    layerPanel.hintText = ""
            }
            cursorShape: btn.effectiveUsable ? Qt.PointingHandCursor : Qt.ArrowCursor
            onClicked: {
                if (layerPanel.editLocked) {
                    layerPanel.hintText = "图层仍在后台加载，可点「跳过图层加载」"
                    bridge.psd_locked_hint()
                } else if (btn.effectiveUsable) {
                    btn.activated()
                } else {
                    // 灰按钮也要能问出「为什么」：把 tip 亮在提示行里，
                    // 再让具体按钮补一句人话（如「先 Ctrl 选中两层」）。
                    layerPanel.hintText = btn.tip
                    btn.blocked()
                }
            }
        }
    }

    Rectangle {
        anchors.fill: parent
        color: "#1d2024"
    }

    // ================= 头部 =================
    Item {
        id: header
        anchors.top: parent.top
        anchors.left: parent.left
        anchors.right: parent.right
        height: headerCol.height + 16

        Column {
            id: headerCol
            anchors.top: parent.top
            anchors.topMargin: 10
            anchors.left: parent.left
            anchors.leftMargin: 10
            anchors.right: parent.right
            anchors.rightMargin: 10
            spacing: 8

            Row {
                width: parent.width
                spacing: 6

                Text {
                    text: "图层"
                    color: "#eef1f4"
                    font.pixelSize: 13
                    font.bold: true
                }
                Text {
                    anchors.verticalCenter: parent.verticalCenter
                    text: bridge.layer_count > 0
                          ? (layerPanel.multiCount > 1
                             ? "已选 " + layerPanel.multiCount + " / " + bridge.layer_count
                             : "共 " + bridge.layer_count + " 个")
                          : "暂无图层"
                    color: "#7b828a"
                    font.pixelSize: 11
                }
            }

            // ---- PSD 阶段 2：逐层进度 + 「跳过图层加载」逃生口 ----
            // 用户定稿：阶段 2 期间禁用全部编辑工具，所以必须能看见进度、
            // 并且随时能一键解锁，避免大文件把人锁死（C2-a / C2-b）。
            Rectangle {
                width: parent.width
                height: 42
                visible: layerPanel.editLocked
                color: "#26313d"
                border.color: "#46617c"
                border.width: 1
                radius: 5

                Text {
                    anchors.left: parent.left
                    anchors.leftMargin: 8
                    anchors.right: parent.right
                    anchors.rightMargin: 8
                    anchors.top: parent.top
                    anchors.topMargin: 4
                    text: bridge.psdProgress.length > 0
                          ? bridge.psdProgress : "正在加载图层…"
                    color: "#dce6f0"
                    font.pixelSize: 10
                    elide: Text.ElideRight
                }
                Text {
                    anchors.right: parent.right
                    anchors.rightMargin: 8
                    anchors.bottom: parent.bottom
                    anchors.bottomMargin: 4
                    text: "跳过图层加载，以合并预览继续编辑 ›"
                    color: "#8ec5ff"
                    font.pixelSize: 10
                    MouseArea {
                        anchors.fill: parent
                        cursorShape: Qt.PointingHandCursor
                        onClicked: bridge.skip_psd_layers()
                    }
                }
            }

            // 第一排：新建 / 复制 / 合并选中层 …… 删除（右端独立，危险色）
            Item {
                width: parent.width
                height: 24

                PanelButton {
                    id: btnNew
                    anchors.left: parent.left
                    glyph: "＋"
                    tip: "新建空图层"
                    usable: bridge.image_width > 0
                    onActivated: bridge.new_layer()
                }
                PanelButton {
                    id: btnDup
                    anchors.left: btnNew.right
                    anchors.leftMargin: 4
                    glyph: "⧉"
                    tip: "复制图层"
                    usable: bridge.selected_layer >= 0
                    onActivated: bridge.duplicate_selected_layer()
                }
                PanelButton {
                    id: btnMerge
                    anchors.left: btnDup.right
                    anchors.leftMargin: 4
                    glyph: "⤓"
                    tip: "合并选中的图层（Ctrl 点击多选，背景层不参与）"
                    usable: layerPanel.multiCount >= 2
                    onBlocked: layerPanel.hintText =
                               "合并要先选中两个以上图层：Ctrl+点击图层行（画布上的图层也可以），背景不参与"
                    onActivated: bridge.merge_selected_layers()
                }
                PanelButton {
                    id: btnGroup
                    anchors.left: btnMerge.right
                    anchors.leftMargin: 4
                    icon: "group"
                    tip: "编组（Ctrl+G）：把选中的两个以上图层收进一组，不改变 z 序"
                    usable: layerPanel.multiCount >= 2
                    onBlocked: layerPanel.hintText =
                               "编组要先选中两个以上图层：Ctrl+点击图层行，背景不参与"
                    onActivated: bridge.group_selected_layers()
                }
                PanelButton {
                    id: btnUngroup
                    anchors.left: btnGroup.right
                    anchors.leftMargin: 4
                    icon: "ungroup"
                    tip: "拆散选中的分组（Ctrl+Shift+G）：图层本身保留"
                    // 只有先点选分组（组标题行高亮）才允许拆散，避免
                    // 「以为在动图层结果把整个组拆了」的误操作（用户反馈）。
                    usable: layerPanel.selectedGroups.length > 0
                    onBlocked: layerPanel.hintText =
                               "拆散分组要先点选分组：点击组标题行（可 Ctrl 多选几个组）"
                    onActivated: {
                        // 多组同时选中 → 一次拆完（一条历史）；单组走原接口。
                        if (layerPanel.selectedGroupIds.length > 1)
                            bridge.ungroup_selected_layers()
                        else
                            bridge.ungroup_group(layerPanel.selectedGroupIds[0])
                    }
                }
                // 删除只保留在右键菜单里：右上角这个 ✕ 太像「关闭面板」，
                // 误点一次就可能删掉图层（用户反馈）。
            }

            // 第二排：对齐（6）｜ 分布（2），两组之间一条细分隔线。
            Row {
                width: parent.width
                spacing: 4

                PanelButton {
                    icon: "left"
                    tip: "左对齐"
                    usable: layerPanel.multiCount > 0
                    onActivated: bridge.align_selected_layers("left")
                }
                PanelButton {
                    icon: "hcenter"
                    tip: "水平居中"
                    usable: layerPanel.multiCount > 0
                    onActivated: bridge.align_selected_layers("hcenter")
                }
                PanelButton {
                    icon: "right"
                    tip: "右对齐"
                    usable: layerPanel.multiCount > 0
                    onActivated: bridge.align_selected_layers("right")
                }
                PanelButton {
                    icon: "top"
                    tip: "顶对齐"
                    usable: layerPanel.multiCount > 0
                    onActivated: bridge.align_selected_layers("top")
                }
                PanelButton {
                    icon: "vcenter"
                    tip: "垂直居中"
                    usable: layerPanel.multiCount > 0
                    onActivated: bridge.align_selected_layers("vcenter")
                }
                PanelButton {
                    icon: "bottom"
                    tip: "底对齐"
                    usable: layerPanel.multiCount > 0
                    onActivated: bridge.align_selected_layers("bottom")
                }

                Rectangle {
                    width: 1
                    height: 16
                    anchors.verticalCenter: parent.verticalCenter
                    color: "#3a4048"
                }

                PanelButton {
                    icon: "spread-h"
                    tip: "水平等距分布（需 3 层以上）"
                    usable: layerPanel.multiCount >= 3
                    onActivated: bridge.distribute_selected_layers("h")
                }
                PanelButton {
                    icon: "spread-v"
                    tip: "垂直等距分布（需 3 层以上）"
                    usable: layerPanel.multiCount >= 3
                    onActivated: bridge.distribute_selected_layers("v")
                }
            }

            // 第三排：混合模式（图层 / 选中组）。
            Row {
                width: parent.width
                height: 20
                spacing: 6
                visible: layerPanel.hasBlendTarget

                Text {
                    anchors.verticalCenter: parent.verticalCenter
                    text: layerPanel.selectedGroups.length > 1 ? "组混合（多组）"
                         : (layerPanel.selectedGroups.length > 0 ? "组混合" : "混合")
                    color: "#a9b0b8"
                    font.pixelSize: 11
                }

                Rectangle {
                    id: blendBtn
                    anchors.verticalCenter: parent.verticalCenter
                    width: 118
                    height: 20
                    radius: 3
                    color: layerPanel.editLocked ? "#24282d" : "#2b3036"
                    border.color: layerPanel.blendListOpen ? "#6fa8dc" : "#3a4048"
                    border.width: 1

                    Text {
                        anchors.verticalCenter: parent.verticalCenter
                        anchors.left: parent.left
                        anchors.leftMargin: 6
                        width: parent.width - 20
                        // 组与散层混选、或多个组的值不一致：目标不明确，
                        // 显示「—」。
                        text: (layerPanel.mixedSelection
                               || (layerPanel.selectedGroups.length > 1
                                   && !layerPanel.groupsBlendSame))
                               ? "—" : layerPanel.currentBlendName()
                        color: (layerPanel.editLocked || layerPanel.mixedSelection)
                               ? "#666c74" : "#e3e7eb"
                        font.pixelSize: 11
                        elide: Text.ElideRight
                    }
                    Text {
                        anchors.verticalCenter: parent.verticalCenter
                        anchors.right: parent.right
                        anchors.rightMargin: 6
                        text: "▾"
                        color: "#8ec7ff"
                        font.pixelSize: 10
                    }
                    MouseArea {
                        anchors.fill: parent
                        cursorShape: Qt.PointingHandCursor
                        onClicked: {
                            if (layerPanel.editLocked) {
                                layerPanel.hintText = "图层加载中，暂不可修改混合模式"
                                return
                            }
                            if (layerPanel.mixedSelection) {
                                layerPanel.hintText = "同时选中了分组和散层：请只选分组（或只选图层）再改混合模式"
                                return
                            }
                            layerPanel.blendListOpen = !layerPanel.blendListOpen
                        }
                    }
                }

                Rectangle {
                    visible: layerPanel.groupMode
                    anchors.verticalCenter: parent.verticalCenter
                    width: 1
                    height: 14
                    color: "#3a4048"
                }
                Rectangle {
                    id: passBtn
                    visible: layerPanel.groupMode
                    anchors.verticalCenter: parent.verticalCenter
                    width: 32
                    height: 18
                    radius: 3
                    color: layerPanel.groupMode && layerPanel.groupsPassAll
                           ? "#2f5b7d" : "#2b3036"
                    border.color: "#4a5560"
                    border.width: 1
                    Text {
                        anchors.centerIn: parent
                        text: "穿透"
                        color: "#d7e2ec"
                        font.pixelSize: 9
                    }
                    MouseArea {
                        anchors.fill: parent
                        cursorShape: Qt.PointingHandCursor
                        onClicked: {
                            if (layerPanel.editLocked || !layerPanel.groupMode)
                                return
                            // 多组：全部为穿透 → 全部关掉；否则全部打开。
                            layerPanel.applyGroupProperty(
                                2, layerPanel.groupsPassAll ? 0 : 1)
                        }
                    }
                }
            }

            // 说明行：hover 按钮时显示按钮用途，平时显示多选手势提示。
            Text {
                width: parent.width
                height: 12
                text: layerPanel.hintText.length > 0
                      ? layerPanel.hintText
                      : "Ctrl 点击加选 / 取消 · Shift 连选 · 双击名称重命名"
                color: "#6f767e"
                font.pixelSize: 10
                elide: Text.ElideRight
            }
        }

        Rectangle {
            anchors.bottom: parent.bottom
            width: parent.width
            height: 1
            color: "#31363c"
        }
    }

    // 混合模式下拉：用 Flickable 装 27 项，面板再高也不溢出。
    MouseArea {
        z: 149
        anchors.fill: parent
        visible: layerPanel.blendListOpen
        onClicked: layerPanel.closeBlendList()
    }
    Rectangle {
        id: blendList
        z: 150
        visible: layerPanel.blendListOpen
        readonly property point origin: blendBtn.mapToItem(layerPanel, 0, 0)
        x: Math.max(4, Math.min(origin.x, layerPanel.width - width - 4))
        y: origin.y + blendBtn.height + 2
        width: 178
        height: listFlick.height + 8
        color: "#2a2f35"
        border.color: "#4a5560"
        border.width: 1
        radius: 6

        Flickable {
            id: listFlick
            x: 4
            y: 4
            width: parent.width - 8
            height: Math.min(276, Math.max(48, layerPanel.height - blendList.y - 12))
            contentWidth: width
            contentHeight: blendCol.height
            clip: true
            boundsBehavior: Flickable.StopAtBounds

            Column {
                id: blendCol
                width: parent.width
                spacing: 2
                Repeater {
                    model: layerPanel.blendChoices
                    delegate: Rectangle {
                        required property var modelData
                        width: blendCol.width
                        height: 24
                        radius: 3
                        color: modelData.i === layerPanel.currentBlend ? "#3d5a80"
                             : blendItemMa.containsMouse ? "#363c44" : "transparent"
                        Text {
                            anchors.verticalCenter: parent.verticalCenter
                            anchors.left: parent.left
                            anchors.leftMargin: 8
                            text: modelData.n
                            color: "#e9eaec"
                            font.pixelSize: 11
                        }
                        Text {
                            visible: modelData.i === layerPanel.currentBlend
                            anchors.verticalCenter: parent.verticalCenter
                            anchors.right: parent.right
                            anchors.rightMargin: 8
                            text: "✓"
                            color: "#ffffff"
                            font.pixelSize: 11
                        }
                        MouseArea {
                            id: blendItemMa
                            anchors.fill: parent
                            hoverEnabled: true
                            cursorShape: Qt.PointingHandCursor
                            onClicked: {
                                layerPanel.closeBlendList()
                                if (layerPanel.groupMode)
                                    layerPanel.applyGroupProperty(1, modelData.i)
                                else
                                    bridge.set_layer_blend_mode(-1, modelData.i)
                            }
                        }
                    }
                }
            }
        }
    }

    // ================= 保真态提示 =================
    // 保真显示时文档只有 1 层（PS 原合成），分组与图层都还不存在 —— 不给
    // 入口的话，用户会以为「这个 PSD 里没有分组」。
    Rectangle {
        id: fidelityHint
        visible: bridge.fidelityMode && bridge.hasPsdLayers
        anchors.top: header.bottom
        anchors.left: parent.left
        anchors.right: parent.right
        height: visible ? 44 : 0
        color: "#2a3646"

        Text {
            anchors.left: parent.left
            anchors.leftMargin: 10
            anchors.right: parent.right
            anchors.rightMargin: 10
            anchors.verticalCenter: parent.verticalCenter
            text: "正在显示 PS 原合成（1 层）· 点此进入分层编辑，查看图层与分组"
            color: "#a8cbef"
            font.pixelSize: 11
            wrapMode: Text.WordWrap
        }

        MouseArea {
            anchors.fill: parent
            cursorShape: Qt.PointingHandCursor
            onClicked: bridge.enter_layered_editing()
        }
    }

    // ================= 列表 =================
    Flickable {
        id: listArea
        anchors.top: fidelityHint.visible ? fidelityHint.bottom : header.bottom
        anchors.bottom: panelFooter.top
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.topMargin: 6
        anchors.bottomMargin: 6
        clip: true
        contentWidth: width
        contentHeight: layerColumn.height + 8
        boundsBehavior: Flickable.StopAtBounds

        Column {
            id: layerColumn
            x: 6
            y: 4
            width: listArea.width - 12
            spacing: layerPanel.rowSpacing

            Repeater {
                id: layerRepeater
                model: panelModel

                delegate: Rectangle {
                    id: layerRow
                    required property int index
                    required property var rowData
                    // 暴露输入框给面板级「点击别处提交」逻辑。
                    property alias renameField: renameInput

                    // 行内容来自 ListModel 的 rowData 角色：删除其它行时本行
                    // 不会被整体重建，也不会因为 layerPanelList 换数组而
                    // 全体重算绑定（删除卡顿）。
                    readonly property var row: rowData
                    readonly property bool isGroup: row !== null
                        && row !== undefined && row.k === "group"
                    readonly property bool isBase: row !== null && row.base === true
                    // ★行内状态（显隐 / 锁 / 不透明度 / 尺寸位置）从 host.layerFlags
                    // 查表原位刷新：不再随 layers_json 整表重建委托（卡顿+闪烁修复）。
                    // 查不到时回退行数据（面板行本身仍带一份快照字段）。
                    readonly property var fl: row !== null
                        ? (host.layerFlags[layerRow.isGroup ? "g" + row.gid
                                                            : "l" + row.i] || row)
                        : row
                    readonly property bool locked: row !== null && fl.l === true
                    // 眼睛图标显示「自身意愿」（ev）：组隐藏时成员图标保持原样。
                    // 合成真值 v 只用于缩略图置灰等非图标语义。
                    readonly property bool vis: row !== null && fl.ev === true
                    // 文件夹语义：组行看「整组选中」集合，图层行看 Rust 算好的单独高亮
                    // 集合（已整组选中的成员不在其中）。
                    readonly property bool sel: layerRow.isGroup
                        ? layerPanel.selGroupSet["g" + layerRow.row.gid] === true
                        : (layerRow.row
                           && layerPanel.panelSelSet[layerRow.row.id] === true)
                    readonly property bool isMark: row !== null && row.k === "mark"
                    readonly property bool renaming: row !== null
                        && (layerRow.isGroup
                            ? layerPanel.renamingGroupId === row.gid
                            : (host.renamingIndex !== -1
                               && host.renamingIndex === row.i))
                    // 嵌套缩进：组行与层行都按 depth 排，PSD 的组套组才看得出来。
                    readonly property int indent: row && row.d
                        ? row.d * (layerPanel.compact ? 10 : 14) : 0
                    // 精简版行内的名字列起点：窄缩略图 + 小间距。
                    readonly property int nameX: (layerPanel.compact ? 30 : 44)
                                                 + layerRow.indent
                    // 缩略图：URL 只跟 thumbEpoch（位图内容 / 后台缩图批次）走。
                    // ★绝不能依赖 layerEpoch（= edit_epoch）：删除 / 开关隐藏 /
                    // 重排这些非像素操作也会 bump edit_epoch，绑上去会让 600+
                    // 行委托整表重算，每行还要跨 cxx-qt 调一次 layer_thumb_url，
                    // 删除/开关隐藏直接卡。Rust 侧文件名本身也只用 thumb_epoch。
                    // 组标题行没有位图，别去问 layer_thumb_url(-1)。
                    readonly property string thumbUrl: {
                        if (layerRow.isGroup)
                            return ""
                        const batch = bridge.thumbEpoch
                        return row ? bridge.layer_thumb_url(row.i) : ""
                    }
                    // 被折叠祖先藏住？模型保留全部行（折叠不重建委托），
                    // 靠这里原位显示 / 隐藏。判据与 EditorContent 的
                    // isPanelRowHidden 一致，显式读 host.layerFlags 建立依赖。
                    readonly property bool hiddenRow: {
                        const anc = row ? (row.anc || []) : []
                        const flags = host.layerFlags
                        for (var a = 0; a < anc.length; a++) {
                            const g = flags["g" + anc[a]]
                            if (g && g.c === true)
                                return true
                        }
                        return false
                    }

                    width: layerColumn.width
                    height: layerPanel.rowHeight
                    visible: !hiddenRow
                    radius: 5
                    // 拖入目标组：整行高亮成绿色，明确提示「松手放进这里」。
                    readonly property bool dropTarget: layerRow.isGroup
                        && layerPanel.dropTargetGroupId === row.gid
                    color: dropTarget ? "#2f5d3f"
                         : sel ? "#31567f"
                         : (rowMa.containsMouse ? "#2b3036" : "transparent")
                    border.width: (sel || dropTarget) ? 1 : 0
                    border.color: dropTarget ? "#7ec8a0" : "#4d84c4"

                    // 选中行左侧强调条。
                    Rectangle {
                        width: 3
                        height: parent.height - 10
                        anchors.left: parent.left
                        anchors.leftMargin: 1
                        anchors.verticalCenter: parent.verticalCenter
                        radius: 2
                        color: "#6fa8dc"
                        visible: layerRow.sel
                    }

                    // ---- 缩略图 ----
                    Item {
                        id: thumbBox
                        x: 9 + layerRow.indent
                        anchors.verticalCenter: parent.verticalCenter
                        width: layerPanel.compact ? 18 : 34
                        height: layerPanel.compact ? 18 : 34
                        visible: !layerRow.isGroup
                        clip: true
                        opacity: layerRow.vis ? 1.0 : 0.4

                        Rectangle {
                            anchors.fill: parent
                            color: "#14171a"
                            radius: 3
                        }
                        Image {
                            anchors.fill: parent
                            source: bridge.checkerTileUrl
                            fillMode: Image.Tile
                            opacity: 0.5
                        }
                        Image {
                            id: thumbImg
                            anchors.fill: parent
                            anchors.margins: 1
                            source: layerRow.thumbUrl
                            // cache：折叠/展开已不再重建委托，但结构变化（增删 /
                            // 重排 / 编组）仍会重建；URL 未变的缩略图直接命中
                            // QML 内存缓存，不再从磁盘重读闪烁。URL 按
                            // (层, pixel_epoch) 唯一，不会有陈旧内容。
                            cache: true
                            asynchronous: true
                            fillMode: Image.PreserveAspectFit
                            smooth: true
                        }
                        Rectangle {
                            anchors.fill: parent
                            color: "transparent"
                            radius: 3
                            border.width: 1
                            border.color: layerRow.sel ? "#7fb2e5" : "#3a4048"
                        }
                        // 标记层的形状种类不再打角标：thumbBox 是 clip 的，
                        // 角标一压边就被切；而且缩略图本身已经画出了形状。
                    }

                    // ---- 组标题行：左侧折叠三角 + 右侧小文件夹 ----
                    // z 要高于行本体 MouseArea：它在左侧，而 rowMa 覆盖整行
                    // （只让出右侧的眼睛/锁），不抬高会被整行点击吃掉。
                    // 用户定稿：三角形在文件夹**左边**，两个图标都别占宽度。
                    Item {
                        id: groupArrow
                        z: 3
                        x: 5 + layerRow.indent
                        anchors.verticalCenter: parent.verticalCenter
                        width: layerPanel.compact ? 22 : 36
                        height: layerPanel.rowHeight
                        visible: layerRow.isGroup

                        Canvas {
                            anchors.centerIn: parent
                            width: 36
                            height: layerPanel.rowHeight
                            // 三角/文件夹按大号行画的固定坐标；精简行等比缩小。
                            scale: layerPanel.compact ? 0.62 : 1.0
                            // 折叠态走 flags 表：模型不再随折叠重建，row.c 是
                            // 建模型时的旧快照。
                            property bool collapsed: layerRow.row
                                ? (layerRow.fl.c === true) : false
                            onCollapsedChanged: requestPaint()
                            Component.onCompleted: requestPaint()
                            onPaint: {
                                var ctx = getContext("2d")
                                ctx.clearRect(0, 0, width, height)
                                const stroke = "#8ec7ff"
                                const cy = height / 2 - 12
                                ctx.strokeStyle = stroke
                                ctx.fillStyle = stroke
                                ctx.lineWidth = 1.1
                                // 折叠三角：折叠 → 向右，展开 → 向下。
                                ctx.beginPath()
                                if (collapsed) {
                                    ctx.moveTo(4, 8 + cy)
                                    ctx.lineTo(4, 16 + cy)
                                    ctx.lineTo(10, 12 + cy)
                                } else {
                                    ctx.moveTo(3, 9 + cy)
                                    ctx.lineTo(11, 9 + cy)
                                    ctx.lineTo(7, 15 + cy)
                                }
                                ctx.closePath()
                                ctx.fill()
                                // 文件夹：主体 15,8 → 32,19；标签页更短。
                                ctx.beginPath()
                                ctx.moveTo(15, 11 + cy)
                                ctx.lineTo(15, 19 + cy)
                                ctx.lineTo(32, 19 + cy)
                                ctx.lineTo(32, 11 + cy)
                                ctx.closePath()
                                ctx.stroke()
                                ctx.beginPath()
                                ctx.moveTo(15, 11 + cy)
                                ctx.lineTo(15, 8 + cy)
                                ctx.lineTo(22, 8 + cy)
                                ctx.lineTo(24, 11 + cy)
                                ctx.closePath()
                                ctx.fill()
                            }
                        }

                        // ★只有三角形本身响应折叠。组行其它位置（含文件夹
                        // 图标、名称）都不拦截事件，落到下面的 rowMa → 只
                        // 选择分组，不展开/收起（用户定稿）。
                        MouseArea {
                            width: layerPanel.compact ? 12 : 14
                            height: parent.height
                            anchors.left: parent.left
                            anchors.verticalCenter: parent.verticalCenter
                            cursorShape: Qt.PointingHandCursor
                            onClicked: if (layerRow.row)
                                bridge.set_group_collapsed(layerRow.row.gid,
                                                           !(layerRow.fl.c === true))
                        }
                    }

                    // ---- 名称 + 副信息 ----
                    //
                    // Column 里只放两行文本：重命名的 TextInput 放在 Column
                    // **外面**。放在里面时它的隐式高度会把两行文字顶上去、
                    // 副标题被行底边切掉半截（TextInput 即使空着也占一行）。
                    Column {
                        x: layerRow.nameX
                        width: parent.width - layerRow.nameX - 54 - layerRow.indent
                        anchors.verticalCenter: parent.verticalCenter
                        spacing: 2

                        Text {
                            id: nameText
                            width: parent.width
                            height: 16
                            verticalAlignment: Text.AlignVCenter
                            text: layerRow.row ? layerRow.row.n : ""
                            color: layerRow.isGroup ? "#a8cbef"
                                 : (layerRow.sel ? "#ffffff" : "#d3d8de")
                            font.pixelSize: 12
                            font.bold: layerRow.sel || layerRow.isGroup
                            elide: Text.ElideRight
                            visible: !layerRow.renaming
                        }

                        // 副信息（尺寸 / 位置 / 类型）：大号版独有；精简版
                        // 窄行放不下，省掉（PS 行为一致：一行名字）。
                        Text {
                            width: parent.width
                            height: 13
                            verticalAlignment: Text.AlignVCenter
                            visible: !layerRow.renaming && !layerPanel.compact
                            text: {
                                if (!layerRow.row)
                                    return ""
                                const r = layerRow.row
                                if (layerRow.isGroup)
                                    return r.cnt + " 个图层 · "
                                           + (layerRow.fl.c === true
                                              ? "已折叠" : "已展开")
                                if (layerRow.isBase && layerRow.fl.bd === true)
                                    return "背景 · 已清空"
                                // 尺寸/位置/不透明度走 flags 表（原位刷新）。
                                const f = layerRow.fl
                                const pos = layerRow.isMark ? "标记"
                                    : ((f.w || 0) + "×" + (f.h || 0))
                                let s = pos + " · " + (f.x || 0) + "," + (f.y || 0)
                                if (f.o !== undefined && f.o < 100)
                                    s += " · " + f.o + "%"
                                return s
                            }
                            color: layerRow.sel ? "#c2d3e5" : "#79818a"
                            font.pixelSize: 10
                            elide: Text.ElideRight
                        }
                    }

                    TextInput {
                        id: renameInput
                        // ★z 必须高于 rowMa（整行鼠标区在它之后声明、默认盖在上层），
                        // 否则鼠标点不进输入框、光标无法定位 —— 「重命名异常」主因。
                        z: 6
                        x: layerRow.nameX
                        y: (parent.height - height) / 2
                        width: parent.width - layerRow.nameX - 54 - layerRow.indent
                        height: 20
                        visible: layerRow.renaming
                        color: "#ffffff"
                        font.pixelSize: 12
                        selectByMouse: true
                        focus: visible
                        // ★不能用 `text: layerRow.row.n` 持续绑定：用户输入会打断
                        // 绑定，第二次双击同一行时输入框保留上次的旧值。改为进入
                        // 编辑时显式灌入当前名字并全选。
                        onVisibleChanged: if (visible && layerRow.row) {
                            text = layerRow.row.n
                            forceActiveFocus()
                            selectAll()
                        }
                        onAccepted: finishRename(true)
                        onActiveFocusChanged: if (!activeFocus && visible)
                            finishRename(true)
                        Keys.onEscapePressed: {
                            finishRename(false)
                            event.accepted = true
                        }

                        function finishRename(commit) {
                            if (commit && text.trim().length > 0) {
                                if (layerRow.isGroup)
                                    bridge.rename_group(layerRow.row.gid,
                                                        text.trim())
                                else
                                    bridge.rename_layer_at(layerRow.row.i,
                                                           text.trim())
                            }
                            host.renamingIndex = -1
                            layerPanel.renamingGroupId = -1
                        }
                    }

                    // ---- 眼睛 ----
                    Item {
                        id: eyeSlot
                        anchors.right: parent.right
                        anchors.rightMargin: 26
                        anchors.verticalCenter: parent.verticalCenter
                        width: 22
                        height: 22

                        Canvas {
                            id: eyeIcon
                            anchors.centerIn: parent
                            width: 17
                            height: 17
                            property bool on: layerRow.vis
                            readonly property bool dim: layerRow.isBase
                                && layerRow.row && layerRow.fl.bd === true
                            onOnChanged: requestPaint()
                            onDimChanged: requestPaint()
                            onPaint: {
                                var ctx = getContext("2d")
                                ctx.clearRect(0, 0, width, height)
                                ctx.lineWidth = 1.4
                                ctx.strokeStyle = dim ? "#454a51"
                                                : (on ? "#8ec7ff" : "#666c74")
                                ctx.beginPath()
                                ctx.moveTo(2, 8.5)
                                ctx.quadraticCurveTo(8.5, 2.4, 15, 8.5)
                                ctx.quadraticCurveTo(8.5, 14.6, 2, 8.5)
                                ctx.stroke()
                                if (on) {
                                    ctx.beginPath()
                                    ctx.arc(8.5, 8.5, 2.4, 0, Math.PI * 2)
                                    ctx.fillStyle = ctx.strokeStyle
                                    ctx.fill()
                                } else {
                                    ctx.beginPath()
                                    ctx.moveTo(4, 13)
                                    ctx.lineTo(13, 4)
                                    ctx.stroke()
                                }
                            }
                        }

                        MouseArea {
                            anchors.fill: parent
                            enabled: !(layerRow.isBase && layerRow.row
                                       && layerRow.fl.bd === true)
                            cursorShape: Qt.PointingHandCursor
                            onClicked: if (layerRow.row) {
                                if (layerRow.isGroup)
                                    bridge.set_group_visible(layerRow.row.gid,
                                                             !(layerRow.fl.sv === undefined
                                                               ? layerRow.fl.v
                                                               : layerRow.fl.sv))
                                else if (layerRow.isBase)
                                    bridge.toggle_base_visible()
                                else
                                    // 用眼睛显示态取反：组隐藏时成员 v=false 但
                                    // ev=true，点眼睛应改「自身意愿」而不是误点亮。
                                    bridge.set_layer_eye(layerRow.row.i,
                                                         !layerRow.vis)
                            }
                        }
                    }

                    // ---- 锁 ----
                    Item {
                        id: lockSlot
                        anchors.right: parent.right
                        anchors.rightMargin: 4
                        anchors.verticalCenter: parent.verticalCenter
                        width: 20
                        height: 22

                        Canvas {
                            id: lockIcon
                            anchors.centerIn: parent
                            width: 15
                            height: 15
                            property bool on: layerRow.locked
                            onOnChanged: requestPaint()
                            onPaint: {
                                var ctx = getContext("2d")
                                ctx.clearRect(0, 0, width, height)
                                ctx.lineWidth = 1.4
                                ctx.strokeStyle = on ? "#e8b34a" : "#5c626a"
                                ctx.fillStyle = on ? "#e8b34a" : "#5c626a"
                                ctx.beginPath()
                                if (on)
                                    ctx.arc(7.5, 6.5, 3.0, Math.PI, 0)
                                else
                                    ctx.arc(7.5, 6.5, 3.0, Math.PI * 0.85,
                                            Math.PI * 0.15, false)
                                ctx.stroke()
                                ctx.beginPath()
                                ctx.roundRect ? ctx.roundRect(3.5, 6.5, 8, 6, 1.5)
                                              : ctx.rect(3.5, 6.5, 8, 6)
                                ctx.fill()
                            }
                        }

                        MouseArea {
                            anchors.fill: parent
                            cursorShape: Qt.PointingHandCursor
                            onClicked: if (layerRow.row) {
                                if (layerRow.isGroup)
                                    bridge.set_group_locked(layerRow.row.gid,
                                                            !layerRow.locked)
                                else if (layerRow.isBase)
                                    bridge.set_base_locked(!layerRow.locked)
                                else
                                    bridge.set_layer_locked(layerRow.row.i,
                                                            !layerRow.locked)
                            }
                        }
                    }

                    // ---- 行本体：点选 / 拖拽排序 / 右键菜单 ----
                    MouseArea {
                        id: rowMa
                        anchors.fill: parent
                        anchors.rightMargin: 50   // 让出眼睛和锁
                        hoverEnabled: true
                        acceptedButtons: Qt.LeftButton | Qt.RightButton
                        cursorShape: Qt.PointingHandCursor
                        property bool reordering: false
                        property int fromPos: -1
                        // 层/组拖动共用「插入缝」模型：toPos = 缝（gap），
                        // toGroup = 落点容器组（0 = 顶层，-1 = 不改归属）。
                        // toZ = 层的目标文档 z 索引（-1 = 只改归属）；组拖动
                        // 用 toAnchor + toAbove 表达「块插到锚点行上/下方」。
                        property int toPos: -1
                        property int toGroup: -1
                        property int toAnchor: -1
                        property bool toAbove: false
                        property int toZ: -1
                        property real pressY: 0
                        // 诊断：最近一次悬停的「缝上那行」快照（onReleased 打日志用）。
                        property var lastAbove: null

                        onPressed: (mouse) => {
                            // 正在重命名时点别的行本体 → 先提交并收起输入框。
                            // （点输入框自身被高 z 的 renameInput 接走，不会到这里。）
                            if (layerRow.renaming !== true
                                && (host.renamingIndex >= 0
                                    || layerPanel.renamingGroupId >= 0))
                                layerPanel.commitInlineRename()
                            if (mouse.button === Qt.RightButton) {
                                const pt = layerRow.mapToItem(layerPanel, mouse.x, mouse.y)
                                if (layerRow.isGroup) {
                                    openLayerContext(-1, false, pt,
                                                     layerRow.row.gid)
                                } else {
                                    // 右键点在「已在多选集合里」的行上：选中态保持
                                    // 原样（整组选中的成员行不高亮，但它在集合里）。
                                    if (!layerRow.sel && layerRow.row && !layerRow.locked
                                        && !layerPanel.inSelection(layerRow.row.id))
                                        bridge.select_layer(layerRow.row.i)
                                    openLayerContext(layerRow.row
                                                     ? layerRow.row.i : -1,
                                                     layerRow.locked, pt, 0)
                                }
                                return
                            }
                            pressY = mouse.y
                            reordering = false
                            toGroup = -1
                            toZ = -1
                            toAnchor = -1
                            toAbove = false
                            // ★拖动期间关掉 Flickable 的惯性/边缘滚动：否则
                            // 鼠标移到列表上下沿时 Qt 自动滚 contentY，落点
                            // 计算跟着跳，图层怎么拖都放不到想去的位置。
                            listArea.interactive = false
                        }

                        onPositionChanged: (mouse) => {
                            // 组行也允许拖动（拖进别的组 / 拖回顶层）。
                            if (!pressed || layerRow.locked || layerRow.isBase)
                                return
                            if (!reordering && Math.abs(mouse.y - pressY) > 6) {
                                reordering = true
                                // gap 是可见行下标，fromPos 也要换算成可见行，
                                // 否则有折叠行时「原地松手」会误判成移动。
                                fromPos = layerPanel.visibleIndexOf(layerRow.index)
                            }
                            if (!reordering)
                                return
                            const pitch = layerPanel.rowHeight + layerPanel.rowSpacing
                            // 落点按「可见行」算：模型里含折叠隐藏行，它们的
                            // 行高不能混进 y → 行号换算。
                            const total = layerPanel.visibleRowsNow().length
                            const colY = layerRow.mapToItem(layerColumn, 0, mouse.y).y
                            const raw = colY / pitch
                            const idx = Math.max(0, Math.min(Math.floor(raw), total - 1))
                            // 「插入缝」几何量提前算好，层/组拖动共用：行的
                            // 上半 = 缝在该行上方、下半 = 缝在下方；above =
                            // 缝上面那行（决定落点容器与 z 锚点）。
                            const inUpper = (raw - Math.floor(raw)) < 0.5
                            const gap = Math.max(0, Math.min(inUpper ? idx : idx + 1,
                                                             total - 1))
                            const above = gap > 0
                                ? layerPanel.visibleRowsNow()[gap - 1] : null
                            lastAbove = above
                            const draggedGroup = layerRow.row && layerRow.isGroup
                                                 ? layerRow.row.gid : 0
                            if (draggedGroup > 0) {
                                // ★组拖动同样用「插入缝」：above = 缝上面
                                // 那行。组标题行下方 = 进该组（嵌套，成为组
                                // 内最上）；层行下方 = 组块排到那行下面（同
                                // 级换位 / 跨容器）；列表顶 / 背景上方 = 顶
                                // 层最上 / 顶层最底。防环由 bridge 校验。
                                const parentGid = layerRow.row.g || 0
                                toPos = gap
                                toGroup = -1
                                toAnchor = -1
                                toAbove = false
                                if (gap === 0 || !above) {
                                    toGroup = 0
                                    const layers = host.layerList
                                    if (layers.length > 1) {
                                        toAnchor = layers[0].i
                                        toAbove = true
                                    }
                                } else if (above.k === "group") {
                                    // 缝在组标题行下方 = 嵌套进该组最上。
                                    toGroup = above.gid
                                    const m = layerPanel.groupTopMemberIndex(above.gid)
                                    if (m > 0) {
                                        toAnchor = m
                                        toAbove = true
                                    }
                                } else if (above.base) {
                                    toGroup = 0
                                    toAnchor = 1
                                    toAbove = false
                                } else {
                                    // 缝在层行下方：组块排到该行下面。
                                    toGroup = above.g || 0
                                    toAnchor = above.i
                                    toAbove = false
                                }
                                const meaningful = toGroup !== parentGid
                                                   || (toAnchor > 0)
                                dropIndicator.y = layerColumn.y + gap * pitch - 2
                                dropIndicator.visible = meaningful && gap !== fromPos
                                dropIndicator.color = toGroup > 0 ? "#7ec8a0" : "#6fa8dc"
                                layerPanel.dropTargetGroupId = toGroup > 0 ? toGroup : -1
                                return
                            }
                            // ★层拖动用「插入缝」判定（PS 语义）：行的上半 =
                            // 缝在这行上方、下半 = 缝在这行下方。以前按最近行
                            // 中心取整，拖到 图层24 下缘一点就被吸附成组标题行
                            // → 误判「放进下面的组」（用户报的问题）。
                            // 缝的容器 = 缝上面那行的容器：层行 → 它的组；
                            // 组标题行 → 该组自身；列表顶端 → 顶层。
                            const from = layerRow.row ? layerRow.row.i : -1
                            const fromGroup = layerRow.row ? (layerRow.row.g || 0) : 0
                            toPos = gap
                            toZ = -1
                            toAnchor = -1
                            toAbove = false
                            // z 索引换算（文档索引，越大越顶）：move_layer 是
                            // 先 remove 再 insert，`to` 即最终文档索引。锚点
                            // 索引先按「自己被移走」平移：m' = m > from ? m-1 : m。
                            //   缝在锚点显示位下方（更底层）→ to = m' - 1
                            //   缝在锚点显示位上方（更顶层）→ to = m' + 1
                            // 上限 = layerList.length - 1：MoveLayer 是
                            // remove 后 insert，insert 位置允许 = 移除后
                            // 的长度（append = 成为全文档最顶层）。n-2 会把
                            // 「插到最顶」钳掉一位：组顶成员就是全文档最顶
                            // 层时，拖到组顶必现落点差一位。
                            const cap = Math.max(0, host.layerList.length - 1)
                            if (gap === 0 || !above) {
                                toGroup = 0
                                const layers = host.layerList
                                const topI = layers.length ? layers[0].i : -1
                                // 自己已经是最顶层时拖到最顶 = 无事可做。
                                // to = topI：remove 后 append 位 → 自己成为
                                // 新的最顶层（topI-1 会落到第二名）。
                                if (topI > 0 && topI !== from)
                                    toZ = Math.min(topI, cap)
                            } else if (above.k === "group") {
                                // 缝在组标题行下方 = 进该组、插到子树最上面
                                // 成员上方（z 更高，成为新的最上成员）。
                                // 锚点是自己（自己已是该组最上成员）= 无事可做。
                                toGroup = above.gid
                                const m = layerPanel.groupTopMemberIndex(above.gid)
                                if (m > 0 && m !== from) {
                                    const mp = m > from ? m - 1 : m
                                    toZ = Math.min(mp + 1, cap)
                                }
                            } else if (above.base) {
                                // 缝在背景行上方 = 最底层（紧贴背景上面）。
                                toGroup = 0
                                toZ = 1
                            } else {
                                // 缝在层行下方 = 与它同容器、紧贴它下面
                                // （z 更低一位）。锚点是自己 = 无事可做。
                                // ★to = m'，不是 m'-1：insert at m' 会把
                                // 锚点顶到 m'+1，落点正好紧贴锚点下方；
                                // 用 m'-1 会和锚点下面那层换位、反而往下掉
                                // （from=1, m=5 → to=3 把 idx4 顶上去）。
                                toGroup = above.g || 0
                                const m = above.i
                                if (m > 0 && m !== from)
                                    toZ = Math.max(1, m > from ? m - 1 : m)
                            }
                            dropIndicator.y = layerColumn.y + gap * pitch - 2
                            dropIndicator.visible = toZ !== from || toGroup !== fromGroup
                            dropIndicator.color = toGroup > 0 ? "#7ec8a0" : "#6fa8dc"
                            layerPanel.dropTargetGroupId = toGroup > 0 ? toGroup : -1
                        }

                        onReleased: (mouse) => {
                            if (mouse.button === Qt.RightButton)
                                return
                            // ★先快照落点、清理视觉状态，再调 bridge：
                            // qinvokable 同步触发 layers_json NOTIFY → 列表
                            // 重建 → 本 delegate 当场销毁，放后面的清理代码
                            // 不会执行 → 绿线 / 组高亮残留（用户报的问题）。
                            const doMove = reordering && toPos >= 0
                            const dragGid = layerRow.row && layerRow.isGroup
                                            ? layerRow.row.gid : 0
                            const snapRow = layerRow.row
                            const snapToGroup = toGroup
                            const snapToZ = toZ
                            const snapAnchor = toAnchor
                            const snapAbove = toAbove
                            const snapParent = snapRow ? (snapRow.g || 0) : 0
                            // 落点诊断：真实交互里 gap/above 的实际值
                            // （dump_panel_rows → stdout → debug 日志可查）。
                            const ab = lastAbove
                            bridge.dump_panel_rows(JSON.stringify({
                                d: "drop",
                                kind: dragGid > 0 ? "group" : "layer",
                                doMove: doMove, gap: toPos,
                                row: snapRow ? { n: snapRow.n, i: snapRow.i,
                                                 g: snapRow.g || 0,
                                                 k: snapRow.k || "" } : null,
                                toG: snapToGroup, toZ: snapToZ,
                                anchor: snapAnchor, abv: snapAbove,
                                ab: ab ? { k: ab.k, i: ab.i, gid: ab.gid,
                                           n: ab.n, g: ab.g || 0 } : null
                            }))
                            reordering = false
                            toPos = -1
                            toGroup = -1
                            toZ = -1
                            toAnchor = -1
                            toAbove = false
                            layerPanel.dropTargetGroupId = -1
                            dropIndicator.visible = false
                            listArea.interactive = true
                            if (doMove) {
                                if (dragGid > 0) {
                                    // 组拖动（缝模型）：★一次调用完成归组 +
                                    // z 排序。拆两次 qinvokable 时第一步的
                                    // layers_json 同步重建会销毁本 delegate、
                                    // 第二步永远不执行（用户报「换分组后
                                    // 顺序异常 / 固定在最上面」的根因）。
                                    // target=-1 = 只排序不改归属；anchor=-1
                                    // = 只归组不排序（bridge 侧分支处理）。
                                    const needRegroup =
                                        snapToGroup >= 0 && snapToGroup !== snapParent
                                    if (needRegroup || snapAnchor > 0) {
                                        bridge.dump_panel_rows(JSON.stringify(
                                            { d: "drop-call",
                                              op: "move_group_to_group_at",
                                              gid: dragGid, g: snapToGroup,
                                              anchor: snapAnchor,
                                              above: snapAbove }))
                                        bridge.move_group_to_group_at(
                                            dragGid,
                                            needRegroup ? snapToGroup : -1,
                                            snapAnchor > 0 ? snapAnchor : -1,
                                            snapAbove)
                                    }
                                } else if (snapRow && snapRow.i > 0) {
                                    // 层拖动：★同样一次调用完成归组 + 落位。
                                    // toZ 是按 PS 缝语义算好的插入 z 索引
                                    // （见 onPositionChanged）；snapToZ<0 =
                                    // 只归组（空组 / 落点无 z 变化）。
                                    const from = snapRow.i
                                    const fromGroup = snapRow.g || 0
                                    if (snapToGroup >= 0 && snapToGroup !== fromGroup) {
                                        bridge.dump_panel_rows(JSON.stringify(
                                            { d: "drop-call",
                                              op: "move_layer_to_group_at",
                                              from: from, g: snapToGroup,
                                              z: snapToZ }))
                                        bridge.move_layer_to_group_at(
                                            from, snapToGroup, snapToZ)
                                    } else if (snapToZ >= 0 && snapToZ !== from) {
                                        bridge.dump_panel_rows(JSON.stringify(
                                            { d: "drop-call", op: "reorder_layer",
                                              from: from, z: snapToZ }))
                                        bridge.reorder_layer(from, snapToZ)
                                    } else {
                                        bridge.dump_panel_rows(JSON.stringify(
                                            { d: "drop-skip", from: from,
                                              z: snapToZ, g: snapToGroup }))
                                    }
                                }
                            } else if (snapRow
                                       && (!layerRow.locked || layerRow.isGroup)) {
                                // 锁定层/背景也可以点选（选中不等于可编辑：
                                // 移动、删除仍被锁定拦截），否则用户没法查看
                                // 或改它们的属性。Ctrl = 切换 / 并入，Shift = 连选，
                                // 普通点击 = 单选。
                                // 事件自带的 modifiers 在「先松鼠标再松 Ctrl」时
                                // 偶尔拿不到 Ctrl（释放事件里键盘状态已经是新的），
                                // 所以再问一次实时键状态（bit0 Shift / bit1 Ctrl）。
                                const bits = bridge.modifier_bits()
                                const ctrl = (mouse.modifiers & Qt.ControlModifier) !== 0
                                             || (bits & 2) !== 0
                                const shift = (mouse.modifiers & Qt.ShiftModifier) !== 0
                                              || (bits & 1) !== 0
                                // ★点选期间抑制 reveal：面板里点组行 / 层行
                                // 不需要展开所在组（行就在眼前）。不加这个，
                                // 点组行会因 selected_layerChanged → reveal
                                // 把该组展开（用户报的「点三角形外也展开」）。
                                layerPanel._suppressReveal = true
                                if (layerRow.isGroup) {
                                    // 点组 = 选中整组（画布出并集包围盒、批量变换
                                    // 吃整组），面板只亮组标题行。修饰键与图层行
                                    // 同一套：Ctrl = 整组加选 / 取消，Shift = 连选
                                    // （主选中层到该组的区间并入）。
                                    bridge.select_group(snapRow.gid,
                                                        ctrl ? 1 : (shift ? 2 : 0))
                                } else {
                                    if (!ctrl && !shift)
                                        bridge.sel_clear()
                                    bridge.select_layer_ex(snapRow.i,
                                                           ctrl ? 1 : (shift ? 2 : 0))
                                }
                                layerPanel._suppressReveal = false
                            }
                        }

                        onCanceled: {
                            // Alt+Tab / 浮层抢焦点导致丢鼠标：标志和滚动锁都要复位，
                            // 否则列表永久不可滚、下一次拖也起不来。
                            reordering = false
                            toPos = -1
                            toGroup = -1
                            toZ = -1
                            toAnchor = -1
                            toAbove = false
                            layerPanel.dropTargetGroupId = -1
                            dropIndicator.visible = false
                            listArea.interactive = true
                        }

                        // ★只有双击在**名称文字上**才进入重命名（用户定稿）：
                        // 双击缩略图、空白处不再弹输入框。`mouse` 是 rowMa 坐标，
                        // 把名称文字的实际矩形（按内容宽度，不含省略号后的
                        // 空白）映射过来做命中测试。
                        onDoubleClicked: (mouse) => {
                            if (!layerRow.row || layerRow.isBase)
                                return
                            const tl = nameText.mapToItem(rowMa, 0, 0)
                            const nameW = Math.min(nameText.implicitWidth,
                                                   nameText.width)
                            const onName = mouse.x >= tl.x
                                          && mouse.x <= tl.x + Math.max(nameW, 12)
                                          && mouse.y >= tl.y
                                          && mouse.y <= tl.y + nameText.height
                            if (!onName)
                                return
                            // 先关掉可能正在编辑的其它行，否则两个输入框同时
                            // 抢焦点；设置状态后 renameInput 的 visible 绑定会
                            // 自动获得焦点并在 onVisibleChanged 里全选。
                            host.renamingIndex = -1
                            layerPanel.renamingGroupId = -1
                            if (layerRow.isGroup)
                                layerPanel.renamingGroupId = layerRow.row.gid
                            else
                                host.renamingIndex = layerRow.row.i
                        }
                    }
                }
            }
        }

        // 拖拽排序的插入位置提示线（放在 Column 外面：Column 会接管子项 y）。
        Rectangle {
            id: dropIndicator
            visible: false
            x: layerColumn.x
            width: layerColumn.width
            height: 2
            radius: 1
            color: "#6fa8dc"
            z: 10
        }

        // 滚动条：只在滚动 / 拖拽期间短暂出现，停手 900ms 后淡出。
        // Qt 的 Flickable 默认不画滚动条，长列表（100+ 层）时用户不知道
        // 还能往下滚；常驻又占地方，所以用「滚动时才显示」。
        // 右缘 14px 是热区：可拖 thumb、可点 track 跳转（用户反馈：
        // 滚动条不能只是个指示灯，得有正常滚动条的手感）。
        Item {
            id: scrollHot
            z: 12
            anchors.right: parent.right
            anchors.top: parent.top
            anchors.bottom: parent.bottom
            width: 10
            visible: listArea.contentHeight > listArea.height + 1

            function ensureVisible() {
                layerPanel.scrollBarVisible = true
                scrollBarHide.restart()
            }

            Rectangle {
                id: listScrollBar
                anchors.right: parent.right
                anchors.rightMargin: 2
                anchors.top: parent.top
                width: 4
                radius: 2
                height: Math.max(24,
                    listArea.height * listArea.height
                    / Math.max(listArea.contentHeight, 1))
                y: listArea.contentHeight > listArea.height
                   ? listArea.contentY / (listArea.contentHeight - listArea.height)
                     * (listArea.height - height) : 0
                color: scrollMa.containsMouse || scrollMa.pressed
                       ? "#8ec7ff" : "#6fa8dc"
                opacity: layerPanel.scrollBarVisible ? 0.85 : 0
                Behavior on opacity { NumberAnimation { duration: 180 } }
            }

            MouseArea {
                id: scrollMa
                anchors.fill: parent
                hoverEnabled: true
                cursorShape: Qt.PointingHandCursor
                property real grabOffset: 0

                function dragTo(newThumbY) {
                    const maxY = listArea.contentHeight - listArea.height
                    const track = listArea.height - listScrollBar.height
                    if (track <= 0 || maxY <= 0)
                        return
                    listArea.contentY = Math.max(0,
                        Math.min(maxY, newThumbY / track * maxY))
                }

                onPressed: (mouse) => {
                    // 命中 thumb → 按下点相对 thumb 顶的偏移；点在 track
                    // 其它位置 → thumb 中心跳到点击处再拖。
                    const thumbY = listScrollBar.y
                    if (mouse.y >= thumbY && mouse.y <= thumbY + listScrollBar.height)
                        grabOffset = mouse.y - thumbY
                    else
                        grabOffset = listScrollBar.height / 2
                    listArea.interactive = false
                    dragTo(mouse.y - grabOffset)
                    scrollHot.ensureVisible()
                }
                onPositionChanged: (mouse) => {
                    if (pressed)
                        dragTo(mouse.y - grabOffset)
                }
                onReleased: {
                    scrollBarHide.restart()
                    listArea.interactive = true
                }
                onCanceled: {
                    scrollBarHide.restart()
                    listArea.interactive = true
                }
            }
        }
        Timer {
            id: scrollBarHide
            interval: 900
            onTriggered: layerPanel.scrollBarVisible = false
        }

        // 滚轮速度：Flickable 默认一滚只挪一点点，长列表难用。WheelHandler
        // 吃掉滚轮事件自己算 contentY，倍率来自设置（bridge.layerScrollSpeed）。
        WheelHandler {
            target: listArea
            onWheel: (event) => {
                if (listArea.contentHeight <= listArea.height) {
                    event.accepted = true
                    return
                }
                const maxY = listArea.contentHeight - listArea.height
                // pixelDelta = 触控板像素；angleDelta/120 = 鼠标一格。
                let dy = event.pixelDelta.y
                if (dy === 0)
                    dy = (event.angleDelta.y > 0 ? -1 : 1)
                         * listArea.height * 0.15 * bridge.layerScrollSpeed
                else
                    dy *= bridge.layerScrollSpeed
                listArea.contentY = Math.max(0, Math.min(maxY,
                    listArea.contentY + dy))
                layerPanel.scrollBarVisible = true
                scrollBarHide.restart()
                event.accepted = true
            }
        }
    }

    property bool scrollBarVisible: false
    Connections {
        target: listArea
        function onContentYChanged() {
            layerPanel.scrollBarVisible = true
            scrollBarHide.restart()
        }
        function onMovingChanged() {
            if (listArea.moving) {
                layerPanel.scrollBarVisible = true
                scrollBarHide.restart()
            }
        }
    }

    // ================= 底部：不透明度 =================
    // 双用途：选中图层 → 图层不透明度；聚焦分组 → 组不透明度
    // （第三排的组滑条已删，统一从这里调，用户反馈）。
    Column {
        id: panelFooter
        anchors.bottom: parent.bottom
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.bottomMargin: 8
        anchors.leftMargin: 10
        anchors.rightMargin: 10
        spacing: 6
        visible: bridge.selected_layer >= 0
                 || layerPanel.selectedGroups.length > 0

        Rectangle { width: parent.width; height: 1; color: "#31363c" }

        Row {
            width: parent.width
            spacing: 6

            Text {
                text: "不透明度"
                color: "#a9b0b8"
                font.pixelSize: 11
                anchors.verticalCenter: parent.verticalCenter
            }

            Item {
                id: opacitySlider
                width: parent.width - 108
                height: 20
                anchors.verticalCenter: parent.verticalCenter

                property real value: 1.0
                property bool dragging: false

                function setValue(x) {
                    value = Math.min(1.0, Math.max(0.0, x / width))
                    if (layerPanel.groupMode)
                        return // 组：拖动期间只刷显示，松手一次性提交（一条历史）
                    bridge.set_selected_opacity(value, false)
                }

                Binding {
                    target: opacitySlider
                    property: "value"
                    // 组焦点优先：点的是组行，滑条就该反映组不透明度。
                    value: layerPanel.groupMode
                           ? (layerPanel.selectedGroups[0].o || 0) / 100.0
                           : (host.selLayer ? (host.selLayer.o || 0) / 100.0 : 1.0)
                    when: !opacitySlider.dragging
                }

                Rectangle {
                    anchors.verticalCenter: parent.verticalCenter
                    width: parent.width
                    height: 4
                    radius: 2
                    color: "#31363c"
                }
                Rectangle {
                    anchors.verticalCenter: parent.verticalCenter
                    width: opacitySlider.value * opacitySlider.width
                    height: 4
                    radius: 2
                    color: "#5b9dff"
                }
                Rectangle {
                    anchors.verticalCenter: parent.verticalCenter
                    x: opacitySlider.value * (opacitySlider.width - 12)
                    width: 12
                    height: 12
                    radius: 6
                    color: opMa.containsMouse || opacitySlider.dragging ? "#8ec7ff" : "#e9eaec"
                }

                MouseArea {
                    id: opMa
                    anchors.fill: parent
                    anchors.margins: -6
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    onPressed: (mouse) => {
                        opacitySlider.dragging = true
                        opacitySlider.setValue(mouse.x + 6)
                    }
                    onPositionChanged: (mouse) => {
                        if (opacitySlider.dragging)
                            opacitySlider.setValue(mouse.x + 6)
                    }
                    onReleased: {
                        opacitySlider.dragging = false
                        if (layerPanel.groupMode)
                            layerPanel.applyGroupProperty(0, opacitySlider.value)
                        else
                            bridge.set_selected_opacity(opacitySlider.value, true)
                    }
                }
            }

            Text {
                width: 40
                text: Math.round(opacitySlider.value * 100) + "%"
                color: "#a9b0b8"
                font.pixelSize: 11
                anchors.verticalCenter: parent.verticalCenter
                horizontalAlignment: Text.AlignRight
            }
        }
    }

    // ================= 右键菜单 =================
    MouseArea {
        z: 99
        anchors.fill: parent
        visible: layerContext.visible
        enabled: layerContext.visible
        onPressed: (mouse) => {
            layerContext.visible = false
            mouse.accepted = true
        }
    }

    Rectangle {
        id: layerContext
        visible: false
        z: 100
        width: 210
        height: ctxFlick.height + 10
        color: "#2a2f35"
        border.color: "#3f4650"
        border.width: 1
        radius: 7
        property int targetIndex: -1
        property bool targetLocked: false
        property bool targetIsMark: false
        // 右键点在组标题行上时 > 0；此时图层类命令全部不适用。
        property int targetGroupId: 0

        // 菜单项较多（分组/合并/排序/全选…），面板矮时用滚动兜住，
        // 否则底部项会被窗口裁掉、点不到。
        Flickable {
            id: ctxFlick
            anchors.top: parent.top
            anchors.topMargin: 5
            anchors.horizontalCenter: parent.horizontalCenter
            width: 200
            height: Math.min(ctxCol.height, Math.max(120, layerPanel.height - 24))
            contentHeight: ctxCol.height
            contentWidth: width
            clip: true
            interactive: ctxCol.height > height
            boundsBehavior: Flickable.StopAtBounds

            Column {
                id: ctxCol
                width: parent.width
                spacing: 0

            MenuRow {
                label: "新建图层"
                onActivated: {
                    layerContext.visible = false
                    bridge.new_layer()
                }
            }
            MenuRow {
                label: "重命名"
                active: layerContext.targetGroupId > 0
                        || (layerContext.targetIndex >= 0
                            && !layerContext.targetLocked)
                onActivated: {
                    layerContext.visible = false
                    host.renamingIndex = -1
                    layerPanel.renamingGroupId = -1
                    if (layerContext.targetGroupId > 0)
                        layerPanel.renamingGroupId = layerContext.targetGroupId
                    else
                        host.renamingIndex = layerContext.targetIndex
                }
            }
            MenuRow {
                label: "复制图层"
                active: layerContext.targetIndex >= 0 && !layerContext.targetLocked
                onActivated: {
                    layerContext.visible = false
                    bridge.duplicate_selected_layer()
                }
            }
            MenuRow {
                label: "编组 (Ctrl+G)"
                active: layerPanel.multiCount >= 2
                onActivated: {
                    layerContext.visible = false
                    bridge.group_selected_layers()
                }
            }
            MenuRow {
                // 只有右键点在分组标题行上才出现（用户反馈：图层行的菜单
                // 不该有拆散项，避免误拆整组）。
                label: "拆散分组"
                active: layerContext.targetGroupId > 0
                onActivated: {
                    layerContext.visible = false
                    bridge.ungroup_group(layerContext.targetGroupId)
                }
            }
            MenuRow {
                label: "折叠 / 展开分组"
                active: layerContext.targetGroupId > 0
                onActivated: {
                    layerContext.visible = false
                    // 折叠态从 flags 表读：模型不随折叠重建，行快照里的 c 是旧的。
                    const g = host.layerFlags["g" + layerContext.targetGroupId]
                    bridge.set_group_collapsed(layerContext.targetGroupId,
                                               !(g && g.c === true))
                }
            }
            MenuRow {
                label: "删除分组（含子组与成员）"
                active: layerContext.targetGroupId > 0
                onActivated: {
                    layerContext.visible = false
                    bridge.delete_group(layerContext.targetGroupId)
                }
            }
            MenuRow {
                label: "合并选中的图层"
                active: layerPanel.multiCount >= 2
                onActivated: {
                    layerContext.visible = false
                    bridge.merge_selected_layers()
                }
            }
            MenuRow {
                label: "合并向下"
                active: layerContext.targetIndex > 0 && !layerContext.targetLocked
                        && layerPanel.multiCount <= 1
                onActivated: {
                    layerContext.visible = false
                    bridge.merge_selected_down()
                }
            }
            MenuRow {
                label: "上移一层 (Ctrl+])"
                active: layerPanel.multiCount >= 1
                onActivated: {
                    layerContext.visible = false
                    bridge.move_selected_layers(1)
                }
            }
            MenuRow {
                label: "下移一层 (Ctrl+[)"
                active: layerPanel.multiCount >= 1
                onActivated: {
                    layerContext.visible = false
                    bridge.move_selected_layers(-1)
                }
            }
            MenuRow {
                label: "置顶 (Ctrl+Shift+])"
                active: layerPanel.multiCount >= 1
                onActivated: {
                    layerContext.visible = false
                    bridge.move_selected_layers_to_edge(true)
                }
            }
            MenuRow {
                label: "置底 (Ctrl+Shift+[)"
                active: layerPanel.multiCount >= 1
                onActivated: {
                    layerContext.visible = false
                    bridge.move_selected_layers_to_edge(false)
                }
            }
            MenuRow {
                label: "全选图层 (Ctrl+Alt+A)"
                active: bridge.layer_count > 1
                onActivated: {
                    layerContext.visible = false
                    bridge.select_all_layers()
                }
            }
            MenuRow {
                label: "栅格化标记"
                active: layerContext.targetIsMark
                onActivated: {
                    layerContext.visible = false
                    bridge.rasterize_selected_mark()
                }
            }
            MenuRow {
                label: "旋转角度…"
                active: layerContext.targetIndex >= 0 && !layerContext.targetLocked
                          && !layerContext.targetIsMark
                onActivated: {
                    layerContext.visible = false
                    const i = layerContext.targetIndex
                    if (i >= 0)
                        host.openRotateLayer(i)
                }
            }
            MenuRow {
                label: "导出 PNG"
                active: layerContext.targetIndex >= 0 && !layerContext.targetIsMark
                onActivated: {
                    layerContext.visible = false
                    const i = layerContext.targetIndex
                    if (i >= 0)
                        bridge.export_layer_png(i)
                }
            }
            MenuRow {
                label: layerPanel.multiCount >= 2
                       ? ("删除所选 " + layerPanel.multiCount + " 个图层")
                       : "删除图层"
                active: layerContext.targetIndex > 0 && !layerContext.targetLocked
                onActivated: {
                    layerContext.visible = false
                    // ★右键时若该行已在多选集合里，选中态保持原样（onPressed
                    // 只对「未选中行」做单选）——这里绝不能再 select_layer(i)，
                    // 否则多选会被收成一层，「删除所选」变成「删除一层」。
                    bridge.delete_selected_layers()
                }
            }
            }
        }
    }

    // 打开右键图层菜单（layerPanel 坐标），夹在面板内不溢出。
    function openLayerContext(index, locked, panelPos, groupId) {
        // 编辑锁期间不打开任何带输入框的浮层（焦点会静默废掉 Delete /
        // 工具键，见既有坑），也不给右键命令任何入口。
        if (layerPanel.editLocked) {
            bridge.psd_locked_hint()
            return
        }
        // 右键切到另一行时先收起正在编辑的输入框。
        commitInlineRename()
        layerContext.targetIndex = index
        layerContext.targetLocked = locked
        layerContext.targetIsMark = false
        layerContext.targetGroupId = groupId || 0
        if (index >= 0) {
            const list = host.layerPanelList
            for (var i = 0; i < list.length; i++) {
                if (list[i].i === index) {
                    layerContext.targetIsMark = list[i].k === "mark"
                    break
                }
            }
        }
        layerContext.x = Math.max(0, Math.min(panelPos.x,
                                 layerPanel.width - layerContext.width))
        layerContext.y = Math.max(0, Math.min(panelPos.y,
                                 layerPanel.height - layerContext.height - 8))
        layerContext.visible = true
    }

    // Esc 处理器（EditorContent）需要感知/关闭右键菜单。
    property bool contextVisible: layerContext.visible
    function closeContext() { layerContext.visible = false }
}
