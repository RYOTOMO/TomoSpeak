# for-developer.md — Windows 分发与 GitHub Release 方案

本文记录 Tomospeak 的发布规划：分发形态怎么选、ZIP 里放什么、怎么在 GitHub 发 Release。面向维护者，不面向最终用户（用户文档见 [README.md](README.md)）。

## 1. 结论（TL;DR）

| 决策 | 选择 | 理由 |
|---|---|---|
| 首发分发形态 | **ZIP 便携包**（解压即用） | 单 exe + Qt DLL，无服务/驱动/文件关联，数据全在用户目录；便于多版本共存、回滚、绿色试用 |
| 安装引导程序 | **暂不做**；需要时用 **Inno Setup（GUI 向导）**，并保留 `/VERYSILENT` 静默参数 | 目标用户是桌面用户，向导式安装体验最自然；Inno 的构建入口是命令行 `ISCC`，可脚本化，不牺牲 CI |
| 不做 CLI 安装器 | — | 用户只有一个 GUI 客户端，命令行安装器（如 MSI `msiexec` 脚本、自写 PowerShell 安装器）只在企业批量部署有意义，本项目无此场景 |
| 自动更新 | 首版不做，靠手动下载新 ZIP 覆盖 | 没有更新服务端与自更新通道，手动覆盖足够 |
| 打包方式 | CI（GitHub Actions）产出 ZIP + SHA256，本地脚本仅用于自测 | 保证可复现、避免把构建产物提交进仓库（`dist/` 已 gitignore） |

一句话：**先发 ZIP，不折腾安装器；等有人抱怨「每次都要建快捷方式」再上 Inno Setup。**

## 2. 现状与约束

