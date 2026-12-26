// Typed calls into DeskZen's Rust side. Nothing here knows about Win32.

import { invoke } from '@tauri-apps/api/core';
import { emit, listen, type UnlistenFn } from '@tauri-apps/api/event';

export interface DesktopItem {
  /** Stable key: the path, or the Shell item ID for virtual items such as the Recycle Bin. */
  id: string;
  name: string;
  path?: string;
  is_folder: boolean;
  is_filesystem: boolean;
  is_shortcut: boolean;
  /** File name under the icon scheme. */
  icon: string;
}

export interface DesktopStatus {
  generation: string;
  host: string | null;
  hostKind: string | null;
  nativeIconsHidden: boolean;
  hiddenByUs: boolean;
}

/** M5: a desktop partition box holding selected icons. */
export interface PartitionBox {
  id: string;
  name: string;
  items: string[];
  x: number;
  y: number;
  w: number;
  collapsed: boolean;
}

export interface Layout {
  order: string[];
  pinned: string[];
  boxes: PartitionBox[];
  desktop_hidden: string[];
}

export interface Settings {
  show_labels: boolean;
  ambience: boolean;
}

export interface State {
  layout: Layout;
  settings: Settings;
}

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** M3: one item's category assignment from the local rule engine. */
export interface Assignment {
  id: string;
  category: string;
}

export const isDemo = () => invoke<boolean>('is_demo');

export const getCategories = () => invoke<Assignment[]>('get_categories');
/** `category = null` clears the override and hands the item back to the rules. */
export const setCategoryOverride = (id: string, category: string | null) =>
  invoke<Assignment[]>('set_category_override', { id, category });
export const onCategoriesChanged = (cb: (list: Assignment[]) => void): Promise<UnlistenFn> =>
  listen<Assignment[]>('categories-changed', (e) => cb(e.payload));

export const listItems = () => invoke<DesktopItem[]>('list_items');
export const launchItem = (id: string) => invoke<void>('launch', { id });
export const desktopStatus = () => invoke<DesktopStatus>('desktop_status');
export const nativeIconsHidden = () => invoke<boolean>('native_icons_hidden');
export const setNativeIcons = (hidden: boolean) => invoke<boolean>('set_native_icons', { hidden });

export const loadState = () => invoke<State>('load_state');
export const saveLayout = (order: string[], pinned?: string[]) =>
  invoke<void>('save_layout', { order, pinned });
export const saveSettings = (settings: Settings) => invoke<void>('save_settings', { settings });
/** M5: persist desktop partition boxes (their items leave the free grid order on the Rust side). */
export const saveBoxes = (boxes: PartitionBox[]) => invoke<void>('save_boxes', { boxes });
export const arrangeDesktop = (mode: 'standard' | 'type') =>
  invoke<string[]>('arrange_desktop', { mode });
export const refreshDesktop = () => invoke<DesktopItem[]>('refresh_desktop');

/** M2: real file operations. `rename_item` returns the new id (renames change the path). */
export const renameItem = (id: string, newName: string) =>
  invoke<string>('rename_item', { id, newName });
export const deleteItems = (ids: string[]) => invoke<number>('delete_items', { ids });
export const createItem = (kind: 'folder' | 'text' | 'shortcut', name: string, target?: string) =>
  invoke<string>('create_item', { kind, name, target });
export const autostartEnabled = () => invoke<boolean>('autostart_enabled');
export const setAutostart = (enabled: boolean) => invoke<boolean>('set_autostart', { enabled });

/** Tell Rust which parts of the dock window are solid; the rest lets clicks through. */
export const setDockHitRegions = (regions: Rect[]) => invoke<void>('dock_set_hit_regions', { regions });
/** Expand the capsule (or shrink back to the arch-shaped peek) on the Rust side. */
export const setDockExpanded = (expanded: boolean, panel = false, drawer = false) =>
  invoke<void>('dock_set_expanded', { expanded, panel, drawer });
export const setDockPanel = (open: boolean) => invoke<void>('dock_set_panel', { open });
export const quit = () => invoke<void>('quit');
/** M4: restore Explorer's icons if a previous exit left them hidden. */
export const repairDesktopIcons = () => invoke<boolean>('repair_desktop_icons');
/** Hand a right-click to Explorer's desktop view so the real Windows context menu shows up
 *  for `ids` (empty = the desktop background). Explorer reads the cursor position itself. */
export const forwardContextMenu = (ids: string[], x: number, y: number) =>
  invoke<boolean>('forward_context_menu', { ids, x: Math.round(x), y: Math.round(y) });
/** Dismiss a lingering Explorer desktop menu when clicking back onto the desk. */
export const dismissNativeMenu = () => invoke<void>('dismiss_native_menu');
/** Start a native Windows OLE drag for the selected desktop items. */
export const beginNativeDrag = (
  ids: string[],
  recycleRect: [number, number, number, number] | null,
) => invoke<boolean>('begin_native_drag', { ids, recycleRect });

/** Send keyboard focus to the tiny key proxy (1x1), not to the full-screen scene window: that
 *  would look like a full-screen app to Wallpaper Engine and pause the wallpaper. */
export const claimSceneKeys = () => invoke<boolean>('scene_claim_keys');

/** While an in-page text editor needs typing/IME, the scene briefly takes the real foreground. */
export const setSceneEditing = (editing: boolean) => invoke<void>('scene_set_editing', { editing });

/** Shortcut keys forwarded from the key proxy (raw Windows virtual-key codes). */
export interface SceneKeyEvent {
  vk: number;
  ctrl: boolean;
  shift: boolean;
  alt: boolean;
}

export const onSceneKey = (cb: (e: SceneKeyEvent) => void): Promise<UnlistenFn> =>
  listen<SceneKeyEvent>('scene-key', (e) => cb(e.payload));

export const onStateChanged = (cb: (state: State) => void): Promise<UnlistenFn> =>
  listen<State>('state-changed', (e) => cb(e.payload));
export const onItemsChanged = (cb: (items: DesktopItem[]) => void): Promise<UnlistenFn> =>
  listen<DesktopItem[]>('items-changed', (e) => cb(e.payload));
export const emitOpenSettings = () => emit('open-settings');
export const onOpenSettings = (cb: () => void): Promise<UnlistenFn> =>
  listen('open-settings', () => cb());
export const emitLocateItem = (id: string) => emit('locate-item', id);
export const onLocateItem = (cb: (id: string) => void): Promise<UnlistenFn> =>
  listen<string>('locate-item', (e) => cb(e.payload));
export const emitToast = (text: string) => emit('dz-toast', text);
export const onToast = (cb: (text: string) => void): Promise<UnlistenFn> =>
  listen<string>('dz-toast', (e) => cb(e.payload));

/** M4: Rust tells both windows to pause animations when hidden or a full-screen app runs. */
export interface PowerState {
  saving: boolean;
  fullscreen: boolean;
}
export const onPowerState = (cb: (state: PowerState) => void): Promise<UnlistenFn> =>
  listen<PowerState>('power-state', (e) => cb(e.payload));

/** Icons are served by a custom scheme; on Windows it is reachable as `http://<scheme>.localhost`.
 *  The `v` query busts WebView2's persisted HTTP cache whenever extraction changes (the
 *  protocol keys on the path and ignores the query); v2 = PerMonitorV2 icon fix. */
const ICON_VERSION = 2;
export const iconUrl = (icon: string) => `http://deskzen-icon.localhost/${icon}.png?v=${ICON_VERSION}`;
