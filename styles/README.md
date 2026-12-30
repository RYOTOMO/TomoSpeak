# TomoSpeak Client 样式系统

本目录是原生 Qt Widgets 客户端的 QSS 主题资源，视觉规范迁移自 Web 项目
`/home/archtomo/project/web-tracking/src/index.css`（Catppuccin Latte / Mocha）。

| 文件 | 说明 |
| --- | --- |
| `app.qss.template` | QSS 模板。颜色写成 `@token@` 占位符，字体写成 `@font-stack@`。 |
| `theme-light.json` | 浅色主题 token（Catppuccin Latte）。 |
| `theme-dark.json` | 深色主题 token（Catppuccin Mocha），键集合与浅色完全一致。 |

## 1. 模板如何被 C++ 加载与替换（约定，不含实现）

1. **读取 token**：`Theme` 类启动时读取 `styles/theme-light.json` 或
   `styles/theme-dark.json`，解析为 `QHash<QString, QString>`（键 → `#rrggbb`）。
   两套 JSON 的键必须完全一致，且与模板中的颜色占位符一一对应。
2. **注册字体**：在创建任何控件前调用
   `QFontDatabase::addApplicationFont("assets/fonts/InterVariable.ttf")`。
   随后 `Theme::fontStack()` 返回字体族字符串，例如：
   `"Inter", "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei", "Noto Sans CJK SC", "Segoe UI", "Helvetica Neue", Arial, sans-serif`。
3. **字符串替换**：读取 `app.qss.template` 全文后执行两次替换：
   - 将 `@font-stack@` 替换为 `fontStack()` 的返回值；
   - 对主题 map 中每个 `key → value`，将 `@key@` 替换为 `value`。
   占位符只出现在 `color`、`background-color`、`border`（颜色部分）、
   `alternate-background-color`、`selection-background-color` 以及
   `font-family`（仅 `@font-stack@`）中；替换后 QSS 中不应残留 `@` 占位符。
4. **应用样式**：把替换结果交给 `qApp->setStyleSheet(qss)`（或主窗口的
   `setStyleSheet(qss)`）。切换主题时重新执行第 1、3、4 步即可。
5. **调色板配合**：QSS 无法设置 `QLineEdit` 的 placeholder 文本色与选中文本色。
   `Theme` 应同步设置 `QPalette::PlaceholderText`（建议 `overlay1`）、
   `QPalette::Highlight`（`accent`）与 `QPalette::HighlightedText`（`base`），
   使 `selection-background-color: @accent@` 时的文字对比度正确。
6. **阴影**：模板中没有任何阴影属性；卡片、弹层、菜单的阴影由 C++ 使用
   `QGraphicsDropShadowEffect` 实现，颜色取 token `shadow-color`（即 `text` 色），
   例如 `QColor(shadowColor)` 配合 `setBlurRadius(24)` / `setOffset(0, 6)`。
7. **动态属性**：`#ServerNameButton[isDefault="true|false"]`、
   `#Sidebar[collapsed="true|false"]`、`#AddressInput[error="true"]` 依赖动态属性。
   C++ 在 `setProperty(...)` 之后需要对其调用 `style()->unpolish(w)` +
   `style()->polish(w)`（并 `w->update()`）才能让 QSS 重新匹配。
8. **QWidget 容器**：`#TopBar`、`#Sidebar`、`#IdentityPopover`、`#UserRow`、
   `#AudioPanel` 等 `QWidget` 子类需要设置
   `setAttribute(Qt::WA_StyledBackground, true)`，否则背景色与圆角不会绘制。
9. **圆角弹层窗口**：`#IdentityPopover`、`#TsMenu`、`QToolTip` 若需要真正透明的
   圆角外缘，C++ 侧需给窗口设置 `Qt::FramelessWindowHint` 与
   `Qt::WA_TranslucentBackground`。
