import { useEffect, useState } from "react";
import { Link, useNavigate, useParams } from "react-router-dom";
import clsx from "clsx";
import { AlertTriangle, CheckCircle2, Circle, Pencil, Play, ShieldCheck, Trash2, Wand2 } from "lucide-react";
import { api } from "../api";
import { useApp } from "../store/app";
import { PageHeader } from "../components/PageHeader";
import { DfsrCard } from "../components/DfsrCard";
import { GpoDrivesCard } from "../components/GpoDrivesCard";
import { NamespaceCard } from "../components/NamespaceCard";
import { NamespaceSwitchCard } from "../components/NamespaceSwitchCard";
import { PermissionsCard } from "../components/PermissionsCard";
import { PrereqCard } from "../components/PrereqCard";
import { ShareCard } from "../components/ShareCard";
import { Button, Card, PathText, ProgressBar, StatusBadge } from "../components/ui";
import { checklist, MS_PRESEED_COMMAND, seedJobWarnings, type ChecklistStep } from "../lib/migration";
import { fmtDateTime, pct } from "../lib/format";
import type { Migration, MigrationChecklist } from "../lib/types";

/** Checklist steps the user can force on or off, and the override each one stores. */
const OVERRIDE_KEY: Partial<Record<ChecklistStep["key"], keyof MigrationChecklist>> = {
  dfsrHealthy: "dfsrHealthyOverride",
  shareCreated: "shareCreatedOverride",
  namespaceOnNewTarget: "namespaceOnNewTargetOverride",
  oldTargetRemoved: "oldTargetRemovedOverride",
  noOldDriveMaps: "noOldDriveMapsOverride",
  noOldGpoPaths: "noOldGpoPathsOverride",
};

