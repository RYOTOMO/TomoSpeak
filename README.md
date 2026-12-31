# Tomospeak

原生 TeamSpeak 3 桌面客户端。**无 Electron、无 WebEngine、无 WebView**：Qt Widgets + QSS 自绘界面，功能层基于开源的 [tsclientlib](https://github.com/ReSpeak/tsclientlib)（Rust），通过手写的 C ABI 桥接给 Qt C++。视觉使用 Catppuccin Latte（浅色）/ Mocha（深色）两套主题。

> **本项目 100% 由 AI 编写。** 详见下方[声明](#100-由-ai-编写)。

## 100% 由 AI 编写

| 环节 | 承担者 |
|---|---|
| 需求、取舍、验收、反馈 | 人类（本人） |
| 首版方案规划（plan） | **GLM 5.3** |
| 后续全部实现（build） | opencode 提供的免费模型：**DeepSeek V4.1 Flash Free**、**GLM 5.3 Flash** |
| 代码、QSS、脚本、文档 | 上述模型直接产出，人类只做验收 |

这意味着：架构、命名与代码风格都是模型输出的直接结果，没有经过人工重构润色。请按「能跑、够用」的标准来读它，而不是当成教学范例；发现问题欢迎开 issue。

## 项目目的

我日常用 TeamSpeak 3 客户端，但只用其中很小一部分功能。这个项目的目标是把**我实际会用的功能**搬到一条最顺手的路径上：

1. **功能全部放在主界面（一级入口）**，不再依赖「菜单 → 子菜单 → 对话框」的多级查找：连接栏、频道区、用户列表、音频面板、身份浮层、齿轮菜单都在首屏，同时保持基本的视觉美观（统一配色、自绘控件、圆角与间距一致）。
2. **彻底取消书签（bookmark）机制**：服务器地址、密码、服务器名自动记忆；连接成功即入库，可标记「默认服务器」并在启动时自动连接。原版「先建书签、再从书签连」的流程被删除。
3. **统一身份**：一个身份（UID）与昵称贯穿所有服务器，不必为每个服务器单独建身份；需要时可生成/切换多个身份，但不再与服务器绑定。

## 与技术选型的取舍

- **不用 Web 技术栈**：没有 Chromium，冷启动快、内存占用低、安装包小。
- **协议与音频交给 Rust**：`tsclientlib` 负责协议编解码，`cpal` + Opus 负责采集/播放，C++ 只做 UI 与状态展示。
- **音频链路自建**：音量门、VAD、静音/音量、私语（定向语音）、通知音效都在 core 内实现，UI 只发命令、收事件。

## 项目结构

```
core/                      Rust 功能层（封装 tsclientlib，导出 C ABI 静态库）
  include/tomospeak.h        C ABI 契约——Rust 与 C++ 之间的唯一接口标准
  src/lib.rs                 FFI 入口、连接任务、事件分发
  src/audio.rs               cpal 采集/播放、Opus 编解码、混音、音量门
  src/dsp.rs                 噪声抑制、瞬态抑制、回声消除、闪避
  src/identity.rs            身份库（identities.json，0600；UID + hash-cash 计数）
  src/notify.rs              通知音效解码/重采样/混音
  src/commands.rs            命令枚举与投递
  src/events.rs              C ABI 事件结构
  src/bin/tscli.rs           无 UI 的协议层调试程序
  README.md                  线程模型、事件映射、tsclientlib 能力缺口
src/                       Qt C++ UI 层
  main.cpp                   入口：字体、主题、样式目录定位、开发参数
  bridge/TsBackend.h         UI 侧抽象接口（镜像 C ABI）
  bridge/FfiBackend.*        真实 Rust core 后端
  bridge/MockBackend.*       假数据后端（无服务器也能跑 UI）
  ui/MainWindow.*            主窗口：连接栏 / 频道区 / 用户列表 / 音频面板 / 设置
  ui/ChatDialog.*            私聊窗口
  ui/Theme.*                 QSS 模板 @token@ 替换 + 颜色查询
  ui/widgets/                自绘控件（FlowLayout / AvatarChip / 用户音量条 / 音量门滑条）
styles/                    app.qss.template（@token@ 占位符）+ theme-light/dark.json + 图标
assets/fonts/              Inter Variable（OFL 许可，随附 LICENSE）
assets/icons/              静音/连接/离开等按钮图标（Adwaita symbolic 重着色，LGPL 3.0）
core/tests/cabi/           C ABI 集成测试
scripts/build-windows.ps1  Windows 一键构建 + windeployqt 部署
for-developer.md           分发与 GitHub Release 方案（维护者阅读）
```

注意：`assets/sounds/` 与 `.tomospeak/` 都在 `.gitignore` 里——音效包只存在于本地，不会上传到公开仓库；克隆者没有音效，构建与运行都不会报错（静默）。

### 分支说明

| 分支 | 内容 | 说明 |
|---|---|---|
| `master` | 代码、主题、字体、图标；`assets/sounds/` 由本地放置（已 ignore） | 可公开；本机构建自带音效，别人克隆后静音 |
| `with-sounds` | 额外带一套**自制短音效包**：自己连上/断开/掉线、他人进出当前频道 | 素材由本项目合成，需要「公开仓库也有声」时用 |

TeamSpeak 3 原版音效包（79 个 wav）**不进入 git**，因为它不能随任何公开仓库/Release 再分发。本机放在 `assets/sounds/`（构建时自动拷到 exe 旁，开箱有声），另存一份备份在仓库外 `F:\project\tomospeak-sounds-ts3\`；也可以放任意目录，在设置里把「音效目录」指过去。缺失的音效只会静默跳过，不影响其它功能。

## 功能现状

- **连接**：地址 + 密码 + 昵称；服务器地址/密码/名称自动记忆；默认服务器启动自动连接；连接失败/断开原因提示，断线自动重连（core 内）。
- **频道**：频道树与子频道展开、进频道、权限/密码频道、创建/编辑/删除频道、频道主题。
- **用户**：用户列表与头像栏、本地音量/静音（按用户）、poke、私聊（独立窗口 + 气泡）、右键菜单（改昵称、踢人、封禁、设置服务器组/频道组、查看权限）。
- **语音**：语音激活（音量门，实时 25 Hz 电平）+ 可选按键说话（默认按住 F8，可在设置里改，仍需通过音量门）、说话高亮（-45 dBFS VAD + 600 ms 拖尾）、私语/定向语音（多用户 + 多频道目标）、DSP（降噪、键盘瞬态抑制、实验性回声消除、说话时播放闪避）。
- **快捷键**：`Ctrl+D` 断开连接（退出服务器）、`Ctrl+M` 麦克风静音、`Ctrl+Shift+M` 扬声器静音、`Ctrl+B` 折叠/展开侧栏、`Ctrl+,` 打开设置、按住 `F8` 说话；全部可在「设置 → 快捷键」重新绑定（退格清空 = 禁用），保存在 `shortcuts/*` 配置项里。
- **身份**：多身份生成/切换/删除，UID 跨连接一致，`identities.json` 0600 持久化。
- **通知**：连接/掉线/他人进出频道/私聊/poke 等事件音效；音效包放本地 `assets/sounds/`（不进 git），也可在设置里指向任意音效目录；没有音效时静默。
- **其它**：浅色/深色主题、侧栏折叠、窗口几何记忆、本地联系人（收藏昵称 + 在线状态）、toast 气泡。

未实现（已知缺口）：文件传输、封禁列表界面、全局快捷键、自动更新。

## 构建

依赖总览：CMake ≥ 3.21、C++17 编译器、Qt 6（Widgets）、Rust（cargo）、Opus 与音频后端开发包。

### Linux（Arch / Debian / Fedora）

```sh
# Arch
sudo pacman -S --needed base-devel cmake ninja qt6-base rust opus pulseaudio alsa-lib

# Debian / Ubuntu
sudo apt install build-essential cmake ninja-build qt6-base-dev \
                 libopus-dev libpulse-dev libasound2-dev rustc cargo

# Fedora
sudo dnf install gcc-c++ cmake ninja-build qt6-qtbase-devel \
                 opus-devel pulseaudio-libs-devel alsa-lib-devel rust cargo
```

```sh
cmake -B build -G Ninja -DCMAKE_BUILD_TYPE=Release
cmake --build build          # 会自动 cargo build --release 并静态链接 core
./build/tomospeak
```

首次构建会从 git 拉取并编译 `tsclientlib` 等 Rust 依赖，需要网络。音频优先走 PulseAudio，失败回退 ALSA/默认设备。

### Windows（原生 MSVC，避免 WSL 交叉编译）

前置条件：

1. Rust（**MSVC toolchain**，[rustup.rs](https://rustup.rs)）
2. Visual Studio Build Tools 2022，勾选「使用 C++ 的桌面开发」
3. CMake 加入 PATH
4. Qt 6 在线安装器，勾选 **MSVC 2022 64-bit** 组件

一键构建（普通 PowerShell，无需 vcvars）：

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1
# Qt 不在默认位置时：-QtBin C:\Qt\6.8.1\msvc2022_64\bin
# 自定义输出：      -OutDir dist\tomospeak   -BuildDir build-windows
```

产物在 `dist\tomospeak\`：`Tomospeak.exe` + windeployqt 收集的 Qt DLL/插件 + `styles\` + `assets\`，整个目录可直接拷到别的 Windows 机器运行（未签名，首次运行可能触发 SmartScreen 提示）。

手动构建等价于：

```powershell
cargo build --release --manifest-path core\Cargo.toml
cmake -B build-windows -G "Visual Studio 17 2022" -A x64 `
      -DCMAKE_PREFIX_PATH=C:\Qt\6.8.1\msvc2022_64
cmake --build build-windows --config Release
# 再用 windeployqt 部署 Tomospeak.exe，并拷贝 styles/、assets/ 到 exe 旁
```

Windows 音频走 WASAPI（cpal 默认后端），Opus 由 `audiopus_sys` 自带源码静态编译，无需另装 opus/pulse；Windows 构建使用独立的 `core/target-windows`，与 Linux 缓存互不影响。

### 只构建界面（不链接 Rust core）

```sh
cmake -B build -G Ninja -DCMAKE_BUILD_TYPE=Release -DTOMOSPEAK_WITH_CORE=OFF
cmake --build build
TOMOSPEAK_BACKEND=mock ./build/tomospeak    # 假数据，无需服务器
```

## 运行、配置与数据位置

| 内容 | 位置 |
|---|---|
| UI 配置（主题、窗口几何、服务器历史/密码、音量、音效目录） | Windows 注册表 `HKCU\Software\tomospeak\tomospeak`；Linux `~/.config/tomospeak/tomospeak.conf` |
| 身份库（UID/密钥/计数） | Qt `AppConfigLocation`：Windows `%LOCALAPPDATA%\tomospeak\tomospeak\identities.json`；Linux `~/.config/tomospeak/identities.json`（0600） |
| 音效 | 内置目录为 exe 旁 `assets/sounds`（`assets/sounds/` 已 ignore，本机放置即生效），可在设置里指向任意音效目录 |

已知小问题：core 在 `ts_core_create` 时会先按默认目录（当前工作目录下的 `.tomospeak\`）初始化身份库，之后才切到 Qt 配置目录，因此便携目录里可能出现多余的 `.tomospeak\`。打包/分发时需清理，修法见 [for-developer.md](for-developer.md)。

## 开发辅助参数

| 参数 / 环境变量 | 作用 |
|---|---|
| `--dark` | 以深色主题启动 |
| `--collapsed` | 以折叠侧栏启动 |
| `--screenshot <path>` | 渲染 2 秒后截图退出（配 `QT_QPA_PLATFORM=offscreen` 做离屏检查） |
| `TOMOSPEAK_BACKEND=mock` | 使用假数据后端 |
| `TOMOSPEAK_DEV_SHOW=whisper\|chat\|settings` | mock 下启动即打开对应弹窗（配 `--screenshot`） |
| `TOMOSPEAK_AUTOCONNECT_ADDR/_NICK/_PASSWORD` | 启动后直连（不写历史、不落配置），用于脚本化联调 |
| `TOMOSPEAK_TEST_ADDR/_PASSWORD/_NICK` | `tscli` 的等价参数 |

例：`QT_QPA_PLATFORM=offscreen ./build/tomospeak --dark --screenshot /tmp/dark.png`

## 架构约定

- **接口契约先行**：`core/include/tomospeak.h` 是唯一标准，C++ 侧 `TsBackend` 镜像它；`FfiBackend` 与 `MockBackend` 可互换，UI 代码零改动。
- **线程模型**：Rust 回调只做深拷贝入队，Qt 在 GUI 线程出队后发信号；UI 线程不持有 Rust 对象。
- **主题**：QSS 无变量，`styles/app.qss.template` 用 `@token@`，`Theme` 在运行时替换；自绘控件用 `Theme::color(token)` 取色。
- **事件即时性**：麦克风电平 25 Hz 实时推送，没有「开始测试」按钮。

## 许可证与合规提醒

- **仓库不含 TeamSpeak 3 原始音效包**（git 历史已清除）。TS3 音效版权归 TeamSpeak Systems，仅限本地个人使用，请勿提交到公开仓库或随 Release 分发。
- `with-sounds` 分支中的音效由本项目自行合成，可随构建产物分发。
- Inter 字体为 SIL OFL 1.1（随附 `assets/fonts/LICENSE-Inter-OFL.txt`）；按钮图标源自 GNOME Adwaita symbolic（LGPL 3.0）；Qt 6 为 LGPLv3（动态链接）。
- 仓库目前尚无顶层 LICENSE 文件，core crate 声明 `MIT OR Apache-2.0`；发布前需补齐，参见 [for-developer.md](for-developer.md)。

## 开发者文档

- [core/README.md](core/README.md)：线程模型、事件映射、tsclientlib 能力缺口、音频链路细节
- [styles/README.md](styles/README.md)：主题 token 与 QSS 模板约定
- [for-developer.md](for-developer.md)：Windows 分发形态选择、打包清单、GitHub Release 流程
