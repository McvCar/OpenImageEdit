import QtQuick 2.15

// C7：主题语义色。当前登记使用频率最高的色值，QML 里可用 `Theme.textPrimary`
// 等语义名替代散落的 #RRGGBB 字面量。check_theme_budget.py 守卫确保每文件
// 颜色字面量只减不增 —— 迁移一处就少一处，新代码不该再硬编码色值。
//
// 注意：cxx-qt-build 0.10 的 QmlModule 没有 singleton 注册 API，所以这里
// 用普通 QtObject 组件（使用时 `Theme { id: theme }`）。这是一个尚未大规模
// 接入的"种子"组件：全量替换 759 处字面量需要逐文件视觉回归，本任务先建立
// 语义色入口 + 防新增守卫，后续逐步迁移。
QtObject {
    // 中性文字 / 面板（68 / 67 / 57 次）
    readonly property color textPrimary: "#3c4043"
    readonly property color surface: "#e9eaec"
    readonly property color onDark: "#ffffff"

    // 次级文字 / 边框（23 / 16 / 16 次）
    readonly property color textSecondary: "#6b7076"
    readonly property color border: "#9aa3b2"
    readonly property color borderStrong: "#8f96a3"

    // 品牌蓝（20 / 18 / 13 次）
    readonly property color accentDeep: "#3d5a80"
    readonly property color accent: "#2979ff"
    readonly property color accentHover: "#5b9dff"
    readonly property color accentSoft: "#cfe4ff"

    // 暗色面板（15 / 11 / 10 次）
    readonly property color darkPanel: "#3a3d42"
    readonly property color darkBorder: "#4a4e54"
    readonly property color darkBg: "#1b1c1e"
    readonly property color darkSurface: "#2a2d31"
}
