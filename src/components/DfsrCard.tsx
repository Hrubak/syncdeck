import { useState } from "react";
import clsx from "clsx";
import { AlertTriangle, ArrowRight, CheckCircle2, RefreshCw, XCircle } from "lucide-react";
import { api } from "../api";
import { Button, Card, PathText } from "./ui";
import { fmtDateTime } from "../lib/format";
import type { DfsrBacklog, DfsrMemberRole, DfsrReport, DfsrState, Migration } from "../lib/types";

const STATE_LABEL: Record<DfsrState, string> = {
  uninitialized: "Uninitialized",
  initialized: "Initialized",
  initialSync: "Initial sync",
  autoRecovery: "Auto recovery",
  normal: "Normal",
  inError: "In error",
  unknown: "Unknown",
};

const ROLE_LABEL: Record<DfsrMemberRole, string> = { this: "This server", old: "Old server", other: "Other member" };

/** DFS Replication health and backlog for the migration's target folder. Read-only report. */
export function DfsrCard({ migration, onChange }: { migration: Migration; onChange: (m: Migration) => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const r = migration.dfsrHealth;

  const check = async () => {
    setBusy(true);
    setError(null);
    try {
      onChange(await api.migrationDfsrHealth(migration.id));
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Card
      title="DFS Replication"
      actions={
        <Button size="sm" variant={r ? "ghost" : "primary"} icon={<RefreshCw size={13} className={busy ? "animate-spin" : undefined} />} onClick={check} disabled={busy}>
          {r ? "Check again" : "Check DFS Replication"}
        </Button>
      }
    >
      <p className="text-[12.5px] text-fg-2 mb-3">
        Finds the replicated folder whose path on this server is the target folder, and checks its state, initial sync, connections and backlog with the old server. Read-only: no DFSR setting is changed. Healthy means state Normal, initial sync finished, both connections enabled and a backlog of {r?.threshold ?? 50} files or fewer each way.
      </p>
      {busy && <div className="text-[12.5px] text-fg-2">Checking DFS Replication… backlog queries can take a minute over a slow link.</div>}
      {error && <div className="text-[12px] text-crit selectable">{error}</div>}
      {!r && !busy && <div className="text-[12.5px] text-fg-3">Not checked yet.</div>}
      {r && !busy && <Report r={r} />}
    </Card>
  );
}

function Report({ r }: { r: DfsrReport }) {
  return (
    <div className="space-y-5">
      <Verdict r={r} />
      {r.error ? (
        <ErrorDetail r={r} />
      ) : (
        <>
          <section>
            <H>Replicated folder</H>
            <dl className="grid grid-cols-[160px_1fr] gap-y-1 text-[12.5px]">
              <dt className="text-fg-2">Replication group</dt>
              <dd className="selectable">{r.groupName}{r.domain && <span className="text-fg-3"> ({r.domain})</span>}</dd>
              <dt className="text-fg-2">Replicated folder</dt>
              <dd className="selectable">{r.folderName}</dd>
              <dt className="text-fg-2">This server's state</dt>
              <dd>
                <span className={clsx("font-medium", r.state === "normal" ? "text-good-text" : "text-warn-text")}>{STATE_LABEL[r.state]}</span>
                {r.stateError && <span className="text-fg-3"> — {r.stateError}</span>}
              </dd>
              <dt className="text-fg-2">Initial sync</dt>
              <dd>{r.initialSyncDone == null ? <span className="text-fg-3">unknown</span> : r.initialSyncDone ? "Finished" : <span className="text-warn-text">Not finished</span>}</dd>
              <dt className="text-fg-2">DFSR service</dt>
              <dd className={clsx(r.serviceStatus && r.serviceStatus !== "Running" && "text-warn-text")}>{r.serviceStatus ?? "unknown"}</dd>
            </dl>
          </section>

          <section>
            <H>Members</H>
            <table className="w-full text-[12.5px]">
              <thead className="text-left text-fg-3 text-[11px] uppercase tracking-wider">
                <tr>
                  <th className="font-semibold pb-1">Computer</th>
                  <th className="font-semibold pb-1">Role</th>
                  <th className="font-semibold pb-1">Content path</th>
                  <th className="font-semibold pb-1">Membership</th>
                </tr>
              </thead>
              <tbody>
                {r.members.map((m) => (
                  <tr key={m.computer} className="border-t border-line">
                    <td className="py-1 font-mono selectable">{m.computer}</td>
                    <td className={clsx("py-1", m.role !== "other" && "font-medium")}>{ROLE_LABEL[m.role]}</td>
                    <td className="py-1 min-w-0">{m.contentPath ? <PathText path={m.contentPath} /> : "—"}</td>
                    <td className="py-1">
                      {m.enabled ? "Enabled" : <span className="text-warn-text">Disabled</span>}
                      {m.readOnly && ", read-only"}
                      {m.primaryMember && ", primary"}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
            {!r.oldMember && <div className="mt-1.5 text-[12px] text-warn-text">The old server {r.oldServer} is not a member of this replicated folder.</div>}
          </section>

          {r.oldMember && (
            <section>
              <H>With the old server</H>
              {r.oldReachable === false && <div className="mb-2 text-[12px] text-crit">{r.oldMember} does not answer on RPC (TCP 135): name, DNS or firewall. The backlog could not be read.</div>}
              <div className="grid grid-cols-2 gap-3">
                {r.connections.map((c) => {
                  const b = r.backlog.find((x) => x.source === c.source && x.destination === c.destination);
                  return (
                    <div key={`${c.source}>${c.destination}`} className="rounded-md bg-surface-3 px-3 py-2.5 space-y-1.5 text-[12.5px]">
                      <div className="flex items-center gap-1.5 font-medium font-mono">
                        {c.source} <ArrowRight size={13} /> {c.destination}
                      </div>
                      <div>
                        Connection:{" "}
                        {c.error ? <span className="text-crit">{c.error}</span> : !c.found ? <span className="text-warn-text">none</span> : c.enabled ? "Enabled" : <span className="text-warn-text">Disabled</span>}
                      </div>
                      {b && <Backlog b={b} threshold={r.threshold} unreachable={r.oldReachable === false} />}
                    </div>
                  );
                })}
              </div>
            </section>
          )}
        </>
      )}
    </div>
  );
}

function Verdict({ r }: { r: DfsrReport }) {
  return (
    <div
      className={clsx(
        "rounded-md px-3 py-2.5 text-[12.5px]",
        r.healthy ? "bg-[color-mix(in_srgb,var(--s-good)_14%,transparent)] text-good-text" : "bg-[color-mix(in_srgb,var(--s-crit)_12%,transparent)] text-crit",
      )}
    >
      <div className="flex items-center gap-2 font-medium text-[13px]">
        {r.healthy ? <CheckCircle2 size={16} /> : <XCircle size={16} />}
        {r.healthy ? "Healthy" : "Not healthy"}
        <span className="ml-auto text-[11.5px] font-normal text-fg-3">Checked {fmtDateTime(r.checkedAt)}</span>
      </div>
      {!r.healthy && r.reasons.length > 0 && (
        <ul className="mt-1.5 ml-6 list-disc space-y-0.5 selectable">
          {r.reasons.map((x) => (
            <li key={x}>{x}</li>
          ))}
        </ul>
      )}
    </div>
  );
}

function ErrorDetail({ r }: { r: DfsrReport }) {
  const e = r.error!;
  return (
    <div className="flex items-start gap-2 rounded-md px-3 py-2 text-[12px] bg-[color-mix(in_srgb,var(--s-warn)_14%,transparent)] text-warn-text">
      <AlertTriangle size={14} className="mt-0.5 shrink-0" />
      <div className="space-y-1">
        {e.code === "moduleMissing" && <div>Install the DFS management tools on this server (see the Prerequisites card), then check again.</div>}
        {e.code === "noReplicatedFolder" &&
          (r.localPaths.length > 0 ? (
            <div>
              Replicated folders on {r.computer}:{" "}
              {r.localPaths.map((p) => (
                <span key={p} className="font-mono selectable mr-2">{p}</span>
              ))}
              <div>Check the migration's target folder, or finish setting up replication in DFS Management.</div>
            </div>
          ) : (
            <div>{r.computer} is not a member of any replicated folder yet. Set up replication in DFS Management first.</div>
          ))}
        {e.code === "queryFailed" && <div>This server must be domain-joined and able to reach a domain controller. Run Syncdeck as a domain account.</div>}
      </div>
    </div>
  );
}

function Backlog({ b, threshold, unreachable }: { b: DfsrBacklog; threshold: number; unreachable: boolean }) {
  if (b.error) return unreachable ? <div className="text-fg-3">Backlog: not read</div> : <div>Backlog: <span className="text-crit">{b.error}</span></div>;
  const n = b.count ?? 0;
  const over = n > threshold || (b.countAtLeast && n >= threshold);
  const more = n - b.sample.length;
  return (
    <div>
      <div>
        Backlog:{" "}
        <span className={clsx("font-medium", over ? "text-warn-text" : "text-good-text")}>
          {b.countAtLeast && "at least "}
          {n.toLocaleString()} file{n === 1 ? "" : "s"}
        </span>
        <span className="text-fg-3"> (limit {threshold})</span>
      </div>
      {b.sample.length > 0 && (
        <ul className="mt-1 font-mono text-[11px] text-fg-2 space-y-0.5 selectable">
          {b.sample.map((s) => (
            <li key={s} className="truncate">{s}</li>
          ))}
          {more > 0 && <li className="font-sans text-fg-3">… and {more.toLocaleString()} more</li>}
        </ul>
      )}
    </div>
  );
}

function H({ children }: { children: React.ReactNode }) {
  return <h3 className="text-[12px] font-semibold uppercase tracking-wider text-fg-3 mb-2">{children}</h3>;
}
