import type { FileDto } from "./types";

/** One rendered row: a folder or a file, already flattened depth-first. */
export interface TreeRow {
  key: string;
  name: string;
  depth: number;
  folder: boolean;
  /** A folder sum of its files; a file's own size. */
  size: number;
  /** File indices below this row (one for a file). */
  indices: number[];
}

export interface TreeSort {
  key: "name" | "size";
  direction: "asc" | "desc";
}

interface Folder {
  name: string;
  path: string;
  folders: Map<string, Folder>;
  files: TreeRow[];
}

const DEFAULT_SORT: TreeSort = { key: "name", direction: "asc" };

export function splitPath(path: string): string[] {
  return path.replace(/\\/g, "/").split("/").filter(Boolean);
}

function compareNamed(
  left: { name: string; size: number },
  right: { name: string; size: number },
  sort: TreeSort,
): number {
  const order = sort.direction === "asc" ? 1 : -1;
  if (sort.key === "size") {
    const difference = left.size - right.size;
    if (difference !== 0) return difference * order;
  }
  // Name stays the tiebreak, so equal sizes still render predictably.
  return left.name.localeCompare(right.name, "pl");
}

/**
 * Builds the dialog tree from the flat file list libtorrent returns.
 * Folders come before files; within each group the caller's sort applies.
 */
export function buildFileTree(files: FileDto[], sort: TreeSort = DEFAULT_SORT): TreeRow[] {
  const root: Folder = { name: "", path: "", folders: new Map(), files: [] };
  for (const file of files) {
    const parts = splitPath(file.path);
    const name = parts.pop() ?? `plik-${file.index}`;
    let folder = root;
    for (const part of parts) {
      let child = folder.folders.get(part);
      if (!child) {
        child = {
          name: part,
          path: folder.path ? `${folder.path}/${part}` : part,
          folders: new Map(),
          files: [],
        };
        folder.folders.set(part, child);
      }
      folder = child;
    }
    folder.files.push({
      key: `f:${file.index}`,
      name,
      depth: 0,
      folder: false,
      size: file.size,
      indices: [file.index],
    });
  }
  return buildRows(root, 0, sort).rows;
}

function buildRows(
  folder: Folder,
  depth: number,
  sort: TreeSort,
): { rows: TreeRow[]; size: number; indices: number[] } {
  const rows: TreeRow[] = [];
  let size = 0;
  const indices: number[] = [];
  const builtFolders = [...folder.folders.values()].map((child) => ({
    child,
    built: buildRows(child, depth + 1, sort),
  }));
  builtFolders.sort((left, right) =>
    compareNamed(
      { name: left.child.name, size: left.built.size },
      { name: right.child.name, size: right.built.size },
      sort,
    ),
  );
  for (const { child, built } of builtFolders) {
    rows.push({
      key: `d:${child.path}`,
      name: child.name,
      depth,
      folder: true,
      size: built.size,
      indices: built.indices,
    });
    rows.push(...built.rows);
    size += built.size;
    indices.push(...built.indices);
  }
  const files = [...folder.files].sort((left, right) => compareNamed(left, right, sort));
  for (const file of files) {
    rows.push({ ...file, depth });
    size += file.size;
    indices.push(file.indices[0]);
  }
  indices.sort((left, right) => left - right);
  return { rows, size, indices };
}

/** Hides the descendants of every collapsed folder while keeping depth-first order. */
export function visibleTreeRows(rows: TreeRow[], collapsed: ReadonlySet<string>): TreeRow[] {
  const visible: TreeRow[] = [];
  let hiddenBelow: number | null = null;
  for (const row of rows) {
    if (hiddenBelow !== null) {
      if (row.depth > hiddenBelow) continue;
      hiddenBelow = null;
    }
    visible.push(row);
    if (row.folder && collapsed.has(row.key)) hiddenBelow = row.depth;
  }
  return visible;
}

/** D2: the dialog starts with every file selected. */
export function defaultSelection(files: FileDto[]): number[] {
  return files
    .map((file) => file.index)
    .sort((left, right) => left - right);
}

export function folderSelectionState(
  row: TreeRow,
  selected: number[],
): "all" | "none" | "partial" {
  const chosen = row.indices.filter((index) => selected.includes(index)).length;
  if (chosen === 0) return "none";
  if (chosen === row.indices.length) return "all";
  return "partial";
}

export function toggleIndices(selected: number[], indices: number[], checked: boolean): number[] {
  const next = new Set(selected);
  for (const index of indices) {
    if (checked) next.add(index);
    else next.delete(index);
  }
  return [...next].sort((left, right) => left - right);
}

export function selectedBytes(files: FileDto[], selected: number[]): number {
  const chosen = new Set(selected);
  return files.reduce((sum, file) => sum + (chosen.has(file.index) ? file.size : 0), 0);
}

/**
 * The file indices covered by a group of highlighted rows. Folders contribute
 * all their descendants, and overlapping rows are counted once.
 */
export function indicesForRows(rows: TreeRow[], keys: ReadonlySet<string>): number[] {
  const chosen = new Set<number>();
  for (const row of rows) {
    if (!keys.has(row.key)) continue;
    for (const index of row.indices) chosen.add(index);
  }
  return [...chosen].sort((left, right) => left - right);
}
