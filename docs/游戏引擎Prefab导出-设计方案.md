# 设计文档：通用菜单 · 导出游戏引擎 Prefab（Cocos Creator 2.4.x）

> 状态：设计稿（待评审后实施）
> 目标：在「⋯」通用菜单中新增「导出游戏引擎 Prefab…」，弹出独立导出窗口，把当前文档的分组目录、烘焙后图层 PNG、图层清单 JSON 与 Cocos Creator 2.4.x 专属 `.meta` / `.prefab` 一次性导出。
> 参考实现：`D:\_GamePrs\XiHa\Ssgw\SsgwClient\tools\psd-extract.js`（只参考目录结构与 `psd-layers.json` 的字段做法，不参考其 PSD 解析与合成逻辑）。
> 关联文档：`docs/图层系统重构-设计确认.md`、`docs/PSD分层可编辑-B方案.md`。

---

## 1. 需求拆解

| # | 需求 | 本设计的落点 |
|---|---|---|
| 1 | 通用菜单新增「导出游戏引擎 prefab」，弹出独立导出窗口 | `TitleBar.menuTree()` 的「文件」分类新增一级命令；新增顶层 `Window`（非页面内浮层） |
| 2 | 可选择导出引擎类型与版本，当前只做 Cocos Creator 2.4.x | 窗口内两个选择器；数据表驱动，Rust 侧按 `engine + version` 分派 writer |
| 3 | 图层导出范围：全部 / 仅可见 / 仅当前选中（分组同样适用） | 三选一；Rust 侧统一解析为「层索引集合 + 组子树」 |
| 4 | 导出按钮 + 导出位置，默认当前文件旁边 | 底部「导出位置 + 浏览…」；默认 `<源文件目录>/<stem>_prefab` |
| 5 | 按规则导出分组目录 + 烘焙后图层 + 基础图层信息，目录/JSON 参考脚本 | `images/` 嵌套目录 + `psd-layers.json` + `psd-tree.txt`，规则完全对齐脚本 |
| 6 | 按引擎生成 `.meta` | PNG / 文件夹 / `.prefab` / JSON 清单都生成 2.4.x 格式 meta |
| 7 | 根据 JSON 图层配置生成引擎专属 prefab | 与 JSON 同一份内存模型生成 `.prefab`，保证二者一致 |
| 8 | 目前只做 Cocos 2.4.x prefab，其它后扩展 | `prefab/` 适配层 + `EngineWriter` 分派，新增引擎只加 writer |
| 9 | 可选导出文件树结构：分组目录 / 一维结构 | `fileLayout` 取 `tree` 或 `flat`；一维结构所有图层进 `images/`，命名为 `分组A-分组B-图层A.png` |
| 10 | 可选图层中文名自动转拼音字母 | `pinyin = true` 时逐汉字转无声调小写拼音，非汉字原样保留 |
| 11 | 可选去除图层名空格 + 自定义替代符（默认 `-`） | `replaceSpaces` / `spaceReplacement`，对层名与组名同时生效 |
| 12 | 可选导出整组烘焙图，每个分组一张，文件名=组名 | `bakeGroups = true` 时对导出树里每个组额外落一张「整组内容」PNG（+meta） |

### 1.1 本版明确不做

- 不做 Cocos Creator 3.x / Unity / Laya / Egret 的 prefab 写出（只预留分派接口）。
- 不做「按图层勾选」的树形范围选择（本版只有三个范围单选项）。
- 不做拼音多音字人工选择、声调标注；生僻字/非汉字保留原字符并记 warning。
- 不做「整组烘焙图自动挂到 prefab 组节点」——只作为独立 PNG 落盘，避免与子图层重复渲染。
- 不做导出后自动调用引擎、自动刷新 Creator 资源库。
- 不做九宫格 / 图集（Atlas）/ 自动图集（Auto Atlas）打包。
- 不改变当前画布、图层与撤销历史（导出只读文档快照）。

---

## 2. 现状盘点（可复用能力）

| 能力 | 位置 | 说明 |
|---|---|---|
| 通用菜单 | `crates/ui/qml/panels/TitleBar.qml#L53-L210` | `menuTree()` 每次展开重建，返回 `{l, sub, run, ok, sep}`；「文件」分类在 `#L86-L101` |
| 菜单渲染 | `crates/ui/qml/panels/OverflowMenu.qml`、`widgets/MenuPanel.qml` | 二级面板，点击执行 `item.run()` |
| 文档窗口内浮层 | `crates/ui/qml/panels/SettingsOverlay.qml`、`ConfirmOverlay.qml` | 半透明遮罩 + 卡片，可作为窗口视觉参考 |
| 独立窗口 | `crates/ui/qml/main.qml#L67-L90`、`qml/editor/DocWindow.qml` | `Component.createObject(null, {...})` 建顶层窗口；本功能不需要复制整套文档窗口 |
| QML 模块注册 | `crates/ui/build.rs#L13-L75` | 新增 QML 文件必须加进 `qml_files([...])`，否则 `import com.imageedit` 找不到类型 |
| Bridge 与 QML | `crates/ui/src/bridge/mod.rs#L95-L280` | `#[qproperty]` / `#[qinvokable]` 声明集中在此；实现按功能拆到 `bridge/ops/*.rs` |
| 图层模型 | `crates/core/src/layer.rs#L206-L251` | `Layer { id, name, visible, opacity, blend, mask, clipping, group, synthetic, content }` |
| 分组模型 | `crates/core/src/layer.rs#L48-L78` | `LayerGroup { id, name, visible, parent, blend, opacity, pass_through }`；成员由 `Layer::group` 反查 |
| 组子树查询 | `crates/core/src/group_ops.rs#L112-L121` | `group_subtree_layers(id)` 返回升序层索引（含嵌套组） |
| 单层位图 | `crates/core/src/layer.rs#L334-L350` | `Layer::plane()`：位图直接取 `image`，标记层栅格化为位图 |
| 图层包围盒 | `crates/core/src/layer.rs#L495-L505` | `Layer::bounds()`：offset + 尺寸（画布坐标，左上原点、Y 向下） |
| 蒙版覆盖率 | `crates/core/src/layer.rs#L195-L204` | `LayerMask::coverage(x, y)`，画布坐标 |
| 剪贴覆盖率 | `crates/core/src/group_ops.rs#L806-L836` | `Document::clip_coverage_at(index, x, y)` |
| 样式已烘焙 | `crates/decode/src/psd_layers/styles.rs#L60` | PSD 导入时投影/描边/叠加等样式已烘进 `layer.image` |
| 单层导出 PNG | `crates/ui/src/bridge/ops/document.rs#L155-L214` | 已有「另存附近 + 重名加后缀」的写法可参考 |
| 图层清单 JSON | `crates/ui/src/bridge/session.rs#L1656-L1713` | 面板用 `layers_json`，字段 `i/id/n/v/o/b/l/x/y/w/h/a/sw/sh/k/g` |
| 分组 JSON | `crates/ui/src/bridge/session.rs#L1725-L1782` | 字段 `id/n/c/v/sv/l/cnt/mids/p/d/b/o/pt` |
| 多选状态 | `crates/ui/src/bridge/ops/layer_cmds.rs#L23-L81` | `selection_indices()` + `selected_group_id` |
| 默认保存路径 | `crates/ui/src/bridge/session.rs#L1611-L1632` | 无源文件时的兜底目录 |
| 后台任务范式 | `crates/ui/src/bridge/session.rs#L527-L563`、`ops/document.rs#L329-L367` | 克隆 `Document` 到工作线程 + `mpsc` + 50ms 轮询 + `catch_unwind` |
| 资源管理器定位 | `crates/ui/src/bridge/ops/shell.rs#L112-L146` | `reveal_in_explorer()` 只定位当前源文件，导出目录需要新入口 |

结论：**不需要改 core 的渲染/合成逻辑**。导出需要的像素、蒙版、剪贴、分组、坐标都能从现有 `Document` 只读拿到；工作重点在 UI 入口、Bridge 编排与 `prefab/` 写出层。

---

## 3. 总体方案

### 3.1 数据流

