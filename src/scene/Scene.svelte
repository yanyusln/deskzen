<script lang="ts">
  import { onMount } from 'svelte';
  import { listen } from '@tauri-apps/api/event';
  import {
    arrangeDesktop,
    claimSceneKeys,
    createItem,
    deleteItems,
    desktopStatus,
    emitOpenSettings,
    beginNativeDrag,
    dismissNativeMenu,
    forwardContextMenu,
    iconUrl,
    launchItem,
    listItems,
    loadState,
    nativeIconsHidden,
    onItemsChanged,
    onLocateItem,
    onPowerState,
    onSceneKey,
    onStateChanged,
    onToast,
    quit,
    refreshDesktop,
    renameItem,
    saveBoxes,
    saveLayout,
    setNativeIcons,
    setSceneEditing,
    type DesktopItem,
    type DesktopStatus,
    type PartitionBox,
    type State,
  } from '../lib/ipc';
  import { cellAt, cellOf, measureGrid, rectOfCell, type GridMetrics } from '../lib/grid';
  import './scene.css';

  let probe: HTMLDivElement | undefined = $state();
  let allItems = $state<DesktopItem[]>([]);
  let appState = $state<State>({
    layout: { order: [], pinned: [], boxes: [], desktop_hidden: [] },
    settings: { show_labels: true, ambience: true },
  });
  let grid = $state<GridMetrics | null>(null);
  let selected = $state<string[]>([]);
  let status = $state<DesktopStatus | null>(null);
  let nativeHidden = $state(false);
  let error = $state('');
  let now = $state(new Date());
  let flashing = $state(false);
  let debugOpen = $state(false);
  let powerSaving = $state(false);

  interface Marquee {
    x: number;
    y: number;
    w: number;
    h: number;
  }
  interface Drag {
    id: string;
    startX: number;
    startY: number;
    x: number;
    y: number;
    active: boolean;
    target: number;
    /** M5: id of the box the icon came from, null for a free desktop icon. */
    fromBox: string | null;
    /** M5: box currently under the pointer while dragging. */
    overBox: string | null;
  }
  interface BoxDrag {
    id: string;
    startX: number;
    startY: number;
    ox: number;
    oy: number;
    moved: boolean;
  }
  interface BoxResize {
    id: string;
    startX: number;
    startW: number;
  }
  interface Toast {
    id: number;
    text: string;
  }
  /** Inline rename editor state. A real <input> lets the IME compose Chinese normally. */
  interface Rename {
    id: string;
    value: string;
  }
  interface NewDialog {
    kind: 'folder' | 'text' | 'shortcut';
    value: string;
    target: string;
  }

  let marquee = $state<Marquee | null>(null);
  let drag = $state<Drag | null>(null);
  let toasts = $state<Toast[]>([]);
  let renaming = $state<Rename | null>(null);
  let renameInput: HTMLInputElement | undefined = $state();
  let newDialog = $state<NewDialog | null>(null);
  let newInput: HTMLInputElement | undefined = $state();
  let groupDialog = $state<{ value: string } | null>(null);
  let groupInput: HTMLInputElement | undefined = $state();
  let boxRenaming = $state<{ id: string; value: string } | null>(null);
  let boxRenameInput: HTMLInputElement | undefined = $state();
  let boxDrag = $state<BoxDrag | null>(null);
  let boxResize = $state<BoxResize | null>(null);
  let dropBox = $state<string | null>(null);
  let toastSeq = 0;
  let marqueeStart: { x: number; y: number; base: Set<string> } | null = null;
  /** Icon drag beyond the threshold starts a native Windows OLE drag (DoDragDrop). */
  let nativeDrag: { ids: string[]; startX: number; startY: number } | null = null;
  let nativeDragActive = false;
  /** Grid index of the last plain click, for Shift+click range selection. */
  let clickAnchor = -1;

  const DAYS = ['SUNDAY', 'MONDAY', 'TUESDAY', 'WEDNESDAY', 'THURSDAY', 'FRIDAY', 'SATURDAY'];
  const MONTHS = ['JAN', 'FEB', 'MAR', 'APR', 'MAY', 'JUN', 'JUL', 'AUG', 'SEP', 'OCT', 'NOV', 'DEC'];
  const pad = (n: number) => String(n).padStart(2, '0');
  const day = $derived(DAYS[now.getDay()]);
  const dateText = $derived(`${pad(now.getDate())} ${MONTHS[now.getMonth()]} ${now.getFullYear()}`);
  const timeText = $derived(`${pad(now.getHours())}:${pad(now.getMinutes())}`);

  /** Clean desktop: the two system icons plus any real Windows desktop item created after
   *  DeskZen's baseline (e.g. "新建 → 文本文档"). All pre-existing shortcuts, files and
   *  folders stay in the top Dock; every rendered tile is still a real Shell PIDL mapping. */
  const DESKTOP_SYSTEM_IDS = new Set([
    '::{20D04FE0-3AEA-1069-A2D8-08002B30309D}', // 此电脑
    '::{645FF040-5081-101B-9F08-00AA002F954E}', // 回收站
  ]);
  const items = $derived(
    allItems.filter((i) => DESKTOP_SYSTEM_IDS.has(i.id) || !appState.layout.desktop_hidden.includes(i.id)),
  );

  const boxes = $derived(appState.layout.boxes);
  const byId = $derived(new Map(items.map((i) => [i.id, i])));
  const boxedIds = $derived(new Set(boxes.flatMap((b) => b.items)));

  /** Free desktop icons in grid order: boxed icons are rendered inside their box instead. */
  const ordered = $derived.by(() => {
    const out: DesktopItem[] = [];
    const seen = new Set<string>();
    for (const id of appState.layout.order) {
      const item = byId.get(id);
      if (item && !boxedIds.has(id) && !seen.has(id)) {
        out.push(item);
        seen.add(id);
      }
    }
    for (const item of items) {
      if (!seen.has(item.id) && !boxedIds.has(item.id)) {
        out.push(item);
        seen.add(item.id);
      }
    }
    return out;
  });

  function boxContents(box: PartitionBox): DesktopItem[] {
    const out: DesktopItem[] = [];
    for (const id of box.items) {
      const item = byId.get(id);
      if (item) out.push(item);
    }
    return out;
  }

  function toast(text: string) {
    const id = ++toastSeq;
    toasts = [...toasts.slice(-2), { id, text }];
    setTimeout(() => {
      toasts = toasts.filter((t) => t.id !== id);
    }, 2800);
  }

  async function refresh() {
    try {
      allItems = await listItems();
      status = await desktopStatus();
      nativeHidden = await nativeIconsHidden();
      error = '';
    } catch (e) {
      error = String(e);
    }
  }

  function layout() {
    if (probe) grid = measureGrid(probe, window.innerHeight);
  }

  function posOf(index: number) {
    return grid ? cellOf(index, grid) : { x: 0, y: 0 };
  }

  function commitOrder(order: string[]) {
    appState = { ...appState, layout: { ...appState.layout, order } };
    saveLayout(order).catch((e) => (error = String(e)));
  }

  // ---- M5: desktop partition boxes ----
  function cloneBoxes(list: PartitionBox[]): PartitionBox[] {
    return list.map((b) => ({ ...b, items: [...b.items] }));
  }

  /** Persist boxes (and optionally the free grid order) and mirror them locally. */
  async function saveBoxState(nextBoxes: PartitionBox[], nextOrder?: string[]) {
    const layout = {
      ...appState.layout,
      boxes: cloneBoxes(nextBoxes),
      order: nextOrder ?? appState.layout.order,
    };
    appState = { ...appState, layout };
    try {
      await saveBoxes(layout.boxes);
      if (nextOrder) await saveLayout(nextOrder);
    } catch (e) {
      toast(`分区保存失败：${e}`);
    }
  }

  function clampBox(box: PartitionBox): PartitionBox {
    const w = Math.min(Math.max(168, box.w), 640);
    const x = Math.min(Math.max(0, box.x), Math.max(0, window.innerWidth - Math.min(w, 120)));
    const y = Math.min(Math.max(0, box.y), Math.max(0, window.innerHeight - 62));
    return { ...box, x, y, w };
  }

  function boxAt(x: number, y: number): string | null {
    const els = document.querySelectorAll<HTMLElement>('.box[data-box-id]');
    for (const el of els) {
      const r = el.getBoundingClientRect();
      // Only the header strip counts while collapsed; the whole panel otherwise.
      if (x >= r.left && x <= r.right && y >= r.top && y <= r.bottom) return el.dataset.boxId ?? null;
    }
    return null;
  }

  function nextBoxId(): string {
    const used = new Set(boxes.map((b) => b.id));
    let n = boxes.length + 1;
    let id = `box-${n}`;
    while (used.has(id)) id = `box-${++n}`;
    return id;
  }

  async function groupSelection() {
    if (renaming || newDialog || groupDialog || boxRenaming) return;
    const ids = selected.filter((id) => byId.has(id));
    if (!ids.length) {
      toast('先选中要收纳的图标');
      return;
    }
    groupDialog = { value: '新分区' };
    queueMicrotask(() => {
      groupInput?.focus();
      groupInput?.select();
    });
  }

  async function commitGroup() {
    const d = groupDialog;
    if (!d) return;
    groupDialog = null;
    const name = d.value.trim();
    if (!name) return;
    const ids = selected.filter((id) => byId.has(id));
    if (!ids.length) return;
    const stripped = cloneBoxes(boxes).map((b) => ({
      ...b,
      items: b.items.filter((id) => !ids.includes(id)),
    }));
    // Cascade new boxes so several of them do not land exactly on top of each other.
    const n = boxes.length;
    const w = 248;
    const box: PartitionBox = clampBox({
      id: nextBoxId(),
      name,
      items: ids,
      x: Math.max(24, window.innerWidth - w - 36 - (n % 4) * 24),
      y: Math.max(96, 110 + (n % 5) * 26),
      w,
      collapsed: false,
    });
    const order = appState.layout.order.filter((id) => !ids.includes(id));
    selected = [];
    await saveBoxState([...stripped, box], order);
    toast(`已收纳 ${ids.length} 项到「${name}」`);
  }

  async function moveItemToBox(id: string, boxId: string) {
    const targetBox = boxes.find((b) => b.id === boxId);
    if (!targetBox || targetBox.items.includes(id)) return;
    const next = cloneBoxes(boxes).map((b) => ({
      ...b,
      items: b.items.filter((x) => x !== id),
    }));
    const target = next.find((b) => b.id === boxId);
    if (!target) return;
    target.items.push(id);
    const order = appState.layout.order.filter((x) => x !== id);
    await saveBoxState(next, order);
    const item = byId.get(id);
    toast(`已将「${item?.name ?? ''}」收进「${target.name}」`);
  }

  async function pullOutOfBox(id: string, fromBox: string, targetCell: number) {
    const next = cloneBoxes(boxes).map((b) =>
      b.id === fromBox ? { ...b, items: b.items.filter((x) => x !== id) } : b,
    );
    const order = appState.layout.order.filter((x) => x !== id);
    if (targetCell >= 0 && targetCell <= order.length) order.splice(targetCell, 0, id);
    else order.push(id);
    await saveBoxState(next, order);
    toast('已移出分区');
  }

  async function dissolveBox(box: PartitionBox) {
    const n = box.items.length;
    if (n && !window.confirm(`移除分区「${box.name}」？其中 ${n} 项将回到桌面。`)) return;
    const next = cloneBoxes(boxes).filter((b) => b.id !== box.id);
    const back = box.items.filter((id) => byId.has(id));
    const order = [...appState.layout.order.filter((x) => !back.includes(x)), ...back];
    await saveBoxState(next, order);
    toast(`已移除分区「${box.name}」`);
  }

  async function toggleBoxCollapse(box: PartitionBox) {
    const next = cloneBoxes(boxes).map((b) =>
      b.id === box.id ? { ...b, collapsed: !b.collapsed } : b,
    );
    await saveBoxState(next);
  }

  function startBoxRename(box: PartitionBox) {
    boxRenaming = { id: box.id, value: box.name };
    queueMicrotask(() => {
      boxRenameInput?.focus();
      boxRenameInput?.select();
    });
  }

  async function commitBoxRename() {
    const edit = boxRenaming;
    if (!edit) return;
    boxRenaming = null;
    const name = edit.value.trim();
    const cur = boxes.find((b) => b.id === edit.id);
    if (!name || !cur || name === cur.name) return;
    const next = cloneBoxes(boxes).map((b) => (b.id === edit.id ? { ...b, name } : b));
    await saveBoxState(next);
  }

  function onBoxHeadPointerDown(event: PointerEvent, box: PartitionBox) {
    if (event.button !== 0) return;
    if ((event.target as HTMLElement).closest('button,input')) return;
    event.stopPropagation();
    boxDrag = { id: box.id, startX: event.clientX, startY: event.clientY, ox: box.x, oy: box.y, moved: false };
  }

  function onBoxResizePointerDown(event: PointerEvent, box: PartitionBox) {
    if (event.button !== 0) return;
    event.preventDefault();
    event.stopPropagation();
    boxResize = { id: box.id, startX: event.clientX, startW: box.w };
  }

  function onBoxIconPointerDown(event: PointerEvent, item: DesktopItem, boxId: string) {
    if (event.button !== 0) return;
    event.stopPropagation();
    if (event.ctrlKey || event.metaKey) {
      selected = selected.includes(item.id) ? selected.filter((id) => id !== item.id) : [...selected, item.id];
    } else if (!selected.includes(item.id)) {
      selected = [item.id];
    }
    if (armNativeDrag(event, item)) return;
    drag = {
      id: item.id,
      startX: event.clientX,
      startY: event.clientY,
      x: event.clientX,
      y: event.clientY,
      active: false,
      target: -1,
      fromBox: boxId,
      overBox: null,
    };
  }

  async function finishBoxDrag() {
    if (!boxDrag) return;
    const d = boxDrag;
    boxDrag = null;
    if (!d.moved) return;
    await saveBoxState(cloneBoxes(boxes).map((b) => clampBox(b)));
  }

  async function finishBoxResize() {
    if (!boxResize) return;
    boxResize = null;
    await saveBoxState(cloneBoxes(boxes).map((b) => clampBox(b)));
  }

  /** Native Explorer selection rules: a plain press on an unselected icon replaces the
   *  selection (pressing an already-selected one keeps the group so it can be dragged), Ctrl
   *  toggles, Shift extends from the last plain click. */
  function selectOnPointerDown(event: PointerEvent, item: DesktopItem, index: number) {
    const toggle = event.ctrlKey || event.metaKey;
    if (event.shiftKey && clickAnchor >= 0) {
      const [a, b] = clickAnchor < index ? [clickAnchor, index] : [index, clickAnchor];
      selected = ordered.slice(a, b + 1).map((i) => i.id);
      return;
    }
    if (toggle) {
      selected = selected.includes(item.id) ? selected.filter((id) => id !== item.id) : [...selected, item.id];
      clickAnchor = index;
    } else {
      if (!selected.includes(item.id)) selected = [item.id];
      clickAnchor = index;
    }
  }

  async function open(item: DesktopItem) {
    try {
      await launchItem(item.id);
    } catch (e) {
      toast(`打开失败：${e}`);
    }
  }

  /** Enter / double-click opens the selection, matching Explorer's desktop behaviour. */
  function openSelection(fallback?: DesktopItem) {
    const ids = fallback && !selected.includes(fallback.id) ? [fallback.id] : selected;
    for (const id of ids) {
      const item = byId.get(id);
      if (item) void open(item);
    }
  }

  async function toggleNative(hidden: boolean) {
    try {
      nativeHidden = await setNativeIcons(hidden);
      status = await desktopStatus();
      toast(hidden ? '已隐藏原生桌面图标' : '已恢复原生桌面图标');
    } catch (e) {
      error = String(e);
    }
  }

  async function arrange(mode: 'standard' | 'type') {
    try {
      const order = await arrangeDesktop(mode);
      appState = { ...appState, layout: { ...appState.layout, order } };
      flashing = true;
      setTimeout(() => (flashing = false), 420);
      toast(mode === 'type' ? '已按类型自动分组' : '已整理桌面图标');
    } catch (e) {
      toast(`整理失败：${e}`);
    }
  }

  async function refreshIcons() {
    try {
      allItems = await refreshDesktop();
      flashing = true;
      setTimeout(() => (flashing = false), 420);
      toast('桌面已刷新');
    } catch (e) {
      toast(`刷新失败：${e}`);
    }
  }

  /** Shared by real DOM key events (editing) and the 1x1 key proxy's forwarded shortcuts. */
  function applyKey(key: string, ctrl: boolean, _shift: boolean): boolean {
    // While an editor is open, let the input (and the IME) own the keyboard.
    if (renaming || newDialog || groupDialog || boxRenaming) {
      if (key === 'Escape') {
        renaming = null;
        newDialog = null;
        groupDialog = null;
        boxRenaming = null;
        return true;
      }
      return false;
    }
    if (key === 'Escape') {
      selected = [];
      debugOpen = false;
      return false;
    }
    if (ctrl && key.toLowerCase() === 'a') {
      selected = items.map((item) => item.id);
      return true;
    }
    // M5: Ctrl+G boxes the current selection into a new desktop partition.
    if (ctrl && key.toLowerCase() === 'g') {
      void groupSelection();
      return true;
    }
    if (key === 'F2' && selected.length === 1) {
      startRename(selected[0]);
      return true;
    }
    if (key === 'Delete' && selected.length) {
      void removeSelected();
      return true;
    }
    if (key === 'Enter' && selected.length) {
      openSelection();
      return true;
    }
    if (key === 'F5') {
      void refreshIcons();
      return true;
    }
    return false;
  }

  function onKey(event: KeyboardEvent) {
    if (applyKey(event.key, event.ctrlKey || event.metaKey, event.shiftKey)) {
      event.preventDefault();
    }
  }

  /** Virtual-key codes forwarded by the key proxy (`dz-shell::keys`). */
  function keyFromVk(vk: number): string | null {
    switch (vk) {
      case 0x0d: return 'Enter';
      case 0x1b: return 'Escape';
      case 0x71: return 'F2';
      case 0x74: return 'F5';
      case 0x2e: return 'Delete';
      case 0x41: return 'a';
      case 0x47: return 'g';
      default: return null;
    }
  }

  function startRename(id: string) {
    const item = byId.get(id);
    if (!item || !item.is_filesystem) {
      toast('系统图标不能重命名');
      return;
    }
    renaming = { id, value: item.name };
    // Select everything but the extension, the way Explorer does.
    queueMicrotask(() => {
      const el = renameInput;
      if (!el) return;
      el.focus();
      const dot = item.name.lastIndexOf('.');
      el.setSelectionRange(0, dot > 0 ? dot : item.name.length);
    });
  }

  async function commitRename() {
    const edit = renaming;
    if (!edit) return;
    const name = edit.value.trim();
    renaming = null;
    if (!name || name === byId.get(edit.id)?.name) return;
    try {
      const newId = await renameItem(edit.id, name);
      selected = [newId];
      toast(`已重命名为「${name}」`);
    } catch (e) {
      toast(`重命名失败：${e}`);
    }
  }

  async function removeSelected() {
    if (!selected.length) return;
    const ids = [...selected];
    const count = ids.length;
    if (!window.confirm(`确定要把选中的 ${count} 项移到回收站吗？`)) return;
    try {
      const n = await deleteItems(ids);
      selected = [];
      toast(n ? `已将 ${n} 项移到回收站` : '所选项目不能删除');
    } catch (e) {
      toast(`删除失败：${e}`);
    }
  }

  function openNew(kind: 'folder' | 'text' | 'shortcut') {
    newDialog = {
      kind,
      value: kind === 'folder' ? '新建文件夹' : kind === 'text' ? '新建文本文档.txt' : '新建快捷方式',
      target: '',
    };
    queueMicrotask(() => newInput?.focus());
  }

  async function commitNew() {
    const d = newDialog;
    if (!d) return;
    const name = d.value.trim();
    newDialog = null;
    if (!name) return;
    try {
      await createItem(d.kind, name, d.kind === 'shortcut' && d.target.trim() ? d.target.trim() : undefined);
      toast('已新建「' + name + '」');
    } catch (e) {
      toast(`新建失败：${e}`);
    }
  }

  // ---- pointer: marquee selection on blank desktop ----
  function onDesktopPointerDown(event: PointerEvent) {
    if (event.button !== 0) return;
    if ((event.target as HTMLElement).closest('.desk-icon, .box')) return;
    const additive = event.ctrlKey || event.metaKey;
    if (!additive) selected = [];
    clickAnchor = -1;
    marqueeStart = { x: event.clientX, y: event.clientY, base: additive ? new Set(selected) : new Set() };
  }

  // ---- pointer: native OLE drag (default) or DeskZen's internal rearrange (Shift/Alt) ----
  /** Physical screen rect of the Recycle Bin tile, for emulating an Explorer drop onto it. */
  function recycleBinRect(): [number, number, number, number] | null {
    const el = [...document.querySelectorAll<HTMLElement>('.desk-icon')].find((e) =>
      /回收站|Recycle Bin/i.test(e.querySelector('.icon-label')?.textContent ?? ''),
    );
    if (!el) return null;
    const r = el.getBoundingClientRect();
    // WebView CSS pixels are DPI-virtualised; Win32 GetCursorPos returns physical pixels.
    const dpr = devicePixelRatio || 1;
    const sx = (screen.width / Math.max(1, innerWidth)) * dpr;
    const sy = (screen.height / Math.max(1, innerHeight)) * dpr;
    return [
      Math.round((screenX + r.left) * sx),
      Math.round((screenY + r.top) * sy),
      Math.round((screenX + r.right) * sx),
      Math.round((screenY + r.bottom) * sy),
    ];
  }

  /** Returns true when native drag was armed (caller should skip internal drag state). */
  function armNativeDrag(event: PointerEvent, item: DesktopItem): boolean {
    if (event.shiftKey || event.altKey) return false;
    // Virtual system icons (This PC, Recycle Bin) have no filesystem path, so Windows will
    // not accept them as an OLE CF_HDROP source — an ordinary drag would look frozen. Let
    // them use the internal grid-reorder drag while real files keep native Shell drag/drop.
    if (!item.is_filesystem) return false;
    const ids = selected.includes(item.id) ? [...selected] : [item.id];
    nativeDrag = { ids, startX: event.clientX, startY: event.clientY };
    return true;
  }

  function onIconPointerDown(event: PointerEvent, item: DesktopItem, index: number) {
    if (event.button !== 0) return;
    event.stopPropagation();
    selectOnPointerDown(event, item, index);
    if (armNativeDrag(event, item)) return;
    drag = {
      id: item.id,
      startX: event.clientX,
      startY: event.clientY,
      x: event.clientX,
      y: event.clientY,
      active: false,
      target: index,
      fromBox: null,
      overBox: null,
    };
  }

  function onWindowPointerMove(event: PointerEvent) {
    if (nativeDrag) {
      if (Math.hypot(event.clientX - nativeDrag.startX, event.clientY - nativeDrag.startY) < 6) return;
      const ids = nativeDrag.ids;
      nativeDrag = null;
      nativeDragActive = true;
      // DoDragDrop blocks the UI thread until the mouse is released; if WebView2 never sees
      // pointerup (dropped onto another window), reset the guard as soon as the IPC returns.
      void beginNativeDrag(ids, recycleBinRect())
        .catch(() => {})
        .finally(() => {
          nativeDragActive = false;
        });
      return;
    }
    if (nativeDragActive) return;
    // M5: dragging a partition box by its header / resizing from its corner.
    if (boxDrag) {
      const b = boxes.find((x) => x.id === boxDrag!.id);
      if (b) {
        const dx = event.clientX - boxDrag.startX;
        const dy = event.clientY - boxDrag.startY;
        if (!boxDrag.moved && Math.hypot(dx, dy) < 3) return;
        boxDrag.moved = true;
        b.x = Math.min(Math.max(0, boxDrag.ox + dx), Math.max(0, window.innerWidth - 60));
        b.y = Math.min(Math.max(0, boxDrag.oy + dy), Math.max(0, window.innerHeight - 46));
      }
      return;
    }
    if (boxResize) {
      const b = boxes.find((x) => x.id === boxResize!.id);
      if (b) b.w = Math.min(Math.max(168, boxResize.startW + (event.clientX - boxResize.startX)), 640);
      return;
    }
    if (marqueeStart && grid) {
      const dx = event.clientX - marqueeStart.x;
      const dy = event.clientY - marqueeStart.y;
      if (!marquee && Math.hypot(dx, dy) < 4) return;
      const x = Math.min(event.clientX, marqueeStart.x);
      const y = Math.min(event.clientY, marqueeStart.y);
      const w = Math.abs(dx);
      const h = Math.abs(dy);
      marquee = { x, y, w, h };
      const hits = new Set(marqueeStart.base);
      ordered.forEach((item, i) => {
        const r = rectOfCell(i, grid!);
        if (r.x < x + w && r.x + r.w > x && r.y < y + h && r.y + r.h > y) hits.add(item.id);
      });
      selected = [...hits];
      return;
    }
    if (drag && grid) {
      drag.x = event.clientX;
      drag.y = event.clientY;
      if (!drag.active && Math.hypot(drag.x - drag.startX, drag.y - drag.startY) < 4) return;
      drag.active = true;
      const over = boxAt(event.clientX, event.clientY);
      drag.overBox = over;
      dropBox = over && over !== drag.fromBox ? over : null;
      drag.target = dropBox ? -1 : cellAt(event.clientX, event.clientY, grid);
    }
  }

  function onWindowPointerUp() {
    nativeDrag = null;
    if (nativeDragActive) {
      setTimeout(() => (nativeDragActive = false), 400);
      return;
    }
    if (boxDrag) void finishBoxDrag();
    if (boxResize) void finishBoxResize();
    if (marqueeStart) {
      marqueeStart = null;
      marquee = null;
    }
    if (!drag) return;
    const d = drag;
    drag = null;
    dropBox = null;
    if (!d.active) return;
    // Dropped into another partition box: it leaves the grid (if free) and joins that box.
    if (d.overBox && d.overBox !== d.fromBox) {
      void moveItemToBox(d.id, d.overBox);
      return;
    }
    // Released back inside the same box: nothing to do.
    if (d.fromBox && d.overBox === d.fromBox) return;
    if (!grid) return;
    // Dragged out of a box onto the desktop: returns to the free grid at the drop cell.
    if (d.fromBox) {
      const cell = cellAt(d.x, d.y, grid);
      void pullOutOfBox(d.id, d.fromBox, cell >= 0 ? cell : -1);
      return;
    }
    if (d.target < 0) return;
    const from = ordered.findIndex((i) => i.id === d.id);
    if (from < 0 || from === d.target) return;
    const ids = ordered.map((i) => i.id);
    const length = Math.max(ids.length, d.target + 1);
    while (ids.length < length) ids.push('');
    const moving = ids[from];
    ids[from] = ids[d.target] ?? '';
    ids[d.target] = moving;
    commitOrder(ids);
    toast(ids[from] ? `已与「${ordered.find((i) => i.id === ids[from])?.name ?? ''}」交换位置` : '已移动到空位');
  }

  // ---- context menu: hand it to Explorer's own desktop view ----
  function onContextMenu(event: MouseEvent) {
    event.preventDefault();
    void dismissNativeMenu().catch(() => {});
    // No custom menu: DeskZen's own operations live in the top bar / tray, and the user's
    // normal Windows right-click menu (including third-party extensions) must keep working.
    // The scene window is click-through where there is no icon, but WebView2 still consumes
    // the click, so mirror the selection into Explorer's list view and let it show the menu
    // at the physical cursor position. Right-clicking an unselected icon selects it first,
    // the way Explorer does.
    const el = (event.target as HTMLElement).closest<HTMLElement>('.desk-icon');
    const id = el?.dataset.id;
    if (id && byId.get(id)) {
      if (!selected.includes(id)) selected = [id];
      void forwardContextMenu([...selected], event.screenX, event.screenY);
    } else {
      selected = [];
      void forwardContextMenu([], event.screenX, event.screenY);
    }
  }

  $effect(() => {
    items.length;
    layout();
  });

  // In-page text editors need real keyboard/IME focus, so the scene may briefly activate for
  // them and then returns to non-activatable so clicks never pause the animated wallpaper.
  $effect(() => {
    const editing = !!(renaming || newDialog || groupDialog || boxRenaming);
    void setSceneEditing(editing).catch(() => {});
  });

  onMount(() => {
    layout();
    void refresh();
    void loadState().then((s) => (appState = s)).catch((e) => (error = String(e)));
    const tick = setInterval(() => (now = new Date()), 1000);
    const unlisten: Array<() => void> = [];
    void onStateChanged((s) => (appState = s)).then((f) => unlisten.push(f));
    void onItemsChanged((list) => (allItems = list)).then((f) => unlisten.push(f));
    void onToast(toast).then((f) => unlisten.push(f));
    void onLocateItem((id) => {
      if (!items.some((i) => i.id === id)) return;
      selected = [id];
      toast(`已在桌面定位并选中「${items.find((i) => i.id === id)!.name}」`);
    }).then((f) => unlisten.push(f));
    void listen('tray-toggle', () => void refresh()).then((f) => unlisten.push(f));
    void onPowerState((s) => (powerSaving = s.saving)).then((f) => unlisten.push(f));
    void onSceneKey((e) => {
      const key = keyFromVk(e.vk);
      if (key) applyKey(key, e.ctrl, e.shift);
    }).then((f) => unlisten.push(f));
    // Clicking the desk hands shortcuts to the 1x1 proxy window instead of activating the
    // full-monitor scene (which would pause animated wallpapers as a "full-screen app").
    const onPointerDown = (event: PointerEvent) => {
      if (event.button !== 0) return;
      void dismissNativeMenu().catch(() => {});
      if (renaming || newDialog || groupDialog || boxRenaming) return;
      void claimSceneKeys().catch(() => {});
    };
    window.addEventListener('resize', layout);
    window.addEventListener('pointermove', onWindowPointerMove);
    window.addEventListener('pointerup', onWindowPointerUp);
    window.addEventListener('keydown', onKey);
    window.addEventListener('pointerdown', onPointerDown, true);
    return () => {
      clearInterval(tick);
      unlisten.forEach((f) => f());
      window.removeEventListener('resize', layout);
      window.removeEventListener('pointermove', onWindowPointerMove);
      window.removeEventListener('pointerup', onWindowPointerUp);
      window.removeEventListener('keydown', onKey);
      window.removeEventListener('pointerdown', onPointerDown, true);
    };
  });
  /**
   * An icon request that failed while the shell was still settling would otherwise stay a
   * blank tile for good (an <img> never retries by itself). Bust the URL with a query — the
   * icon protocol ignores the query and keys on the path — and try twice with a short pause.
   */
  function retryIcon(event: Event) {
    const img = event.currentTarget as HTMLImageElement;
    const tries = Number(img.dataset.retry ?? '0');
    if (tries >= 2 || !img.src) return;
    img.dataset.retry = String(tries + 1);
    const base = img.src.split('?')[0];
    window.setTimeout(() => {
      img.src = `${base}?retry=${tries + 1}`;
    }, 350 * (tries + 1));
  }
