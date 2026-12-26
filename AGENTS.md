# DeskZen · Agent 规则

DeskZen 是 Windows 桌面图标管理软件，目标是替代 Coodesker。

本文件只写规则，不写技术细节。技术方案和已确认的决策都在 [`doc/deskzen-technical-design.md`](doc/deskzen-technical-design.md)。

## 规则 1：本文件最多 200 行

- 本文件上限 200 行。
- 放不下的内容分到 `doc/` 下的独立文档，这里只留链接。
- 技术细节一律写到 `doc/`，即使本文件还没到 200 行。

## 规则 2：有进展就写对话记忆

- 工作过程中，每有进展，就写一条超级精简摘要，追加到「AI 对话记忆」文档，不要等到对话结束才写。完成一件事、定下一个结论，都算进展。
- 每次对话结束前，再写一条收尾摘要。
- 这个文档是项目 `memory/` 目录下的 `ai-conversation-memory.md`。
- 每条只写三样：日期和时间、做了什么、定了什么。一两句话，不写过程。
- 只追加，不改写旧条目。

## 规则 3：只做图标管理

- 本项目只做桌面图标管理。
- 完全不做壁纸：不读取、不绘制、不切换壁纸。

## 相关文档

| 文档 | 内容 |
| --- | --- |
| [`doc/deskzen-technical-design.md`](doc/deskzen-technical-design.md) | 技术方案、已确认的决策、里程碑、风险 |
| [`doc/deskzen-packaging.md`](doc/deskzen-packaging.md) | 安装包、sidecar、代码签名与卸载还原说明 |
| [`memory/ai-conversation-memory.md`](memory/ai-conversation-memory.md) | 工作过程中每有进展、以及每次对话收尾时写下的超级精简摘要 |