```
用户点「导出游戏引擎 Prefab…」
        │
        ▼
TitleBar.menuTree() → host.openPrefabExport()（EditorContent 函数）
        │
        ▼
ExportPrefabWindow（独立 Window）
  ├─ 打开时调 bridge.prefab_export_info() 取默认目录/画布/三种范围计数
  ├─ 选择引擎、版本、范围、文件结构、命名选项、整组烘焙、导出目录
  └─ 点「导出」→ bridge.start_prefab_export(optionsJson)
        │
        ▼
Rust（UI 线程只做快照与状态）
  ├─ 校验 options / 目录
  ├─ 解析范围 → ExportSelection { layer_ids, group_id }
  ├─ session.doc.clone() + 选中信息 → 工作线程
  └─ 工作线程：
       collect（过滤/建树/坐标）
       → bake（蒙版/剪贴/PNG 编码）
       → manifest（psd-layers.json / psd-tree.txt）
       → EngineWriter（meta + prefab）
       → mpsc 进度/结果
        │
        ▼
ExportPrefabWindow 的 50ms Timer 调 bridge.poll_prefab_export()
  → 更新进度条 / 成功提示 / 失败原因 /「打开目录」
```

### 3.2 三个关键决策

**决策 A：窗口放独立 `Window`，不用页面内浮层。**
需求明确「弹出独立导出窗口」。做法：在 `EditorContent.qml` 内声明一个 `ExportPrefabWindow`（顶层 `Window`，`flags: Qt.Dialog`，`modality: Qt.WindowModal`），每条文档窗口各带一个，天然拿到自己的 `bridge`，不跨窗口共享状态。比 `main.qml` 的 `createObject` 工厂简单，也不会因为 JS 引用丢失被 GC。

**决策 B：导出逻辑放 Rust，QML 只收集选项。**
写文件、编码 PNG、生成 UUID/meta/prefab 都是纯 Rust 工作；QML 只负责三件事：展示默认值、展示进度、把选项 JSON 传下去。这样能复用现有 `Document` 数据与 `image` 编码器，也便于单元测试。

**决策 C：JSON 清单与 prefab 由同一份内存模型生成。**
先把过滤后的树构造成 `ExportModel`，再分别写 `psd-layers.json`、PNG/meta、prefab。**不**回读 JSON 再生成 prefab，避免「清单和 prefab 不一致」与二次解析错误；JSON 仍然是可对外消费的落盘配置。

---

## 4. 详细设计

### 4.1 菜单入口

在 `TitleBar.qml` 的「文件」分类中，「另存为 PSD…」之后、分隔线之后加：

```js
{ l: "导出游戏引擎 Prefab…", ok: bridge.image_width > 0 && !bridge.editingLocked,
  run: function () { host.openPrefabExport() } }
```

- `ok` 只挡「没有画布 / PSD 分层加载中（编辑锁）」；`fidelityMode` / `psdLayersPending` 不在这里灰掉，而是让窗口打开后显示阻塞提示（见 4.2），用户能明确知道「要先进入分层编辑」。
- 不放顶部图标栏：低频命令，按现有规则收进「⋯」菜单。

---

### 4.2 导出窗口 UI

新增 `crates/ui/qml/panels/ExportPrefabWindow.qml`，根类型 `Window`：

```
┌──────────────────────────────────────────────┐
│ 导出游戏引擎 Prefab                        ✕ │
├──────────────────────────────────────────────┤
│ 引擎类型   [ Cocos Creator              ▼ ]  │
│ 引擎版本   [ 2.4.x                      ▼ ]  │
│                                              │
│ 导出范围                                     │
│  (•) 导出所有图层                            │
│  ( ) 只导出可见图层（隐藏图层不导出）        │
│  ( ) 只导出当前选中的图层/分组               │
│      将导出 37 个图层 / 5 个分组              │
│                                              │
│ 文件结构                                     │
│  (•) 分组结构：按分组建子目录                │
│  ( ) 一维结构：全部放进 images/              │
│      命名示例 按钮-子组-btn_ok.png           │
│                                              │
│ 命名选项                                     │
│  [ ] 中文名自动转拼音（按钮 → anniu）        │
│  [x] 去除图层名空格，替换为 [ - ]            │
│  [ ] 额外导出整组烘焙图（每组一张，组名命名）│
│                                              │
│ 画布 1920 × 1080 · 图层 42 · 分组 6          │
├──────────────────────────────────────────────┤
│ 导出位置 [ D:/Res/ui_prefab            ][…]  │
│                          [ 取消 ] [ 导出 ]   │
└──────────────────────────────────────────────┘
```

要点：

| 项 | 设计 |
|---|---|
| 引擎 / 版本选择器 | 本版各只有一项，仍做成可展开下拉（复用 `MenuPanel` 的视觉）；选项表放 QML 常量，后续加项即可 |
| 范围单选 | 自绘 `RadioRow`（新 widget，或窗口内联）。切换时用 `prefab_export_info()` 返回的计数刷新「将导出 N 个图层 / M 个分组」 |
| 文件结构 | 两个单选项：`tree`（分组目录）/ `flat`（一维）。切到 `flat` 时在下方灰字实时展示命名示例 `分组A-分组B-图层A.png` |
| 命名选项 | 复用现有 `widgets/CheckRow.qml`；「去除空格」勾选后旁边的替代符输入框才可用（`TextInput`，默认 `-`，限制 1–3 个字符且不能含 Windows 非法字符；留空 = 直接删除空格） |
| 整组烘焙 | 勾选后每个导出组额外生成一张 PNG；计数行追加「另导出 K 张分组烘焙图」。该选项**不影响** prefab 结构 |
| 默认导出位置 | `prefab_export_info().defaultDir`：`<源文件目录>/<stem>_prefab`；无源文件时用 `default_save_path()` 的父目录（临时目录） |
| 浏览 | `QtQuick.Dialogs` 的 `FolderDialog`（Qt6 内置，项目当前未用，需确认构建 Qt 模块可用；不可用则退回 `FileDialog { fileMode: FileDialog.Directory }`） |
| 阻塞态 | `editingLocked` / `psdLayersPending` / `fidelityMode` 时：显示一行黄色提示「请先进入分层编辑并等待图层加载完成」，「导出」置灰 |
| 空范围 | 计数为 0 时「导出」置灰，并提示「当前选择没有可导出的图层」 |
| 运行态 | 进度条 + 「正在导出 12/37…」；「导出」变「取消」（P5 提供） |
| 完成态 | 成功：显示导出目录 + 「打开目录」；失败：保留窗口，显示可读错误 |
| 关闭 | 运行中关闭 = 取消任务（丢弃接收端，线程在下一个图层边界退出） |


窗口声明后，`EditorContent.qml` 增加：

```qml
ExportPrefabWindow {
    id: prefabExportWindow
    bridge: bridge
}
function openPrefabExport() { prefabExportWindow.open() }
```

并把新 QML 文件加入 `crates/ui/build.rs` 的 `qml_files([...])`。

---

### 4.3 Bridge 接口

在 `bridge/mod.rs` 的 `qobject` 块新增（实现放 `bridge/ops/prefab.rs`）：

| 类型 | 名称 | 说明 |
|---|---|---|
| `#[qproperty(bool, prefab_export_running, cxx_name="prefabExportRunning")]` | 是否在导出 | 驱动窗口进度条 |
| `#[qproperty(i32, prefab_export_progress, cxx_name="prefabExportProgress")]` | 0–100 | 按已处理图层数 |
| `#[qproperty(QString, prefab_export_message, cxx_name="prefabExportMessage")]` | 状态文本 | 「正在导出 12/37」/ 失败原因 |
| `#[qproperty(QString, prefab_export_result, cxx_name="prefabExportResult")]` | 结果 JSON | 成功后含 `outputDir`/`pngCount`/`bakedGroupCount`/`prefabPath`/`warnings` |
| `#[qinvokable] fn prefab_export_info(self) -> QString` | 打开窗口时调 | 返回默认目录、画布、三种范围计数与组计数、阻塞原因 |
| `#[qinvokable] fn start_prefab_export(self, options_json: &QString)` | 开始 | 立即返回，后续靠轮询 |
| `#[qinvokable] fn poll_prefab_export(self)` | 50ms 轮询 | 排空进度/完成消息 |
| `#[qinvokable] fn cancel_prefab_export(self)` | 取消 | 设置 `Arc<AtomicBool>` |
| `#[qinvokable] fn reveal_prefab_export_dir(self)` | 打开目录 | 复用/扩展 `shell.rs`，按配置的导出目录调 explorer |

