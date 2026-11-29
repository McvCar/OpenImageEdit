// 图层纯函数（阶段 4 从 EditorContent 迁出）。
.import "typed.js" as Typed

function parseLayers(s) {
    // A3：数组型 JSON 走统一的 Typed 校验（字段名保持不变，零回归）。
    return Typed.parseArray("layers", s)
}

function isLocked(item) {
    return item !== null && item !== undefined && item.l === true
}

function findBase(layerList) {
    for (var i = 0; i < layerList.length; i++)
        if (layerList[i].base === true)
            return layerList[i]
    return null
}
