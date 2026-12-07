import type { JobDraft, RunKind } from "./types";

export const SYSTEM_FOLDERS = ["$RECYCLE.BIN", "System Volume Information", "RECYCLER", "$WINDOWS.~BT", "Config.Msi"];

export function cleanRoot(p: string): string {
  let s = p.trim().replace(/\//g, "\\");
  while (s.endsWith("\\") && !(s.length === 3 && s[1] === ":")) s = s.slice(0, -1);
  if (s.length === 3 && s.endsWith("\\")) s += ".";
  return s;
}

/** Display-only mirror of src-tauri/src/engine/robocopy/args.rs (the Rust side is authoritative). */
export function robocopyArgs(job: JobDraft, kind: RunKind): string[] {
  const a: string[] = [cleanRoot(job.source) || "<source>", cleanRoot(job.destination) || "<destination>"];
  const f = job.filters;
  const o = job.options;
  if (f.includeMasks.length) a.push(...f.includeMasks);
  a.push(job.mode === "mirror" ? "/MIR" : "/E");
  if (kind === "preview") a.push("/L");
  a.push(o.copySecurity ? "/COPY:DATSO" : o.copyAttributes ? "/COPY:DAT" : "/COPY:D");
  a.push(o.copyAttributes ? "/DCOPY:DAT" : "/DCOPY:T");
  if (o.backupMode) a.push("/ZB");
  if (o.threads > 1 && kind === "execute") a.push(`/MT:${o.threads}`);
  a.push(`/R:${o.retries}`, `/W:${o.waitSeconds}`);
  const xa = (f.excludeHidden ? "H" : "") + (f.excludeSystem ? "S" : "");
  if (xa) a.push(`/XA:${xa}`);
  if (f.excludeFiles.length) a.push("/XF", ...f.excludeFiles);
  const xd = [...f.excludeDirs, ...(f.excludeSystemFolders ? SYSTEM_FOLDERS : [])];
  if (xd.length) a.push("/XD", ...xd);
  a.push("/BYTES", "/FP", "/NJH");
  if (o.logLevel === "verbose") a.push("/V");
  return a;
}

export function quoteArg(s: string): string {
  return /[\s&]/.test(s) ? `"${s}"` : s;
}

/** Display-only mirror of `describe` in src-tauri/src/engine/sharepoint/mod.rs. */
export function sharepointCommandLine(job: JobDraft, kind: RunKind): string {
  const f = job.filters;
  const a: string[] = ["sharepoint-upload", `"${cleanRoot(job.source) || "<source>"}"`, `"${job.destination.trim() || "<SharePoint folder>"}"`];
  a.push(job.mode === "mirror" ? "/MIR" : "/E");
  if (kind === "preview") a.push("/L");
  a.push(...f.includeMasks.filter((m) => m.trim()));
  const xa = (f.excludeHidden ? "H" : "") + (f.excludeSystem ? "S" : "");
  if (xa) a.push(`/XA:${xa}`);
  const xf = f.excludeFiles.filter((m) => m.trim());
  if (xf.length) a.push("/XF", ...xf);
  const xd = [...f.excludeDirs.filter((m) => m.trim()), ...(f.excludeSystemFolders ? SYSTEM_FOLDERS : [])];
  if (xd.length) a.push("/XD", ...xd);
  if (kind === "execute") a.push(`/PARALLEL:${Math.min(8, Math.max(1, job.options.threads))}`);
  a.push(`/R:${Math.min(10, job.options.retries)}`);
  return a.join(" ");
}

export function commandLine(job: JobDraft, kind: RunKind): string {
  if (job.sharepoint) return sharepointCommandLine(job, kind);
  return "robocopy " + robocopyArgs(job, kind).map(quoteArg).join(" ");
}