`prefab_export_info()` 返回示例：

```json
{
  "sourcePath": "D:/Res/ui.psd",
  "baseName": "ui",
  "defaultDir": "D:/Res/ui_prefab",
  "canvas": { "width": 1920, "height": 1080 },
  "layerCount": 42,
  "groupCount": 6,
  "counts": { "all": 42, "visible": 37, "selected": 5 },
  "groupCounts": { "all": 6, "visible": 4, "selected": 2 },
  "blocked": "",
  "blockedReason": "",
  "engines": [
    { "id": "cocos-creator", "name": "Cocos Creator", "versions": ["2.4.x"] }
  ]
}
```

`blocked` 取值：`""` / `"editing-locked"` / `"psd-pending"` / `"fidelity-mode"` / `"no-document"`。

`start_prefab_export` 的 `options_json`：

```json
{
  "engine": "cocos-creator",
  "version": "2.4.x",
  "scope": "all",
  "outputDir": "D:/Res/ui_prefab",
  "fileLayout": "tree",
  "pinyin": false,
  "replaceSpaces": true,
  "spaceReplacement": "-",
  "bakeGroups": false
}
```

字段约束：

| 字段 | 取值 | 校验 |
|---|---|---|
| `fileLayout` | `"tree"` / `"flat"` | 缺省 `"tree"` |
| `pinyin` | bool | 缺省 `false` |
| `replaceSpaces` | bool | 缺省 `true` |
| `spaceReplacement` | 字符串，可为空 | 长度 ≤ 3；不能含 Windows 文件名非法字符（见 4.7.2）；空串 = 删除空格 |
| `bakeGroups` | bool | 缺省 `false` |

实现要点：

- 参数解析后先校验：引擎/版本是否支持、`outputDir` 非空、范围计数非 0、`spaceReplacement` 合法。
- 解析范围时**必须在 UI 线程**把稳定 id 解析成当时的下标/子树，再和 `Document` 快照一起交给工作线程（`Document` 已实现 `Clone`）。
- 任务结构参考现有 `SaveJob`：`PrefabExportJob { session_id, rx, cancel }` 存进 `BridgeRust`；“会话 id 不匹配”或“接收端被丢弃”都不落任何 UI 状态。
- 工作线程用 `std::panic::catch_unwind(AssertUnwindSafe(...))` 包住，避免坏图层 panic 崩进程（与保存任务一致）。
- 每个文件用现有原子写（参考 `session.rs` 的 `atomic_write`）先写临时文件再 rename，失败不会留下半张 PNG。

---

### 4.4 导出范围过滤

输入是三选一 `scope`；输出是 `ExportSelection`：

```rust
struct ExportSelection {
    layer_ids: Vec<u32>,        // 稳定 id，UI 线程解析
    group_id: Option<u32>,      // 当前组焦点（selected_group_id > 0 时）
}
```

定稿语义：

| 范围 | 图层 | 分组 |
|---|---|---|
| `all` | 所有非 `synthetic` 图层，**包含隐藏层** | 所有至少有一个被包含图层的组 |
| `visible` | `layer.visible == true` 且非 `synthetic` | 子树里至少有一个可见层的组 |
| `selected` | 当前多选集合里的图层，非 `synthetic`；若 `selected_group_id > 0`，把该组整棵子树并入 | 只需作为祖先结构出现；选中组按整组导出 |

补充规则（三个范围都适用）：

1. **`synthetic` 影子层永远不导出**：它们是 PSD 组样式的派生替身，导出会重复内容（面板也本来不显示）。
2. **可见性判定用 `layer.visible`**，不要用 `layer_display_visible()`。后者带「隐藏组前的手动显隐快照」，是给眼睛图标用的；隐藏组已经把成员批量写成 `visible=false`，`layer.visible` 才是合成口径。
3. **标记图层（Mark）照常导出**：用 `Layer::plane()` 栅格化成位图，和位图层同一套流程。
4. **背景层（`layers[0]`）当普通图层处理**：在范围内就导出；`selected` 时未选中就不导。
5. **选中组优先**：`selected_group_id > 0` 时即使多选集合只含部分成员，也按整组子树导出；`selected` 下若只选中组内一层，则只导这一层 + 祖先组节点（祖先组没有其他被导成员时也保留，作为结构）。
6. **空组不落地**：没有可导图层的组不建目录、不建 prefab 节点。
7. **非连续组**：应用允许「组 1 的成员是层 2、层 5，层 3 不属于组」。树形 prefab 无法表达这种交叉 z 序。导出时以组子树内**最小层索引**作为该组在父节点 children 里的排序键，把组收缩成一个连续块；检测到组成员不连续时在结果 `warnings` 里报一条，提示用户画布 z 序可能与 prefab 不完全一致。
8. **z 序**：`doc.layers` 索引 0 = 最底。源数组按索引升序 = 从下到上；Cocos 的 `_children` 中**越靠后越靠上**，因此 children 数组按排序键升序写入即可，不要反转。

`selected` 的实现直接复用 `Bridge::selection_indices()`（`layer_cmds.rs#L23-L42`）与 `selected_group_id`；不要读 QML 的 `layerSelectionIds` 字符串再解析。

---

### 4.5 烘焙规则（「烘焙后图层」的口径）

定义：导出的每张 PNG = 该图层**单独可见时的最终像素**（透明底），可被引擎直接当 Sprite 使用。

| 组成 | 处理 | 理由 |
|---|---|---|
| 图层样式（投影/描边/渐变叠加等） | 已在导入时烘进 `layer.image`（`decode/psd_layers/styles.rs#L60`），直接使用 | 不重复计算，结果与画布一致 |
| 图层蒙版 | **乘进 alpha**：`a *= mask.coverage(canvasX, canvasY)` | 引擎侧不还原 PS 蒙版；烘焙后所见即所得 |
| 剪贴蒙版 | 若剪贴基底也在本次导出集合内，乘 `clip_coverage_at()`；基底不在则**不烘剪贴**并记 warning | 基底不在时烘了会把整层变透明，用户会觉得「丢图」 |
| 图层不透明度 | **不烘进 PNG**，写进 prefab `_opacity` | 引擎里仍可调，且避免重复叠乘 |
| 图层混合模式 | v1 只支持 `Normal`；其它模式写 `Normal` + warning | Cocos 2.4 的 Sprite 只能表达有限混合因子，无法完整映射 PS 模式 |
| 非破坏性变换（旋转/缩放） | `layer.image` 是已变换后的显示缓存，直接导出；prefab 不再写旋转/缩放 | 与现有 `export_layer_png` 口径一致 |
| 组不透明度 / 组混合 | 组不透明度写组节点 `_opacity`；组混合模式忽略 + warning | Cocos 2.4 节点不支持组级混合；组不透明度与 PS「整组合成后再应用」在重叠处有差异 |
| 隐藏层（`all` 范围） | 照常导出 PNG，prefab 节点 `_active = false` | 用户要「全部」就保留可编辑性 |
| 整组烘焙图（`bakeGroups`） | 每个导出组额外输出一张组内容合成图（见下） | 方便引擎侧「整组一张图」的使用方式 |

像素来源：

```rust
// 位图层
let (img, offset) = (layer.img().clone(), layer.offset());
// 标记层
let (img, offset) = layer.plane();
```

然后逐像素做 alpha 修正（只在画布坐标有效处采样蒙版/剪贴），PNG 用现有 `decode::encode(..., Format::Png, quality)`（与 `export_layer_png` 相同）。

#### 整组烘焙图（可选，`bakeGroups = true`）

