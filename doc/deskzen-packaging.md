# DeskZen 打包与分发

## 当前状态

`src-tauri/tauri.conf.json` 已配置 NSIS 单用户安装包（`currentUser`，简中/英文可选），
并把 `deskzen-watchdog` 作为 `externalBin` sidecar 一起打包。Windows 11 自带 WebView2；
Windows 10 由 `downloadBootstrapper` 引导安装运行时。

打包前需要准备的二进制：

```
src-tauri/binaries/deskzen-watchdog-x86_64-pc-windows-msvc.exe
```

Tauri 的 `externalBin` 约定按 target triple 查找文件，所以文件名必须带
`-x86_64-pc-windows-msvc` 后缀。更新 watchdog 后要重新拷贝：

```bash
cargo build --release -p deskzen-watchdog
cp target/release/deskzen-watchdog.exe src-tauri/binaries/deskzen-watchdog-x86_64-pc-windows-msvc.exe
```

## 构建安装包

本机通过 `@tauri-apps/cli` 2.13.1 直接构建（不需要全局 `cargo-tauri`）：

```bash
npm run tauri build
```

产物在 `target/release/bundle/nsis/DeskZen_0.1.0_x64-setup.exe`（约 1.65 MiB，
未签名）。release profile 已启用
`lto = "thin"`、`strip = true`、`panic = "abort"`，体量符合方案里的 3–10 MB 目标
（WebView2 运行时由系统提供，不随包分发）。

## 签名

未签名的安装包在用户机器上会触发 SmartScreen 警告。方案参考 Seelen UI / PecoFence
通过 [SignPath](https://signpath.org/) 为开源项目申请免费证书。拿到证书后，在
`bundle > windows` 里补：

```json
"certificateThumbprint": "<证书 SHA1>",
"digestAlgorithm": "sha256",
"timestampUrl": "http://timestamp.digicert.com"
```

`signtool.exe` 来自 Windows SDK（本机已装）。若使用自定义签名命令，配置 `signCommand`，
其中 `%1` 是待签名二进制路径的占位符。

> 没有证书时也可以先出未签名包供内部测试，但不要对外分发。

## 卸载时还原原生图标

已通过 NSIS `installerHooks`（`src-tauri/windows/hooks.nsh`）闭环：
`NSIS_HOOK_PREUNINSTALL` 在删除二进制之前以无 PID 参数调用随包安装的
`deskzen-watchdog.exe`。watchdog 读 `%APPDATA%\DeskZen\watchdog.flag`，
只有标记存在且记录的进程已退出时才执行 `set_hidden(false)` 并带重试；
正常退出或从未接管的机器上是无操作。这样即使 DeskZen 被强杀后直接卸载，
桌面图标也会被强制还原，不再依赖用户手动点托盘 / 设置页的「修复桌面图标」。

## 多显示器与全屏应用

- 多显示器：按已确认决策 6，v1 只在主显示器显示，M4 未改动。
- 全屏应用：`src-tauri/src/power.rs` 每秒检测前台窗口是否覆盖整块显示器，命中时隐藏
  顶部图标栏并暂停所有 CSS 动画；`anchor.rs` 在全屏期间不做 z 序搬运，避免与避让冲突。
