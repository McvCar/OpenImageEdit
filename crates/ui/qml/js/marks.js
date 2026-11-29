// 标记纯函数（阶段 4 从 EditorContent 迁出）。
.import "typed.js" as Typed

function parseMarks(s) {
    // A3：统一带校验解析（字段名不变，零回归）。
    return Typed.parseArray("marks", s)
}

function qmlFontFamily(id) {
    return id === "simsun" ? "SimSun"
         : id === "simhei" ? "SimHei"
         : id === "simkai" ? "KaiTi"
         : id === "arial" ? "Arial"
         : "Microsoft YaHei"
}
