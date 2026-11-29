// A3 · 带校验的 JSON 解析（配合 Rust 桥接层的 `v` 版本号）。
//
// 为什么需要：桥接 JSON 字段名打错、版本不匹配时，旧代码 `JSON.parse` 会
// 静默返回 undefined，界面就「什么都不显示但也不报错」。这里集中一处做
// 检查，明确 console.warn 出字段与版本，便于从日志定位。
//
// 用法：
//   const o = Typed.parse(schema, str)
//   const arr = Typed.parseArray(schema, str)

.pragma library

var SCHEMA_VERSION = 1

function parse(schema, s) {
    if (!s)
        return null
    var v
    try {
        v = JSON.parse(s)
    } catch (e) {
        console.warn("[typed] " + schema + ": JSON 解析失败", String(e))
        return null
    }
    if (!v || typeof v !== "object") {
        console.warn("[typed] " + schema + ": 顶层不是对象")
        return null
    }
    if (v.v !== undefined && v.v !== SCHEMA_VERSION)
        console.warn("[typed] " + schema + ": 版本 " + v.v + " != " + SCHEMA_VERSION)
    return v
}

// 数组型 JSON 当前不带 v（保持 QML 零回归），只做 Array 校验。
function parseArray(schema, s) {
    if (!s)
        return []
    var v
    try {
        v = JSON.parse(s)
    } catch (e) {
        console.warn("[typed] " + schema + ": JSON 解析失败", String(e))
        return []
    }
    if (!Array.isArray(v)) {
        console.warn("[typed] " + schema + ": 顶层不是数组")
        return []
    }
    return v
}
