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

interface Folder {
  name: string;
  path: string;
  folders: Map<string, Folder>;
  files: TreeRow[];
}

export function splitPath(path: string): string[] {
  return path.replace(/\\/g, "/").split("/").filter(Boolean);
}

/**
 * Builds the dialog tree from the flat file list libtorrent returns.
 * Folders come before files and both are sorted by name, so the same torrent
 * always renders in the same order.
 */
export function buildFileTree(files: FileDto[]): TreeRow[] {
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
  return buildRows(root, 0).rows;
}

function buildRows(folder: Folder, depth: number): { rows: TreeRow[]; size: number; indices: number[] } {
  const rows: TreeRow[] = [];
  let size = 0;
  const indices: number[] = [];
  const folders = [...folder.folders.values()].sort((left, right) =>
    left.name.localeCompare(right.name),
  );
  for (const child of folders) {
    const built = buildRows(child, depth + 1);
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
  const files = [...folder.files].sort((left, right) => left.name.localeCompare(right.name));
  for (const file of files) {
    rows.push({ ...file, depth });
    size += file.size;
    indices.push(file.indices[0]);
  }
  indices.sort((left, right) => left - right);
  return { rows, size, indices };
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
