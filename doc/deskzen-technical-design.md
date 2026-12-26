# DeskZen 技术方案（草案 v0.2）

> **状态：关键决策已确认，尚未编码。** 这份文档只定方向和关键取舍，细节实现留到 M0 技术验证之后。
>
> - 日期：2026-12-25
> - 输入：`UI/deskzen-ui-v2.html`（v2.3.0「顶部图标栏与自动分类」）及由它生成的设计说明 `UI/deskzen-ui-v2.md`
> - 文中标有「已核实」的事实来自官方文档、项目源码或本机实测；标有「待验证」的必须在 M0 阶段实测确认
>
> **v0.2 变更**：记录已确认的 7 项决策（第 10 节）；窗口模型从 1 个窗口改为「场景窗口 + 常驻图标栏窗口」；删除全部壁纸相关内容。

---

## 0. 结论先行

| 问题 | 结论 |
| --- | --- |
| 定位 | Windows 桌面图标管理软件，**目标是替代 Coodesker** |
| 范围 | **只做图标管理，完全不做壁纸**。DeskZen 不读取、不绘制、不切换壁纸 |
| 参考哪个开源项目 | **主参考 Seelen UI**：样式与设计稿最接近（壁纸之上的深色玻璃胶囊条、桌面层时钟、启动器面板），且同为 Tauri + Rust。**工程副参考 PecoFence**：同品类（接管桌面图标的整理软件），桌面层定位与图标还原的做法可直接借鉴，Apache-2.0 |
| UI 技术栈 | **Tauri 2 + WebView2**，前端 Svelte 5 + TypeScript。设计稿的 HTML/CSS/SVG 原样演进，不换绘制语言 |
| 窗口模型 | **两个透明窗口**。① **场景窗口**：主显示器上的全屏窗口，承载图标网格、时钟、右键菜单等，Z 序锚定在 Explorer 桌面宿主正上方。② **图标栏窗口**：顶部居中的小窗口，**常驻置顶**，承载顶部图标栏及展开的分类面板、设置弹层。两者都不做跨进程 `SetParent` |
| 原生桌面图标 | 用 Explorer 自己的「显示桌面图标」开关隐藏；正常退出时还原；崩溃由 watchdog 还原；接管前备份原始坐标 |
| 真实文件 | 枚举 Desktop 命名空间；`ShellExecuteEx`（PIDL）启动；`IFileOperation` 改名、删除、移动；`SHChangeNotifyRegister` 同步变化 |
| 自动分类 | 本地规则引擎（类型、扩展名、快捷方式目标、路径）加用户覆盖。设计稿明确「不是 AI 语义分类」 |
| 下一步 | 先做 M0 技术验证（6 项），通过后再排功能里程碑 |

---

## 1. 设计稿告诉了我们什么

### 1.1 产品形态

DeskZen 不是「管理桌面图标的后台工具」，而是**桌面本身的一个替代呈现**：壁纸、图标网格、左上时钟、顶部图标栏、右键菜单共同构成一幅桌面。它的目标是替代 Coodesker。这意味着真实产品必须做到三件事，缺一个就不是设计稿里的东西：

1. **接管图标层**：自己枚举、绘制、摆放桌面项，并隐藏 Explorer 原生图标。
2. **贴在桌面层**：图标层位于壁纸之上、所有应用窗口之下，Win+D 之后仍然可见。
3. **操作是真的**：双击真的启动，重命名真的改文件，外部改动实时反映。

顶部图标栏按已确认的决策**常驻置顶**（见第 10 节决策 2），不随桌面被遮挡。

### 1.2 设计稿里已经完成、可以直接沿用的部分

- 全部视觉令牌：色彩（墨夜 `#0A1411`、暖纸 `#FFF8EB`、鎏金 `#E7C98F`、松石 `#1F8A7A`、选择蓝 `#78BEFF`）、字阶、圆角、阴影层级。
- 全部交互与动效：单选、多选、框选、拖拽吸附与交换、原地重命名、Esc 分层关闭、Toast 避让规则，以及设计说明第 6 节的动效表（时长、曲线齐全）。
- 组件结构：顶部图标栏、分类下拉面板、嵌套分类详情、设置弹层、右键菜单、动作条。

这些都是 HTML/CSS/JS，**只要 UI 层继续用 Web 技术，这部分工作几乎是零成本继承**。这是选择技术栈时权重最高的一条。

### 1.3 设计稿明确标注「演示 / 未实现」、真实产品必须补齐的部分

| 设计稿里的做法 | 真实产品需要 |
| --- | --- |
| 16 个内置图标，手绘 SVG | 枚举真实桌面项，提取系统真实图标 |
| 双击只弹 Toast「正在启动…（演示）」 | 真正启动应用、打开文件夹和文件 |
| 重命名只改页面内文字 | 真实改名文件（含中文输入法） |
| `cat` 字段预设 5 类 | 自动分类引擎 |
| 设置「仅当前演示会话」 | 持久化 |
| 「收纳到项目资料」只给反馈 | 留到下一阶段（设计稿已说明） |
| 壁纸是一张 CDN 图片 | 不处理。场景窗口透明，用户的壁纸透过来 |

