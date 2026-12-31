# Tomospeak

原生桌面 TeamSpeak 客户端。**无 Electron、无 WebEngine、无 WebView**：Qt Widgets + QSS 自建 UI，功能层基于开源的 [tsclientlib](https://github.com/ReSpeak/tsclientlib)（Rust），通过自写的 C ABI 桥接给 Qt C++。视觉风格继承自 `~/project/web-tracking`（Catppuccin Latte 浅色 / Mocha 深色）。

## 结构

```
core/                 Rust 功能层（封装 tsclientlib，导出 C ABI）
  include/tomospeak.h   C ABI 契约（Rust 与 C++ 的唯一接口标准）
  src/bin/tscli.rs      无 UI 的协议层测试程序
  README.md             线程模型、事件映射、tsclientlib 能力缺口清单
src/                  Qt C++ UI 层
  bridge/               TsBackend 抽象接口 + FfiBackend（真实 Rust core）+ MockBackend（假数据）
  ui/                   主窗口、主题加载
  ui/widgets/           自绘控件（FlowLayout / AvatarChip / UserVolumeSlider / GateSlider）
styles/               app.qss.template（占位符模板）+ theme-light/dark.json
assets/fonts/         Inter Variable（OFL 许可）
```

## 构建运行

依赖：qt6-base、cmake、ninja、rust（cargo）、libopus、libpulse 与 ALSA 开发包。当前里程碑 M2（真实协议 + 真实音频）：

```sh
# 构建 UI + 自动 cargo build --release Rust core 并静态链接
cmake -B build -G Ninja -DCMAKE_BUILD_TYPE=Release
cmake --build build
./build/tomospeak

# 仅协议层 / 命令行调试
cd core && cargo build --release
./target/release/tscli --addr ts.example.com:9987 --nick yourname

# 强制使用 MockBackend（无需连接服务器）
TOMOSPEAK_BACKEND=mock ./build/tomospeak
```

CMake 选项 `-DTOMOSPEAK_WITH_CORE=ON|OFF` 控制是否链接 Rust core（默认 ON）。
`tscli` 也支持 `TOMOSPEAK_TEST_ADDR` / `TOMOSPEAK_TEST_PASSWORD` / `TOMOSPEAK_TEST_NICK` 环境变量。

## 开发辅助参数

| 参数 | 作用 |
|---|---|
| `--dark` | 以深色主题启动 |
| `--collapsed` | 以折叠侧边栏启动 |
| `--screenshot <path>` | 启动 2 秒后截图退出（配合 `QT_QPA_PLATFORM=offscreen` 用于离屏检查） |

环境变量：`TOMOSPEAK_AUTOCONNECT_ADDR` / `_NICK` / `_PASSWORD` 可在启动后直接连接（不经过地址输入框、不写历史/配置），用于脚本化联调。

例：`QT_QPA_PLATFORM=offscreen ./build/tomospeak --dark --screenshot /tmp/dark.png`

## 当前状态

- **M1（已完成）**：真实 Rust core 接入——连接/断开、服务器名、频道列表、用户列表、进入频道、昵称/离开/静音、poke、踢人/封禁、建删频道等命令经 C ABI 全链路打通。
- **M2（已完成）**：真实音频——cpal 采集/播放（优先 PulseAudio，失败回退 ALSA/默认设备）、格式与采样率自动转换（44.1/48 kHz、f32/i16/u16、声道映射）、Opus 编解码、音量门（阈值 dBFS，实时 MicLevel 25 Hz）、按住 F8 按键说话（应用窗口聚焦内有效）、他用户本地音量/静音生效；DSP 开关仍为界面占位。详见 `core/README.md` 的 Audio (M2) 章节。
- **M3（已完成）**：频道管理（编辑名称/主题/密码、删除、创建频道/子频道、带密码频道进入）、用户组/权限（服务器组/频道组列表与指派、用户显式权限查看）、多身份管理（身份生成/选择/删除，持久化于 `~/.config/tomospeak/identities.json`（0600），UID 跨连接一致，hash-cash 计数器断线回写）；踢人/封禁/修改简介/本地静音接入右键菜单。
- **M4（已完成）**：私聊（每用户独立窗口、未开窗 toast 预览）；talking 指示（远端 -45 dBFS VAD + 600ms hangover、自己发射状态，经 `UserUpdated` 推送，头像高亮）；DSP 实装（噪声底软扩展器、键盘瞬态抑制默认开，NLMS 回声消除实验性默认关，说话时播放闪避 0-40 dB）；通知音效（复用 TeamSpeak 音效包 wav，core 内解码/重采样/混音，设置页可配置音效包路径，映射连接/私聊/poke/切频道/静音/进出频道等事件）。详见 `core/README.md` M4 章节。
- **M5（下一步）**：whisper、文件传输、通知音量与细节打磨。

## 架构约定

- **接口契约先行**：`core/include/tomospeak.h` 是唯一接口标准；C++ 侧 `TsBackend`（QObject 接口）镜像它。`FfiBackend`（调 C ABI）与 `MockBackend`（假数据）可互换，UI 代码零改动。
- **线程模型**：Rust 事件回调只做序列化并入队；Qt 侧统一在 GUI 线程出队后发信号，UI 线程不直接持有 Rust 对象。
- **主题**：QSS 不支持变量，`styles/app.qss.template` 用 `@token@` 占位符，`Theme` 类在运行时替换；自绘控件用 `Theme::color(token)` 取色。
- **事件即时性**：音量门面板实时渲染麦克风电平（`TsEvent_MicLevel`），没有"开始测试"。
