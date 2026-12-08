import type { ActionClass } from "./types";

export interface ClassMeta {
  label: string;
  short: string;
  color: string;
  description: string;
}

/** Fixed order and colors per action class; color follows the class, never its rank. */
export const CLASS_META: Record<ActionClass, ClassMeta> = {
  new: { label: "New", short: "NEW", color: "var(--c-new)", description: "Exists only in source" },
  newer: { label: "Newer", short: "NEWER", color: "var(--c-newer)", description: "Source is newer than destination" },
  changed: { label: "Changed", short: "CHG", color: "var(--c-changed)", description: "Same timestamp, different size" },
  modified: { label: "Modified", short: "MOD", color: "var(--c-modified)", description: "Same size and timestamp, different change time (compared when copying permissions)" },
  older: { label: "Older", short: "OLDER", color: "var(--c-older)", description: "Source is older than destination (overwritten)" },
  extra: { label: "Extra", short: "EXTRA", color: "var(--c-extra)", description: "Only in destination (deleted by mirror)" },
  failed: { label: "Failed", short: "FAIL", color: "var(--s-crit)", description: "Could not be copied" },
  newDir: { label: "New dir", short: "DIR+", color: "var(--c-new)", description: "Directory created" },
  extraDir: { label: "Extra dir", short: "DIR-", color: "var(--c-extra)", description: "Directory only in destination" },
  mismatch: { label: "Mismatch", short: "HASH≠", color: "var(--s-crit)", description: "Copied, but the hash check after the copy found different content" },
};

export const CHART_CLASSES: ActionClass[] = ["new", "newer", "changed", "modified", "older", "extra"];
