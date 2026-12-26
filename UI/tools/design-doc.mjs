#!/usr/bin/env node
/**
 * DeskZen · design document binding tool (v2 · 模拟桌面)
 *
 * The HTML file is the single source of truth. This script reads the embedded
 * #design-spec JSON from the HTML, renders the bound Markdown document, and
 * writes the HTML file's SHA-256 into the Markdown frontmatter.
 *
 * Usage:
 *   node tools/design-doc.mjs sync    Generate / overwrite the bound Markdown
 *   node tools/design-doc.mjs check   Verify that Markdown matches the current HTML
 */
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, '..');
const HTML_FILE = path.join(ROOT, 'deskzen-ui-v2.html');
const HTML_NAME = 'deskzen-ui-v2.html';
const MD_NAME = 'deskzen-ui-v2.md';
const MD_FILE = path.join(ROOT, MD_NAME);
const SPEC_PATTERN = /<script\s+type="application\/json"\s+id="design-spec"\s*>([\s\S]*?)<\/script>/;
const ESCAPABLE = /[\\`*_{}\[\]()#+\-.!|>]/g;

function sha256(text) {
  return crypto.createHash('sha256').update(text, 'utf8').digest('hex');
}

function loadSource() {
  if (!fs.existsSync(HTML_FILE)) {
    throw new Error(`找不到源文件：${HTML_FILE}`);
  }
  const html = fs.readFileSync(HTML_FILE, 'utf8');
  const match = html.match(SPEC_PATTERN);
  if (!match) {
    throw new Error(`在 ${HTML_NAME} 中找不到 <script type="application/json" id="design-spec"> 区块。`);
  }
  let spec;
  try {
    spec = JSON.parse(match[1]);
  } catch (error) {
    throw new Error(`#design-spec JSON 解析失败：${error.message}`);
  }
  validateSpec(spec);
  return { html, spec, hash: sha256(html) };
}

function validateSpec(spec) {
  const requiredTop = ['meta', 'overview', 'scenes', 'screens', 'designSystem', 'componentInventory', 'motion', 'feedbackRules', 'boundaries', 'binding', 'acceptance'];
  for (const key of requiredTop) {
    if (spec[key] === undefined) throw new Error(`#design-spec 缺少字段：${key}`);
  }
  for (const key of ['product', 'title', 'version', 'edition', 'tagline', 'html', 'md', 'docType']) {
    if (!spec.meta || !spec.meta[key]) throw new Error(`#design-spec.meta 缺少字段：${key}`);
  }
  if (spec.meta.html !== HTML_NAME || spec.meta.md !== MD_NAME) {
    throw new Error(`meta.html / meta.md 必须分别为 ${HTML_NAME} / ${MD_NAME}`);
  }
  if (!Array.isArray(spec.acceptance) || spec.acceptance.length === 0) throw new Error('acceptance 不能为空');
}

/** Escape plain text so generated Markdown stays literal. */
function inline(text) {
  return String(text).replace(ESCAPABLE, '\\$&').replace(/\r?\n/g, ' ');
}

function bulletList(items, indent = '') {
  return items.map(item => `${indent}- ${inline(item)}`).join('\n');
}

function numberedList(items) {
  return items.map((item, i) => `${i + 1}. ${inline(item)}`).join('\n');
}