</script>

<div
  class="scene"
  class:power-saving={powerSaving}
  class:labels-hidden={!appState.settings.show_labels}
  class:ambience-off={!appState.settings.ambience}
  role="listbox"
  aria-multiselectable="true"
  aria-label="桌面图标"
>
  {#snippet iconBody(item: DesktopItem)}
    <div class="icon-tile"><img src={iconUrl(item.icon)} alt="" draggable="false" onerror={retryIcon} /></div>
    <div class="icon-label-wrap">
      {#if renaming?.id === item.id}
        <input
          class="rename-input"
          bind:this={renameInput}
          bind:value={renaming.value}
          aria-label="重命名"
          onkeydown={(e) => {
            if (e.key === 'Enter') {
              e.preventDefault();
              void commitRename();
            }
          }}
          onblur={() => void commitRename()}
          onpointerdown={(e) => e.stopPropagation()}
          ondblclick={(e) => e.stopPropagation()}
          spellcheck="false"
        />
      {:else}
        <div class="icon-label">{item.name}</div>
      {/if}
    </div>
  {/snippet}

  <div class="grid-probe" bind:this={probe}></div>

  <div class="ambience" aria-hidden="true">
    <span class="dust d1"></span><span class="dust d2"></span><span class="dust d3"></span>
    <span class="dust d4"></span><span class="dust d5"></span><span class="dust d6"></span>
    <span class="dust d7"></span><span class="dust d8"></span>
  </div>

  <div class="clock" role="timer" aria-label="桌面时钟">
    <div class="clock-day">{day}</div>
    <div class="clock-row">
      <span>{dateText}</span>
      <span class="clock-rule"></span>
      <span>{timeText}</span>
    </div>
  </div>

  <main
    class="desktop"
    class:flashing={flashing}
    onpointerdown={onDesktopPointerDown}
    oncontextmenu={onContextMenu}
    ondragstart={(event) => event.preventDefault()}
  >
    <!-- M5: desktop partition boxes sit below the free icon layer. -->
    <div class="boxes-layer">
      {#each boxes as box (box.id)}
        {@const contents = boxContents(box)}
        <section
          class="box"
          class:is-collapsed={box.collapsed}
          class:is-drop={dropBox === box.id}
          class:is-moving={boxDrag?.moved && boxDrag.id === box.id}
          data-box-id={box.id}
          style="transform: translate({box.x}px, {box.y}px); width: {box.w}px"
          aria-label={`分区 ${box.name}`}
          onpointerdown={(event) => event.stopPropagation()}
        >
          <header
            class="box-head"
            onpointerdown={(event) => onBoxHeadPointerDown(event, box)}
            ondblclick={(event) => {
              if ((event.target as HTMLElement).closest('button')) return;
              startBoxRename(box);
            }}
          >
            <button
              class="box-collapse"
              type="button"
              aria-label={box.collapsed ? '展开分区' : '收起分区'}
              aria-expanded={!box.collapsed}
              onclick={() => void toggleBoxCollapse(box)}
            >
              <svg viewBox="0 0 10 10" aria-hidden="true">
                <path d={box.collapsed ? 'M2.5 1.5 L7.5 5 L2.5 8.5' : 'M1.5 2.5 L5 7.5 L8.5 2.5'} />
              </svg>
            </button>
            {#if boxRenaming?.id === box.id}
              <input
                class="box-name-input"
                bind:this={boxRenameInput}
                bind:value={boxRenaming.value}
                aria-label="分区名称"
                spellcheck="false"
                onkeydown={(e) => {
                  if (e.key === 'Enter') {
                    e.preventDefault();
                    void commitBoxRename();
                  }
                }}
                onblur={() => void commitBoxRename()}
                onpointerdown={(e) => e.stopPropagation()}
              />
            {:else}
              <span class="box-name" title="双击重命名">{box.name}</span>
            {/if}
            <span class="box-count">{contents.length}</span>
            <button class="box-close" type="button" aria-label="移除分区" onclick={() => void dissolveBox(box)}>
              <svg viewBox="0 0 10 10" aria-hidden="true"><path d="M2 2 L8 8 M8 2 L2 8" /></svg>
            </button>
          </header>
          {#if !box.collapsed}
            <div class="box-body">
              {#if contents.length}
                {#each contents as item (item.id)}
                  {@const dragging = drag?.active && drag.id === item.id}
                  <div
                    class="desk-icon box-icon"
                    class:selected={selected.includes(item.id)}
                    class:dragging={dragging}
                    data-id={item.id}
                    style="transform: translate({dragging ? drag!.x - drag!.startX : 0}px, {dragging ? drag!.y - drag!.startY : 0}px)"
                    role="option"
                    aria-selected={selected.includes(item.id)}
                    tabindex="-1"
                    onpointerdown={(event) => onBoxIconPointerDown(event, item, box.id)}
                    ondblclick={() => openSelection(item)}
                  >
                    {@render iconBody(item)}
                  </div>
                {/each}
              {:else}
                <p class="box-empty">把图标拖进来收纳</p>
              {/if}
            </div>
            <span
              class="box-resize"
              role="presentation"
              aria-hidden="true"
              onpointerdown={(event) => onBoxResizePointerDown(event, box)}
            ></span>
          {/if}
        </section>
      {/each}
    </div>

    <div class="icon-layer">
      {#each ordered as item, index (item.id)}
        {@const pos = posOf(index)}
        {@const on = selected.includes(item.id)}
        {@const dragging = drag?.active && drag.id === item.id}
        <div
          class="desk-icon"
          class:selected={on}
          class:dragging={dragging}
          data-id={item.id}
          style="transform: translate({pos.x + (dragging ? drag!.x - drag!.startX : 0)}px, {pos.y + (dragging ? drag!.y - drag!.startY : 0)}px)"
          role="option"
          aria-selected={on}
          tabindex="-1"
          onpointerdown={(event) => onIconPointerDown(event, item, index)}
          ondblclick={() => openSelection(item)}
        >
          {@render iconBody(item)}
        </div>
      {/each}
    </div>

    {#if drag?.active && grid}
      {@const r = drag.target >= 0 ? rectOfCell(drag.target, grid) : null}
      {@const occupied = drag.target >= 0 ? ordered[drag.target] : undefined}
      {#if r}
        <div
          class="drop-slot"
          class:is-swap={!!occupied && occupied.id !== drag.id}
          style="transform: translate({r.x}px, {r.y}px); width: {r.w}px; height: {r.h}px"
        >
          <span>{occupied && occupied.id !== drag.id ? `与「${occupied.name}」交换` : '松开以放置到此处'}</span>
        </div>
      {/if}
    {/if}

    {#if marquee}
      <div
        class="marquee"
        style="transform: translate({marquee.x}px, {marquee.y}px); width: {marquee.w}px; height: {marquee.h}px"
      ></div>
    {/if}
  </main>

  {#if groupDialog}
    <div class="modal-backdrop" role="presentation" onpointerdown={() => (groupDialog = null)}></div>
    <div class="new-dialog" role="dialog" aria-label="收纳到新分区">
      <h3>收纳到新分区</h3>
      <label>
        分区名称
        <input
          bind:this={groupInput}
          bind:value={groupDialog.value}
          onkeydown={(e) => {
            if (e.key === 'Enter') {
              e.preventDefault();
              void commitGroup();
            }
          }}
          spellcheck="false"
        />
      </label>
      <p class="dialog-hint">选中项会进入新分区，之后可继续把图标拖进来或拖出去。</p>
      <div class="dialog-actions">
        <button onclick={() => (groupDialog = null)}>取消</button>
        <button class="primary" onclick={() => void commitGroup()}>创建分区</button>
      </div>
    </div>
  {/if}

  {#if newDialog}
    <div class="modal-backdrop" role="presentation" onpointerdown={() => (newDialog = null)}></div>
    <div class="new-dialog" role="dialog" aria-label="新建桌面项">
      <h3>
        {newDialog.kind === 'folder'
          ? '新建文件夹'
          : newDialog.kind === 'text'
            ? '新建文本文档'
            : '新建快捷方式'}
      </h3>
      <label>
        名称
        <input
          bind:this={newInput}
          bind:value={newDialog.value}
          onkeydown={(e) => {
            if (e.key === 'Enter') {
              e.preventDefault();
              void commitNew();
            }
          }}
          spellcheck="false"
        />
      </label>
      {#if newDialog.kind === 'shortcut'}
        <label>目标路径（可选）<input bind:value={newDialog.target} spellcheck="false" /></label>
      {/if}
      <div class="dialog-actions">
        <button onclick={() => (newDialog = null)}>取消</button>
        <button class="primary" onclick={() => void commitNew()}>创建</button>
      </div>
    </div>
  {/if}

  <div class="toast-stack" aria-live="polite">
    {#each toasts as t (t.id)}
      <div class="toast"><span class="toast-ic">✦</span><span class="toast-msg">{t.text}</span></div>
    {/each}
  </div>

  <button class="debug-toggle" onclick={() => (debugOpen = !debugOpen)}>M0</button>
  {#if debugOpen}
    <div class="debug-panel">
      <h3>M0 / M1 技术验证</h3>
      <dl>
        <dt>桌面代际</dt><dd>{status?.generation ?? '-'}</dd>
        <dt>桌面宿主</dt><dd>{status?.hostKind ?? '-'} {status?.host ?? ''}</dd>
        <dt>桌面项</dt><dd>{items.length}</dd>
        <dt>原生图标隐藏</dt><dd>{String(nativeHidden)}</dd>
        <dt>由 DeskZen 隐藏</dt><dd>{String(status?.hiddenByUs)}</dd>
      </dl>
      <div class="row">
        <button onclick={() => void refresh()}>刷新</button>
        <button disabled={nativeHidden} onclick={() => void toggleNative(true)}>隐藏原生图标</button>
        <button disabled={!nativeHidden} onclick={() => void toggleNative(false)}>显示原生图标</button>
        <button class="danger" onclick={() => void quit()}>退出 DeskZen</button>
      </div>
      {#if error}<div class="error">{error}</div>{/if}
    </div>
  {/if}
</div>
