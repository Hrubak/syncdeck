import { useState } from "react";
import clsx from "clsx";
import { AlertTriangle, CheckCircle2, RefreshCw, XCircle } from "lucide-react";
import { api } from "../api";
import { Button, Card, PathText } from "./ui";
import { fmtDateTime } from "../lib/format";
import type { DfsrMemberRole, Migration, NamespaceReport } from "../lib/types";

const ROLE_LABEL: Record<DfsrMemberRole, string> = { this: "This server", old: "Old server", other: "Other server" };

/** DFS namespace folder targets for the migration's namespace folder. Read-only report. */
export function NamespaceCard({ migration, onChange }: { migration: Migration; onChange: (m: Migration) => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const r = migration.namespaceReport;
  const ns = migration.namespacePath?.trim();

  const check = async () => {
    setBusy(true);
    setError(null);
    try {
      onChange(await api.migrationNamespaceCheck(migration.id));
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Card
      title="DFS Namespace"
      actions={
        <Button size="sm" variant={r ? "ghost" : "primary"} icon={<RefreshCw size={13} className={busy ? "animate-spin" : undefined} />} onClick={check} disabled={busy || !ns}>
          {r ? "Check again" : "Check namespace"}
        </Button>
      }
    >
      <p className="text-[12.5px] text-fg-2 mb-3">
        Reads the folder targets of the namespace folder. The new server counts when one of its targets is online and its share points at the target folder. The old target counts as removed when the old server has no online target. Read-only: no namespace or share setting is changed. Clients may keep an old referral until their cache expires: check with <span className="font-mono">dfsutil /pktinfo</span> on a client.
      </p>
      {!ns && <div className="text-[12.5px] text-fg-3">Set the DFS namespace folder on this migration (Edit) to run this check.</div>}
      {busy && <div className="text-[12.5px] text-fg-2">Checking the namespace…</div>}
      {error && <div className="text-[12px] text-crit selectable">{error}</div>}
      {ns && !r && !busy && <div className="text-[12.5px] text-fg-3">Not checked yet.</div>}
      {r && !busy && <Report r={r} />}
    </Card>
  );
}

function Report({ r }: { r: NamespaceReport }) {
  return (
    <div className="space-y-4">
      <div className="grid grid-cols-2 gap-3">
        <Verdict ok={r.onNewTarget} okText="On the new target" badText={r.error ? "New target not checked" : "Not on the new target"} reasons={r.newTargetReasons} />
        <Verdict ok={r.oldTargetRemoved} okText="Old target removed" badText={r.error ? "Old target not checked" : "Old target still online"} reasons={r.oldTargetReasons} />
      </div>
      <div className="text-[11.5px] text-fg-3">
        Checked {fmtDateTime(r.checkedAt)} · <span className="font-mono selectable">{r.namespacePath}</span>
        {r.folderState && <> · folder {r.folderState}</>}
      </div>
      {r.error ? (
        <ErrorDetail r={r} />
      ) : (
        <table className="w-full text-[12.5px]">
          <thead className="text-left text-fg-3 text-[11px] uppercase tracking-wider">
            <tr>
              <th className="font-semibold pb-1">Target</th>
              <th className="font-semibold pb-1">Server</th>
              <th className="font-semibold pb-1">State</th>
              <th className="font-semibold pb-1">Referral priority</th>
              <th className="font-semibold pb-1">Local folder</th>
            </tr>
          </thead>
          <tbody>
            {r.targets.map((t) => (
              <tr key={t.targetPath} className="border-t border-line">
                <td className="py-1 min-w-0"><PathText path={t.targetPath} /></td>
                <td className={clsx("py-1", t.role !== "other" && "font-medium")}>{ROLE_LABEL[t.role]}</td>
                <td className={clsx("py-1", t.online ? "text-good-text" : "text-warn-text")}>{t.state || "unknown"}</td>
                <td className="py-1 text-fg-2">
                  {t.priorityClass ?? "—"}
                  {t.priorityRank != null && t.priorityRank !== 0 && ` (rank ${t.priorityRank})`}
                </td>
                <td className="py-1 min-w-0">
                  {t.role !== "this" ? <span className="text-fg-3">—</span> : t.shareError ? <span className="text-crit">{t.shareError}</span> : t.localPath ? <PathText path={t.localPath} /> : "unknown"}
                </td>
              </tr>
            ))}
            {r.targets.length === 0 && (
              <tr className="border-t border-line">
                <td colSpan={5} className="py-1 text-fg-3">This folder has no targets.</td>
              </tr>
            )}
          </tbody>
        </table>
      )}
    </div>
  );
}

function Verdict({ ok, okText, badText, reasons }: { ok: boolean; okText: string; badText: string; reasons: string[] }) {
  return (
    <div
      className={clsx(
        "rounded-md px-3 py-2.5 text-[12.5px]",
        ok ? "bg-[color-mix(in_srgb,var(--s-good)_14%,transparent)] text-good-text" : "bg-[color-mix(in_srgb,var(--s-crit)_12%,transparent)] text-crit",
      )}
    >
      <div className="flex items-center gap-2 font-medium text-[13px]">
        {ok ? <CheckCircle2 size={16} /> : <XCircle size={16} />}
        {ok ? okText : badText}
      </div>
      {!ok && reasons.length > 0 && (
        <ul className="mt-1.5 ml-6 list-disc space-y-0.5 selectable">
          {reasons.map((x) => (
            <li key={x}>{x}</li>
          ))}
        </ul>
      )}
    </div>
  );
}

function ErrorDetail({ r }: { r: NamespaceReport }) {
  const code = r.error!.code;
  const hint =
    code === "moduleMissing"
      ? "Install the DFS management tools on this server (see the Prerequisites card), then check again."
      : code === "notAFolder"
        ? "Edit the migration and set the namespace path to the folder under the root, for example \\\\corp.local\\files\\Projects."
        : code === "queryFailed"
          ? "Check the namespace path. This server must be domain-joined and able to reach a domain controller and the namespace server; run Syncdeck as a domain account."
          : null;
  if (!hint) return null;
  return (
    <div className="flex items-start gap-2 rounded-md px-3 py-2 text-[12px] bg-[color-mix(in_srgb,var(--s-warn)_14%,transparent)] text-warn-text">
      <AlertTriangle size={14} className="mt-0.5 shrink-0" />
      <div>{hint}</div>
    </div>
  );
}