function renderMarkdown(spec, hash) {
  const { meta, overview, scenes, screens, designSystem, componentInventory, motion, feedbackRules, boundaries, binding, acceptance } = spec;
  const lines = [];

  lines.push('---');
  lines.push(`title: "${meta.title.replace(/"/g, '\\"')}"`);
  lines.push(`product: "${meta.product}"`);
  lines.push(`version: "${meta.version}"`);
  lines.push(`edition: "${meta.edition}"`);
  lines.push(`source: "./${meta.html}"`);
  lines.push(`source_sha256: "${hash}"`);
  lines.push('binding: "generated-from-html"');
  lines.push('generated: "do-not-edit-directly"');
  lines.push('---');
  lines.push('');
  lines.push(`# ${meta.title}`);
  lines.push('');
  lines.push(`> **${meta.tagline}**　·　${meta.edition}　·　v${meta.version}　·　${meta.docType}`);
  lines.push('>');
  lines.push(`> 本文档由 \`${meta.html}\` 内嵌的 \`#design-spec\` 规格自动生成，**请勿直接编辑**。需要修改内容时，请修改 HTML（及其中内嵌规格），然后执行 \`node tools/design-doc.mjs sync\` 重新生成本文档。`);
  lines.push('');
  lines.push('## 0. 文档绑定与阅读方式');
  lines.push('');
  lines.push(`- **源文件**：\`${meta.html}\``);
  lines.push(`- **生成产物**：\`${meta.md}\`（只读，不直接手改）`);
  lines.push(`- **当前源文件 SHA-256**：\`${hash}\``);
  lines.push(`- **唯一事实源**：${binding.sourceOfTruth}`);
  lines.push(`- **适用读者**：${meta.audience}`);
  lines.push('');
  lines.push('| 目的 | 命令 |');
  lines.push('| --- | --- |');
  lines.push('| 生成 / 更新本文档 | `node tools/design-doc.mjs sync` |');
  lines.push('| 校验 HTML 与 MD 是否一致 | `node tools/design-doc.mjs check` |');
  lines.push('');
  lines.push(`> **绑定规则**：${binding.rule}`);
  lines.push('');

  lines.push('## 1. 设计定位与目标');
  lines.push('');
  lines.push(overview.concept);
  lines.push('');
  lines.push('### 1.1 设计目标');
  lines.push('');
  lines.push(numberedList(overview.goals));
  lines.push('');
  lines.push('### 1.2 设计原则');
  lines.push('');
  for (const principle of overview.principles) {
    lines.push(`- **${inline(principle.title)}**：${inline(principle.text)}`);
  }
  lines.push('');

  lines.push('## 2. 模拟桌面场景构成');
  lines.push('');
  lines.push('本阶段是一整屏 100vw × 100vh 的模拟管理桌面，由四个层级叠合而成：壁纸与氛围、桌面图标、桌面固定件、桌面管理浮层。没有任何后台页面或独立管理窗口。');
  lines.push('');
  scenes.forEach((scene, i) => {
    lines.push(`### 2.${i + 1} ${scene.name}（\`${scene.id}\`）`);
    lines.push('');
    lines.push(scene.purpose);
    lines.push('');
    lines.push('**包含区域**');
    lines.push('');
    lines.push(bulletList(scene.zones));
    lines.push('');
    lines.push('**可交互**');
    lines.push('');
    lines.push(bulletList(scene.interactions));
    lines.push('');
  });

  lines.push('## 3. 桌面交互模块');
  lines.push('');
  lines.push('以下模块描述用户在模拟桌面上的直接操作方式、反馈与边界。所有操作都发生在桌面本身，不进入后台页面。');
  lines.push('');
  screens.forEach((screen, i) => {
    lines.push(`### 3.${i + 1} ${screen.name}（\`${screen.id}\`）`);
    lines.push('');
    lines.push(`- **模块标识**：${screen.eyebrow}`);
    lines.push(`- **作用**：${screen.purpose}`);
    lines.push('');
    lines.push('**关键元素**');
    lines.push('');
    lines.push(bulletList(screen.elements));
    lines.push('');
    lines.push('**可交互**');
    lines.push('');
    lines.push(bulletList(screen.interactions));
    lines.push('');
  });

  lines.push('## 4. 设计系统');
  lines.push('');
  lines.push('### 4.1 色彩');
  lines.push('');
  lines.push('| 名称 | CSS 变量 | 主色值 | 变体 / 深色适配 | 用途 |');
  lines.push('| --- | --- | --- | --- | --- |');
  for (const c of designSystem.colors) {
    lines.push(`| ${inline(c.name)} | \`${c.token}\` | \`${c.light}\` | \`${c.dark}\` | ${inline(c.usage)} |`);
  }
  lines.push('');
  lines.push('### 4.2 字阶');
  lines.push('');
  lines.push('| 层级 | 规格 | 用途 |');
  lines.push('| --- | --- | --- |');
  for (const t of designSystem.typography) {
    lines.push(`| ${inline(t.role)} | ${inline(t.spec)} | ${inline(t.usage)} |`);
  }
  lines.push('');
  lines.push('### 4.3 图标、布局、圆角、阴影与主题');
  lines.push('');
  lines.push(`- **图标**：${inline(designSystem.iconography)}`);
  lines.push(`- **布局栅格**：${inline(designSystem.layout)}`);
  lines.push(`- **圆角**：${inline(designSystem.radii)}`);
  lines.push(`- **阴影层级**：${inline(designSystem.elevation)}`);
  lines.push(`- **主题**：${inline(designSystem.themes)}`);
  lines.push('');

  lines.push('## 5. 组件与样式覆盖');
  lines.push('');
  for (const group of componentInventory) {
    lines.push(`- **${inline(group.group)}**：${group.items.map(inline).join('、')}`);
  }
  lines.push('');
  lines.push('### 5.1 反馈规则');
  lines.push('');
  lines.push(bulletList(feedbackRules));
  lines.push('');

  lines.push('## 6. 动效规范');
  lines.push('');
  lines.push('| 动效 | 触发 | 时长 | 曲线 | 说明 |');
  lines.push('| --- | --- | --- | --- | --- |');
  for (const m of motion) {
    lines.push(`| ${inline(m.name)} | ${inline(m.trigger)} | ${inline(m.duration)} | \`${m.easing}\` | ${inline(m.note)} |`);
  }
  lines.push('');
  lines.push('> 开启系统「减少动态效果」后，所有过渡与循环动画都会停用，页面状态仍然完整可用。');
  lines.push('');

  lines.push('## 7. 实现边界：设计稿未能呈现的效果');
  lines.push('');
  lines.push('以下内容说明这份可交互模拟桌面“做了什么、没做什么”。它们不影响演示，但在进入真实开发前必须明确取舍。');
  lines.push('');
  lines.push('| 项目 | 状态 | 说明 |');
  lines.push('| --- | --- | --- |');
  for (const b of boundaries) {
    lines.push(`| ${inline(b.item)} | ${inline(b.state)} | ${inline(b.detail)} |`);
  }
  lines.push('');

  lines.push('## 8. HTML 与 Markdown 的绑定机制');
  lines.push('');
  lines.push(binding.rule);
  lines.push('');
  lines.push(`- **唯一事实源**：${binding.sourceOfTruth}`);
  lines.push('');
  lines.push('| 操作 | 命令 |');
  lines.push('| --- | --- |');
  for (const c of binding.commands) {
    lines.push(`| ${inline(c.label)} | \`${c.command}\` |`);
  }
  lines.push('');
  lines.push('**约束如何生效**');
  lines.push('');
  lines.push(bulletList(binding.enforcement));
  lines.push('');
  lines.push('**为什么不能直接修改 Markdown？**');
  lines.push('');
  lines.push('因为 Markdown 是从 HTML 派生出的只读产物，而不是第二份手写稿。直接修改 Markdown 会导致正文或哈希与 HTML 不一致；下次执行 `sync` 时也会被整篇覆盖。哪怕只改了 HTML 的样式、文案或空白，`source_sha256` 也会变化，必须重新 `sync`，让哈希与正文一起更新。');
  lines.push('');

  lines.push('## 9. 本阶段验收清单');
  lines.push('');
  lines.push(acceptance.map(item => `- [ ] ${inline(item)}`).join('\n'));
  lines.push('');
  lines.push('---');
  lines.push('');
  lines.push(`_本文档由 \`tools/design-doc.mjs\` 自动生成。源文件：\`${meta.html}\`　·　源文件 SHA-256：\`${hash}\`_`);
  lines.push('');
  return lines.join('\n');
}

