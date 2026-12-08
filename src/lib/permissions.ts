// Presentation rules for the migration permission report (slice 2). Read-only.
import type { PermissionReport, Principal, PrincipalKind } from "./types";

export type KindTone = "group" | "callout" | "neutral";

export const KIND_INFO: Record<PrincipalKind, { label: string; tone: KindTone; hint: string }> = {
  domainGroup: { label: "AD group", tone: "group", hint: "Domain group: grant permissions to these." },
  domainUser: { label: "User", tone: "callout", hint: "Individual domain user. Better granted through an AD group." },
  computer: { label: "Computer", tone: "callout", hint: "Computer account in AD." },
  localGroup: { label: "Local group", tone: "callout", hint: "Group local to the old server. Its SID does not exist on the new server." },
  localUser: { label: "Local user", tone: "callout", hint: "User local to the old server. Its SID does not exist on the new server." },
  builtin: { label: "Built-in", tone: "neutral", hint: "Built-in group (same SID on every server)." },
  wellKnown: { label: "System", tone: "neutral", hint: "Well-known identity such as SYSTEM, CREATOR OWNER or Everyone." },
  orphaned: { label: "Orphaned SID", tone: "callout", hint: "The account no longer exists (deleted, or from an old domain)." },
  unknown: { label: "Unknown type", tone: "callout", hint: "Name resolved, but the account type could not be read from AD." },
};

export function principalName(p: Principal): string {
  return p.name || p.sid || "(unknown)";
}

/** Every principal in the report, once each (by SID, else name). */
export function uniquePrincipals(r: PermissionReport): Principal[] {
  const all: Principal[] = [
    ...r.shareAccess.map((a) => a.principal),
    ...(r.folder?.entries ?? []).map((e) => e.principal),
    ...r.subfolders.flatMap((f) => f.entries.map((e) => e.principal)),
  ];
  const seen = new Map<string, Principal>();
  for (const p of all) {
    const key = (p.sid || p.name || "").toLowerCase();
    if (!seen.has(key)) seen.set(key, p);
  }
  return [...seen.values()];
}

export interface PermissionSummary {
  groups: Principal[];
  /** Users, computers, local accounts, orphaned SIDs and unknown types: worth a look. */
  callouts: Principal[];
  byKind: Partial<Record<PrincipalKind, number>>;
}

export function summarize(r: PermissionReport): PermissionSummary {
  const ps = uniquePrincipals(r);
  const byKind: Partial<Record<PrincipalKind, number>> = {};
  for (const p of ps) byKind[p.kind] = (byKind[p.kind] ?? 0) + 1;
  return {
    groups: ps.filter((p) => p.kind === "domainGroup"),
    callouts: ps.filter((p) => KIND_INFO[p.kind].tone === "callout"),
    byKind,
  };
}
