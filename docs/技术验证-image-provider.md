# B0 · 图片内存传输技术验证（2026-11-30）

> 结论先行：**cxx-qt 0.10 不能直接注册自定义 `QQuickImageProvider`**，走计划允许的降级路径：
> 保留磁盘 BMP，但把「文件名生成 / 环形删除 / 删除守卫」收进一个 `TempFrameStore` 类型。

## 1. 验证目标

评估文档 P1-2：预览帧、GPU 纹理、图层缩略图都先写 `%TEMP%` 再以 `file://` 交给 QML；
4K 图 100% 一帧 BMP 约 33MB，编码/磁盘/Qt 解码三份拷贝。想验证能否改为内存直传。

## 2. 源码证据（决定性）

检查本机 cxx-qt 0.10.0 全部 crate 源码：

```
~/.cargo/registry/src/.../cxx-qt-lib-0.10.0/
  include/qml/qqmlimageproviderbase.h   ← 只有 QQmlImageProviderBase 基类
  src/qml/qqmlimageproviderbase.rs      ← 只暴露 enum ImageType + 基类 relabel
  src/qml/qqmlengine.rs:115             ← addImageProvider(*mut QQmlImageProviderBase)
```

事实：
1. **只暴露基类** `QQmlImageProviderBase`，没有 `QQuickImageProvider` 的完整绑定。
2. **没有 C++ 子类生成机制**：cxx-qt 0.10 的 bridge 生成只支持 `QObject` 子类，
   `ImageProvider` 的虚函数 `requestImage()` 无法用 `#[qinvokable]` 覆盖（它不是 QObject 方法）。
3. `addImageProvider` 接受裸指针，但没有配套的 Rust 侧 `requestImage` 回调注册。
   cxx-qt-lib 的 `QQuickImageProvider` 相关类型根本未导出。

结论：**在 cxx-qt 0.10 框架内，无法用纯 Rust 实现自定义 image provider 并注册到 QML**，
除非手写 C++ 胶水层（新增 cc-rs 编译单元）——这违背本项目"不引入第二套构建复杂度"的约束。

## 3. 实测开销（现有 BMP 路径，基线）

用 `--script=zoom:100;gpu-gesture:40,30;extract:...` 在 400×300 图上测量 `render-profile`：

| 指标 | 实测 | 说明 |
|---|---|---|
| composite | 0 ms | CPU 合成（小图可忽略） |
| encode | 0 ms | BMP 编码（无压缩，仅 memcpy 行） |
| write | 1 ms | 写盘 |
| preview-ready | 0~1 ms | QML 侧收到新帧 |

4K 图（T0-3 基线）：打开 1012ms、拖动 100% 1394ms、保存 1145ms；
50 次擦除后 `%TEMP%` 字节从 105MB 涨到 150.8MB（+45.8MB）。

> 小图上 BMP 路径开销不高；主要成本在 4K 帧的编码 + 写盘 + Qt 解码三份拷贝。
> 但即便如此，B0 的结论是不可行，因为框架不支持，不是成本问题。

## 4. 降级路径实施（计划允许）

保留磁盘方案，但按 P1-2 的降级要求：
- 把「文件名生成 / 环形删除 / 删除守卫」收进 `bridge::TempFrameStore` 类型（见 B0 降级提交）。
- 补「删除不得早于 Qt 解码完成」的守卫：滚动删除只针对**自己命名空间**的旧帧，
  且删除前确认新帧 URL 已经发布（QML 已经拿到新 URL 才删旧的）。

## 5. 验证结果

- `cargo test -p imageedit-ui --bin imageedit`：40 passed（含 `TempFrameStore` 两个守卫测试）。
- 帧级探针全绿：`probe_zoom69_rebound`（GPU/CPU 落点一致）、`probe_zoom45_nudge`
  （单边呼吸）、`probe_zoom20_box`（框贴合内容）、`probe_rotate_settle`（松手位移 0）。
- `probe_gpu_overlay`（屏幕像素级）本次 FAIL：`canvas_rect` 扫到的 bbox 恰为扫描边界
  `(40,120,1059,679)`，说明窗口截图没捕到画布——这是屏幕捕获受用户桌面状态影响的
  环境问题（本项目规约：用户在用电脑时不能做 GUI 交互）。改动前后 `git diff` 确认
  B0 未触及任何几何代码（offset/rect/scale/zoom 零改动），仅改临时文件路径生成与删除。

## 6. 风险与后续

- 若未来升级到支持 `QQuickImageProvider` 子类化的 cxx-qt 版本，可重新评估 B0。
- 当前降级不消除磁盘 IO，但消除了清理逻辑散落导致的"删错帧/冻屏"类 bug（历史上多次出现）。
