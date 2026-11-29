// 调色纯函数（阶段 4 从 EditorContent 迁出）。
.import "typed.js" as Typed

function parseAdjust(s) {
    const empty = { e: 0, c: 0, hi: 0, sh: 0, sa: 0, te: 0, ti: 0,
                    se: 0, sp: 0, bl: 0, ga: 1, wh: 1, mh: 0.5 }
    if (!s)
        return empty
    const v = Typed.parse("adjust", s)
    if (!v)
        return empty
    for (const k in empty)
        if (v[k] === undefined)
            v[k] = empty[k]
    return v
}

function parseHistogram(s) {
    const v = Typed.parse("histogram", s)
    return (v && v.r && v.g && v.b) ? v : null
}