| 项 | 规则 |
|---|---|
| 对象 | 导出树里**每个有被导出后代的组**（含嵌套组；仅作为祖先结构的组也生成） |
| 内容 | 该组子树内、属于本次导出集合、且 `layer.visible == true` 的图层，按 z 序合成到透明底；隐藏层不参与（与画布口径一致） |
| 透明度 | 应用**本组自身** `opacity`；祖先组 opacity 不参与（每个组各烘各的）；组 `blend != Normal` 时在透明底上按 Normal 输出 + warning |
| 尺寸/位置 | 组 `bbox`（4.6），PNG 尺寸 = bbox；bbox 外透明 |
| 文件名 | 树结构：`<组名>.png`，放在该组目录内；一维结构：`<完整组路径>.png`，放 `images/` |
| meta | 与普通图层 PNG 相同，生成 image/texture/sprite-frame 三层 meta |
| prefab | **不挂**到组节点（组节点仍只有子图层），仅作为独立资源落盘 |
| 空组烘焙 | 组内可见层为 0 时仍输出全透明 PNG，并记 warning「组 X 的烘焙图为空」 |

实现依赖 core 新增只读入口 `Document::flatten_subset(layer_indices: &[usize], group: Option<GroupId>) -> RgbaImage`（内部复用现有 `composite_range`，见 5.2），避免在 ui 层重写一遍合成规则。输出后再按组 `bbox` 裁切到透明底。如果实现阶段不想动 core，可退化为「克隆文档 → 隐藏子树外图层 → `flatten_in_doc_space` → 裁切」，但每张组图都要整份合成，性能较差，仅作备选。

---

### 4.6 坐标系与层级

**坐标口径与 `psd-extract.js` 默认模式完全一致**：原点在画布**左下角**，Y 轴**向上**。JSON 里的 `bbox` / `center` 都已经是这个坐标系，prefab 直接使用，不再二次翻转。

- 画布高 `canvasH`。
- 图层 `offset = (ox, oy)`（PSD 左上原点）、尺寸 `(w, h)`：
  - `center.x = ox + w / 2`
  - `center.y = canvasH - (oy + h / 2)`
  - `bbox = { x: ox, y: canvasH - (oy + h), width: w, height: h }`（左下角 + 尺寸，Y 向上）
- 组 `bbox` = 子树内**被导出图层**的并集（同一坐标系）。

prefab 节点：

| 节点 | anchor | contentSize | position（相对父节点） |
|---|---|---|---|
| 根节点 | `(0, 0)` | 画布 `(W, H)` | `(0, 0)` |
| 组节点 | `(0, 0)` | 组 `bbox` 尺寸 | `(bbox.x - parentBBox.x, bbox.y - parentBBox.y)` |
| 图层节点 | `(0.5, 0.5)` | PNG 尺寸 | `(center.x - parentBBox.x, center.y - parentBBox.y)` |

其中「父节点」为根时 `parentBBox = (0, 0, W, H)` 的左下角即 `(0, 0)`。这样：
- 根节点放在场景任意位置，内容相对根左下角排布；
- 组节点只做层级与偏移，不额外缩放；
- 图层 Sprite 以中心对齐，符合 Creator 的常规习惯。

> 说明：Cocos 2.x 子节点坐标以父节点 anchor 为原点；根/组统一用 `(0,0)` 把原点固定为左下角，避免「anchor 改变导致整棵子树漂移」。

---

### 4.7 导出目录结构

默认 `outputDir = <源文件目录>/<stem>_prefab`；用户浏览选择的目录**直接作为导出根**，不再自动追加子目录。

#### 4.7.1 两种文件结构

`fileLayout = "tree"`（默认，分组目录）：

```
ui_prefab/                          ← 导出根（Cocos 资源目录可直接放这里）
├─ images.meta
├─ images/
│  ├─ 按钮.meta                     ← 组目录
│  ├─ 按钮/
│  │  ├─ 按钮.png                   ← 整组烘焙图（bakeGroups=true 时）
│  │  ├─ 按钮.png.meta
│  │  ├─ btn_ok.png
│  │  ├─ btn_ok.png.meta
│  │  ├─ 子组.meta
│  │  └─ 子组/
│  │     ├─ 子组.png                ← 嵌套组也各有一张整组烘焙图
│  │     ├─ 子组.png.meta
│  │     └─ icon.png
│  │     └─ icon.png.meta
│  └─ 背景图.png
│     └─ 背景图.png.meta
├─ ui.prefab
├─ ui.prefab.meta
├─ psd-layers.json
├─ psd-layers.json.meta
└─ psd-tree.txt                     ← .txt 不会被 Creator 当资源导入
```

`fileLayout = "flat"`（一维结构，所有 PNG 平铺在 `images/`，不建分组子目录）：

```
ui_prefab/
├─ images.meta
├─ images/
│  ├─ 按钮.png                      ← 组「按钮」的整组烘焙
│  ├─ 按钮.png.meta
│  ├─ 按钮-子组.png                 ← 组「按钮/子组」的整组烘焙
│  ├─ 按钮-子组.png.meta
│  ├─ 按钮-btn_ok.png               ← 图层「按钮/btn_ok」
│  ├─ 按钮-btn_ok.png.meta
│  ├─ 按钮-子组-icon.png            ← 图层「按钮/子组/icon」
│  ├─ 按钮-子组-icon.png.meta
│  ├─ 背景图.png
│  └─ 背景图.png.meta
├─ ui.prefab
├─ ui.prefab.meta
├─ psd-layers.json
├─ psd-layers.json.meta
└─ psd-tree.txt
```

一维结构只影响**落盘路径与文件名**；prefab 仍然按分组节点树生成（与文件结构无关），`psd-layers.json` 里的 `parentPath` / `groupId` 也保持完整层级。

#### 4.7.2 命名流水线（顺序固定，层名与组名都走同一套）

1. **原始名**：图层 `layer.name` 或组 `group.name`。
2. **拼音（可选，`pinyin=true`）**：逐汉字转无声调小写拼音并直接拼接（`按钮 → anniu`）；非汉字字符原样保留（`图层A → tucenga`）。生僻字/无法映射的字符回退原字符并记 warning。
3. **去空格（可选，`replaceSpaces=true`）**：把连续的半角空格、全角空格（U+3000）、Tab 替换为 `spaceReplacement`（默认 `-`）；替代符为空串 = 直接删除。只在名称内部处理，不做首尾补位。
4. **sanitize**：替换 Windows 非法字符 `< > : " / \ | ? *` 为 `_`；去掉首尾空格与点；空名 → `unnamed`；Windows 保留名（`CON`/`PRN`/`AUX`/`NUL`/`COM1..9`/`LPT1..9`）前加 `_`。
5. **一维前缀（仅 `flat`）**：`<祖先组名>-<…>-<自身名>`，分隔符固定为 `-`；树结构只用自身名。
6. **同名去重**：同一目标目录下，图层文件名、子组目录名、整组烘焙文件名共用一个命名空间；首次不加后缀，之后依次 `_1`、`_2`。

补充：

- 组路径分隔符固定 `-`，可能与「空格替代符」相同（默认都是 `-`），因此 `分组 A` 与 `分组/A` 可能落到同一个候选名；由第 6 步去重解决，报告里会记录最终名。
- 中文名在 `pinyin=false` 时原样保留（Creator 支持 CJK 资源名）；文件内容统一 UTF-8 无 BOM。
- 导出根自身的 `.meta` 不生成（若它已在 Creator 的 `assets` 下，Creator 会自己补）；只生成 `images/` 及其子目录的 meta。
- `bakeGroups=true` 时，整组烘焙图与同目录图层/子组同名时同样走 `_1` 后缀（例如组 `按钮` 与图层 `按钮.png` 撞名）。

---

### 4.8 图层清单 `psd-layers.json`

结构对齐脚本，字段只增不改；`layers` 采用**深度优先、从上到下**（与脚本 `_processNode` 一致），prefab 排序用新增的 `z` 字段。