export default function MigrationDetail() {
  const { id = "" } = useParams();
  const nav = useNavigate();
  const jobs = useApp((s) => s.jobs);
  const live = useApp((s) => s.live);
  const refreshJobs = useApp((s) => s.refreshJobs);
  const [m, setM] = useState<Migration | null>(null);
  const [cmd, setCmd] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    api.getMigration(id).then(setM, (e) => setError(String(e)));
  }, [id]);

  const job = jobs.find((j) => j.id === m?.seedJobId) ?? null;
  const progress = Object.values(live).find((p) => p.jobId === m?.seedJobId);

  useEffect(() => {
    if (job) api.commandLine(job, "execute").then(setCmd, () => setCmd(null));
  }, [job]);

  if (!m) return <div className="p-7 text-fg-3">{error ?? "Loading…"}</div>;

  const c = checklist(m, job, !!progress);
  const warnings = seedJobWarnings(job);

  const act = async (f: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await f();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const createSeed = () =>
    act(async () => {
      setM(await api.createSeedJob(m.id));
      await refreshJobs();
    });

  const runSeed = (kind: "preview" | "execute") =>
    act(async () => {
      await api.startRun(job!.id, kind);
      if (kind === "preview") nav(`/jobs/${job!.id}/preview`);
    });

  const tick = (key: keyof MigrationChecklist, v: boolean | null) =>
    act(async () => {
      setM(await api.saveMigration({ ...m, checklist: { ...m.checklist, [key]: v } }));
    });

  const remove = () =>
    act(async () => {
      if (!confirm(`Delete migration "${m.name}"? The seed job and its history stay.`)) return;
      await api.deleteMigration(m.id);
      nav("/migrations");
    });

  return (
    <div>
      <PageHeader
        title={m.name}
        crumbs={[{ label: "Migrations", to: "/migrations" }, { label: m.name }]}
        actions={
          <>
            <Button variant="ghost" icon={<Trash2 size={14} />} onClick={remove} disabled={busy}>
              Delete
            </Button>
            <Button icon={<Pencil size={14} />} onClick={() => nav(`/migrations/${m.id}/edit`)}>
              Edit
            </Button>
          </>
        }
      />
      <div className="p-7 max-w-[960px] space-y-5">
        {error && <div className="text-[12px] text-crit">{error}</div>}

        <Card title="Shares">
          <dl className="grid grid-cols-[180px_1fr] gap-y-1.5 text-[13px]">
            <dt className="text-fg-2">Source (old server)</dt>
            <dd className="min-w-0"><PathText path={m.sourceShare} /></dd>
            <dt className="text-fg-2">Target (this server)</dt>
            <dd className="min-w-0"><PathText path={m.targetPath} /></dd>
            <dt className="text-fg-2">DFS namespace folder</dt>
            <dd className="min-w-0">{m.namespacePath ? <PathText path={m.namespacePath} /> : <span className="text-fg-3">not set</span>}</dd>
          </dl>
        </Card>

        <PermissionsCard migrationId={m.id} />

        <ShareCard migration={m} onChange={setM} />

        <DfsrCard migration={m} onChange={setM} />

        <NamespaceCard migration={m} onChange={setM} />

        <NamespaceSwitchCard key={m.id} migration={m} onChange={setM} />

        <GpoDrivesCard migration={m} onChange={setM} />

        <Card title="Cutover checklist">
          <ol className="space-y-2.5">
            {c.steps.map((s, i) => (
              <li key={s.key} className="flex items-start gap-3">
                <div className="mt-0.5">{s.state === "done" ? <CheckCircle2 size={17} className="text-good-text" /> : <Circle size={17} className="text-fg-3" />}</div>
                <div className="flex-1 min-w-0">
                  <div className="text-[13.5px] font-medium">
                    {i + 1}. {s.label}
                    {s.manual && <span className="ml-2 text-[10.5px] font-semibold uppercase tracking-wider text-fg-3">manual check</span>}
                  </div>
                  {s.detail && <div className="text-[12px] text-fg-2">{s.detail}</div>}
                </div>
                {OVERRIDE_KEY[s.key] && (
                  <select
                    className="text-[12px] bg-surface-3 rounded-md px-1.5 py-1 shrink-0"
                    value={s.override == null ? "auto" : s.override ? "on" : "off"}
                    disabled={busy}
                    title="Follow the last check, or force this step"
                    onChange={(e) => tick(OVERRIDE_KEY[s.key]!, e.target.value === "auto" ? null : e.target.value === "on")}
                  >
                    <option value="auto">From last check</option>
                    <option value="on">Force done</option>
                    <option value="off">Force not done</option>
                  </select>
                )}
              </li>
            ))}
          </ol>
          <div
            className={clsx(
              "mt-4 flex items-center gap-2 rounded-md px-3 py-2.5 text-[13px] font-medium",
              c.safeToRemoveOld ? "bg-[color-mix(in_srgb,var(--s-good)_14%,transparent)] text-good-text" : "bg-surface-3 text-fg-2",
            )}
          >
            <ShieldCheck size={16} />
            {c.safeToRemoveOld ? "Safe to remove old server" : "Not yet safe to remove the old server"}
          </div>
        </Card>

        <Card title="DFSR pre-seed job">
          {!m.seedJobId && (
            <div className="space-y-3">
              <p className="text-[12.5px] text-fg-2">
                Creates an ordinary robocopy job from the source share to the target folder, set up the way Microsoft recommends for pre-seeding DFSR. Security must be copied, or DFSR finds a hash mismatch on every file and replicates everything again.
              </p>
              <Button variant="primary" icon={<Wand2 size={14} />} onClick={createSeed} disabled={busy}>
                Create seed job
              </Button>
            </div>
          )}
          {m.seedJobId && !job && <div className="text-[12.5px] text-crit">The linked seed job no longer exists.</div>}
          {job && (
            <div className="space-y-3">
              <div className="flex items-center gap-3">
                <Link to={`/jobs/${job.id}`} className="text-[13.5px] font-medium hover:underline truncate">
                  {job.name}
                </Link>
                {progress ? <StatusBadge status="running" /> : job.lastRun ? <StatusBadge status={job.lastRun.status} /> : <StatusBadge status="never" label="Not run" />}
                {job.lastRun && !progress && <span className="text-[12px] text-fg-3">{fmtDateTime(job.lastRun.endedAt ?? job.lastRun.startedAt)}</span>}
                <div className="ml-auto flex gap-2">
                  <Button size="sm" onClick={() => runSeed("preview")} disabled={busy || !!progress}>
                    Preview
                  </Button>
                  <Button size="sm" variant="primary" icon={<Play size={13} />} onClick={() => runSeed("execute")} disabled={busy || !!progress}>
                    Run seed
                  </Button>
                </div>
              </div>
              {progress && (
                <div className="space-y-1">
                  <ProgressBar value={pct(progress.bytesDone, progress.bytesTotal)} active indeterminate={progress.phase === "scanning" || progress.phase === "starting"} />
                  <div className="text-[11.5px] text-fg-2 flex justify-between">
                    <span>{progress.phase}</span>
                    <Link to={`/jobs/${job.id}/run`} className="hover:underline">Watch live</Link>
                  </div>
                </div>
              )}
              <div className="text-[12px] space-y-1">
                <div className="text-fg-2">Microsoft guidance</div>
                <code className="block font-mono text-[11.5px] bg-surface-3 rounded-md px-2.5 py-1.5 selectable break-all">{MS_PRESEED_COMMAND}</code>
                <div className="text-fg-2 pt-1">This job runs</div>
                <code className="block font-mono text-[11.5px] bg-surface-3 rounded-md px-2.5 py-1.5 selectable break-all">{cmd ?? "…"}</code>
              </div>
              {warnings.map((w) => (
                <Warn key={w}>{w}</Warn>
              ))}
            </div>
          )}
          <div className="mt-3">
            <Warn>
              Auditing entries (SACLs) are not copied: the job copies data, attributes, timestamps, permissions and owner (/COPY:DATSO), not the <span className="font-mono">U</span> of /COPYALL. The seed still runs. If this share uses auditing, DFSR may re-replicate the affected files; a perfect pre-seed for such shares needs a later engine change.
            </Warn>
          </div>
        </Card>

        <PrereqCard />
      </div>
    </div>
  );
}

function Warn({ children }: { children: React.ReactNode }) {
  return (
    <div className="flex items-start gap-2 rounded-md px-3 py-2 text-[12px] bg-[color-mix(in_srgb,var(--s-warn)_14%,transparent)] text-warn-text">
      <AlertTriangle size={14} className="mt-0.5 shrink-0" />
      <div>{children}</div>
    </div>
  );
}
