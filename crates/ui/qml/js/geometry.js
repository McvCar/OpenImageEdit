// 几何/光标纯函数（阶段 4 从 EditorContent 迁出）。
//
// ---- 视图换算（A1 收口，唯一 QML 入口）------------------------------------
// 这些公式与 crates/core/src/view.rs 的 ViewTransform 逐行对应。Rust 端是
// 唯一真值；这里只服务「拖窗口边/滚轮的 120ms 节流期间必须本地预测」的场景，
// 因为那段时间 Rust 的 viewport 还没更新。任何其它 QML 文件都不得再手写
// dpr/zoom 乘除（scripts/check_view_math.py 守卫）。
// ★改公式必须同时改 view.rs 并重跑往返测试，否则落地瞬间会跳变。

function validDpr(dpr) {
    return (isFinite(dpr) && dpr > 0) ? dpr : 1.0
}

// 适应窗口的缩放（物理像素/图像像素），上限 100%。对应 ViewTransform::fit_zoom。
function fitZoom(canvasW, canvasH, viewportW, viewportH, dpr) {
    dpr = validDpr(dpr)
    if (canvasW <= 0 || canvasH <= 0 || viewportW <= 0 || viewportH <= 0)
        return 1.0
    return Math.min(viewportW * dpr / canvasW, viewportH * dpr / canvasH, 1.0)
}

// 画布的 QML 逻辑显示尺寸。对应 ViewTransform::display_size。
function displaySize(canvasW, canvasH, zoom, dpr) {
    dpr = validDpr(dpr)
    const s = (isFinite(zoom) && zoom > 0 ? zoom : 1.0) / dpr
    return {
        w: Math.max(1, Math.min(32767, Math.round(canvasW * s))),
        h: Math.max(1, Math.min(32767, Math.round(canvasH * s)))
    }
}

// 逻辑值对齐到设备像素边界：round(v*dpr)/dpr。对应 ViewTransform::snap_round。
function snapRound(v, dpr) {
    dpr = validDpr(dpr)
    return Math.round(v * dpr) / dpr
}

// 图层的预览覆盖框：起点 floor、终点 ceil，宽高恒定只依赖 size*scale。
// 与 render::layers::preview_dst / ViewTransform::coverage_rect 同口径。
function coverBox(b, s) {
    if (b === null || !(s > 0))
        return null
    const E = 1e-6
    const x0 = Math.floor(b.x * s + E)
    const y0 = Math.floor(b.y * s + E)
    const w = Math.max(1, Math.ceil(b.w * s))
    const h = Math.max(1, Math.ceil(b.h * s))
    return { x: x0, y: y0, w: w, h: h }
}

function boxCursor(x, y, bx, by, bw, bh) {
    const tol = 7
    if (x < bx - tol || x > bx + bw + tol
            || y < by - tol || y > by + bh + tol)
        return -1
    const nearL = Math.abs(x - bx) <= tol
    const nearR = Math.abs(x - (bx + bw)) <= tol
    const nearT = Math.abs(y - by) <= tol
    const nearB = Math.abs(y - (by + bh)) <= tol
    if ((nearL || nearR) && (nearT || nearB))
        return (nearL === nearT) ? Qt.SizeFDiagCursor
                                 : Qt.SizeBDiagCursor
    if (nearL || nearR)
        return Qt.SizeHorCursor
    if (nearT || nearB)
        return Qt.SizeVerCursor
    if (x > bx && x < bx + bw && y > by && y < by + bh)
        return Qt.SizeAllCursor
    return -1
}
