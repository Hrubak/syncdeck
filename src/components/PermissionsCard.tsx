import { useState } from "react";
import clsx from "clsx";
import { AlertTriangle, KeyRound, Lock, RefreshCw, Users } from "lucide-react";
import { api } from "../api";
import { Button, Card, PathText } from "./ui";
import { KIND_INFO, principalName, summarize } from "../lib/permissions";
import { fmtDateTime } from "../lib/format";
import type { AclEntry, FolderAcl, PermissionReport, Principal, PrincipalKind } from "../lib/types";

/** Source share definition, share permissions and NTFS permissions. Read-only report. */
export function PermissionsCard({ migrationId }: { migrationId: string }) {
  const [report, setReport] = useState<PermissionReport | null>(null);
  const [subfolders, setSubfolders] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const scan = async () => {
    setBusy(true);
    setError(null);
    try {
      setReport(await api.migrationPermissions(migrationId, subfolders));
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Card
      title="Permissions"
      actions={
        <div className="flex items-center gap-3">
          <label className="flex items-center gap-1.5 text-[12px] text-fg-2 cursor-pointer">
            <input type="checkbox" checked={subfolders} disabled={busy} onChange={(e) => setSubfolders(e.target.checked)} />
            Include first-level subfolders
          </label>
          <Button size="sm" variant={report ? "ghost" : "primary"} icon={<RefreshCw size={13} className={busy ? "animate-spin" : undefined} />} onClick={scan} disabled={busy}>
            {report ? "Scan again" : "Scan permissions"}
          </Button>
        </div>
      }
    >
      <p className="text-[12.5px] text-fg-2 mb-3">
        Reads the source share and its NTFS permissions so you can plan the new share. Read-only: nothing is changed on either server. Grant access through AD groups; anything else is called out below.
      </p>
      {busy && <div className="text-[12.5px] text-fg-2">Reading share and permissions… this can take a minute on a large ACL or a distant server.</div>}
      {error && <div className="text-[12px] text-crit selectable">{error}</div>}
      {report && !busy && <Report r={report} />}
    </Card>
  );
}

function Report({ r }: { r: PermissionReport }) {
  const s = summarize(r);
  const calloutKinds = (Object.keys(s.byKind) as PrincipalKind[]).filter((k) => KIND_INFO[k].tone === "callout");
  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-center gap-2 text-[12px]">
        <span className="inline-flex items-center gap-1.5 rounded-md px-2 py-1 bg-accent-soft text-accent font-medium">
          <Users size={13} /> {s.groups.length} AD group{s.groups.length === 1 ? "" : "s"}
        </span>
        {calloutKinds.map((k) => (
          <span key={k} className="rounded-md px-2 py-1 bg-[color-mix(in_srgb,var(--s-warn)_14%,transparent)] text-warn-text font-medium">
            {s.byKind[k]} {KIND_INFO[k].label.toLowerCase()}
            {s.byKind[k] === 1 ? "" : "s"}
          </span>
        ))}
        <span className="ml-auto text-fg-3">Scanned {fmtDateTime(r.scannedAt)}</span>
      </div>

      {s.callouts.length > 0 && (
        <div className="flex items-start gap-2 rounded-md px-3 py-2 text-[12px] bg-[color-mix(in_srgb,var(--s-warn)_14%,transparent)] text-warn-text">
          <AlertTriangle size={14} className="mt-0.5 shrink-0" />
          <div>
            <div className="font-medium mb-1">Not granted through an AD group</div>
            <ul className="space-y-0.5">
              {s.callouts.map((p) => (
                <li key={p.sid ?? p.name}>
                  <span className="font-mono selectable">{principalName(p)}</span> — {KIND_INFO[p.kind].hint}
                </li>
              ))}
            </ul>
          </div>
        </div>
      )}

      <section>
        <h3 className="text-[12px] font-semibold uppercase tracking-wider text-fg-3 mb-2">Share</h3>
        {r.shareError && <ErrorLine>{r.shareError}</ErrorLine>}
        {r.share && (
          <>
            <dl className="grid grid-cols-[180px_1fr] gap-y-1.5 text-[13px] mb-3">
              <dt className="text-fg-2">Share name</dt>
              <dd className="font-mono selectable">
                \\{r.server}\{r.share.name}
              </dd>
              <dt className="text-fg-2">Path on {r.server}</dt>
              <dd className="min-w-0">{r.share.path ? <PathText path={r.share.path} /> : <span className="text-fg-3">unknown</span>}</dd>
              {r.share.description && (
                <>
                  <dt className="text-fg-2">Description</dt>
                  <dd>{r.share.description}</dd>
                </>
              )}
            </dl>
            <Table head={["Principal", "Type", "Access", "Share permission"]}>
              {r.shareAccess.map((a, i) => (
                <tr key={i} className="border-t border-line">
                  <PrincipalCell p={a.principal} />
                  <KindCell p={a.principal} />
                  <AllowCell allow={a.allow} />
                  <td className="py-1.5 pr-3">{a.right}</td>
                </tr>
              ))}
            </Table>
          </>
        )}
      </section>

      <section>
        <h3 className="text-[12px] font-semibold uppercase tracking-wider text-fg-3 mb-2">NTFS permissions</h3>
        {r.folderError && <ErrorLine>{r.folderError}</ErrorLine>}
        {r.folder && <FolderView f={r.folder} />}
      </section>

      {r.includeSubfolders && r.folder && (
        <section>
          <h3 className="text-[12px] font-semibold uppercase tracking-wider text-fg-3 mb-2">First-level subfolders</h3>
          <div className="text-[12px] text-fg-2 mb-2">
            {r.subfoldersScanned.toLocaleString()} checked{r.subfoldersTruncated ? " (stopped at the limit)" : ""}.{" "}
            {r.subfolders.length === 0 ? "All of them only inherit from the share folder." : `${r.subfolders.length} differ from what they inherit; only their explicit entries are shown.`}
          </div>
          <div className="space-y-4">
            {r.subfolders.map((f) => (
              <div key={f.path} className="rounded-md border border-line p-3">
                <FolderView f={f} sub />
              </div>
            ))}
          </div>
        </section>
      )}
    </div>
  );
}