- 构建产物 `dist\tomospeak\`：`Tomospeak.exe`（约 12 MB）+ Qt DLL + 插件目录 + `styles\` + `assets\`；主分支构建约 63 MB（不含音效）。
- 音效策略：`assets/sounds/` 已 ignore——本地放置即可随构建进包，**永不进入 git/公开仓库**；别人克隆后没有音效，构建与运行都静默不报错。自制可分发音效包在本地 `with-sounds` 分支；TS3 原版备份在仓库外 `F:\project\tomospeak-sounds-ts3\`。
- `opengl32sw.dll` 约 20 MB，只是无 GPU/RDP 场景的软件渲染兜底。
- 当前脚本未带 `--compiler-runtime`，依赖机器已装 VC++ 2015-2022 运行库。
- 仓库无顶层 `LICENSE`；`dist/`、构建目录均已 gitignore；当前分支 `master`，尚未配置 GitHub remote。
- 程序会把身份库写到 `%LOCALAPPDATA%\tomospeak\tomospeak\identities.json`，同时在**当前工作目录**生成一份 `.tomospeak\`（core 初始化时序问题），打包前必须清理。
- 身份（UID）按机器生成、不进安装包：对方首次启动时 AppConfig 目录没有身份文件，core 会新建一套密钥。**绝不能把自己的 `identities.json` 打包出去**，否则所有用户共用同一个 UID。

## 3. 分发形态对比

| 方案 | 首次体验 | 体积 | 维护成本 | 适用性 |
|---|---|---|---|---|
| ZIP 便携包 | 解压、双击 exe；需自建快捷方式；SmartScreen 提示 | 最小（可裁到约 43 MB） | 极低，一个压缩步骤 | **首发选择** |
| Inno Setup 安装包（GUI 向导） | 下一步下一步，生成开始菜单/桌面快捷方式与卸载项 | +1 MB | 中：要维护 `.iss`、安装路径、卸载清理 | 用户变多后再加 |
| MSIX / App Installer | 双击安装、支持自动更新 | 较大 | 高：需签名证书与清单 | 不推荐（签名成本） |
| winget 清单 | 命令行/商店一键装 | 依赖安装包 | 低（只需提交 manifest 到 winget-pkgs） | 有了安装包后再考虑 |

安装器若要做，选 **Inno Setup** 而不是 NSIS：脚本可读性好、默认支持简体中文、`PrivilegesRequired=lowest` 可实现**免管理员**的按用户安装（`%LOCALAPPDATA%\Programs\Tomospeak`），且 `ISCC.exe` 可直接在 CI 里跑。

## 4. 打包内容清单（ZIP 内部）

目录结构以 `dist\tomospeak\` 为准，发布前按此表增删：

```
Tomospeak-<version>-win64\
├── Tomospeak.exe
├── Qt6Core.dll  Qt6Gui.dll  Qt6Widgets.dll  Qt6Network.dll  Qt6Svg.dll
├── opengl32sw.dll                    # 可选，见下方说明
├── vcruntime140.dll msvcp140*.dll    # 需 windeployqt --compiler-runtime
├── platforms\   (qwindows.dll)
├── imageformats\ (qgif/qico/qjpeg/qsvg)
├── iconengines\ (qsvgicon.dll)
├── tls\         (qcertonlybackend/qschannelbackend)
├── networkinformation\ (qnetworklistmanager.dll)
├── generic\     (qtuiotouchplugin.dll)
├── styles\      (qmodernwindowsstyle.dll + app.qss.template + theme-*.json + icons\)
├── assets\
│   ├── fonts\   (InterVariable.ttf + LICENSE-Inter-OFL.txt)
│   ├── icons\
│   └── sounds\  # 仅 with-sounds 分支构建时存在（自制合成音，可分发）
└── licenses\    (Qt LGPLv3 文本、Adwaita 图标说明、Inter OFL、第三方依赖清单)
```

| 内容 | 打包 | 说明 |
|---|---|---|
| `Tomospeak.exe` | ✅ | 必须；已静态链接 Rust core（含 Opus） |
| Qt DLL 与插件目录 | ✅ | 由 `windeployqt` 生成；删除任一插件可能导致无窗口/无图标/无 TLS |
| `opengl32sw.dll` | ⚠️ 可选 | 保留则 +20 MB，兼容 RDP/虚拟机；追求体积可 `--no-opengl-sw`，但要有「黑屏/白屏」的退路 |
| `styles\`（本项目主题文件） | ✅ | 注意 windeployqt 也会往 `styles\` 放 `qmodernwindowsstyle.dll`，两者共存；程序靠 `app.qss.template` 判断是否为样式目录，切勿只拷其一 |
| `assets\fonts\`、`assets\icons\` | ✅ | 需连同许可证文本一起分发 |
| `assets\sounds\` | ⚠️ 视本地情况 | 本地放了音效时会被构建拷进包，发布前必须删除；CI 用干净 checkout，天然没有该目录 |
| `.tomospeak\` | ❌ | 运行时残留（可能含身份密钥），必须删除，否则泄露密钥 |
| `*.pdb`、`core\target-*`、`build-*` | ❌ | 调试/中间产物 |

体积预估：`master` 全量 ≈ 63 MB，再去掉 `opengl32sw.dll` 后 ≈ 43 MB；ZIP 压缩后约 18–22 MB。`with-sounds` 构建只多约 90 KB。

## 5. 发布前的必要修改

1. **音效（已完成）**：TS3 音效包已从 git 历史清除并加入 `.gitignore`，原始文件保留在仓库外；自制短音效包放在本地 `with-sounds` 分支（连接/断开/掉线/他人进出，共 5 个 wav），该分支含合法素材，可用来构建「开箱有声」的版本。
2. **清理运行时目录**：打包前执行 `Remove-Item -Recurse -Force dist\Tomospeak\.tomospeak`。
3. **VC 运行库**：`build-windows.ps1` 里的 windeployqt 增加 `--compiler-runtime`，把 `vcruntime140*.dll`、`msvcp140*.dll` 收进包内，避免用户侧「缺少 DLL」。
4. **修 `.tomospeak` 落盘时序**（可选但建议）：`core/src/lib.rs` 中 `ts_core_create` 用默认目录 `IdentityStore::load(...)` 会立即落盘一份新身份；改为延迟到显式 `ts_identity_set_dir` 之后再加载/创建，从而彻底消除 cwd 污染。
5. **补齐 LICENSE**：仓库根目录加 `LICENSE`（core 已声明 `MIT OR Apache-2.0`），并在 `licenses\` 放 Qt LGPLv3 全文与第三方依赖授权清单。
6. **版本号唯一来源**：`CMakeLists.txt` 的 `project(tomospeak VERSION 0.5.0 ...)` 与 git tag 保持一致（`v0.5.0`）。

## 6. GitHub Release 流程

### 6.1 一次性准备

```sh
git remote add origin git@github.com:<you>/tomospeak.git
git push -u origin master
```

仓库 Settings → Actions 保持默认即可；Release 附件由 CI 生成，不提交到 git。

### 6.2 版本与 tag 约定

- tag：`v<major>.<minor>.<patch>`（与 `CMakeLists.txt` 一致），例如 `v0.5.0`。
- 附件命名：`Tomospeak-0.5.0-win64.zip`（若将来出 Linux：`Tomospeak-0.5.0-linux-x86_64.tar.gz`）。
- `0.x` 阶段一律勾选 **Pre-release**。

### 6.3 构建与打包（CI 工作流）

新增 `.github/workflows/release.yml`：

```yaml
name: release
on:
  push:
    tags: ['v*']
permissions:
  contents: write