function cmdSync() {
  const { spec, hash } = loadSource();
  const markdown = renderMarkdown(spec, hash);
  fs.writeFileSync(MD_FILE, markdown, 'utf8');
  console.log(`✓ 已生成 ${MD_NAME}（${Buffer.byteLength(markdown, 'utf8')} bytes）`);
  console.log(`  源文件：${HTML_NAME}`);
  console.log(`  SHA-256：${hash}`);
}

function cmdCheck() {
  let source;
  try {
    source = loadSource();
  } catch (error) {
    console.error(`✗ 读取源文件失败：${error.message}`);
    process.exit(1);
  }
  if (!fs.existsSync(MD_FILE)) {
    console.error(`✗ 找不到 ${MD_NAME}。请先运行：node tools/design-doc.mjs sync`);
    process.exit(1);
  }
  const actual = fs.readFileSync(MD_FILE, 'utf8').replace(/\r\n/g, '\n');
  const expected = renderMarkdown(source.spec, source.hash);
  if (actual !== expected) {
    const actualHashMatch = actual.match(/^source_sha256:\s*"?([0-9a-f]{64})"?/m);
    console.error(`✗ 校验失败：${MD_NAME} 与 ${HTML_NAME} 不一致。`);
    console.error(`  当前 HTML 的 SHA-256：${source.hash}`);
    console.error(`  MD 记录的 SHA-256：  ${actualHashMatch ? actualHashMatch[1] : '（未找到）'}`);
    console.error('  MD 可能已过期，或有人直接编辑了 MD。');
    console.error('  请修改 HTML 后运行：node tools/design-doc.mjs sync（不要直接手改 MD）');
    process.exit(1);
  }
  console.log(`✓ 校验通过：${MD_NAME} 与 ${HTML_NAME} 一致`);
  console.log(`  SHA-256：${source.hash}`);
}

const command = process.argv[2];
if (command === 'sync') cmdSync();
else if (command === 'check') cmdCheck();
else {
  console.error('用法：node tools/design-doc.mjs <sync|check>');
  process.exit(2);
}