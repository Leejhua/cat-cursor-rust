# Cat Cursor — Rust 移植工程规范 (PORTING.md)

将 [wxwxOk/cat-cursor](https://github.com/wxwxOk/cat-cursor)（pure Swift + AppKit 的 macOS 桌面猫咪伴侣）完整移植到 **Windows** 与 **Linux (KDE Plasma 6 / Wayland)**。

- Swift 原文（只读参考）：`C:\Users\ljh\.orca\bots\bot\cat-cursor-src`
- Rust 工程：`C:\Users\ljh\.orca\bots\bot\cat-cursor-rust`
- 原文规模：约 14,000 行 Swift。核心层 `CatCursorCore`（~9,700 行）为纯数学/几何逻辑，逐模块 1:1 翻译；平台层 `CatCursor`（~4,300 行）按平台重写。

## 架构

```
crates/catcore    — 平台无关核心（纯 Rust 移植 CatCursorCore），无 OS 依赖
crates/catcursor  — 可执行文件：平台层（窗口/输入/音量/音效/托盘/设置持久化）
kwin/             — KDE Wayland 辅助脚本（KWin script bridge，研究后确定）
docs/             — 调研结论与平台方案文档
```

## 模块映射与进度

| Swift 源文件 | Rust 目标文件 | 说明 | 状态 |
|---|---|---|---|
| `CatCursorCore/Core/CatTypes.swift` | `catcore/src/types.rs` | 共享词汇类型 | ✅ 已完成 |
| `CatCursorCore/Core/CatSkeleton.swift` (CatPose 部分) | `catcore/src/pose.rs` | 姿态参数结构体 | ✅ 已完成 |
| `CatCursorCore/Core/CatSkeleton.swift` (IK/投影部分) | `catcore/src/skeleton.rs` | CatRigSpec/CatRootFrame/SolvedCatRig/求解器/CatProjection | ✅ 已完成 (933行, 7测试) |
| `CatCursorCore/Core/CatAnimations.swift` | `catcore/src/animations.rs` | 17 段程序化动画 | ✅ 已完成 (2022行, 13测试) |
| `CatCursorCore/Core/TypingAvoidance.swift` | `catcore/src/typing_avoidance.rs` | 打字躲避几何 | ✅ 已完成 (849行, 18测试) |
| `CatCursorCore/Core/CornerPlayDirector.swift` | `catcore/src/corner_play.rs` | 边角玩耍/坞站环境类型 | ✅ 已完成 (1120行, 18测试) |
| `CatCursorCore/Core/CatStateMachine.swift` | `catcore/src/state_machine.rs` | 行为状态机（最大模块） | ✅ 已完成 (4684行, 22测试) |
| `CatCursorCore/Rendering/CatRenderer.swift` | `catcore/src/renderer.rs` | SDF + Marching Squares 渲染器 | ✅ 已完成 (5测试, 调用方Y-up契约) |
| `CatCursorCore/App/AppSettings.swift` | `catcore/src/settings.rs` | 设置（generation计数器+JSON） | ✅ 已完成 (596行, 8测试) |
| `CatCursorCore/App/AppLocalization.swift` | `catcore/src/localization.rs` | 多语言字符串（48成员） | ✅ 已完成 (508行, 4测试) |
| `CatCursor/System/SoundEngine.swift` | `catcursor/src/sound.rs` | 音效引擎（rodio 0.23） | ✅ 已完成 (1499行, 14测试) |
| `CatCursor/UI/CatOverlayWindow.swift` | `catcursor/src/app.rs` + `platform/windows/overlay.rs` + `platform/linux/overlay.rs` | 透明穿透覆盖层窗口 | ✅ Windows完成 / 🟡 Linux进行中 |
| `CatCursor/System/InputMonitor.swift` 等 | `catcursor/src/platform/windows/input.rs` + `platform/linux/input.rs` | 全局输入监听 | ✅ Windows完成 / 🟡 Linux进行中 |
| `CatCursor/System/VolumeMonitor.swift` | `catcursor/src/platform/windows/volume.rs` + `platform/linux/volume.rs` | 系统音量监听 | ✅ Windows完成 / 🟡 Linux进行中 |
| `CatCursor/System/DockMonitor.swift` | `platform/windows/coords.rs` + `overlay.rs::corner_environment` + `platform/linux/overlay.rs` | 任务栏/面板监控（corner 模式） | ✅ Windows完成 / 🟡 Linux进行中 |
| `CatCursor/UI/MenuBar*` / `MechanismInspectorWindow.swift` | `catcursor/src/platform/*/tray.rs` + `actions.rs` | 托盘菜单 + 机制检查器窗口 | ✅ 托盘完成 / ⬜ Inspector 未移植 |

状态图例：⬜ 待移植 / 🟡 移植中 / ✅ 已完成并通过 `cargo check` / 🔗 待集成

## 移植约定（所有子任务必须遵守）

1. **忠实 1:1 移植**：保持算法、常数、数值、分支结构与原文一致；保留原文注释（可翻译为英文或保留中文），不要"顺手优化"算法。确实需要适应 Rust 的地方（见下）做最小改动并加注释说明。
2. **命名**：Swift `camelCase` → Rust `snake_case`（字段/函数/变量）；类型名 `PascalCase`；enum case `PascalCase`。例如 `impactL` → `impact_l`，`legFL` → `leg_fl`，`CatClip.lieDown` → `CatClip::LieDown`。
3. **类型映射**：
   - `Double` → `f64`，`Float` → `f32`，`Int` → `i32`（索引用 `usize`/ `i32` 视情况，保持一致即可），`Bool` → `bool`
   - `CGPoint`/`CGSize`/`CGRect` → `crate::geom::{Point, Size, Rect}`
   - `CGColor` → `crate::canvas::Color`
   - `CGContext` → `crate::canvas::CatCanvas`
   - `Optional<T>` → `Option<T>`；`guard let x else { return }` → `let Some(x) = ... else { return };`
   - `Codable` → `serde::{Serialize, Deserialize}`，**raw string 值必须与 Swift 完全一致**（如 `"lieDown"`、`"onPointer"`）
   - `CaseIterable` → 提供 `pub const ALL: &[Self]` 常量
   - Swift `struct` 的 mutating 方法 → `&mut self`；`class`（如 `CatStateMachine`）→ `struct` + `&mut self` 方法
   - `@inline(__always)` → `#[inline(always)]`（仅热点路径）
4. **坐标政策（重要）**：核心层保持 **Cocoa 逻辑坐标系**（Y 轴向上，原点在主屏幕左下角），与 Swift 原文一致，`geom::Rect/Point` 即此坐标系。Windows/Wayland 的物理坐标（Y 向下）与逻辑坐标的换算**只在 `catcursor` 平台层边界进行**，核心层不做任何坐标系改动。
5. **渲染政策**：`catcore::canvas::CatCanvas` 基于 tiny-skia，设备像素坐标 **Y 向下**。`renderer::draw` 在 **调用方建立的 Y-up 用户空间**中绘图（与 Swift 原版 AppKit 视图上下文一致），函数自身不做翻转、不改动任何圆弧 `clockwise` 标志。应用层调用前必须：
   `canvas.save(); canvas.translate(0.0, canvas_height); canvas.scale(1.0, -1.0); draw(canvas, Rect::new(0.0, 0.0, w, h), ...); canvas.restore();`
   （注意：这是最终契约，取代早先"draw 入口自翻转"的初稿。）
6. **代码质量**：核心层禁止 `unsafe`；禁止在逐帧路径中 `unwrap()`/`panic!`（用 `expect` 带明确信息或正确处理）；核心类型尽量派生 `Clone, Copy, Debug, PartialEq` 并满足 `Send`。
7. **文件边界**：每个子任务只编辑自己被分配的文件。若依赖其它模块尚未提供的符号，**不要修改其它模块文件**，在最终报告中列出缺失符号清单，由集成者处理。
8. **验证**：完成后运行 `cargo check -p catcore`（在 `C:\Users\ljh\.orca\bots\bot\cat-cursor-rust` 下，Git Bash），必须通过（允许存在其它模块 stub 导致的无关错误，需在报告中说明）；有可测逻辑尽量附 `#[cfg(test)]` 单元测试并运行 `cargo test -p catcore`。
9. **进度登记**：不要编辑本文档（多子任务并行写会冲突）。在最终报告中总结：移植内容、编译结果、遗留问题、依赖的缺失符号；由集成者统一更新上方progress表。

## 关键接口契约（已冻结，供各模块编码时参考）

- `types.rs`：`CatClip`（18 个 case，含 `display_name/frame_count/duration/loops/ALL/as_str`）、`CatCoat`（5）、`CursorFollowMode`、`PointerDotStyle`、`Vec3`、`CatExpression`、`CatSoundCategory`、`CatSoundPolicy`、`CatSoundCue`、`CatFXState`
- `pose.rs`：`CatPose` 及 `Root/TorsoJoint/Head/Ear/LegTarget/TailParams/Eyes/Mouth/Spinner/Shadow`，含 `rest()/neutral_standing()/expression()/wrap()/lerp()/mirrored_x()`
- `geom.rs`：`Point/Size/Rect`（Y-up 逻辑坐标）
- `canvas.rs`：`CatCanvas`（save/restore/translate/scale/rotate/begin_path/move_to/line_to/quad_to/curve_to/close_path/add_rect/add_ellipse/add_arc/add_path/set_fill_color/set_stroke_color/set_line_width/set_line_cap/set_line_join/set_alpha/fill_path/stroke_path/draw_path/fill_ellipse/clip/transform_scale/pixmap）、`CanvasPath`、`Color`、`LineCap`、`LineJoin`、`DrawMode`
- 状态机逐帧入口（Swift 原文）：`updatePointer(_:followMode:pixelsPerUnit:cornerAnchor:)` + `tick(dt:) -> CatFrameSnapshot`；输入事件入口：`handleLeftClick/handleLeftDrag/handleLeftUp/handleRightClick/handleMiddleClick/handleScroll/handleTypingAvoidance/clearTypingAvoidance/handleVolumeChange/triggerManualClip/triggerCornerActivity/updateCornerEnvironment/setSystemBusy`
- 渲染入口（Swift 原文）：`CatRenderer.draw(in:rect:pose:yaw:pixelsPerUnit:options:)`，`CatPalette.palette(for:)`
- 动画入口（Swift 原文）：`CatAnimations.evaluate(clip:progress:yaw:ambientTime:) -> CatPose`、`blend(_:_:weight:)`、`evaluateJump(progress:)` 等

## 平台层方案（调研后填入 docs/）

- Windows：分层窗口 `UpdateLayeredWindow`（逐像素 alpha + 穿透）、`SetWindowsHookEx` 全局钩子、`GetCursorPos` 轮询、托盘、Core Audio 音量、rodio 音效 — 见 `docs/research-windows.md`
- Linux KDE Wayland：layer-shell 全屏覆盖层（空输入区域）、全局光标/输入方案（KWin script bridge 或 libei portal）、SNI 托盘、PipeWire 音量 — 见 `docs/research-linux-wayland.md`