jobs:
  windows:
    runs-on: windows-latest
    steps:
      - uses: actions/checkout@v4

      - uses: dtolnay/rust-toolchain@stable
      - uses: Swatinem/rust-cache@v2
        with:
          workspaces: core

      - uses: jurplel/install-qt-action@v4
        with:
          version: '6.8.1'
          arch: win64_msvc2022_64
          cache: true

      - name: Build (core + UI + windeployqt)
        shell: pwsh
        run: ./scripts/build-windows.ps1 -QtBin "$env:QT_ROOT_DIR/bin" -OutDir dist/Tomospeak

      - name: Strip private runtime leftovers
        shell: pwsh
        run: Remove-Item -Recurse -Force dist/Tomospeak/.tomospeak -ErrorAction SilentlyContinue

      - name: Package
        shell: pwsh
        run: |
          $v = "${{ github.ref_name }}".TrimStart('v')
          Rename-Item dist/Tomospeak "Tomospeak-$v-win64"
          Compress-Archive -Path "dist/Tomospeak-$v-win64" -DestinationPath "Tomospeak-$v-win64.zip"
          Get-FileHash "Tomospeak-$v-win64.zip" -Algorithm SHA256 |
            ForEach-Object { "$($_.Hash)  Tomospeak-$v-win64.zip" } |
            Out-File SHA256SUMS.txt -Encoding ascii

      - uses: softprops/action-gh-release@v2
        with:
          prerelease: true
          files: |
            Tomospeak-*-win64.zip
            SHA256SUMS.txt
```

要点：

- `install-qt-action` 会把 Qt 装到 `QT_ROOT_DIR`，必须显式传 `-QtBin`，脚本的自动探测在 runner 上不可靠。
- `build-windows.ps1` 在本机检测不到 vcvars 时用 VS 生成器，runner 上同样成立。
- 若坚持本机构建（不接 CI），等价命令：

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1
Remove-Item -Recurse -Force dist\tomospeak\.tomospeak
# 本地工作区若自带音效包，发布前剔除（CI 用干净 checkout，不存在此问题）
Remove-Item -Recurse -Force dist\tomospeak\assets\sounds -ErrorAction SilentlyContinue
Rename-Item dist\tomospeak Tomospeak-0.5.0-win64
Compress-Archive -Path dist\Tomospeak-0.5.0-win64 -DestinationPath Tomospeak-0.5.0-win64.zip
gh release create v0.5.0 Tomospeak-0.5.0-win64.zip `
   --title "Tomospeak 0.5.0" --notes-file release-notes.md --prerelease
```

### 6.4 Release Notes 模板

```markdown
## Tomospeak 0.5.0（Windows x64，便携版）

解压后双击 `Tomospeak.exe`。免安装、免管理员权限；配置与身份分别位于
注册表 `HKCU\Software\tomospeak` 与 `%LOCALAPPDATA%\tomospeak`。

### 新增
- ...

### 修复
- ...

### 已知问题
- 未签名，SmartScreen 会提示「未知发布者」，可选择「更多信息 → 仍要运行」。
- 发布包不含通知音效（`master` 分支无音效），可在设置中指向本地音效目录。
- 首次运行会在程序目录生成 `.tomospeak\` 残留（见 for-developer.md）。

SHA256: 见附件 `SHA256SUMS.txt`
```

### 6.5 发布后

- 用另一台干净机器（无 Qt、无 Rust、无 VC++ 运行库）下载 ZIP 解压试跑，确认能启动、能连接、能出声。
- 若用户反馈 SmartScreen 拦截严重，再考虑代码签名（Azure Trusted Signing / OV 证书）或做 Inno Setup 安装包（签名后体验更一致）。
- 有了安装包后可向 [winget-pkgs](https://github.com/microsoft/winget-pkgs) 提交 manifest，实现 `winget install Tomospeak`。

## 7. 发布检查清单

- [ ] `CMakeLists.txt` 版本号 = tag（去掉 `v`）
- [ ] `scripts/build-windows.ps1` 跑通，`dist\tomospeak\Tomospeak.exe` 可启动
- [ ] 从 `master` 构建：确认 `git log --all -- assets/sounds` 为空，ZIP 内无音效、无 `.tomospeak`、无 `*.pdb`
- [ ] 若要发「有声版」：从 `with-sounds` 分支构建，且音效只含自制合成音
- [ ] ZIP 内含 `licenses`（Qt LGPLv3、Inter OFL、Adwaita/LGPL 说明、Rust 依赖清单）
- [ ] **别打包自己的身份**：`%LOCALAPPDATA%\tomospeak\tomospeak\identities.json` 与程序目录的 `.tomospeak\` 都不进 ZIP——否则所有人共用一个 UID；对方首次运行会自动生成新身份
- [ ] 干净机器冒烟：启动 → 连接 → 进频道 → 说话 → 私聊 → 切主题 → 退出
- [ ] `SHA256SUMS.txt` 已上传并与附件一致
- [ ] Release 说明写清「未签名 / 无音效 / 便携版」三点