```json
{
  "generator": "ImageEdit",
  "generatorVersion": "1.0",
  "engine": "cocos-creator",
  "engineVersion": "2.4.x",
  "scope": "visible",
  "fileLayout": "tree",
  "naming": { "pinyin": false, "replaceSpaces": true, "spaceReplacement": "-" },
  "bakeGroups": true,
  "sourceFile": "ui.psd",
  "psdSize": { "width": 1920, "height": 1080 },
  "canvas": { "width": 1920, "height": 1080 },
  "coordinateSystem": { "origin": "bottom-left", "yAxis": "up" },
  "totalLayers": 42,
  "exportedImages": 37,
  "exportedGroupImages": 5,
  "layers": [
    {
      "index": 3,
      "z": 41,
      "id": 12,
      "type": "group",
      "groupId": 7,
      "name": "按钮",
      "visible": true,
      "active": true,
      "depth": 0,
      "parentPath": "/",
      "parentGroupId": 0,
      "bbox": { "x": 100, "y": 700, "width": 300, "height": 80 },
      "center": { "x": 250, "y": 740 },
      "size": { "width": 300, "height": 80 },
      "opacity": 100,
      "blend": "normal",
      "exportedImage": null,
      "bakedImage": "images/按钮/按钮.png",
      "bakedImageUuid": "8a2b6c1d-...",
      "childrenCount": 2
    },
    {
      "index": 2,
      "z": 40,
      "id": 18,
      "type": "layer",
      "name": "btn_ok",
      "visible": true,
      "active": true,
      "depth": 1,
      "parentPath": "/按钮",
      "parentGroupId": 7,
      "bbox": { "x": 110, "y": 710, "width": 120, "height": 60 },
      "center": { "x": 170, "y": 740 },
      "size": { "width": 120, "height": 60 },
      "opacity": 100,
      "blend": "normal",
      "exportName": "btn_ok",
      "exportNameFinal": "btn_ok",
      "exportedImage": "images/按钮/btn_ok.png",
      "imageUuid": "3f1c1f0e-...",
      "maskApplied": true,
      "clipBaked": false
    }
  ]
}
```

字段说明：

| 字段 | 含义 |
|---|---|
| `index` | 脚本式遍历序号（自增，仅供阅读/对照） |
| `z` | `doc.layers` 下标，0 = 最底；prefab 兄弟排序用 |
| `id` / `groupId` | 稳定 id，方便回查；`0` 表示无 |
| `type` | `group` / `layer` |
| `fileLayout`（根级） | `tree` / `flat`，记录本次落盘结构 |
| `naming`（根级） | 拼音/去空格/替代符的最终取值，便于复现同一批文件名 |
| `bakeGroups`（根级） | 是否额外输出整组烘焙图 |
| `exportedImages` / `exportedGroupImages`（根级） | 本次导出的图层 PNG 数 / 整组烘焙图数 |
| `visible` | 图层/组自身显隐（`layer.visible` / `group.visible`） |
| `active` | 连祖先组后的最终显示态（prefab `_active`） |
| `depth` | 组嵌套深度，顶层 0 |
| `parentPath` | 以 `/` 连接的父组路径，顶层为 `/`（与脚本一致） |
| `bbox` / `center` / `size` | 4.6 的左下原点、Y 向上坐标 |
| `opacity` | 0–100 整数 |
| `blend` | 字符串（`normal` / `multiply` / …，取自 `BlendMode`） |
| `exportedImage` | 图层 PNG 相对导出根的 POSIX 路径；组为 `null` |
| `bakedImage` / `bakedImageUuid` | 整组烘焙图路径与 SpriteFrame uuid；`bakeGroups=false` 或图层行为 `null` |
| `imageUuid` | Cocos SpriteFrame 子资源的独立 uuid（4.9），组无 |
| `maskApplied` / `clipBaked` | 本次是否把蒙版/剪贴烘进 alpha |

`psd-tree.txt`：脚本同款人类可读树，每行

```
画布 size: 1920x1080
- 按钮(组) size: 300x80, center: 250,740
  - btn_ok(图层) size: 120x60, center: 170,740
```

---

### 4.9 Cocos Creator 2.4.15 `.meta` 生成

> 规则来源（本机 Creator 2.4.15 源码，已逐字段核对）：
> - `resources/app/editor/share/assets/meta/texture.js`（PNG 顶层，ver 2.3.7）
> - `resources/app/editor/share/assets/meta/sprite-frame.js`（SpriteFrame 子资源，ver 1.0.6）
> - `resources/app/editor/share/assets/meta/prefab.js`（ver 1.3.2）
> - `resources/app/editor/share/assets/meta/json.js`（ver 1.0.2）
> - `resources/app/asset-db/lib/meta/folder.js`（ver 1.1.3）
>
> 交叉验证（真实 2.4.15 工程）：`SsgwClient/assets/bundle/common/icon/DNCS/lv291.png.meta`、`.../BloodBar.prefab.meta`、`SsgwClient/assets/bundle.meta`、`.../golds.prefab`。

**与常见旧资料的差异（必须按 2.4.15 来）**：

1. PNG 顶层 importer 是 `texture`（不是 `image`），`ver` 是 `2.3.7`。
2. `subMetas` 里只放 **一个 sprite-frame 子资源**，key = **PNG 文件名去扩展名**（`btn_ok`），不是 `6c48a` / `f9941`。
3. sprite-frame 有**独立 uuid**（不是 `父uuid@后缀`）；prefab 的 `_spriteFrame.__uuid__` 直接引用这个独立 uuid。
4. prefab meta 的 `optimizationPolicy` 是字符串 `"AUTO"`；prefab 文件里的 `optimizationPolicy` 才是数字 `0`。
5. folder meta 含 `inlineSpriteFrames: {}`。
6. 落盘文件都带 `"importer"` 字段（源码的默认 meta 类不写，由 asset-db 序列化时补）。

**UUID 策略：确定性 UUID。**

用 `uuid::Uuid::new_v5(NAMESPACE, key)`（新增 `uuid` 依赖，features `v4`/`v5`）：

- PNG texture uuid：key = `<资源标识>|images/<路径>.png#texture`
- PNG sprite-frame uuid：key = `<资源标识>|images/<路径>.png#sprite-frame`
- 文件夹：key = `<资源标识>|images/<分组路径>#folder`
- prefab：key = `<资源标识>|<stem>.prefab#prefab`
- 清单：key = `<资源标识>|psd-layers.json#json`

`<资源标识>` 优先用源文件绝对路径（无源文件时用 `stem + 画布尺寸`）。同一 PSD 反复导出到同一目录时 uuid 不变，Creator 不会把资源当成新资源重导，prefab 引用也不会失效。

**1）PNG 的 `<name>.png.meta`**

```json
{
  "ver": "2.3.7",
  "uuid": "a7932d21-7263-4b62-b191-565f4131af6e",
  "importer": "texture",
  "type": "sprite",
  "wrapMode": "clamp",
  "filterMode": "bilinear",
  "premultiplyAlpha": false,
  "genMipmaps": false,
  "packable": true,
  "width": 120,
  "height": 60,
  "platformSettings": {},
  "subMetas": {
    "btn_ok": {
      "ver": "1.0.6",
      "uuid": "a02d6f99-be6d-4459-8a2a-3b7e1d2df54e",
      "importer": "sprite-frame",
      "rawTextureUuid": "a7932d21-7263-4b62-b191-565f4131af6e",
      "trimType": "auto",
      "trimThreshold": 1,
      "rotated": false,
      "offsetX": 0,
      "offsetY": 0,
      "trimX": 0,
      "trimY": 0,
      "width": 120,
      "height": 60,
      "rawWidth": 120,
      "rawHeight": 60,
      "borderTop": 0,
      "borderBottom": 0,
      "borderLeft": 0,
      "borderRight": 0,
      "subMetas": {}
    }
  }
}
```

说明：`subMetas` 的 key 与文件名同源，因此同一目录下的同名 PNG（已被 `_1` 去重）不会冲突；`width/height` 是 SpriteFrame 尺寸，未裁剪时等于 `rawWidth/rawHeight`。

**2）文件夹的 `<folder>.meta`**

```json
{
  "ver": "1.1.3",
  "uuid": "28f22517-367d-4347-81db-4899e6fbebc8",
  "importer": "folder",
  "isBundle": false,
  "bundleName": "",
  "priority": 1,
  "compressionType": {},
  "optimizeHotUpdate": {},
  "inlineSpriteFrames": {},
  "isRemoteBundle": {},
  "subMetas": {}
}
```

**3）prefab 的 `<stem>.prefab.meta`**

```json
{
  "ver": "1.3.2",
  "uuid": "ac7bff30-44bd-4a82-9d65-b553e619b5ac",
  "importer": "prefab",
  "optimizationPolicy": "AUTO",
  "asyncLoadAssets": false,
  "readonly": false,
  "subMetas": {}
}
```

