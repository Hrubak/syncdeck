import type { SmbCredential } from "./types";

/** Lower-case `\\server\share` for a UNC path (also `\\?\UNC\...`), or null. Mirrors `smb::share_root` in Rust. */
export function shareRoot(path: string): string | null {
  const p = path.trim().replace(/\//g, "\\");
  let rest: string;
  if (p.toLowerCase().startsWith("\\\\?\\unc\\")) rest = p.slice(8);
  else if (p.startsWith("\\\\")) rest = p.slice(2);
  else return null;
  const [server, share] = rest.split("\\").filter(Boolean);
  if (!server || !share || server === "?" || server === ".") return null;
  return `\\\\${server}\\${share}`.toLowerCase();
}

/** The saved credential whose share contains `path`. */
export function findCredential(creds: SmbCredential[], path: string): SmbCredential | undefined {
  const root = shareRoot(path);
  return root ? creds.find((c) => shareRoot(c.root) === root) : undefined;
}