10. **QSS 能力边界**：
    - 不支持 `transition`：悬停配色即时生效；如需动画由 C++ 用
      `QPropertyAnimation` 实现（参考 Web 的 180ms）。
    - 不支持 `transform`：`:pressed` 用 `padding-top: 1px` 模拟下移 1px。
    - 不支持 `opacity`：`:disabled` 用 `overlay0` / `mantle` / 浅色 `accent-soft`
      等低对比颜色模拟 0.55 透明度。
    - 不支持 `outline`：`:focus` 统一用 `border: 2px solid @accent@` 模拟焦点环，
      并同步收缩 1px padding 以避免文字跳动。
    - 不支持多层阴影与 `color-mix()`：所有混色已在 JSON 中算成具体 hex
      （`accent-soft`、`danger-soft`），hover 直接使用 `crust` 等实色。

## 2. Token 对照表

| Token | 用途 | Light（Latte） | Dark（Mocha） |
| --- | --- | --- | --- |
| `base` | 卡片/输入框/弹层底、accent 上的文字色 | `#eff1f5` | `#1e1e2e` |
| `mantle` | 页面底、侧边栏、顶栏、禁用底 | `#e6e9ef` | `#181825` |
| `crust` | 列表项/菜单项 hover、侧边栏 hover | `#dce0e8` | `#11111b` |
| `text` | 主文字 | `#4c4f69` | `#cdd6f4` |
| `subtext0` | 次要文字、图标按钮 | `#6c6f85` | `#a6adc8` |
| `subtext1` | 次级文字、未选中 chip 文字 | `#5c5f77` | `#bac2de` |
| `overlay0` | 禁用文字/禁用滑块 | `#9ca0b0` | `#6c7086` |
| `overlay1` | 占位符、滚动条拇指 hover | `#8c8fa1` | `#7f849c` |
| `surface0` | 普通按钮底、面板分隔、分隔线 | `#ccd0da` | `#313244` |
| `surface1` | 按钮 hover、滑轨、滚动条禁用 | `#bcc0cc` | `#45475a` |
| `surface2` | 按钮 pressed、滚动条拇指 | `#acb0be` | `#585b70` |
| `accent` | 主色（= Catppuccin blue） | `#1e66f5` | `#89b4fa` |
| `accent-hover` | 主色 hover | `#1957d0` | `#74a0ee` |
| `accent-active` | 主色 pressed | `#1547ab` | `#5e8bdc` |
| `accent-soft` | accent 15% 混入 base（选中底、头像悬停叠加） | `#d0dcf5` | `#2e344d` |
| `danger` | 错误边框/危险文字 | `#d20f39` | `#f38ba8` |
| `danger-soft` | danger 15% 混入 base（错误输入框底） | `#ebcfd9` | `#3e2e40` |
| `success` | 成功状态、电平表 chunk | `#40a02b` | `#a6e3a1` |
| `border` | 默认边框（= `surface0`） | `#ccd0da` | `#313244` |
| `border-hover` | 边框 hover（= `surface1`） | `#bcc0cc` | `#45475a` |
| `tooltip-bg` | `QToolTip` 背景（反色：取 text） | `#4c4f69` | `#cdd6f4` |
| `tooltip-text` | `QToolTip` 文字（反色：取 base） | `#eff1f5` | `#1e1e2e` |
| `shadow-color` | C++ 阴影颜色（= `text`，QSS 中不使用） | `#4c4f69` | `#cdd6f4` |

`accent-soft` / `danger-soft` 计算方式：`round(fg * 0.15 + base * 0.85)`（逐通道）。

## 3. 组件与选择器对照