**4）清单的 `psd-layers.json.meta`**

```json
{
  "ver": "1.0.2",
  "uuid": "d4e5f6a7-...",
  "importer": "json",
  "subMetas": {}
}
```

写文件统一：UTF-8、无 BOM、2 空格缩进（与 Creator 一致）、`\n` 换行，便于 git diff。

---

### 4.10 Cocos Creator 2.4.15 `.prefab` 生成

prefab 是一个 JSON 数组，元素用 `__id__` 互相引用。真实 2.4.15 prefab（`BloodBar.prefab` / `golds.prefab`）的结构：

```json
[
  { "__type__": "cc.Prefab", "_name": "", "_objFlags": 0, "_native": "",
    "data": { "__id__": 1 }, "optimizationPolicy": 0,
    "asyncLoadAssets": false, "readonly": false },

  { "__type__": "cc.Node", "_name": "ui", "_objFlags": 0, "_parent": null,
    "_children": [ { "__id__": 2 } ], "_active": true, "_components": [],
    "_prefab": { "__id__": 4 },
    "_opacity": 255,
    "_color": { "__type__": "cc.Color", "r": 255, "g": 255, "b": 255, "a": 255 },
    "_contentSize": { "__type__": "cc.Size", "width": 1920, "height": 1080 },
    "_anchorPoint": { "__type__": "cc.Vec2", "x": 0, "y": 0 },
    "_trs": { "__type__": "TypedArray", "ctor": "Float64Array",
              "array": [0, 0, 0, 0, 0, 0, 1, 1, 1, 1] },
    "_eulerAngles": { "__type__": "cc.Vec3", "x": 0, "y": 0, "z": 0 },
    "_skewX": 0, "_skewY": 0, "_is3DNode": false,
    "_groupIndex": 0, "groupIndex": 0, "_id": "" },

  { "__type__": "cc.Node", "_name": "btn_ok", "_objFlags": 0,
    "_parent": { "__id__": 1 }, "_children": [], "_active": true,
    "_components": [ { "__id__": 3 } ], "_prefab": { "__id__": 5 },
    "_opacity": 255,
    "_color": { "__type__": "cc.Color", "r": 255, "g": 255, "b": 255, "a": 255 },
    "_contentSize": { "__type__": "cc.Size", "width": 120, "height": 60 },
    "_anchorPoint": { "__type__": "cc.Vec2", "x": 0.5, "y": 0.5 },
    "_trs": { "__type__": "TypedArray", "ctor": "Float64Array",
              "array": [70, 40, 0, 0, 0, 0, 1, 1, 1, 1] },
    "_eulerAngles": { "__type__": "cc.Vec3", "x": 0, "y": 0, "z": 0 },
    "_skewX": 0, "_skewY": 0, "_is3DNode": false,
    "_groupIndex": 0, "groupIndex": 0, "_id": "" },

  { "__type__": "cc.Sprite", "_name": "", "_objFlags": 0,
    "node": { "__id__": 2 }, "_enabled": true,
    "_materials": [ { "__uuid__": "eca5d2f2-8ef6-41c2-bbe6-f9c79d09c432" } ],
    "_srcBlendFactor": 770, "_dstBlendFactor": 771,
    "_spriteFrame": { "__uuid__": "a02d6f99-be6d-4459-8a2a-3b7e1d2df54e" },
    "_type": 0, "_sizeMode": 0, "_fillType": 0,
    "_fillCenter": { "__type__": "cc.Vec2", "x": 0, "y": 0 },
    "_fillStart": 0, "_fillRange": 0, "_isTrimmedMode": true,
    "_atlas": null, "_id": "" },

  { "__type__": "cc.PrefabInfo", "root": { "__id__": 1 },
    "asset": { "__id__": 0 }, "fileId": "", "sync": false },

  { "__type__": "cc.PrefabInfo", "root": { "__id__": 1 },
    "asset": { "__id__": 0 }, "fileId": "7foIpoPJJKTKFSV7AydVSV", "sync": false }
]
```

节点字段映射（严格按真实 2.4.15 序列化结果）：

| 来源 | Cocos 2.4.15 字段 |
|---|---|
| 根节点名 | `_name = <stem>`；`cc.Prefab._name` 保持 `""` |
| 组/图层名 | `_name`（保留原名，空名用 `unnamed`） |
| `visible` + 祖先 | `_active` |
| `opacity / 255` | `_opacity`（0–255 四舍五入） |
| 尺寸 | `_contentSize { width, height }` |
| 坐标（4.6） | `_trs.array[0], _trs.array[1]`；z = 0 |
| — | `_trs.array = [x, y, 0, 0, 0, 0, 1, 1, 1, 1]`（位置 + 单位四元数 + 缩放 1） |
| anchor | `_anchorPoint`（根/组 `0,0`；图层 `0.5,0.5`） |
| 图片 | `cc.Sprite._spriteFrame.__uuid__ = <sprite-frame uuid>`（4.9 的独立 uuid） |
| 混合 | `Normal` → `_srcBlendFactor = 770`，`_dstBlendFactor = 771`；其它模式 v1 也写 Normal + warning |
| 材质 | `_materials = [{ "__uuid__": "eca5d2f2-8ef6-41c2-bbe6-f9c79d09c432" }]`（内置 2D Sprite 材质，已在本机 2.4.15 资源中确认） |
| 其它 | `_color` 纯白、`_eulerAngles` 全 0、`_skewX/_skewY = 0`、`_is3DNode = false`、`_groupIndex/groupIndex = 0`、`_id = ""` |

生成规则：

- **节点字段集合**就是真实 2.4.15 的 19 个字段：`_name/_objFlags/_parent/_children/_active/_components/_prefab/_opacity/_color/_contentSize/_anchorPoint/_trs/_eulerAngles/_skewX/_skewY/_is3DNode/_groupIndex/groupIndex/_id`。不要写 3.x 的 `_contentSizeProvider`、`_anchorPointProvider`、`_scale`。
- **Sprite 字段集合**：`_name/_objFlags/node/_enabled/_materials/_srcBlendFactor/_dstBlendFactor/_spriteFrame/_type/_sizeMode/_fillType/_fillCenter/_fillStart/_fillRange/_isTrimmedMode/_atlas/_id`；`_id` 为空串。
- `_sizeMode` 枚举是 `CUSTOM=0 / TRIMMED=1 / RAW=2`（源码 `CCSprite.js`）。我们用 `0`（CUSTOM），让 `_contentSize` 精确等于 PNG 尺寸；`_isTrimmedMode` 按 Creator 默认写 `true`（本设计不裁剪 PNG，二者结果一致）。
- `cc.PrefabInfo`：根节点 `fileId = ""`；所有子节点 `fileId` 为 22 字符 base64url（由「节点路径 + 图层稳定 id」哈希 16 字节得到），同文件内唯一且重复导出稳定；`root` 指向根节点 `__id__`；`asset` 一律 `{"__id__": 0}`；`sync = false`。
- `_parent`：根为 `null`，其余指向父节点 `__id__`。
- `_children`：只含直接被导出的子节点，按 4.4 的排序键升序；越靠后越靠上。
- 组节点不挂 `cc.Sprite`；根节点也不挂。
- `cc.Prefab.optimizationPolicy = 0`、`asyncLoadAssets = false`、`readonly = false`。
- 整组烘焙图（`bakeGroups`）只作为独立 PNG 资源落盘，**不给组节点挂 `cc.Sprite`**；组节点仍然只承载子图层，避免与子图层重复渲染。需要「整组一张图」时，使用方可在 Creator 里用烘焙图替换该组内容。
- `fileLayout` 不影响 prefab 的节点树、父子关系与 `_children` 顺序；它只改变 PNG 落盘路径（以及由相对路径推导的 texture / sprite-frame uuid）。同一次导出内 prefab 与 meta 始终由同一份模型生成，引用保持一致。

---

### 4.11 引擎适配层（为后续扩展留口）

