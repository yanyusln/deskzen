// The icon grid: cell size comes from the design's CSS variables, items fill top to bottom
// then column by column, the way Explorer arranges desktop icons.

export interface GridMetrics {
  left: number;
  top: number;
  cellW: number;
  cellH: number;
  rows: number;
}

/** Space kept free under the grid for the taskbar, until the work area is known exactly. */
const BOTTOM_PAD = 72;

export function measureGrid(probe: HTMLElement, viewportHeight: number): GridMetrics {
  const style = getComputedStyle(probe);
  const left = parseFloat(style.left);
  const top = parseFloat(style.top);
  const cellW = probe.offsetWidth;
  const cellH = probe.offsetHeight;
  const usable = Math.max(cellH, viewportHeight - top - BOTTOM_PAD);
  return { left, top, cellW, cellH, rows: Math.max(1, Math.floor(usable / cellH)) };
}

export function cellOf(index: number, grid: GridMetrics): { x: number; y: number } {
  const col = Math.floor(index / grid.rows);
  const row = index % grid.rows;
  return { x: grid.left + col * grid.cellW, y: grid.top + row * grid.cellH };
}

/** Grid cell under a viewport point, or -1 if the point is outside the grid. */
export function cellAt(px: number, py: number, grid: GridMetrics): number {
  const col = Math.floor((px - grid.left) / grid.cellW);
  const row = Math.floor((py - grid.top) / grid.cellH);
  if (col < 0 || row < 0 || row >= grid.rows) return -1;
  return col * grid.rows + row;
}

export function rectOfCell(index: number, grid: GridMetrics) {
  const { x, y } = cellOf(index, grid);
  return { x, y, w: grid.cellW, h: grid.cellH };
}