---

## 2. 开源项目调研与选型

### 2.1 调研方法

在 GitHub 上按 `desktop icon organizer`、`fences desktop`、`desktop organizer windows`、`dock launcher windows` 等关键词搜索并按 star 排序，再逐个读 README、依赖清单和关键源码。搜索结果里绝大多数是个位数 star 的个人项目，没有参考价值，下表只列有分量的。

### 2.2 候选项目（数据取自 GitHub API，2026-12-25）

| 项目 | Star | 许可证 | 技术栈 | 是什么 | 最近提交 |
| --- | --- | --- | --- | --- | --- |
| [eythaann/Seelen-UI](https://github.com/eythaann/Seelen-UI) | 19.2k | AGPL-3.0 | Rust + Tauri 2（锁 2.13.1，tao 用作者自己的 fork）+ Svelte / React | Windows 桌面环境替代：顶部工具栏、Dock、启动器、桌面小组件、平铺窗口管理 | 2026-12-23 |
| [DayuanJiang/PecoFence](https://github.com/DayuanJiang/PecoFence) | 2.0k | Apache-2.0 | Rust（Win32 + Direct2D + Composition），WebView2 只用于设置页和网页插件 | 开源 Fences 替代：玻璃围栏收纳桌面图标、自动归类规则、按虚拟桌面切换 | 2026-12-24（2026-09 新建） |
| [limbo666/DesktopFramesPlus](https://github.com/limbo666/DesktopFramesPlus) | 707 | MIT（README 标注） | C# / .NET 8 | 带标签页的桌面框架、实时文件夹、便签 | 2026-12-13 |
| [lively-community/lively](https://github.com/lively-community/lively) | 20.6k | GPL-3.0 | C# | 动态壁纸（网页壁纸默认用 WebView2） | 2026-12-02 |
| [rainmeter/rainmeter](https://github.com/rainmeter/rainmeter) | 6.3k | GPL-2.0 | C++ | 桌面小组件 | 2026-12-24 |

另外查了 MyDockFinder：仓库只有 issue 和文档，没有源码，商业发售，不能作为代码参考。

### 2.3 与设计稿的相似度

对照设计稿的 7 个特征逐一比较：

| 设计稿特征 | Seelen UI | PecoFence | DesktopFramesPlus |
| --- | --- | --- | --- |
| 壁纸之上的深色玻璃胶囊条（顶部图标栏） | ● 截图里的顶栏就是一排深色胶囊 | ○ 玻璃面板，但默认是浅色格子 | ○ |
| 桌面层大时钟 | ● 有桌面时钟小组件 | ◐ 时钟以插件形式提供 | ◐ |
| 启动器与分类面板 | ● 有启动器面板 | ◐ Peek 搜索加围栏分类 | ◐ 标签页 |
| 壁纸完整暴露、没有后台式界面 | ● | ● | ● |
| 接管桌面图标、自绘图标层 | ✕ 不管理桌面图标 | ● | ● |
| 玻璃质感（模糊、圆角、描边、阴影） | ● CSS 主题可调 | ● Liquid Glass | ◐ |
| UI 与设计稿同为 HTML/CSS | ● | ◐ 主体是原生绘制 | ✕ XAML |

**看样式，Seelen UI 最像**：它的截图是「壁纸 + 顶部深色胶囊条 + 桌面层大时钟」，和设计稿的构图是同一类；而且它用 CSS 做主题，说明「深墨玻璃配鎏金」这种定制视觉在这套技术栈里是自然的。它置顶的工具栏也让「图标栏常驻」有现成的参照。

**看品类，PecoFence 最像**：它是真正「接管桌面图标」的软件，设计稿下一阶段要做的「桌面分区盒子」就是它的围栏。

### 2.4 结论：怎么用这两个参考

| | Seelen UI（主参考） | PecoFence（工程副参考） |
| --- | --- | --- |
| 参考什么 | 整体样式与构图；常驻工具栏的窗口处理；Tauri 跑桌面层 Web UI 的可行性；CSS 主题组织方式；Svelte 小组件写法 | 桌面层窗口的定位算法；原生图标隐藏与还原；崩溃守护；桌面项枚举、图标提取、系统右键菜单的拆分方式 |
| 具体入口 | `src/background/platform/window/`、`libs/ui` | `crates/platform/src/desktop.rs`、`anchor.rs`、`shell_icons.rs`、`crates/watchdog` |
| 许可证约束 | **AGPL-3.0**：DeskZen 已确定开源，但除非采用 GPL 兼容的许可证，否则**只看思路，不复制代码** | Apache-2.0：可以借鉴代码，需保留版权与许可声明 |

### 2.5 两个参考项目在桌面层做法上的差别（影响选型）

| | Seelen UI / Lively 的做法 | PecoFence 的做法 |
| --- | --- | --- |
| 方式 | 把窗口 `SetParent` 到 Explorer 的 `WorkerW` 里 | 保持普通顶层窗口，用 `SetWindowPos` 把自己排在桌面宿主的正上方 |
| 输入 | 跨进程重挂后键盘焦点有已知问题；Lively 靠全局钩子转发鼠标 | 窗口属于本进程线程，鼠标、键盘、输入法都是正常路径 |
| WebView2 兼容 | 有问题：[WebView2Feedback#985](https://github.com/MicrosoftEdge/WebView2Feedback/issues/985) 报告换父窗口后控件不可见，另有键盘输入进不去的案例 | 不涉及（PecoFence 主界面是原生绘制） |
| Explorer 重建窗口时 | 挂在里面的窗口一起被销毁 | 不受影响，重新锚定即可 |
| 24H2 适配 | Seelen UI 和 Lively 都为此改过实现 | 源码里按「能力」区分新旧两代桌面层级，两种都处理 |

Seelen UI 源码里的两处注释把重挂的代价写得很直接（已核实）：

- `wallpaper_manager/windows.rs`：「在一个已经抬起的 WorkerW 上再发 spawn 消息，会让 Explorer 把它拆掉重建，**连挂在我们里面的 WebView 一起销毁**」，于是只能把小组件整个重新拉起。
- `wallpaper-manager/index.ts`：tao 不知道窗口被重挂过，改窗口样式时不带 `WS_CHILD`，窗口进入「有父窗口却没有子窗口样式」的不一致状态。

DeskZen 的图标层需要键盘（F2 重命名、Ctrl+A、中文输入法）和 WebView2，所以**采用 PecoFence 的方式**。我在 Seelen UI 源码里搜到的 WorkerW 重挂只出现在它的壁纸管理窗口（点击穿透、不需要键盘）。

---

## 3. 本机环境实测（已核实）

写方案前在这台开发机上做了一次只读探测，结果直接影响方案：

| 项目 | 实测结果 | 对方案的影响 |
| --- | --- | --- |
| 系统版本 | Windows 11 build 26300 | 属于 24H2 之后的「新桌面层级」 |
| `Progman` | 带 `WS_EX_NOREDIRECTIONBITMAP`，是 `GetShellWindow` 返回的窗口 | 与微软在 Lively issue 里说明的新结构一致；PecoFence 也用这个标志判断新旧 |
| `SHELLDLL_DefView` | 是 `Progman` 的子窗口，带 `WS_EX_LAYERED` | 同上 |
| `SysListView32`「FolderView」 | 仍然存在，是 `Progman` 的后代窗口 | 经典图标视图还在。`IFolderView2` 这条读取坐标的路线预计可用，需 M0 实测 |
| 子 `WorkerW` | 存在于 `Progman` 之下，带 `WS_EX_TRANSPARENT` | 这是壁纸层 |
| **Wallpaper Engine** | **正在运行**，其 `WPELiveWallpaper` 窗口挂在 `Progman` 下 | 场景窗口必须透明，不能挡住用户的动态壁纸 |
| **Coodesker 酷呆桌面** | 正在运行，桌面窗口被挂到 `Progman` 之下（跨进程重挂父窗口） | 这是本项目要替代的软件。开发调试 DeskZen 时要先退出，否则两者会争抢「隐藏桌面图标」的还原 |
| 「显示桌面图标」 | `HideIcons = 0`（显示） | — |
| WebView2 运行时 | 159.0.4402.78 | 无需额外安装 |
| 屏幕逻辑尺寸 | 1707 × 1067（推测为 2560 × 1600、150% 缩放） | 必须按 Per-Monitor V2 处理 DPI |

关于 24H2 的桌面层级变更：Lively 维护者在 [lively#2074](https://github.com/lively-community/lively/issues/2074) 里贴出了微软的说明——「`Progman` 改为带 `WS_EX_NOREDIRECTIONBITMAP`，DefView 变成 `WS_EX_LAYERED` 子窗口，抬起的桌面用一个子 `WorkerW` 画壁纸」。本机探测与这段说明完全吻合。

---

## 4. 技术栈选型

### 4.1 候选对比

| 方案 | 设计稿复用度 | 常驻资源 | 桌面层可行性 | 开发成本 | 结论 |
| --- | --- | --- | --- | --- | --- |
| **Tauri 2 + WebView2**（Rust + Web 前端） | 高：HTML/CSS/SVG 直接用 | 中：WebView2 进程估计 100 MB 量级 | 可行，Seelen UI 已验证 | 中：Rust 侧估计 3–6k 行 Win32/COM 互操作 | **采用** |
| Electron（Node + Web 前端） | 高 | 高：第三方测试空闲 150–300 MB | 可行 | 中：不需要 Rust，Win32 调用走 FFI | 已排除（决策 4 接受 Rust） |
| 纯原生 Rust（Win32 + Direct2D + Composition） | 低：全部重画 | 极低：PecoFence 宣称空闲 2–5 MB | 可行，PecoFence 已验证 | 高：布局、文字、动画、拖拽、输入法全部手写 | 暂不采用 |
| C# WPF（.NET 8） | 低：XAML 重画 | 中 | 可行，Lively 和 DesktopFramesPlus 已验证 | 中高 | 已排除 |
| WinUI 3 / Qt / Flutter | 低 | 中 | 可行 | 高 | 不采用 |

### 4.2 选 Tauri 2 的理由

1. **设计稿就是为 Web 技术写的。** 玻璃、圆角、鎏金描边、衬线标题、动效曲线，在设计稿里全是现成的 CSS。换任何一种原生 UI 框架，这些都要重做一遍，而且很难做到像素一致。
2. **有同构的成功先例。** Seelen UI（19.2k star）用同样的栈在 Windows 10/11 上跑了两年多，包含置顶工具栏、桌面小组件和壁纸层窗口。
3. **体量适中。** 安装包约 3–10 MB（第三方数据，Electron 约 85 MB）；Windows 11 自带 WebView2 运行时，Windows 10 需要引导安装。
4. **Windows 互操作有成熟的库。** 微软官方的 `windows` crate 覆盖 `IFolderView2`、`IShellLink`、`IShellItemImageFactory`、`IFileOperation` 这类 Shell 接口；Seelen UI 和 PecoFence 都基于微软的 windows-rs 系列。

### 4.3 什么时候应该重新考虑方案

上线后如果常驻内存或功耗不可接受，参考 PecoFence 把常驻表面（图标层）改成原生 Composition 绘制，面板仍然用 WebView2。PecoFence 正是这个混合结构。

### 4.4 前端框架

**Svelte 5 + TypeScript + Vite**（决策 3）：编译产物小、没有虚拟 DOM，适合常驻的动画界面；Seelen UI 的新代码也用 Svelte。设计稿的 CSS 可以整体搬过去，拖拽这类命令式逻辑用 Svelte 的 action 封装。

---

## 5. 总体架构

```
┌──────────────── 图标栏窗口（主显示器顶部居中，透明，常驻置顶） ────────────────┐
│   顶部图标栏 · 分类下拉面板 · 嵌套分类详情 · 设置弹层                          │
│                       前端：Svelte 5 + TypeScript（与场景窗口共用一套代码）     │
└───────────────────────────────────┬───────────────────────────────────────────┘
┌──────────────── 场景窗口（主显示器，全屏透明，Z 序锚定在桌面宿主上方） ────────┐
│   图标网格 · 选框与落点槽 · 左上时钟 · 右键菜单 · 动作条 · Toast · 氛围动效     │
│                       前端：Svelte 5 + TypeScript（由设计稿 HTML 演进）         │
└───────────────────────────────────┬───────────────────────────────────────────┘
                                    │ Tauri IPC（commands / events；图标位图走自定义协议）
┌───────────────────────────────────┴───────────────────────────────────────────┐
│                         Rust 核心（Tauri 后端）                                │
│   desktop   桌面层：新旧代际识别、宿主解析、Z 序锚定、原生图标隐藏与还原        │
│   dock      图标栏窗口：置顶、点击穿透、焦点策略                              │
│   shell     桌面项：枚举、.lnk 解析、图标提取与缓存、启动、文件操作、右键菜单  │
│   watch     变更同步：SHChangeNotifyRegister 为主，ReadDirectoryChangesW 兜底   │
│   classify  自动分类：规则引擎 + 用户覆盖                                      │
│   store     布局、分类、设置的持久化（JSON，原子写，自动备份）                  │
│   官方插件：autostart · single-instance · tray-icon · global-shortcut           │
└───────────────────────────────────┬──────────────────────────────┬─────────────┘
                                    │ Win32 / COM                    │ 标记文件 + 父进程句柄
              Explorer（Progman / DefView）          文件系统       deskzen-watchdog（崩溃时还原图标）
                用户桌面 + 公共桌面
```

### 5.1 窗口与进程

| 单元 | 说明 |
| --- | --- |
| 场景窗口 | 一个。无边框、透明、全屏、不出现在任务栏和 Alt+Tab、可激活（需要键盘和输入法）。承载图标网格、时钟、选框、右键菜单、动作条、Toast |
| 图标栏窗口 | 一个。无边框、透明、置顶、顶部居中，不出现在任务栏和 Alt+Tab。承载顶部图标栏；分类面板和设置弹层展开时，窗口矩形随之扩大把它们包进来 |
| 托盘图标 | 退出、暂停 DeskZen、设置入口。关闭窗口等于退出并还原图标 |
| `deskzen-watchdog.exe` | 独立小进程，等待主进程退出；主进程崩溃时负责把原生图标显示回来 |
| 系统右键菜单宿主 | 第三方资源管理器扩展可能崩溃，放在独立进程或独立线程里调用（M3 再定） |

**为什么是两个窗口**：图标层要像桌面一样待在应用窗口之下，图标栏要常驻在所有窗口之上，这两件事在同一个窗口里做不到。

---

## 6. 关键技术方案

### 6.1 桌面层定位：Z 序锚定（场景窗口）

**方案**：场景窗口是普通顶层窗口，通过 `SetWindowPos(hwnd, hWndInsertAfter = 桌面宿主, …)` 让自己始终紧贴在宿主上方。

**要处理的情形**（全部来自 PecoFence `desktop.rs` / `anchor.rs` 的实现，已核实其存在）：

| 情形 | 处理 |
| --- | --- |
| 新旧两代桌面层级 | 按能力判断：`GetShellWindow()` 带 `WS_EX_NOREDIRECTIONBITMAP` 为新的一代（DefView 常驻 `Progman` 下），否则按旧结构（DefView 在顶层 `WorkerW` 里）查找 |
| **Win+D 显示桌面** | Explorer 会把桌面宿主抬到所有普通窗口之上，普通窗口排不到它上面（PecoFence `anchor.rs` 注释原话：「raises the desktop over the fences without telling anyone」）。所以必须检测到「显示桌面」后把场景窗口**临时放进置顶带**（排在任务栏之下），显示桌面结束时再离开置顶带并重新锚定。Rainmeter 在 24H2 上的小组件正是被这一变化盖住的（[rainmeter#377](https://github.com/rainmeter/rainmeter/issues/377)） |
| Explorer 重启 | 监听 `TaskbarCreated` 广播消息，重新解析宿主并锚定 |
| 宿主位置变化没有事件 | 用 `WinEventHook` 加低频定时器（约 250 ms）检查前台窗口和 Z 序 |
| 提权窗口 | UIPI 不允许把自己排到管理员权限窗口下面，捕获 `ERROR_ACCESS_DENIED` 后改为「先置底、再把自己排到该窗口上方」 |
| 自己意外进入置顶带 | 锚定时如果发现带 `WS_EX_TOPMOST`，用 `HWND_NOTOPMOST` 离开 |
| 锁屏解锁、显示器变化、DPI 变化 | 对应系统事件后重新锚定并重算布局 |

**代价**：这一套逻辑没有事件通知，靠 `WinEventHook` 加轮询发现 Z 序被改动，是整个方案里最琐碎的部分。PecoFence 的 `anchor.rs` 超过 1400 行，其中相当一部分在处理显示桌面和前台切换，并且只能在真实桌面环境上测试（CI 里跑不了）。DeskZen 要按同样的重视程度对待。

**待验证**：Win+D 之后的实际表现需要在本机（26300）和一台 23H2 或更早的系统上实测。

### 6.2 原生桌面图标的接管与还原

这是整个产品**风险最高**的一点：隐藏了用户的桌面图标，就必须保证任何情况下都能还回来。

| 环节 | 方案 |
| --- | --- |
| 隐藏 | 向 Explorer 发送它自己菜单「查看 → 显示桌面图标」用的同一条命令 `WM_COMMAND 0x7402`；用 `SHGetSetSettings(SSF_HIDEICONS)` 读取当前状态（PecoFence `shell_icons.rs` 的做法） |
| 备份 | 接管前通过 `IFolderView2` 读取每个原生图标的坐标并保存，卸载时可以按原样还原 |
| 正常退出 | 恢复到接管前的状态。**注意**：如果用户接管前本来就是隐藏的，退出后要保持隐藏 |
| 崩溃 | 启动时写标记文件并拉起 watchdog；主进程异常退出后 watchdog 重新拉起主进程接管，拉不起来就自己发显示命令 |
| 注销、关机 | 处理 `WM_ENDSESSION`，在系统给出的短时间内直接还原 |
| 恢复入口 | 设置页提供「修复 Windows 桌面图标」按钮 |

另一种隐藏方式是改注册表 `HideIcons` 再广播 `SHCNE_ASSOCCHANGED`，效果持久但会让整个 Shell 刷新一次，不采用。

**待验证**：`IFolderView2` 这条路线（`IShellWindows::FindWindowSW(SWC_DESKTOP)` → `QueryActiveShellView`）在 24H2 之后没有查到失效报告，但需要在 M0 实测。

### 6.3 常驻图标栏窗口

**方案**：图标栏是一个独立的小窗口，置顶（`WS_EX_TOPMOST`）、透明、位于主显示器顶部居中。分类面板和设置弹层展开时，窗口矩形随之扩大。

| 议题 | 方案 |
| --- | --- |
| 点击穿透 | 窗口矩形里形状以外的透明区域，必须让鼠标事件穿到下面的应用。做法是按指针位置切换 Tauri 的「忽略鼠标事件」开关：在形状内接收，形状外忽略。备选是用窗口区域（`SetWindowRgn`）精确裁剪，但会裁掉胶囊外侧的柔和投影 |
| 焦点 | 胶囊设为不激活（`WS_EX_NOACTIVATE`），点常用应用时不会从当前应用抢走键盘焦点。面板打开后要响应 Esc，这时再让窗口接受焦点，关闭时把焦点还给原来的窗口 |
| Win+D | 置顶窗口不受「显示桌面」影响（任务栏同理），预期图标栏保持可见 |
| 压住应用窗口 | 图标栏位于顶部居中约 340 × 52，会盖住最大化窗口顶部中间的一条（例如浏览器的标签栏）。按决策 2 接受这一点，后续可以加自动隐藏选项 |
| 全屏应用 | 置顶窗口会出现在全屏游戏之上。M4 评估「前台是全屏窗口时自动隐藏」 |
| 多显示器 | v1 只在主显示器显示（决策 6） |

**待验证**：切换点击穿透在 Windows 10 上有渲染竞争的报告（tauri#15947），M0 要确认 Windows 11 上的稳定性；「不激活 + 面板打开时接受焦点」的切换是否顺畅，同样在 M0 验证。

### 6.4 玻璃质感

**约束**：DeskZen 不读取壁纸（决策 7），图标栏又压在任意应用窗口之上，所以设计稿里「模糊背后内容」的毛玻璃既不能靠壁纸推算，也不能靠 CSS。`backdrop-filter` 只能模糊页面自己画的内容，窗口以外的内容模糊不到（[WebView2Feedback#4945](https://github.com/MicrosoftEdge/WebView2Feedback/issues/4945) 仍在 open 状态）。

**方案分两层**：

| 层 | 做法 | 状态 |
| --- | --- | --- |
| 基础层：所有玻璃表面 | 深色半透明底、1px 暖色描边、顶部高光、投影，沿用设计稿的令牌。图标栏和它的面板因为在应用窗口之上，底色不透明度调高到约 0.85 保证可读。设计稿里窗口内部的模糊（例如分类面板压暗并模糊自己的卡片网格）照常生效 | v1 采用，没有技术风险 |
| 增强层：图标栏胶囊的真实模糊 | 用系统提供的窗口背景模糊（Tauri 的 `set_effects`）。它在 Windows 上依赖未公开的系统接口，模糊覆盖整个窗口矩形，胶囊的圆角需要额外裁剪，官方文档提示拖动和缩放时性能不佳 | M0 验证，可行才启用 |

**设计上的取舍**：基础层没有模糊，玻璃感来自深色半透明、描边和高光；在应用窗口之上看到的是压暗后的应用内容。如果增强层验证不过，这是与设计稿唯一的视觉差异。

### 6.5 桌面项模型与图标

| 主题 | 方案 |
| --- | --- |
| 枚举 | 通过 Shell 命名空间枚举桌面根目录，而不是只扫 `%USERPROFILE%\Desktop`。原因是桌面视图是「用户桌面 + 公共桌面」的合并，还包含回收站、此电脑等虚拟项 |
| 解析快捷方式 | `IShellLinkW` + `IPersistFile`。`GetPath` 可能为空（MSI 广告快捷方式、UWP 应用链接），这时改用 `GetIDList` 解析出真正的目标 |
| 图标提取 | `IShellItemImageFactory::GetImage` 按 DPI 取 48–96 px 的位图，Rust 侧编码成 PNG，通过自定义协议（如 `deskzen://icon/<id>`）给前端；内存缓存，后台按可见顺序预取 |
| 快捷方式小箭头 | 设计稿里没有。是否显示作为可选项，M0 确认提取接口的默认行为 |
| 启动 | `ShellExecuteEx`，带 `SEE_MASK_INVOKEIDLIST` 并传 PIDL。这样「以管理员身份运行」的快捷方式、UWP 应用、文件夹和文件关联的行为都与资源管理器一致 |
| 改名、删除、移动、新建 | `IFileOperation`；删除进回收站 |
| 外部变化同步 | `SHChangeNotifyRegister` 监听桌面 PIDL（能覆盖虚拟项），`ReadDirectoryChangesW` 监听两个桌面目录兜底；变化转成事件推给前端 |

### 6.6 右键菜单

设计稿的右键菜单是自定义的精简菜单。真实用户依赖资源管理器右键菜单里的第三方扩展（压缩、Git、属性等），所以：

- v1：保留设计稿的自定义菜单，增加一项「更多选项」，弹出真实的系统右键菜单。
- 后续：评估把常用系统项合并进自定义菜单。

系统菜单的调用放在独立的进程或线程，避免第三方扩展崩溃时带走 DeskZen（PecoFence 用独立的 `shellhost.exe`）。

### 6.7 自动分类

分类为沟通与助手、开发与设计、游戏、影音与娱乐、文件与资料、系统工具加「其他」。真实分类用**本地规则引擎**（`category-rules.json`，随内置规则版本升级），按优先级依次匹配：

1. **用户覆盖**：用户在面板里手动改过归属的，永远优先。
2. **虚拟项**：回收站、此电脑、网络等 → 系统工具。
3. **文件夹** → 文件与资料。
4. **快捷方式**：解析目标后，按「产品名 / 文件描述 / 可执行文件名」匹配内置的应用特征表（如微信 → 沟通与助手，VS Code → 开发与设计，Steam / WeGame / 游戏 → 游戏），再用关键词规则兜底；指向文档的快捷方式 → 文件与资料。
5. **普通文件**：任何带后缀的文件（含 `.html`、`.mp4`、`.exe`）一律 → 文件与资料，不按开发/影音/系统细分。
6. 都不命中 → 其他。

分类卡片的预览槽位绑定真实 Shell 项 id：删除文件或卸载软件后对应槽位留空、不补位，溢出部分用 `+N` 标记，分类数量同步变化。

用户在分类面板里把图标拖到另一个分类，就生成一条用户覆盖。规则以数据文件形式存放，可以扩充。

设计稿明确写了「不是 AI 语义分类」，v1 不引入模型，保证离线、即时、可解释。

### 6.8 布局与持久化

- DeskZen 接管后，图标位置由 DeskZen 的布局文件管理，与 Explorer 的坐标无关。
- 布局文件记录：每个桌面项所在的格子、分类覆盖、图标栏固定的 5 个应用、各项设置。
- JSON 格式、原子写、每日自动备份；配置放在 `%APPDATA%\DeskZen\`，并支持便携模式。
- 网格从设计稿的「2 列 × 8 行」扩展为按需增加列数，桌面项再多也能排下；网格下边界取任务栏工作区，避免图标被任务栏挡住。

### 6.9 前端实现要点

- 设计稿的结构拆到两个窗口：图标栏窗口拿走 `.dock-cluster`（图标栏、分类面板、设置弹层）；场景窗口保留时钟、`.desktop`（图标层、落点槽、选框）、动作条、Toast、右键菜单。
- 场景窗口不画壁纸，保持透明。
- 两个窗口共用一套前端代码，通过 Tauri 事件同步状态（场景里改名后分类面板要刷新；面板里点图标，场景里定位并选中）。
- 图标由手绘 SVG 换成系统图标位图；界面控件图标继续用设计稿的 SVG 雪碧图。
- 字体 Manrope、Noto Serif SC、Noto Sans SC 打包进应用，离线可用，不走 CDN。
- 动画只用 `transform` 和 `opacity`；场景窗口被其他应用完全遮挡时暂停其中的动画，露出时恢复。
- 单击桌面会让场景窗口成为前台窗口，这是预期行为（Explorer 桌面也如此）。需要拦截两个窗口的 `Alt+F4` 和关闭请求，改为「退出并还原图标」。

### 6.10 安装、自启与更新

- 打包：Tauri 的 NSIS 或 MSI；Windows 10 上引导安装 WebView2 运行时。
- 开机自启：`tauri-plugin-autostart`。
- 单实例：`tauri-plugin-single-instance`。
- 代码签名：Seelen UI 和 PecoFence 都通过 SignPath 获得免费签名，否则用户会遇到 SmartScreen 警告。

---

## 7. 设计稿到真实产品的映射

| 设计稿元素 | 真实产品 | 阶段 |
| --- | --- | --- |
| 图标网格、选择、框选、拖拽交换 | 同设计稿，数据换成真实桌面项 | M1 |
| 顶部图标栏（常驻置顶） | 同设计稿；中间 5 个常用应用固定的是桌面上的快捷方式 | M1 |
| 双击打开 | `ShellExecuteEx` | M1 |
| F2 / 右键重命名 | `IFileOperation::RenameItem` | M2 |
| 外部增删改同步 | 变更监听 | M2 |
| 分类面板与嵌套详情 | 规则引擎聚合 | M3 |
| 设置弹层两个开关 | 持久化设置 | M1 |
| 一键整理、按类型分组 | 重排布局文件并写入 | M1 |
| 右键「刷新桌面」 | 重新枚举并清空图标缓存 | M1 |
| 收纳到「项目资料」 | 桌面分区盒子 | 下一阶段（设计稿已说明） |
| 桌面氛围动效 | 叠加在透明场景窗口上的花瓣、光尘动画，不涉及壁纸 | M4 |
| 系统右键菜单 | 「更多选项」入口 | M3 |
| 多显示器 | 副显示器 | M4 之后 |

---

## 8. 里程碑

| 阶段 | 内容 | 通过标准 |
| --- | --- | --- |
| **M0 技术验证**（不写功能） | ① 全屏透明 WebView2 窗口在本机稳定显示，无黑块、无闪烁；② Z 序锚定：开应用、Win+D、重启 Explorer、锁屏解锁后图标层位置正确；③ 隐藏与还原原生图标，包括强杀进程后 watchdog 还原；④ 枚举桌面项、提取图标、双击启动；⑤ 图标栏窗口：常驻置顶、形状外点击穿透、不抢焦点，在最大化的应用窗口之上正常显示；⑥ 图标栏胶囊的系统模糊：可行性、圆角、性能 | 前五项在本机（26300）全部通过，②③ 在一台 23H2 或更早的系统上通过；⑥ 通过则启用，不通过则采用基础层 |
| M1 最小可用 | 真实图标网格、选择、拖拽、布局持久化、启动、常驻图标栏、设置持久化、托盘、开机自启 | 可以作为日常桌面连续使用一周 |
| M2 文件操作与同步 | 重命名（中文输入法）、删除、新建、外部变化同步 | — |
| M3 分类与菜单 | 自动分类、分类面板、系统右键菜单入口 | — |
| M4 打磨与分发 | 安装包、签名、氛围动效、多显示器、全屏应用避让、性能与功耗、异常恢复 | — |
| M5 扩展 | 桌面分区盒子、图标栏自动隐藏 | 视需求 |

**M0 的意义**：六项验证覆盖了本方案全部的高风险点。前五项任何一项不过，都要回到第 4 节重新选型，而不是带着问题往下做。

---

## 9. 风险清单

| 风险 | 影响 | 应对 |
| --- | --- | --- |
| 崩溃后用户桌面图标不回来 | 高：用户会认为软件弄坏了电脑 | watchdog + 标记文件 + 设置页修复按钮 + 卸载时强制还原 |
| 24H2 之后桌面层级继续变化 | 高 | 按能力而不是按版本号判断；M0 在多版本系统上验证；跟随 Lively、PecoFence、Rainmeter 的 issue |
| 图标栏的焦点与点击穿透处理不当（点不中、抢焦点、穿透失效） | 中：日常使用中每分钟都会碰到 | M0 第 ⑤ 项验证；备选方案是窗口区域裁剪 |
| 透明窗口在 Windows 10 上黑块 | 中 | Windows 11 为主要目标，Windows 10 尽力支持 |
| 图标栏没有真实模糊 | 中：玻璃质感与设计稿有差异 | 先用基础层；增强层验证通过再启用 |
| 系统模糊依赖未公开接口 | 中：可能随系统更新失效 | 作为可选增强，失效时自动退回基础层 |
| 常驻图标栏盖住应用窗口顶部 | 低：已按决策 2 接受 | 后续提供自动隐藏选项 |
| 用户同时开着 Coodesker、Fences 等同类软件 | 中：争抢图标显示状态 | 启动时检测并提示 |
| 两个 WebView2 窗口的常驻内存和动画功耗 | 中 | 被遮挡时停动画；必要时按 4.3 迁移到混合结构 |
| 第三方右键菜单扩展崩溃 | 低 | 独立进程调用 |

---

## 10. 已确认的决策（2026-12-25）

| # | 决策 | 结论 | 带来的变化 |
| --- | --- | --- | --- |
| 1 | 目标系统 | Windows 11 为主，Windows 10 尽力支持 | 不变 |
| 2 | 顶部图标栏 | **从 v1 起常驻置顶**。本项目用来替代 Coodesker，不存在遮挡问题 | 窗口从 1 个变 2 个；玻璃方案改为「深色半透明为主，系统模糊待验证」；M0 增加第 ⑤⑥ 两项 |
| 3 | 前端框架 | Svelte 5 + TypeScript | 不变 |
| 4 | Rust | 接受 | 不变 |
| 5 | 许可证 | 开源，具体许可证待定 | 可以借鉴 PecoFence 的代码；Seelen UI 的代码仍只看思路，除非采用 GPL 兼容的许可证 |
| 6 | 多显示器 | v1 只做主显示器 | 不变 |
| 7 | 壁纸 | **完全不做壁纸，只做图标管理** | 删除 DeskZen 壁纸模式和壁纸快照；DeskZen 不读取、不绘制、不切换壁纸；场景窗口透明 |

**两处留待你一句话确认，不影响开工**：

- DeskZen 自身用哪种开源许可证（MIT、Apache-2.0、GPL 等）。
- 设计稿里的「桌面氛围动效」（花瓣、光尘）是叠加动画而不是壁纸功能，目前按设计稿保留在 M4。如果你认为它也属于壁纸类，可以直接删掉。

---

## 11. 参考资料

**参考项目**

- Seelen UI：https://github.com/eythaann/Seelen-UI
- PecoFence：https://github.com/DayuanJiang/PecoFence（重点文件：`crates/platform/src/desktop.rs`、`crates/app/src/anchor.rs`、`crates/platform/src/shell_icons.rs`、`crates/watchdog/src/main.rs`）
- DesktopFramesPlus：https://github.com/limbo666/DesktopFramesPlus
- Lively Wallpaper：https://github.com/lively-community/lively
- Rainmeter：https://github.com/rainmeter/rainmeter

**Windows 桌面层级与兼容性**

- Lively#2074（24H2 桌面层级变更，含微软说明）：https://github.com/lively-community/lively/issues/2074
- Rainmeter#377（24H2 上 Win+D 隐藏桌面小组件）：https://github.com/rainmeter/rainmeter/issues/377
- `SetParent` 跨进程注意事项：https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setparent
- `IShellWindows::FindWindowSw`：https://learn.microsoft.com/en-us/windows/win32/api/exdisp/nf-exdisp-ishellwindows-findwindowsw
- `IFolderView2::SetCurrentFolderFlags`（自定义坐标需要 `FVO_CUSTOMPOSITION`）：https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ifolderview2-setcurrentfolderflags
- `IShellItemImageFactory::GetImage`：https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ishellitemimagefactory-getimage
- `IShellLink::GetPath` 为空的情况：https://devblogs.microsoft.com/oldnewthing/20251219-00/?p=111885
- `SHELLEXECUTEINFO` 与 `SEE_MASK_INVOKEIDLIST`：https://learn.microsoft.com/en-us/windows/win32/api/shellapi/ns-shellapi-shellexecuteinfoa

**Tauri、WebView2、Electron**

- tauri#14764 透明窗口闪标题栏底色：https://github.com/tauri-apps/tauri/issues/14764
- tauri#15947 Windows 10 透明窗口黑块：https://github.com/tauri-apps/tauri/issues/15947
- tauri#14859 无边框无阴影时出现标题栏：https://github.com/tauri-apps/tauri/issues/14859
- WebView2Feedback#4945 透明背景下 CSS 渲染差异：https://github.com/MicrosoftEdge/WebView2Feedback/issues/4945
- WebView2Feedback#985 更换父窗口后控件不可见：https://github.com/MicrosoftEdge/WebView2Feedback/issues/985
- Electron 透明窗口限制：https://www.electronjs.org/docs/latest/tutorial/window-customization
- microsoft/windows-rs：https://github.com/microsoft/windows-rs