```
crates/ui/src/bridge/prefab/
├─ mod.rs         // ExportRequest / ExportScope / ExportModel / ExportError / 入口 run_export
├─ collect.rs     // 范围过滤 + 组树 + z 排序 + 坐标换算
├─ bake.rs        // 蒙版/剪贴 alpha 修正 + PNG 编码
├─ manifest.rs    // psd-layers.json + psd-tree.txt
├─ naming.rs      // 拼音 / 去空格 / sanitize / 一维前缀 / 去重
├─ uuid.rs        // 确定性 texture/sprite-frame uuid / fileId
├─ cocos2.rs      // Cocos Creator 2.4.x：png.meta / folder.meta / prefab.meta / prefab
└─ engine.rs      // EngineTarget 枚举 + writer 分派
```

```rust
pub enum EngineTarget { CocosCreator24x }

pub trait EngineWriter {
    fn write_assets(&self, model: &ExportModel, out: &Path,
                    progress: &mut dyn FnMut(u32, u32)) -> Result<(), ExportError>;
}

pub fn writer_for(engine: &str, version: &str) -> Result<Box<dyn EngineWriter>, ExportError>;
```

新增引擎 = 新增 `xxx.rs` + 在 `engine.rs` 注册；`collect` / `bake` / `manifest` 完全复用。

---

## 5. 代码改动清单

### 5.1 新增

| 文件 | 内容 |
|---|---|
| `crates/ui/qml/panels/ExportPrefabWindow.qml` | 独立导出窗口（4.2） |
| `crates/ui/qml/widgets/RadioRow.qml` | 范围单选项（也可内联，视实现） |
| `crates/ui/src/bridge/ops/prefab.rs` | 5 个 qinvokable 实现 + 后台任务 + 轮询 |
| `crates/ui/src/bridge/prefab/mod.rs` | 导出模型、错误、`run_export` |
| `crates/ui/src/bridge/prefab/collect.rs` | 范围过滤 / 组树 / z 排序 / 坐标 |
| `crates/ui/src/bridge/prefab/bake.rs` | 图层蒙版/剪贴 + 整组烘焙 + PNG |
| `crates/ui/src/bridge/prefab/naming.rs` | 拼音转换 / 去空格 / sanitize / 一维前缀 / 去重 |
| `crates/ui/src/bridge/prefab/manifest.rs` | 两个清单文件 |
| `crates/ui/src/bridge/prefab/uuid.rs` | 确定性 uuid / fileId |
| `crates/ui/src/bridge/prefab/cocos2.rs` | meta + prefab 写出 |
| `crates/ui/src/bridge/prefab/engine.rs` | 引擎分派 |
| `crates/ui/tests/fixtures/cocos24/*` | Creator 2.4.15 参考 meta/prefab（测试用） |

### 5.2 修改

| 文件 | 改动 |
|---|---|
| `crates/ui/build.rs` | `qml_files([...])` 注册 `ExportPrefabWindow.qml`（及 `RadioRow.qml`） |
| `crates/ui/qml/panels/TitleBar.qml` | 「文件」分类加 4.1 的菜单项 |
| `crates/ui/qml/editor/EditorContent.qml` | 声明 `ExportPrefabWindow`；新增 `openPrefabExport()` |
| `crates/ui/src/bridge/mod.rs` | 新增 4 个 `#[qproperty]` + 5 个 `#[qinvokable]` 声明、`BridgeRust` 字段、`mod prefab;` |
| `crates/ui/src/bridge/ops/mod.rs` | `pub(super) mod prefab;` |
| `crates/ui/src/bridge/ops/shell.rs`（可选） | 新增按路径打开目录/定位的入口，供「打开目录」按钮用 |
| `crates/core/src/document/mod.rs` | 新增只读 `Document::flatten_subset(layer_indices, group) -> RgbaImage`（复用 `composite_range`，供整组烘焙） |
| `crates/ui/Cargo.toml` + 根 `Cargo.toml` | 加 `serde`、`serde_json`（options/清单/模板结构化写出）、`uuid`（`v4`+`v5`）、`pinyin`（汉字转拼音） |

`serde` / `serde_json` 已在 `Cargo.lock` 中作为传递依赖存在，提升为直接依赖不会新增编译树体积；用它构造嵌套 prefab 图比手拼 `format!` 更不易出错。

`pinyin` crate 会把汉字字典编译进二进制（体积增加约数百 KB～1 MB 量级）；实施前确认其许可证与体积可接受。若不可接受，退化方案是只覆盖常用字表（同样会引入字典数据），不推荐自造。

core 的其它能力沿用现状：`Layer::plane`、`Layer::bounds`、`LayerMask::coverage`、`Document::clip_coverage_at`、`Document: Clone`。新增的 `flatten_subset` 只是把已有私有 `composite_range` 暴露成只读入口，不改变现有渲染路径。

---

## 6. 错误处理与边界

| 场景 | 行为 |
|---|---|
| 无文档 / 无画布 | 菜单置灰 |
| PSD 分层加载中（`editingLocked` / `psdLayersPending`） | 窗口可开，显示阻塞提示，「导出」置灰 |
| 保真模式（`fidelityMode`，尚未进入分层编辑） | 同上，提示「先进入分层编辑」 |
| 当前范围 0 层 | 「导出」置灰，提示「当前选择没有可导出的图层」 |
| 导出目录为空/不可写/磁盘满 | 不开始任务，窗口内红字提示；写入失败时保留已写文件并报告失败路径 |
| 同名文件已存在 | 覆盖同名文件；不动目录内其它文件；不清理上次残留（v1 明确不删） |
| 图层名为空 / Windows 保留名 / 末尾点空格 | `sanitize` 兜底（4.7） |
| 同目录同名（图层/子组/整组烘焙图） | 共用一个命名空间，`_1`、`_2` 后缀 |
| 拼音遇到生僻字 / 无法映射字符 | 保留原字符 + `warnings`，不中断导出 |
| `spaceReplacement` 过长（>3）或含非法字符 | 窗口内即时红字提示，「导出」置灰 |
| 一维结构下 `分组 A` 与 `分组/A` 撞名 | 第 6 步去重，`warnings` 记录候选名冲突 |
| 组内可见层为 0（整组烘焙） | 仍输出全透明 PNG + warning「组 X 的烘焙图为空」 |
| `bakeGroups=false` | 不生成任何组烘焙图，清单 `bakedImage=null` |
| 路径超过 240 字符 | 导出前提示「路径过长，建议换更短的目录」，允许继续（Creator 侧可能仍有限制） |
| 0 尺寸图层 | 跳过并在 `warnings` 记录 |
| 蒙版全黑 | 仍导出全透明 PNG（保留节点位置），`warnings` 不报 |
| 剪贴基底不在导出集合 | 不烘剪贴 + `warnings` |
| 非 Normal 混合 | 写 Normal + `warnings` |
| 组混合 / 组不透明度 | 组不透明度写节点；组混合忽略 + `warnings` |
| 非连续组成员 | 收缩为连续块 + `warnings` |
| 导出中被关闭窗口 / 换文档 | 丢弃接收端即取消；不写任何 UI 状态到新会话 |
| 工作线程 panic | `catch_unwind` → 失败消息「导出时发生内部错误」 |
| 结果 JSON 中 `warnings` | 窗口完成态折叠显示前 5 条 + 「共 N 条」 |

---

## 7. 分阶段实施计划

| 阶段 | 内容 | 验收 |
|---|---|---|
| **P1 入口与窗口骨架** | 菜单项、`ExportPrefabWindow`、`prefab_export_info()`、默认目录/计数展示、阻塞态、全部选项控件（结构/拼音/去空格/组烘焙） | 三个文档窗口都能打开独立窗口；默认目录正确；切范围计数变化；选项可交互且校验生效 |
| **P2 目录 + PNG + 清单 + 命名** | `collect` + `naming` + `bake` + `manifest`；tree/flat 两种落盘、拼音/去空格、重名后缀、`psd-layers.json`、`psd-tree.txt` | 两种目录结构都符合 4.7；命名流水线单测通过；PNG 与画布单层可见结果一致；JSON 字段齐全 |
| **P3 整组烘焙** | core `flatten_subset` + `bake.rs` 组烘焙；组 bbox 裁切、组 opacity、空组处理 | 每个导出组一张 `<组名>.png`；内容与该组单独显示一致；tree/flat 路径正确 |
| **P4 Cocos meta + prefab** | `uuid` + `cocos2`；png/folder/prefab/json 四类 meta；`.prefab` 节点树 | 导出目录拖进 Creator 2.4.15 无报错；实例化 prefab 后位置/尺寸/透明度/层级正确；组节点不挂烘焙图 |
| **P5 后台任务 + 进度 + 取消** | 工作线程、mpsc、轮询属性、取消、原子写 | 100 层文档导出不卡 UI；取消后停在图层边界；进度单调 |
| **P6 收尾** | 打开目录、warnings 展示、设置记忆（上次引擎/范围/结构/命名选项）、清理策略评估 | 关闭重开记住选择；错误提示可读 |

