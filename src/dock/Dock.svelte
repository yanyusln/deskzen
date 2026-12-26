<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import {
    arrangeDesktop,
    autostartEnabled,
    dismissNativeMenu,
    emitToast,
    forwardContextMenu,
    getCategories,
    iconUrl,
    launchItem,
    listItems,
    loadState,
    onCategoriesChanged,
    onItemsChanged,
    onOpenSettings,
    onPowerState,
    onStateChanged,
    quit,
    repairDesktopIcons,
    saveSettings,
    setAutostart,
    setCategoryOverride,
    setDockExpanded,
    setDockHitRegions,
    type Assignment,
    type DesktopItem,
    type State,
  } from '../lib/ipc';
  import './dock.css';

  let dock = $state<HTMLDivElement | undefined>();
  let capsule = $state<HTMLElement | undefined>();
  let panel = $state<HTMLElement | undefined>();
  let drawer = $state<HTMLElement | undefined>();
  let items = $state<DesktopItem[]>([]);
  let appState = $state<State>({
    layout: { order: [], pinned: [], boxes: [], desktop_hidden: [] },
    settings: { show_labels: true, ambience: true },
  });
  let settingsOpen = $state(false);
  /** M3: category drawer, mutually exclusive with the settings popover. */
  let drawerOpen = $state(false);
  let activeCategory = $state<string | null>(null);
  /** Rule-engine assignments, keyed by item id; user overrides are already applied. */
  let assignments = $state<Assignment[]>([]);
  /** Item being dragged between category cards, and the card currently under the pointer. */
  let dragItemId = $state<string | null>(null);
  let dropCategory = $state<string | null>(null);
  let autostart = $state(false);
  let powerSaving = $state(false);
  let error = $state('');
  let launching = $state('');

  /** The bar is hidden by default; only the arch-shaped peek is visible. */
  let expanded = $state(false);
  /** Per-icon magnification factors, computed on pointer move (no DOM reads in the template). */
  let magnifications = $state<number[]>([]);
  /** True while the pointer is inside the expanded capsule, used for the collapse delay. */
  let hovering = $state(false);
  let collapseTimer: ReturnType<typeof setTimeout> | undefined;

  /** The cloth morph runs on this single rAF clock; the Win32 rect stays fixed during hover. */
  const MORPH_MS = 380;
  /** Let the icon bar fade out before the cloth starts shrinking, so it never gets clipped. */
  const ICON_FADE_MS = 160;
  const COLLAPSE_DELAY = 260;
  const PEEK_W = 240;
  const PEEK_H = 44;
  const CAPSULE_W = 372;
  const CAPSULE_H = 52;

  /* The cloth is ONE path with a fixed command sequence (M + 5 C + Z). Rest and expanded
     states differ only in the control points, so interpolating every number is a genuine
     shape morph. The SVG has a fixed 372x72 viewBox with preserveAspectRatio="none"; CSS
     sizes the element to 240x44 (rest) or 372x52 (expanded), mapping the same viewBox onto
     the current window rect. Doing it in JS avoids relying on Chromium's CSS `d` transition. */
  type Seg = [number, number, number, number, number, number];
  const REST: [Seg, Seg, Seg, Seg, Seg] = [
    [0, 1, 0, 0, 2, 0],
    [124, 0, 248, 0, 370, 0],
    [372, 0, 372, 1, 372, 2],
    // Rounded bell bottom (control points dip below the endpoint) instead of a flat shelf,
    // so the mid-morph silhouette never looks like a horizontal slice.
    [310, 5, 232, 68, 186, 60],
    [140, 68, 62, 5, 0, 2],
  ];
  const EXPANDED_SHAPE: [Seg, Seg, Seg, Seg, Seg] = [
    [0, 14, 8, 0, 18, 0],
    [130, 0, 254, 0, 354, 0],
    [364, 0, 372, 14, 372, 26],
    [372, 48, 364, 72, 186, 72],
    [8, 72, 0, 48, 0, 26],
  ];
  const REST_START: [number, number] = [0, 2];
  const EXP_START: [number, number] = [0, 26];

  let morph = $state(0);
  let morphFrame = 0;

  function easeOut(t: number): number {
    // Smoothstep, matching `ease` in dock.rs: ~45% lower peak velocity than cubic ease-out.
    return t * t * (3 - 2 * t);
  }

  function interpolate(a: number, b: number, t: number): number {
    return a + (b - a) * t;
  }

  const shape = $derived.by(() => {
    const t = morph;
    const start: [number, number] = [
      interpolate(REST_START[0], EXP_START[0], t),
      interpolate(REST_START[1], EXP_START[1], t),
    ];
    const segs: Seg[] = REST.map((seg, i) =>
      seg.map((v, j) => interpolate(v, EXPANDED_SHAPE[i][j], t)) as Seg,
    );
    // Body: pinned top edge (segs 0..2) then the bell / lower edge (segs 3..4).
    const body = `M${start[0]},${start[1]} ` + segs.map((s) => `C${s.join(' ')}`).join(' ') + ' Z';
    // Sheen traces only the lower edge, starting at the end of the pinned top edge.
    const s3 = segs[3];
    const s4 = segs[4];
    const sheenStart = [segs[2][4], segs[2][5]];
    const sheen = `M${sheenStart[0]},${sheenStart[1]} C${s3.join(' ')} C${s4.join(' ')}`;
    return { body, sheen };
  });

  /** The SVG box grows in lockstep with the path morph and the Win32 rect. */
  const clothW = $derived(PEEK_W + (CAPSULE_W - PEEK_W) * morph);
  const clothH = $derived(PEEK_H + (CAPSULE_H - PEEK_H) * morph);

  function animateMorph(target: number) {
    cancelAnimationFrame(morphFrame);
    const from = morph;
    const began = performance.now();
    const step = (now: number) => {
      const raw = Math.min(1, (now - began) / MORPH_MS);
      morph = from + (target - from) * easeOut(raw);
      if (raw < 1) morphFrame = requestAnimationFrame(step);
    };
    morphFrame = requestAnimationFrame(step);
  }

  // The 5 pinned shortcuts are persisted in layout.json; until a pin is chosen, fall back to
  // the first five shortcuts in Explorer order.
  const pinned = $derived.by(() => {
    const byId = new Map(items.map((i) => [i.id, i]));
    const chosen = appState.layout.pinned
      .map((id) => byId.get(id))
      .filter((i): i is DesktopItem => !!i)
      .slice(0, 5);
    if (chosen.length >= 5) return chosen;
    for (const i of items) {
      if (chosen.length >= 5) break;
      if (i.is_shortcut && !chosen.some((c) => c.id === i.id)) chosen.push(i);
    }
    return chosen;
  });

  /** Categories in fixed display order, mirroring `classify.rs::CATEGORIES`. */
  const CATEGORIES = [
    { id: 'social', name: '沟通与助手', hint: '聊天 · AI 助手' },
    { id: 'dev', name: '开发与设计', hint: 'IDE · 设计工具' },
    { id: 'game', name: '游戏', hint: '游戏平台 · 游戏' },
    { id: 'media', name: '影音与娱乐', hint: '影音 · 剪辑' },
    { id: 'files', name: '文件与资料', hint: '文件夹 · 文档' },
    { id: 'system', name: '系统工具', hint: '系统 · 设置' },
    { id: 'other', name: '其他', hint: '未归类' },
  ] as const;


  /** Local, offline rules live on the Rust side (`classify.rs`); the drawer only renders them. */
  function categoryOf(item: DesktopItem): string {
    return assignments.find((a) => a.id === item.id)?.category ?? 'other';
  }

  /** Items grouped by category, in the design's fixed order. */
  const groups = $derived.by(() => {
    const map = new Map<string, DesktopItem[]>(CATEGORIES.map((c) => [c.id, []]));
    for (const item of items) map.get(categoryOf(item))!.push(item);
    return CATEGORIES.map((c) => ({ ...c, items: map.get(c.id)! })).filter((g) => g.items.length > 0);
  });

  /** Detail layer's selected category; derived so the template needs no `{@const ...}`. */
  const activeGroup = $derived(groups.find((g) => g.id === activeCategory) ?? null);

  const byId = $derived(new Map(items.map((i) => [i.id, i])));

  /** Fixed preview slots per category, bound to real Shell item ids.
   *  When an item is deleted (or a program uninstalled), its slot becomes empty instead of
   *  letting the next item slide in, so the drawer visibly loses exactly one icon. New items
   *  only fill vacant slots; overflow beyond the visible slots is shown as a `+N` badge. */
  const PREVIEW_SLOTS = 4;
  let previewSlots = $state<Record<string, Array<string | null>>>({});

  $effect(() => {
    // Read `groups` reactively but read the old slots untracked, otherwise writing
    // `previewSlots` would re-trigger this effect on every run.
    const prev = untrack(() => previewSlots);
    const next: Record<string, Array<string | null>> = {};
    for (const group of groups) {
      const ids = group.items.map((i) => i.id);
      const present = new Set(ids);
      const old = prev[group.id] ?? [];
      const slots: Array<string | null> = Array.from({ length: PREVIEW_SLOTS }, (_, idx) => {
        const id = old[idx] ?? null;
        return id && present.has(id) ? id : null;
      });
      const placed = new Set(slots.filter((s): s is string => !!s));
      for (const id of ids) {
        if (placed.has(id)) continue;
        const free = slots.indexOf(null);
        if (free < 0) break;
        slots[free] = id;
        placed.add(id);
      }
      next[group.id] = slots;
    }
    previewSlots = next;
  });

  /** Card data with concrete items resolved for each stable slot; deleted slots stay visible. */
  const drawerGroups = $derived(
    groups.map((group) => {
      const slots = (previewSlots[group.id] ?? []).map((id, idx) => ({
        idx,
        id,
        item: id ? byId.get(id) : undefined,
      }));
      return {
        ...group,
        slots,
        overflow: Math.max(0, group.items.length - slots.filter((s) => !!s.item).length),
      };
    }),
  );

  /** macOS Dock magnification: a smooth falloff from the pointer's x position. */
  function magnify(x: number, center: number): number {
    const d = Math.abs(x - center);
    const reach = 92;
    if (d >= reach) return 1;
    const t = 1 - d / reach;
    return 1 + 0.42 * t * t * (3 - 2 * t);
  }

  function reportHitRegions() {
    if (!dock) return;
    const scale = window.devicePixelRatio || 1;
    const px = (v: number) => v * scale;
    const regions: Array<{ x: number; y: number; w: number; h: number }> = [];
    const r = dock.getBoundingClientRect();
    const ox = -r.left;
    const oy = -r.top;
    if (!expanded) {
      // Resting: window is 240x44 at the screen top; only the small cloth bulge is solid.
      regions.push({ x: px(ox + r.width / 2 - 44), y: px(oy), w: px(88), h: px(34) });
      regions.push({ x: px(ox + r.width / 2 - 70), y: px(oy), w: px(140), h: px(18) });
    } else {
      // Expanded: the window is exactly the 372x52 capsule, flush with the screen top. Cover
      // the icon gaps (so moving between icons never fires dock-pointer-out) but NOT the four
      // rounded corners: those must stay click-through, which is what made them look like
      // invisible solid blocks. A pill is approximated with a central band plus three stepped
      // bands on each semicircular end.
      const capX = ox + (r.width - 372) / 2;
      const rad = 26;
      regions.push({ x: px(capX + rad), y: px(oy), w: px(372 - 2 * rad), h: px(52) });
      // [vertical inset, horizontal inset, band width] for each half-round end.
      for (const [yi, xi, w] of [
        [4, 12, 14],
        [10, 5, 21],
        [18, 1, 25],
      ]) {
        regions.push({ x: px(capX + xi), y: px(oy + yi), w: px(w), h: px(52 - 2 * yi) });
        regions.push({ x: px(capX + 372 - xi - w), y: px(oy + yi), w: px(w), h: px(52 - 2 * yi) });
      }
      if (settingsOpen && panel) {
        const pr = panel.getBoundingClientRect();
        const prad = 18;
        regions.push(
          { x: px(pr.left + ox + prad), y: px(pr.top + oy), w: px(pr.width - 2 * prad), h: px(pr.height) },
          { x: px(pr.left + ox), y: px(pr.top + oy + prad), w: px(pr.width), h: px(pr.height - 2 * prad) },
        );
      }
      if (drawerOpen && drawer) {
        const dr = drawer.getBoundingClientRect();
        const drad = 22;
        regions.push(
          { x: px(dr.left + ox + drad), y: px(dr.top + oy), w: px(dr.width - 2 * drad), h: px(dr.height) },
          { x: px(dr.left + ox), y: px(dr.top + oy + drad), w: px(dr.width), h: px(dr.height - 2 * drad) },
        );
      }
    }
    setDockHitRegions(regions).catch((e) => (error = String(e)));
  }

  async function setExpanded(next: boolean) {
    if (expanded === next) return;
    expanded = next;
    if (!next) {
      settingsOpen = false;
      drawerOpen = false;
      activeCategory = null;
      magnifications = [];
      hovering = false;
      // Fade the icon bar out while the cloth is still full-size.
      await new Promise<void>((resolve) => setTimeout(resolve, ICON_FADE_MS));
      if (expanded !== next) return;
    }
    // One clock only: the Win32 rect no longer animates during hover, so the cloth morphs
    // inside a fixed window with zero resize-induced WebView repaint lag or edge slicing.
    animateMorph(next ? 1 : 0);
    await tick();
    reportHitRegions();
    void setDockExpanded(next, next && settingsOpen, next && drawerOpen).catch((e) => (error = String(e)));
  }

  function cancelCollapse() {
    if (collapseTimer) clearTimeout(collapseTimer);
    collapseTimer = undefined;
  }

  function scheduleCollapse() {
    cancelCollapse();
    if (settingsOpen || drawerOpen) return;
    collapseTimer = setTimeout(() => {
      if (!hovering) void setExpanded(false);
    }, COLLAPSE_DELAY);
  }

  async function setPanel(open: boolean) {
    if (settingsOpen === open) return;
    settingsOpen = open;
    if (open) {
      drawerOpen = false; // mutually exclusive
      activeCategory = null;
      cancelCollapse();
      if (!expanded) await setExpanded(true);
    }
    await setDockExpanded(true, open, false);
    reportHitRegions();
  }

  async function setDrawer(open: boolean) {
    if (drawerOpen === open) return;
    drawerOpen = open;
    if (open) {
      settingsOpen = false; // mutually exclusive
      cancelCollapse();
      if (!expanded) await setExpanded(true);
    } else {
      activeCategory = null;
    }
    await setDockExpanded(true, settingsOpen, open);
    reportHitRegions();
  }

  function onPeekEnter() {
    cancelCollapse();
    hovering = true;
    void setExpanded(true);
  }

  function onCapsuleEnter() {
    hovering = true;
    cancelCollapse();
    if (!expanded) void setExpanded(true);
  }

  function onCapsuleLeave() {
    hovering = false;
    if (!settingsOpen) scheduleCollapse();
  }

  function onCapsuleMove(event: PointerEvent) {
    if (!capsule || !expanded) return;
    const x = event.clientX;
    const buttons = capsule.querySelectorAll<HTMLElement>('.dock-app');
    const next: number[] = [];
    buttons.forEach((b) => {
      const r = b.getBoundingClientRect();
      next.push(magnify(x, r.left + r.width / 2));
    });
    magnifications = next;
  }

  function onPeekClick() {
    cancelCollapse();
    hovering = true;
    void setExpanded(true);
  }

  /** Every dock icon is the mapped Shell shortcut / file / folder (PIDL), never a web image.
   *  Show the item's own Windows context menu instead of WebView2's "save image" menu. */
  function onItemContextMenu(event: MouseEvent, item: DesktopItem) {
    event.preventDefault();
    event.stopPropagation();
    void dismissNativeMenu().catch(() => {});
    void forwardContextMenu([item.id], event.screenX, event.screenY);
  }

  async function open(item: DesktopItem) {
    launching = item.id;
    try {
      await setDrawer(false);
      await launchItem(item.id);
    } catch (e) {
      emitToast(`打开失败：${e}`);
    } finally {
      setTimeout(() => (launching = ''), 400);
    }
  }

  /** M3: dragging an icon onto another category creates a permanent user override. */
  async function applyOverride(id: string, category: string | null) {
    try {
      assignments = await setCategoryOverride(id, category);
      const name = items.find((i) => i.id === id)?.name ?? '';
      emitToast(
        category
          ? `已将「${name}」归入「${CATEGORIES.find((c) => c.id === category)?.name ?? category}」`
          : `「${name}」已恢复自动分类`,
      );
    } catch (e) {
      error = String(e);
    }
  }

  function onDragStart(event: DragEvent, item: DesktopItem) {
    dragItemId = item.id;
    event.dataTransfer?.setData('text/plain', item.id);
    if (event.dataTransfer) event.dataTransfer.effectAllowed = 'move';
  }

  function onDragEnd() {
    dragItemId = null;
    dropCategory = null;
  }

  function onCardDragOver(event: DragEvent, category: string) {
    if (!dragItemId) return;
    event.preventDefault();
    dropCategory = category;
  }

  function onCardDrop(event: DragEvent, category: string) {
    event.preventDefault();
    const id = dragItemId ?? event.dataTransfer?.getData('text/plain');
    dragItemId = null;
    dropCategory = null;
    if (id && assignments.find((a) => a.id === id)?.category !== category)
      void applyOverride(id, category);
  }

  async function updateSetting(key: 'show_labels' | 'ambience', value: boolean) {
    const settings = { ...appState.settings, [key]: value };
    appState = { ...appState, settings };
    try {
      await saveSettings(settings);
      emitToast(value ? '已开启' : '已关闭');
    } catch (e) {
      error = String(e);
    }
  }

  async function toggleAutostart() {
    try {
      autostart = await setAutostart(!autostart);
      emitToast(autostart ? '已开启开机自启' : '已关闭开机自启');
    } catch (e) {
      error = String(e);
    }
  }

  async function arrange(mode: 'standard' | 'type') {
    await setPanel(false);
    try {
      await arrangeDesktop(mode);
      emitToast(mode === 'type' ? '已按类型自动分组' : '已整理桌面图标');
    } catch (e) {
      emitToast(`整理失败：${e}`);
    }
  }

  async function repairDesktop() {
    try {
      const hidden = await repairDesktopIcons();
      emitToast(hidden ? '修复失败，请稍后重试或使用托盘菜单' : '桌面图标已修复');
    } catch (e) {
      error = String(e);
    }
  }

  function onKey(event: KeyboardEvent) {
    if (event.key === 'Escape') {
      if (activeCategory) activeCategory = null;
      else if (drawerOpen) void setDrawer(false);
      else if (settingsOpen) void setPanel(false);
      else void setExpanded(false);
    }
  }

  $effect(() => {
    void expanded;
    void settingsOpen;
    void drawerOpen;
    void activeCategory;
    void pinned.length;
    setTimeout(reportHitRegions, 40);
  });

  onMount(() => {
    reportHitRegions();
    listItems()
      .then((list) => (items = list))
      .catch((e) => (error = String(e)));
    loadState()
      .then((s) => (appState = s))
      .catch((e) => (error = String(e)));
    autostartEnabled()
      .then((v) => (autostart = v))
      .catch((e) => (error = String(e)));
    getCategories()
      .then((list) => (assignments = list))
      .catch((e) => (error = String(e)));
    const unlisten: Array<() => void> = [];
    void onStateChanged((s) => (appState = s)).then((f) => unlisten.push(f));
    void onItemsChanged((list) => {
      items = list;
      // The first enumeration can finish after mount, so re-read the assignments whenever
      // the item list arrives. Rules are cheap; the link-info cache keeps COM work bounded.
      void getCategories().then((a) => (assignments = a)).catch((e) => (error = String(e)));
    }).then((f) => unlisten.push(f));
    void onCategoriesChanged((list) => (assignments = list)).then((f) => unlisten.push(f));
    void onPowerState((s) => (powerSaving = s.saving)).then((f) => unlisten.push(f));
    void onOpenSettings(() => void setPanel(true)).then((f) => unlisten.push(f));
    // Outside the visible shape the window is click-through and WebView gets no pointerenter
    // or pointerleave; the Rust hit-test thread emits these on the transitions instead.
    void import('@tauri-apps/api/event').then(({ listen }) =>
      Promise.all([
        listen<void>('dock-peek-enter', () => onPeekEnter()).then((f) => unlisten.push(f)),
        listen<void>('dock-pointer-out', () => {
          hovering = false;
          if (expanded && !settingsOpen && !drawerOpen) scheduleCollapse();
        }).then((f) => unlisten.push(f)),
      ]),
    );
    window.addEventListener('resize', reportHitRegions);
    window.addEventListener('keydown', onKey);
    return () => {
      cancelCollapse();
      unlisten.forEach((f) => f());
      cancelAnimationFrame(morphFrame);
      window.removeEventListener('resize', reportHitRegions);
      window.removeEventListener('keydown', onKey);
    };
  });
