import { useState } from "react";
import clsx from "clsx";
import { AlertTriangle, CheckCircle2, CircleDashed, Eye, FolderPlus, Trash2, XCircle } from "lucide-react";
import { api } from "../api";
import { Button, Card, Field, inputCls, PathText, Segmented } from "./ui";
import { fmtDateTime } from "../lib/format";
import type { Migration, ShareGrant, SharePermissionMode, SharePlan, ShareRight } from "../lib/types";

const RIGHT_LABEL: Record<ShareRight, string> = { full: "Full Control", change: "Change", read: "Read" };
const MODE_OPTIONS: { value: SharePermissionMode; label: string; hint: string }[] = [
  { value: "copy", label: "Copy the old share's permissions", hint: "Allow entries that resolve on this server. Local, orphaned, deny and custom entries are listed, not copied." },
  { value: "authenticatedUsers", label: "Authenticated Users: Full Control", hint: "One share entry; NTFS permissions (copied by the seed job) decide access." },
];

const norm = (p: string | null | undefined) => (p ?? "").trim().replace(/\\+$/, "").toLowerCase();
/** \\fs01\Projects -> "Projects". */
const uncShare = (p: string) => p.trim().replace(/^\\+/, "").split("\\").filter(Boolean)[1] ?? "";

/**
 * Share on the new server (slice 7). The preview is read-only; "Create share" and "Remove share"
 * are the first writes in a migration and each needs its own confirm.
 */
