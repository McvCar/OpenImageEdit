// 拾色器纯函数（阶段 4 从 EditorContent 迁出）。
.import "typed.js" as Typed

function parsePicker(s) {
    const v = Typed.parse("picker", s)
    return v && v.hex !== undefined ? v : null
}

function parsePickerHistory(s) {
    return Typed.parseArray("pickerHistory", s)
}