function FolderView({ f, sub }: { f: FolderAcl; sub?: boolean }) {
  return (
    <div className="space-y-2">
      <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-[12.5px]">
        <span className="min-w-0 font-medium">
          <PathText path={f.path} />
        </span>
        {f.protected ? (
          <span className="inline-flex items-center gap-1 text-warn-text">
            <Lock size={12} /> Inheritance disabled
          </span>
        ) : (
          <span className="text-fg-3">Inherits from parent</span>
        )}
        {f.owner && (
          <span className="inline-flex items-center gap-1 text-fg-2">
            <KeyRound size={12} /> Owner <span className="font-mono">{principalName(f.owner)}</span>
          </span>
        )}
      </div>
      {f.error && <ErrorLine>{f.error}</ErrorLine>}
      {f.entries.length > 0 && (
        <Table head={["Principal", "Type", "Access", "Rights", "Applies to", sub ? "" : "Inherited"]}>
          {f.entries.map((e, i) => (
            <EntryRow key={i} e={e} sub={sub} />
          ))}
        </Table>
      )}
    </div>
  );
}

function EntryRow({ e, sub }: { e: AclEntry; sub?: boolean }) {
  return (
    <tr className="border-t border-line">
      <PrincipalCell p={e.principal} />
      <KindCell p={e.principal} />
      <AllowCell allow={e.allow} />
      <td className="py-1.5 pr-3 whitespace-nowrap">{e.rights}</td>
      <td className="py-1.5 pr-3 text-fg-2">{e.appliesTo}</td>
      <td className="py-1.5 pr-3 text-fg-3">{sub ? "" : e.inherited ? "yes" : "no"}</td>
    </tr>
  );
}

function Table({ head, children }: { head: string[]; children: React.ReactNode }) {
  return (
    <div className="overflow-x-auto">
      <table className="w-full text-[12.5px]">
        <thead>
          <tr className="text-left text-[11px] uppercase tracking-wider text-fg-3">
            {head.map((h, i) => (
              <th key={i} className="font-semibold pb-1.5 pr-3">
                {h}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>{children}</tbody>
      </table>
    </div>
  );
}

function PrincipalCell({ p }: { p: Principal }) {
  const tone = KIND_INFO[p.kind].tone;
  return (
    <td className={clsx("py-1.5 pr-3 font-mono selectable break-all", tone === "group" && "font-semibold", tone === "neutral" && "text-fg-2")} title={p.sid ?? undefined}>
      {principalName(p)}
      {p.kind === "orphaned" && p.name && p.sid && <div className="text-[11px] text-fg-3">{p.sid}</div>}
    </td>
  );
}

function KindCell({ p }: { p: Principal }) {
  const k = KIND_INFO[p.kind];
  return (
    <td className="py-1.5 pr-3 whitespace-nowrap" title={k.hint}>
      <span
        className={clsx(
          "inline-block rounded px-1.5 py-0.5 text-[11px] font-medium",
          k.tone === "group" && "bg-accent-soft text-accent",
          k.tone === "callout" && "bg-[color-mix(in_srgb,var(--s-warn)_16%,transparent)] text-warn-text",
          k.tone === "neutral" && "bg-surface-3 text-fg-2",
        )}
      >
        {k.label}
      </span>
    </td>
  );
}

function AllowCell({ allow }: { allow: boolean }) {
  return <td className={clsx("py-1.5 pr-3", allow ? "text-fg-2" : "text-crit font-medium")}>{allow ? "Allow" : "Deny"}</td>;
}

function ErrorLine({ children }: { children: React.ReactNode }) {
  return (
    <div className="flex items-start gap-2 rounded-md px-3 py-2 mb-2 text-[12px] bg-[color-mix(in_srgb,var(--s-crit)_12%,transparent)] text-crit">
      <AlertTriangle size={14} className="mt-0.5 shrink-0" />
      <div className="selectable">{children}</div>
    </div>
  );
}