</script>

<div
  class="dock-hit"
  class:expanded={expanded}
  class:power-saving={powerSaving}
  bind:this={dock}
  oncontextmenu={(event) => event.preventDefault()}
  onpointerenter={onPeekEnter}
  onpointermove={onCapsuleMove}
  onpointerleave={onCapsuleLeave}
>
  <!-- ONE shape, not two. The same SVG path morphs from the small arch (resting) into a
       rounded rectangle that wraps the icon bar (expanded). CSS `d` transitions make this a
       continuous "cloth pops out of the top edge" animation with no separate window jump. -->
  <svg
    class="capsule-cloth"
    viewBox="0 0 372 72"
    preserveAspectRatio="none"
    style="--morph: {morph}; width: {clothW}px; height: {clothH}px"
    aria-hidden="true"
  >
    <defs>
        <linearGradient id="clothEdge" x1="0" y1="0" x2="1" y2="0">
          <stop offset="0%" stop-color="#fff8eb" stop-opacity="0" />
          <stop offset="18%" stop-color="#fff8eb" stop-opacity="0.32" />
          <stop offset="50%" stop-color="#fff8eb" stop-opacity="0.85" />
          <stop offset="82%" stop-color="#fff8eb" stop-opacity="0.32" />
          <stop offset="100%" stop-color="#fff8eb" stop-opacity="0" />
        </linearGradient>
      <linearGradient id="flowGrad" x1="0" y1="0" x2="1" y2="1">
        <stop offset="0%" stop-color="#fff8eb" stop-opacity="0" />
        <stop offset="55%" stop-color="#e7c98f" stop-opacity="0.15" />
        <stop offset="100%" stop-color="#fff8eb" stop-opacity="1" />
      </linearGradient>
    </defs>
    <path class="cloth-body" d={shape.body} />
    <path class="cloth-sheen" d={shape.sheen} />
  </svg>

  <!-- Resting ring: a hollow circle pinned to the very top edge, with a light flow on its
       rim and a tiny hand-drawn smile inside. The rim breathes through warm/cool hues. -->
  <div class="peek-ring" class:hidden={expanded} aria-hidden={!expanded}>
    <svg viewBox="0 0 32 32" aria-hidden="true">
      <!-- steady base ring: always fully present, never fades out -->
      <circle class="ring-track" cx="16" cy="16" r="11" />
      <!-- a soft halo whose hue breathes on the rim -->
      <circle class="ring-aura" cx="16" cy="16" r="11" />
      <!-- travelling light, kept -->
      <circle class="ring-flow" cx="16" cy="16" r="11" />
      <!-- minimal smile: two eyes and a curved mouth -->
      <g class="ring-face">
        <circle cx="12.4" cy="13.6" r="1" />
        <circle cx="19.6" cy="13.6" r="1" />
        <path d="M12.2 19.2 C13.8 21 18.2 21 19.8 19.2" />
      </g>
    </svg>
  </div>

  <button
    class="peek-handle"
    class:hidden={expanded}
    type="button"
    aria-label="展开顶部任务栏"
    onclick={onPeekClick}
  ></button>

  <!-- The icon bar has NO background of its own: the cloth is its backdrop. -->
  <header
    class="top-dock"
    class:visible={expanded}
    bind:this={capsule}
    aria-label="DeskZen 顶部图标栏"
    aria-hidden={!expanded}
    onpointerenter={onCapsuleEnter}
  >
    <button
      class="dock-btn dock-launcher"
      class:is-open={drawerOpen}
      type="button"
      aria-label="全部应用分类"
      title="全部应用分类"
      aria-haspopup="true"
      aria-expanded={drawerOpen}
      onclick={() => void setDrawer(!drawerOpen)}
    >
      <span class="launcher-art" aria-hidden="true">
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round">
          <rect x="4" y="4" width="6.2" height="6.2" rx="2" />
          <rect x="13.8" y="4" width="6.2" height="6.2" rx="2" />
          <rect x="4" y="13.8" width="6.2" height="6.2" rx="2" />
          <rect x="13.8" y="13.8" width="6.2" height="6.2" rx="2" />
        </svg>
      </span>
    </button>
    <span class="dock-sep" aria-hidden="true"></span>
    <div class="dock-apps" role="group" aria-label="常用软件">
      {#each pinned as item, index (item.id)}
        <button
          class="dock-app"
          class:is-launching={launching === item.id}
          type="button"
          title={item.name}
          aria-label={item.name}
          style="--mag: {magnifications[index] ?? 1}"
          onclick={() => void open(item)}
          oncontextmenu={(event) => onItemContextMenu(event, item)}
        >
          <img class="mini-art" src={iconUrl(item.icon)} alt="" draggable="false" />
        </button>
      {/each}
    </div>
    <span class="dock-sep" aria-hidden="true"></span>
    <button
      class="dock-btn dock-settings"
      class:is-open={settingsOpen}
      type="button"
      aria-label="桌面图标设置"
      title="桌面图标设置"
      aria-haspopup="true"
      aria-expanded={settingsOpen}
      onclick={() => void setPanel(!settingsOpen)}
    >
      <svg class="ui-ico gear-svg" viewBox="0 0 24 24" aria-hidden="true">
        <path d="M10.2 2.8h3.6l.4 2.2 1.8.8 1.9-1.3 2.5 2.5-1.3 1.9.8 1.8 2.2.4v3.6l-2.2.4-.8 1.8 1.3 1.9-2.5 2.5-1.9-1.3-1.8.8-.4 2.2h-3.6l-.4-2.2-1.8-.8-1.9 1.3-2.5-2.5 1.3-1.9-.8-1.8-2.2-.4v-3.6l2.2-.4.8-1.8-1.3-1.9 2.5-2.5 1.9 1.3 1.8-.8z" />
        <circle cx="12" cy="12" r="3.1" />
      </svg>
    </button>
  </header>

  <!-- M3 category drawer: unfolds from beneath the cloth, category cards stagger in. -->
  {#if drawerOpen}
    <section class="app-drawer" bind:this={drawer} aria-label="全部应用分类">
      <div class="drawer-head">
        <div class="drawer-title">
          <span class="drawer-all">全部</span>
          <span class="drawer-count">{items.length} 个图标 · {groups.length} 类自动分类</span>
        </div>
        <span class="drawer-view">视图：类别 <span aria-hidden="true">⌄</span></span>
      </div>

      <div class="drawer-body" class:is-nested={!!activeCategory}>
        {#each drawerGroups as group, i (group.id)}
          <button
            class="cat-card"
            class:is-drop={dropCategory === group.id}
            type="button"
            style="--i: {i}"
            onclick={() => (activeCategory = group.id)}
            ondragover={(e) => onCardDragOver(e, group.id)}
            ondragleave={() => (dropCategory = null)}
            ondrop={(e) => onCardDrop(e, group.id)}
          >
            <span class="cat-preview">
              {#each group.slots as slot (slot.idx)}
                {#if slot.item}
                  <span
                    class="cat-mini"
                    class:is-dragging={dragItemId === slot.item.id}
                    draggable="true"
                    title={slot.item.name}
                    ondragstart={(e) => onDragStart(e, slot.item!)}
                    ondragend={onDragEnd}
                    onclick={(event) => {
                      event.stopPropagation();
                      void open(slot.item!);
                    }}
                    oncontextmenu={(event) => onItemContextMenu(event, slot.item!)}
                  >
                    <img src={iconUrl(slot.item.icon)} alt="" draggable="false" />
                  </span>
                {:else}
                  <span class="cat-mini cat-mini-empty" aria-hidden="true"></span>
                {/if}
              {/each}
              {#if group.overflow > 0}
                <span class="cat-more">+{group.overflow}</span>
              {/if}
            </span>
            <span class="cat-name">{group.name} <em>{group.items.length}</em></span>
          </button>
        {/each}
      </div>

      <div class="drawer-foot">
        <span>点击图标直接打开 · 拖动图标到别的分类可固定归属</span>
        <span>共 {groups.length} 类 · 离线规则自动归类</span>
      </div>

      {#if activeCategory && activeGroup}
        <div class="drawer-detail">
          <div class="detail-head">
            <button class="detail-back" type="button" onclick={() => (activeCategory = null)}>‹ 返回分类</button>
            <h3 class="detail-title">{activeGroup.name}</h3>
            <span class="detail-meta">{activeGroup.items.length} 个图标</span>
          </div>
          <div class="detail-scroll">
            <div class="detail-grid">
              {#each activeGroup.items as item, i (item.id)}
                <button
                  class="detail-item"
                  type="button"
                  style="--i: {i}"
                  title={item.name}
                  draggable="true"
                  ondragstart={(e) => onDragStart(e, item)}
                  ondragend={onDragEnd}
                  onclick={() => void open(item)}
                  oncontextmenu={(event) => onItemContextMenu(event, item)}
                >
                  <span class="detail-art"><img src={iconUrl(item.icon)} alt="" draggable="false" /></span>
                  <span class="detail-label">{item.name}</span>
                </button>
              {/each}
            </div>
          </div>
        </div>
      {/if}
    </section>
  {/if}

  {#if settingsOpen}
    <section class="settings-panel" bind:this={panel} aria-label="桌面图标设置">
      <div class="sp-head">
        <div>
          <div class="sp-eyebrow">DESKZEN SETTINGS</div>
          <h2>桌面图标设置</h2>
        </div>
        <button class="sp-close" type="button" aria-label="关闭" onclick={() => void setPanel(false)}>×</button>
      </div>

      <div class="sp-rows">
        <button
          class="sp-row"
          type="button"
          role="switch"
          aria-checked={appState.settings.ambience}
          onclick={() => void updateSetting('ambience', !appState.settings.ambience)}
        >
          <span class="sp-label">
            <strong>桌面氛围动效</strong>
            <small>飘落光尘，叠加在透明场景上</small>
          </span>
          <span class="switch" class:on={appState.settings.ambience}><i></i></span>
        </button>
        <button
          class="sp-row"
          type="button"
          role="switch"
          aria-checked={appState.settings.show_labels}
          onclick={() => void updateSetting('show_labels', !appState.settings.show_labels)}
        >
          <span class="sp-label">
            <strong>图标名称标签</strong>
            <small>关闭后悬停或选中时仍会显示</small>
          </span>
          <span class="switch" class:on={appState.settings.show_labels}><i></i></span>
        </button>
        <button class="sp-row" type="button" role="switch" aria-checked={autostart} onclick={() => void toggleAutostart()}>
          <span class="sp-label">
            <strong>开机自启</strong>
            <small>登录 Windows 时自动接管桌面</small>
          </span>
          <span class="switch" class:on={autostart}><i></i></span>
        </button>
      </div>

      <div class="sp-actions">
        <button class="sp-primary" type="button" onclick={() => void arrange('standard')}>一键整理</button>
        <button class="sp-secondary" type="button" onclick={() => void arrange('type')}>按类型分组</button>
      </div>

      <div class="sp-foot">
        <span>设置即时生效 · 自动保存</span>
        <div class="sp-foot-actions">
          <button class="sp-repair" type="button" onclick={() => void repairDesktop()}>修复桌面图标</button>
          <button class="sp-quit" type="button" onclick={() => void quit()}>退出 DeskZen</button>
        </div>
      </div>
      {#if error}<div class="dock-error">{error}</div>{/if}
    </section>
  {/if}
</div>
