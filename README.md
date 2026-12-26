# DeskZen

> 让桌面只留下清爽的留白：把图标收进顶部胶囊，把真实文件操作留给 Windows。

DeskZen 是一款面向 Windows 的桌面图标管理软件，基于 **Tauri 2 + Svelte 5 + Rust** 构建。它接管 Explorer 的桌面图标层，用自绘网格替换默认图标排布，并把全部图标收纳进顶部常驻的玻璃胶囊与分类抽屉；所有启动、重命名、删除、拖拽、右键菜单仍然作用于真实的 Windows Shell 项目，而不是网页里的假图标。

桌面默认只保留「此电脑 / 回收站」等系统项；通过 Windows 原生「新建」或粘贴产生的真实桌面文件会即时出现，并拥有完整的原生菜单与拖拽行为。

---

## 界面预览

> 以下截图均由内置 **安全演示模式**（`DESKZEN_DEMO=1`）生成：使用虚构项目名与程序生成的抽象图标，不展示任何真实软件、文件或个人信息。

| 桌面概览 | 顶部图标栏展开 |
| --- | --- |
| ![桌面概览](docs/screenshots/01-desktop.png) | ![顶部图标栏展开](docs/screenshots/02-dock-expanded.png) |

| 自动分类抽屉 | 分类详情 |
| --- | --- |
| ![自动分类抽屉](docs/screenshots/03-categories.png) | ![分类详情](docs/screenshots/04-category-detail.png) |

---

## 核心特性

### 桌面层
- **真实 Shell 映射**：枚举 Desktop 命名空间，用绝对 PIDL 映射每个快捷方式、文件、目录与虚拟项；图标由系统提取并缓存。
- **原生操作不打折**：双击通过 `ShellExecuteExW(SEE_MASK_INVOKEIDLIST)` 启动，右键弹出由 `IContextMenu` 构建的真实 Windows 项菜单（含第三方 Shell 扩展），拖拽走 `DoDragDrop` / `CF_HDROP` OLE 原生拖放。
- **桌面基线策略**：原有图标收入 Dock，桌面只留系统项；基线之后新建或粘贴的真实项立即显示，并参与原生菜单、拖拽与重命名。
- **壁纸友好**：场景窗口使用 `WS_EX_NOACTIVATE` 加 1×1 键盘代理，不抢占前台、不让动态壁纸暂停。
- **崩溃恢复**：`deskzen-watchdog` 在异常退出后还原 Explorer 原生图标，避免桌面变空。

### 顶部 Dock 与分类
- **常驻胶囊**：顶部居中 5 个固定项，鼠标移入平滑展开，支持图标放大效果与设置弹层。
- **7 类离线自动分类**：沟通与助手、开发与设计、游戏、影音与娱乐、文件与资料、系统工具、其他。本地规则引擎按「用户覆盖 → 虚拟项 → 文件夹 → 快捷方式目标特征 → 普通文件」优先级判定，无需联网或模型；规则文件 `%APPDATA%\DeskZen\category-rules.json` 支持手工扩展并随内置版本自动升级。
- **响应式分类预览**：分类卡片上的图标槽位绑定真实 Shell 项 ID；删除文件或卸载软件后对应槽位留空、不补位，数量徽标与 `+N` 溢出角标实时同步。
- **合理的窗口层级**：使用 DeskZen 时 Dock 升到非焦点普通窗口之上；仅当指针离开 Dock 且确实点击/激活了其他应用时才降层，不会因右键菜单或连续操作擅自收起面板。

---

## 技术栈与结构

| 层 | 技术 |
| --- | --- |
| 前端 | Svelte 5 + TypeScript + Vite |
| 应用层 | Tauri 2（两个透明 WebView 窗口：Scene 与 Dock） |
| 系统层 | Rust + `windows` crate 0.62（Win32 / Shell / COM / OLE） |

```text
src/                  Svelte 前端：桌面网格、顶部 Dock、分类抽屉
src-tauri/src/        Tauri 命令层：状态、分类、文件操作、窗口层级与命中线程
crates/dz-shell/      Win32 与 Shell 封装：枚举、图标、原生菜单、OLE 拖拽、键位代理
crates/deskzen-watchdog/  原生图标异常退出恢复守护
crates/dz-tool/       Shell 诊断命令行工具
doc/                  技术方案与打包说明
UI/                   设计稿与视觉资源
docs/screenshots/     演示模式生成的 README 截图
```

两个窗口都不做跨进程 `SetParent`：Scene 窗口锚定在 Explorer 桌面宿主之上，Dock 窗口常驻顶部并按交互态调整 Z 序。所有桌面文件操作都在 Rust 侧完成，前端只负责呈现与交互。

---

## 构建与运行

### 环境要求
- Windows 10 / 11（x64），WebView2 Runtime
- Rust 1.85+（MSVC toolchain）
- Node.js + pnpm / npm

### 开发运行
```bash
npm install
npm run build
cargo build --workspace
DESKZEN_WEBVIEW_NO_SANDBOX=1 ./target/debug/deskzen.exe
```

### 打包安装程序
先生成 watchdog sidecar，再执行 Tauri 打包：
```bash
cargo build --release -p deskzen-watchdog
cp target/release/deskzen-watchdog.exe src-tauri/binaries/deskzen-watchdog-x86_64-pc-windows-msvc.exe
npm run tauri build
```
产物位于 `target/release/bundle/nsis/`。更多签名与分发细节见 [doc/deskzen-packaging.md](doc/deskzen-packaging.md)。

### 安全演示模式
```bash
DESKZEN_DEMO=1 ./target/debug/deskzen.exe
```
该模式使用内存中的虚构项目与程序生成的抽象图标，不枚举真实桌面、不读写 `layout.json`、不接管 Explorer 图标、不写入 watchdog 标记，适合录制演示或截取文档配图。

---

## Git 工作流与版本发布

- 主分支：`main`，所有发布标签采用语义化版本 `v<major>.<minor>.<patch>`（与 `Cargo.toml` / `package.json` 版本一致）。
- 发布方式：在 `main` 上打轻量或附注标签并推送，随后在 GitHub / Gitee 创建对应发行版并附上构建产物：
  ```bash
  git tag -a v0.1.0 -m "DeskZen v0.1.0"
  git push origin main --tags
  ```
- 运行数据（`%APPDATA%\DeskZen`）、构建目录、依赖目录与本地日志均已写入 [.gitignore](.gitignore)，不会进入版本库。

---

## 仓库

- GitHub：https://github.com/yanyusln/deskzen
- Gitee：https://gitee.com/years_of_misty_rain/deskzen

技术方案详见 [doc/deskzen-technical-design.md](doc/deskzen-technical-design.md)。