每阶段独立可回滚；P2/P3 的纯函数先写单测再接 UI。

---

## 8. 测试计划

### 8.1 单元测试（Rust）

- `sanitize`：非法字符、空名、保留名、中文、末尾点空格、超长。
- 命名流水线：拼音（`按钮 → anniu`、`图层A → tucenga`）、非汉字保留、生僻字回退；去空格（半角/全角/Tab、替代符 `-`/空串）；`flat` 前缀 `分组A-分组B-图层A`；组路径分隔符与替代符相同的情况。
- 重名计数器：同目录图层/子组/整组烘焙图共用命名空间；跨目录互不影响；tree/flat 各自正确。
- 坐标：`offset/size → bbox/center`，含负偏移、画布高非整数边界；组 bbox 并集。
- 范围过滤：全部/可见/选中；隐藏层；隐藏组；`synthetic` 剔除；选中组整组；空组；背景层。
- z 排序：普通嵌套组、同层多组、非连续组收缩、`_children` 顺序。
- 整组烘焙：bbox 裁切、组 opacity、隐藏层不参与、嵌套组各烘各的、空组输出全透明 + warning。
- UUID：同输入两次一致；不同路径不同；PNG 的 texture uuid 与 subMeta `rawTextureUuid` 闭环；sprite-frame 子资源 uuid 独立且被 prefab 直接引用。
- 模板快照：png/folder/prefab/json meta 与真实 2.4.15 工程的样本逐字段相等；prefab 数组所有 `__id__` 引用合法、所有 `__uuid__` 能在 meta 中找到。

### 8.2 集成测试

- 构造 5 层 + 2 组的合成 `Document`，分别以 tree / flat 导出到临时目录，断言文件树、清单、prefab。
- 命名选项全开（pinyin + 去空格 + 自定义替代符）导出，断言实际文件名与清单 `exportNameFinal` 一致。
- `bakeGroups=true`：断言每个组一张烘焙图、文件落点正确、prefab 组节点没有 `cc.Sprite`。
- 蒙版/剪贴：断言 alpha 符合预期；基底不在集合时 `clipBaked=false`。
- 空范围/只读目录/已存在文件：断言错误与 warnings。

### 8.3 Creator 实机

- 用 Creator 2.4.15 新建空项目，把导出根放到 `assets/` 下，等待导入完成；
- 场景里拖入 `.prefab`，截图与编辑器内画布对照（位置、尺寸、透明度、层级）；
- 修改一张 PNG 重新导出，确认资源 uuid 不变、prefab 引用不断。

### 8.4 自动化探针（沿用现有模式）

新增 CLI 参数（与 `--script` 探针同一套事件输出）：

```
imageedit --probe-prefab-export <psd路径> <输出目录> --scope visible \
         --engine cocos-creator --version 2.4.x \
         [--layout tree|flat] [--pinyin] [--space-repl -] [--bake-groups]
```

导出完成后打印一行 JSON 报告（文件数、warnings、耗时、prefab 路径），供 CI 断言。

---

## 9. 风险与待确认

### 9.1 已定决策

1. **窗口形态**：独立 `Qt.Dialog` 顶层窗口（非页面浮层），非无边框，降低自绘标题栏/缩放的风险。
2. **坐标**：与 `psd-extract.js` 默认模式一致（左下原点、Y 向上），JSON 与 prefab 共用。
3. **烘焙**：样式沿用导入结果；蒙版烘进 alpha；不透明度/可见性留在 prefab；剪贴按基底是否在集合决定。
4. **UUID**：确定性生成；PNG 分别生成 texture uuid 与独立的 sprite-frame uuid，prefab 引用后者。
5. **范围**：`all` 包含隐藏层（prefab 置 `_active=false`）；`visible` 只含可见层；`selected` 组按整组导出。
6. **清空策略**：v1 只覆盖同名文件，不删除历史残留。
7. **文件结构**：`tree` 默认（分组目录）；`flat` 只改变 PNG 落盘路径与命名，prefab 节点树/层级不变。
8. **命名流水线**：拼音 → 去空格 → sanitize → 一维前缀 → 去重，顺序固定；拼音逐字转无声调小写、直接拼接。
9. **整组烘焙**：每个导出组一张，尺寸=组 bbox，仅合成组内可见层，仅应用本组 opacity；只落盘 + meta，不挂 prefab。
10. **引擎基线**：以本机 Creator **2.4.15** 源码与实际工程为准；meta 版本为 PNG `2.3.7` / SpriteFrame `1.0.6` / folder `1.1.3` / prefab `1.3.2` / json `1.0.2`；PNG 顶层 importer 为 `texture`，subMetas key 为文件名去扩展名。

### 9.2 已确认（默认不开启）

以下三项按「默认都不开启」执行，文档已按此定稿：

1. **拼音音节分隔**：不开启。保持逐字直接拼接（`按钮 → anniu`），不插入音节分隔符。
2. **`bakeGroups` 默认值**：不开启。默认 `false`，用户需要时在窗口里勾选。
3. **一维结构分隔符可配**：不开启。固定使用 `-` 作为组路径分隔符，不提供额外配置。

### 9.3 仍需确认（不阻塞 P1–P3）

1. **导出根命名**：默认 `<stem>_prefab` 是否合适？也可改 `<stem>_cocos`。
2. **prefab 根节点 anchor**：本设计用 `(0,0)` 左下原点；若使用方更希望「根节点居中、直接拖进 Canvas 即居中」，可改 `(0.5,0.5)` + 根位置 `(W/2, H/2)`，只需改一处坐标。
3. **重复导出清理**：是否需要「导出前清空 `images/`」选项，避免删层后旧 PNG 残留。
4. **引擎版本细化**：`2.4.x` 是否需要在 meta 里区分 2.4.0–2.4.15 的细微差异（本设计统一按 2.4.15）。
5. **组不透明度/混合的精度要求**：若要求与 PS 完全一致，需要把组整体烘成一张图（即本设计的 `bakeGroups` 产物），但默认不挂 prefab；是否需要在 prefab 里提供「整组单图」模式需产品确认。

---

## 10. 验收标准（Definition of Done）

- 通用菜单「文件」下出现「导出游戏引擎 Prefab…」，三个文档窗口均可打开独立导出窗口。
- 引擎/版本两个选择器存在；当前只有 Cocos Creator / 2.4.x。
- 三种范围都能正确过滤（含分组、嵌套组、隐藏、选中组、无选择）。
- 文件结构可切换：`tree` 按分组建目录；`flat` 全部平铺在 `images/`，图层名形如 `分组A-分组B-图层A.png`。
- 命名选项生效：拼音转换、去空格及自定义替代符（默认 `-`）在真实文件名与 JSON 清单中一致；非法替代符被拦截。
- 默认导出位置为源文件旁的 `<stem>_prefab`；可浏览改目录。
- 导出产物：`images/`（tree/flat）+ `psd-layers.json` + `psd-tree.txt` + `<stem>.prefab` + 四类 `.meta`。
- 勾选「整组烘焙」时，每个导出组都有 `<组名>.png` + meta，内容与该组单独显示一致；prefab 组节点不因此多出 Sprite。
- 把导出根放入 Creator 2.4.15 `assets/` 后无导入错误；实例化 prefab 的位置、尺寸、透明度、层级与编辑器画布一致（允许已声明的混合/组不透明度差异）。
- 导出期间 UI 不冻结，进度可见；取消可用；失败有可读原因。
- 单元/集成测试通过；`--probe-prefab-export` 可重复输出稳定报告。