| objectName | 控件类型 | 关键规格 |
| --- | --- | --- |
| `#TopBar` | QWidget | 背景 `mantle`，底边 1px `border`，min-height 64px |
| `#AddressInput` | QLineEdit | 高 40px、圆角 12px、字号 15px；`:focus` 2px accent |
| `#ConnectButton` | QPushButton（primary） | 高 46px、圆角 12px、accent 底 + base 字、16px/600 |
| `#ServerNameButton` | QPushButton | 默认表面色；`[isDefault="true"]` 时 accent 底 + base 字 |
| `#HistoryList` / `::item` | QListWidget | 弹层圆角 12px；item 高 36px、圆角 10px、hover `crust`、selected `accent-soft` |
| `#Sidebar` | QWidget | `[collapsed="true"]` 与 `[collapsed="false"]` 均为 `mantle` 底 |
| `#AvatarChip` | QPushButton（圆形） | 不写死底色（由代码动态设置），文字 `base`；hover/pressed 仅叠加半透明感色块 |
| `#UserRow` / `#UserNick` | QWidget / QLabel | 行圆角 10px，hover `crust`；昵称 13px/600 |
| `#PokeButton` | QPushButton（小图标） | 28×28、圆角 8px、透明底、hover `crust` |
| `#UserVolumeSlider` / `#GateSlider` | QSlider | 4px 滑轨、14px 圆形 accent 手柄 |
| `#LevelMeter` | QWidget / QProgressBar | 高 6px、圆角 3px、底色 `surface1`、chunk `success` |
| `#DeviceCombo` | QComboBox | 高 36px、圆角 10px，下拉视图圆角 10px |
| `#MuteToggle` | QPushButton（可勾选） | 高 34px、圆角 10px；`:checked` accent 底 + base 字 |
| `#ChannelChip` | QPushButton | 高 34px、圆角 10px；未选中低对比 `mantle` 底、hover `crust`；`:checked` accent 底 + base 字 |
| `#AudioPanel` | QWidget | `base` 底、1px `border`、圆角 14px、padding 12px |
| `#DspCheck` | QCheckBox | 14px 圆角 6px 指示器；checked accent 实心底；focus 2px accent 外框 |
| `QSpinBox` | QSpinBox | 高 34px、圆角 10px，上下按钮 20px 宽，箭头图标见 `styles/icons/` |
| `#PttButton` | QPushButton（可勾选） | 高 40px、圆角 12px；`:checked` accent 底 + base 字 |
| `#IdentityButton` | QPushButton（圆形） | 36×36、圆角 18px、accent 底 + base 字 |
| `#IdentityPopover` | QWidget 弹层 | `base` 底、1px `border`、圆角 14px、padding 14px |
| `#TsMenu` + `QMenu` | QMenu | 圆角 12px、padding 8px；item 高 32px、圆角 8px、hover `crust`；separator 用 `border` 色 |
| `#NicknameInput` | QLineEdit | 高 36px、圆角 10px、字号 13px |
| 通用 | `QScrollArea` | 默认透明视口；`#ChannelArea` 保留 `base` 卡片底与 1px `border` |
| 通用 | `QToolTip` | 圆角 8px、12.5px 字、反色配色 |
| 通用 | `QScrollBar`（横/竖） | 6px 宽、圆角 3px 拇指、无箭头按钮、透明轨道 |
| 通用 | `QSlider` | groove 4px、sub-page accent、add-page surface1、handle 14px 圆形 accent |

> 额外约定：`#AddressInput[error="true"]` 用于校验失败态（`danger` 边框 +
> `danger-soft` 底色）；`#UserRow[selected="true"]` 可用于高亮当前选中用户。
> C++ 未设置这些属性时对应规则不会生效。

## 4. 字体

- `assets/fonts/InterVariable.ttf`：Inter v4.1 可变字重版（官方 release 解压所得）。
- `assets/fonts/LICENSE-Inter-OFL.txt`：随字体分发的 SIL Open Font License 1.1。
- 字体族名：`Inter`。字重通过 `QFont::setWeight()` 使用（QSS 的 `font-weight`
  仅对模板里的 `font-weight: 600` 等固定值生效）。