export function ShareCard({ migration: m, onChange }: { migration: Migration; onChange: (m: Migration) => void }) {
  const plan = m.sharePlan ?? null;
  const rec = m.shareAction ?? null;
  const active = !!rec && !rec.removedAt;
  const [name, setName] = useState(plan?.shareName ?? uncShare(m.sourceShare));
  const [mode, setMode] = useState<SharePermissionMode>(plan?.permissionMode ?? "copy");
  const [busy, setBusy] = useState<null | "plan" | "create" | "remove">(null);
  const [confirm, setConfirm] = useState<null | "create" | "remove">(null);
  const [error, setError] = useState<string | null>(null);

  // The preview must be for what the form shows now and for the migration as it is now.
  const planStale =
    !!plan && (plan.shareName !== name.trim() || plan.permissionMode !== mode || norm(plan.sourceShare) !== norm(m.sourceShare) || norm(plan.targetPath) !== norm(m.targetPath));

  const run = async (kind: "plan" | "create" | "remove", f: () => Promise<Migration>) => {
    setBusy(kind);
    setError(null);
    setConfirm(null);
    try {
      onChange(await f());
    } catch (e) {
      setError(String(e));
      // The server stores a fresh preview when it refuses; show it.
      api.getMigration(m.id).then(onChange, () => {});
    } finally {
      setBusy(null);
    }
  };

  const preview = () => run("plan", () => api.migrationSharePlan(m.id, name.trim() || null, mode));
  const create = () => run("create", () => api.migrationShareCreate(m.id, plan!.shareName, plan!.permissionMode, plan!.fingerprint));
  const remove = () => run("remove", () => api.migrationShareRemove(m.id));

  return (
    <Card
      title="Share on this server"
      actions={
        !active && (
          <Button size="sm" variant={plan ? "ghost" : "primary"} icon={<Eye size={13} />} onClick={preview} disabled={!!busy || !name.trim()}>
            {plan ? "Preview again" : "Preview share"}
          </Button>
        )
      }
    >
      <p className="text-[12.5px] text-fg-2 mb-3">
        Creates the share for the target folder on this server, with the old share's description, access-based enumeration and caching mode. The preview only reads. Creating and removing change this server and each asks you to confirm first. NTFS permissions are not touched: the seed job copies them. Needs Syncdeck running as administrator.
      </p>

      {active && rec && (
        <div className="mb-4 rounded-md px-3 py-2.5 text-[12.5px] bg-[color-mix(in_srgb,var(--s-good)_14%,transparent)] text-good-text">
          <div className="flex items-center gap-2 font-medium text-[13px]">
            <CheckCircle2 size={16} />
            Created by Syncdeck: <span className="font-mono selectable">\\{rec.computer}\{rec.shareName}</span>
          </div>
          <div className="mt-1 ml-6 text-fg-2">
            On <span className="font-mono selectable">{rec.path}</span> · {fmtDateTime(rec.createdAt)} by <span className="selectable">{rec.createdBy || "unknown"}</span> · {rec.grants.length} share permission(s)
          </div>
          {confirm !== "remove" && (
            <div className="mt-2 ml-6">
              <Button size="sm" variant="secondary" icon={<Trash2 size={13} />} onClick={() => setConfirm("remove")} disabled={!!busy}>
                Remove share…
              </Button>
            </div>
          )}
        </div>
      )}

      {confirm === "remove" && rec && (
        <ConfirmPanel
          title={`Remove the share \\\\${rec.computer}\\${rec.shareName}?`}
          action="Remove share"
          danger
          busy={busy === "remove"}
          onConfirm={remove}
          onCancel={() => setConfirm(null)}
        >
          <p>Only this share is removed. The folder {rec.path} and its files stay. Syncdeck refuses if the share now points somewhere else, or while a user is connected or a file is open.</p>
        </ConfirmPanel>
      )}

      {rec && !active && (
        <div className="mb-4 text-[12px] text-fg-3">
          Syncdeck created <span className="font-mono">\\{rec.computer}\{rec.shareName}</span> on {fmtDateTime(rec.createdAt)} and removed it on {fmtDateTime(rec.removedAt!)}
          {rec.removedBy ? ` (${rec.removedBy})` : ""}. {rec.removeNote}
        </div>
      )}

      {!active && (
        <div className="grid grid-cols-[220px_1fr] gap-4 mb-4">
          <Field label="Share name" hint="Default: the old share's name, so namespace targets keep the same path.">
            <input className={`${inputCls} font-mono`} value={name} onChange={(e) => setName(e.target.value)} disabled={!!busy} maxLength={80} />
          </Field>
          <Field label="Share permissions" hint={MODE_OPTIONS.find((o) => o.value === mode)?.hint}>
            <Segmented value={mode} onChange={setMode} options={MODE_OPTIONS.map(({ value, label }) => ({ value, label }))} />
          </Field>
        </div>
      )}

      {busy === "plan" && <div className="text-[12.5px] text-fg-2">Reading the old share and this server's shares…</div>}
      {busy === "create" && <div className="text-[12.5px] text-fg-2">Checking the preview again and creating the share…</div>}
      {busy === "remove" && <div className="text-[12.5px] text-fg-2">Checking the share and removing it…</div>}
      {error && <div className="mb-3 text-[12px] text-crit selectable">{error}</div>}
      {!plan && !busy && <div className="text-[12.5px] text-fg-3">No preview yet.</div>}

      {plan && busy !== "plan" && (
        <div className="space-y-4">
          <Verdict plan={plan} />
          {!active && planStale && (
            <Banner>The share name, the permission choice or the migration changed since this preview. Preview again before creating.</Banner>
          )}
          <PlanDetail plan={plan} />
          {!active && !plan.shareReady && confirm !== "create" && (
            <div className="flex items-center gap-3">
              <Button variant="primary" icon={<FolderPlus size={14} />} onClick={() => setConfirm("create")} disabled={!!busy || !plan.canCreate || planStale}>
                Create share…
              </Button>
              {!plan.canCreate && <span className="text-[12px] text-fg-3">Resolve the items above, then preview again.</span>}
            </div>
          )}
          {confirm === "create" && (
            <ConfirmPanel title={`Create \\\\${plan.computer}\\${plan.shareName} on this server?`} action="Create share" busy={busy === "create"} onConfirm={create} onCancel={() => setConfirm(null)}>
              <dl className="grid grid-cols-[150px_1fr] gap-y-1">
                <dt className="text-fg-2">Folder</dt>
                <dd className="font-mono selectable">{plan.targetPath}</dd>
                <dt className="text-fg-2">Share permissions</dt>
                <dd>
                  {plan.grants.map((g) => (
                    <div key={g.account}>
                      <span className="selectable">{g.account}</span>: {RIGHT_LABEL[g.right]}
                    </div>
                  ))}
                </dd>
                <dt className="text-fg-2">Settings</dt>
                <dd>{settingsLine(plan)}</dd>
              </dl>
              <p className="mt-2">Syncdeck reads everything again first and stops if anything changed since this preview.</p>
            </ConfirmPanel>
          )}
        </div>
      )}
    </Card>
  );
}

function settingsLine(p: SharePlan): string {
  return `Access-based enumeration ${p.folderEnumerationMode === "AccessBased" ? "on" : "off"}, caching ${p.cachingMode}${p.description ? `, description "${p.description}"` : ""}`;
}

function Verdict({ plan }: { plan: SharePlan }) {
  const tone = plan.shareReady ? "good" : plan.canCreate ? "neutral" : "crit";
  const title = plan.shareReady
    ? `\\\\${plan.computer}\\${plan.shareName} exists on the target folder`
    : plan.canCreate
      ? `Ready to create \\\\${plan.computer}\\${plan.shareName}`
      : "Cannot create the share";
  return (
    <div
      className={clsx(
        "rounded-md px-3 py-2.5 text-[12.5px]",
        tone === "good" && "bg-[color-mix(in_srgb,var(--s-good)_14%,transparent)] text-good-text",
        tone === "neutral" && "bg-surface-3 text-fg",
        tone === "crit" && "bg-[color-mix(in_srgb,var(--s-crit)_12%,transparent)] text-crit",
      )}
    >
      <div className="flex items-center gap-2 font-medium text-[13px]">
        {tone === "good" ? <CheckCircle2 size={16} /> : tone === "neutral" ? <CircleDashed size={16} /> : <XCircle size={16} />}
        {title}
      </div>
      {!plan.shareReady && plan.blockers.length > 0 && (
        <ul className="mt-1.5 ml-6 list-disc space-y-0.5 selectable">
          {plan.blockers.map((b) => (
            <li key={b}>{b}</li>
          ))}
        </ul>
      )}
      <div className="mt-1 ml-6 text-[11.5px] opacity-80">
        Previewed {fmtDateTime(plan.checkedAt)} on {plan.computer || "this server"}
        {plan.sourceMethod && <> · old share read with {plan.sourceMethod}</>}
      </div>
    </div>
  );
}

function PlanDetail({ plan }: { plan: SharePlan }) {
  return (
    <div className="space-y-3 text-[12.5px]">
      <dl className="grid grid-cols-[180px_1fr] gap-y-1">
        <dt className="text-fg-2">Share</dt>
        <dd className="font-mono selectable">\\{plan.computer}\{plan.shareName}</dd>
        <dt className="text-fg-2">Folder</dt>
        <dd className="min-w-0"><PathText path={plan.targetPath} /></dd>
        <dt className="text-fg-2">Description</dt>
        <dd className="selectable">{plan.description || <span className="text-fg-3">none</span>}</dd>
        <dt className="text-fg-2">Access-based enumeration</dt>
        <dd>{plan.folderEnumerationMode === "AccessBased" ? "On" : "Off"}</dd>
        <dt className="text-fg-2">Offline files (caching)</dt>
        <dd>{plan.cachingMode}</dd>
        <dt className="text-fg-2">Left at defaults</dt>
        <dd className="text-fg-2">Encryption off, no concurrent user limit, no continuous availability</dd>
      </dl>

      {plan.notes.map((n) => (
        <Banner key={n}>{n}</Banner>
      ))}

      {!plan.shareReady && <GrantTable title="Share permissions to grant" grants={plan.grants} empty="None" />}

      {!plan.shareReady && plan.skipped.length > 0 && (
        <Banner>
          <div className="font-medium mb-1">Not copied from the old share ({plan.skipped.length})</div>
          <ul className="space-y-0.5 selectable">
            {plan.skipped.map((s) => (
              <li key={`${s.account}|${s.right}`}>
                <span className="font-medium">{s.account}</span> ({s.right}): {s.reason}
              </li>
            ))}
          </ul>
        </Banner>
      )}

      {plan.existing.length > 0 && (
        <div>
          <div className="text-[11px] uppercase tracking-wider font-semibold text-fg-3 mb-1">Shares on this server with this name or folder</div>
          <table className="w-full">
            <thead className="text-left text-fg-3 text-[11px] uppercase tracking-wider">
              <tr>
                <th className="font-semibold pb-1">Name</th>
                <th className="font-semibold pb-1">Folder</th>
                <th className="font-semibold pb-1">Permissions</th>
                <th className="font-semibold pb-1">In use</th>
              </tr>
            </thead>
            <tbody>
              {plan.existing.map((e) => (
                <tr key={e.name} className="border-t border-line align-top">
                  <td className="py-1 pr-3 font-mono selectable">{e.name}</td>
                  <td className="py-1 pr-3 min-w-0">{e.path ? <PathText path={e.path} /> : "—"}</td>
                  <td className="py-1 text-fg-2 selectable">{e.access.map((a) => `${a.account} ${a.allow ? "" : "DENY "}${a.right}`).join(", ") || "—"}</td>
                  <td className="py-1 text-fg-2">
                    {e.currentUsers ?? "?"} user(s), {e.openFiles ?? "?"} open file(s)
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}

      {!plan.shareReady && (
        <div>
          <div className="text-fg-2 mb-1">PowerShell that runs on confirm (values are passed as data)</div>
          <code className="block font-mono text-[11.5px] bg-surface-3 rounded-md px-2.5 py-1.5 selectable break-all">{plan.command}</code>
        </div>
      )}
    </div>
  );
}

function GrantTable({ title, grants, empty }: { title: string; grants: ShareGrant[]; empty: string }) {
  return (
    <div>
      <div className="text-[11px] uppercase tracking-wider font-semibold text-fg-3 mb-1">{title}</div>
      {grants.length === 0 ? (
        <div className="text-fg-3">{empty}</div>
      ) : (
        <table className="w-full">
          <tbody>
            {grants.map((g) => (
              <tr key={g.account} className="border-t border-line">
                <td className="py-1 selectable">{g.account}</td>
                <td className="py-1 text-fg-2">{RIGHT_LABEL[g.right]}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </div>
  );
}

function ConfirmPanel({
  title,
  action,
  danger,
  busy,
  onConfirm,
  onCancel,
  children,
}: {
  title: string;
  action: string;
  danger?: boolean;
  busy: boolean;
  onConfirm: () => void;
  onCancel: () => void;
  children: React.ReactNode;
}) {
  return (
    <div className={clsx("mb-4 rounded-md border px-3 py-3 text-[12.5px]", danger ? "border-crit" : "border-accent")}>
      <div className="font-medium text-[13px] mb-2 selectable">{title}</div>
      <div className="text-fg-2">{children}</div>
      <div className="mt-3 flex gap-2">
        <Button size="sm" variant={danger ? "danger" : "primary"} onClick={onConfirm} disabled={busy}>
          {action}
        </Button>
        <Button size="sm" variant="ghost" onClick={onCancel} disabled={busy}>
          Cancel
        </Button>
      </div>
    </div>
  );
}

function Banner({ children }: { children: React.ReactNode }) {
  return (
    <div className="flex items-start gap-2 rounded-md px-3 py-2 text-[12px] bg-[color-mix(in_srgb,var(--s-warn)_14%,transparent)] text-warn-text">
      <AlertTriangle size={14} className="mt-0.5 shrink-0" />
      <div>{children}</div>
    </div>
  );
}
