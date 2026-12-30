# Tomospeak

原生桌面 TeamSpeak 客户端。**无 Electron、无 WebEngine、无 WebView**：Qt Widgets + QSS 自建 UI，功能层基于开源的 [tsclientlib](https://github.com/ReSpeak/tsclientlib)（Rust），通过自写的 C ABI 桥接给 Qt C++。视觉风格继承自 `~/project/web-tracking`（Catppuccin Latte 浅色 / Mocha 深色）。

## 结构

```
core/                 Rust 功能层（封装 tsclientlib，导出 C ABI）
  include/tomospeak.h   C ABI 契约（Rust 与 C++ 的唯一接口标准）
  src/bin/tscli.rs      无 UI 的协议层测试程序
src/                  Qt C++ UI 层
  bridge/               TsBackend 抽象接口 + MockBackend（假数据）
  ui/                   主窗口、主题加载
  ui/widgets/           自绘控件（FlowLayout / AvatarChip / UserVolumeSlider / GateSlider）
styles/               app.qss.template（占位符模板）+ theme-light/dark.json
assets/fonts/         Inter Variable（OFL 许可）
```

## 构建运行

依赖：qt6-base、cmake、ninja、rust。

```sh
# UI（当前默认使用 MockBackend，无需 Rust）
cmake -B build -G Ninja -DCMAKE_BUILD_TYPE=Release
cmake --build build
./build/tomospeak

# Rust core（协议层）
cd core && cargo build --release
./target/release/tscli --addr ts.example.com:9987 --nick yourname
```

## 开发辅助参数

| 参数 | 作用 |
|---|---|
| `--dark` | 以深色主题启动 |
| `--collapsed` | 以折叠侧边栏启动 |
| `--screenshot <path>` | 启动 2 秒后截图退出（配合 `QT_QPA_PLATFORM=offscreen` 用于离屏检查） |

例：`QT_QPA_PLATFORM=offscreen ./build/tomospeak --dark --screenshot /tmp/dark.png`

## 架构约定

- **接口契约先行**：`core/include/tomospeak.h` 是唯一接口标准；C++ 侧 `TsBackend`（QObject 接口）镜像它。`MockBackend` 假数据实现与未来的 `FfiBackend`（调 C ABI）可互换，UI 代码零改动。
- **线程模型**：Rust 事件回调只做序列化并入队；Qt 侧统一在 GUI 线程出队后发信号，UI 线程不直接持有 Rust 对象。
- **主题**：QSS 不支持变量，`styles/app.qss.template` 用 `@token@` 占位符，`Theme` 类在运行时替换；自绘控件用 `Theme::color(token)` 取色。
- **事件即时性**：音量门面板实时渲染麦克风电平（`TsEvent_MicLevel`），没有"开始测试"。
