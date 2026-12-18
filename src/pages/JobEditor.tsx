import { useEffect, useMemo, useState, type ReactNode } from "react";
import { useNavigate, useParams } from "react-router-dom";
import clsx from "clsx";
import { AlertTriangle, ArrowDownUp, CalendarClock, Check, Cloud, Copy, Eye, FolderOpen, Info, Save, ShieldAlert, Trash2, X } from "lucide-react";
import { SharePointPicker } from "../components/SharePointPicker";
import { api } from "../api";
import { useApp } from "../store/app";
import { PageHeader } from "../components/PageHeader";
import { Button, Card, ChipInput, Field, inputCls, NumberInput, Segmented, Toggle } from "../components/ui";
import { findCredential } from "../lib/smb";
import { defaultDraft, type SmbCredential, type JobDraft, type SpTarget, type LogLevel, type ScheduleKind } from "../lib/types";
import { describeSchedule, nextRun } from "../lib/schedule";
import { SYSTEM_FOLDERS } from "../lib/robocopyArgs";
import { fmtDateTime, fmtRelative } from "../lib/format";

const SECTIONS = [
  { id: "paths", label: "Paths" },
  { id: "mode", label: "Mode" },
  { id: "filters", label: "Filters" },
  { id: "options", label: "Options" },
  { id: "schedule", label: "Schedule" },
];

export default function JobEditor() {
  const { id } = useParams();
  const nav = useNavigate();
  const refreshJobs = useApp((s) => s.refreshJobs);
  const [draft, setDraft] = useState<JobDraft>(defaultDraft());
  const [cmd, setCmd] = useState("");
  const [saving, setSaving] = useState(false);
  const [touched, setTouched] = useState(false);
  const [pathInfo, setPathInfo] = useState<Record<"source" | "destination", { exists: boolean; isUnc: boolean; message?: string } | null>>({ source: null, destination: null });
  const [copied, setCopied] = useState(false);
  const [spOpen, setSpOpen] = useState(false);
  const [smbCreds, setSmbCreds] = useState<SmbCredential[]>([]);
  useEffect(() => {
    api.smbList().then(setSmbCreds, () => {});
  }, []);
  const sp = !!draft.sharepoint;

  useEffect(() => {
    if (id) api.getJob(id).then((j) => setDraft(j));
  }, [id]);

  useEffect(() => {
    const t = setTimeout(() => api.commandLine(draft, "execute").then(setCmd), 120);
    return () => clearTimeout(t);
  }, [draft]);

  useEffect(() => {
    const t = setTimeout(async () => {
      const [s, d] = await Promise.all([draft.source ? api.validatePath(draft.source) : null, draft.destination && !draft.sharepoint ? api.validatePath(draft.destination) : null]);
      setPathInfo({ source: s, destination: d });
    }, 300);
    return () => clearTimeout(t);
  }, [draft.source, draft.destination]);

  const set = <K extends keyof JobDraft>(k: K, v: JobDraft[K]) => setDraft((d) => ({ ...d, [k]: v }));
  const setF = <K extends keyof JobDraft["filters"]>(k: K, v: JobDraft["filters"][K]) => setDraft((d) => ({ ...d, filters: { ...d.filters, [k]: v } }));
  const setO = <K extends keyof JobDraft["options"]>(k: K, v: JobDraft["options"][K]) => setDraft((d) => ({ ...d, options: { ...d.options, [k]: v } }));
  const setS = <K extends keyof JobDraft["schedule"]>(k: K, v: JobDraft["schedule"][K]) => setDraft((d) => ({ ...d, schedule: { ...d.schedule, [k]: v } }));

  const errors = useMemo(() => {
    const e: Partial<Record<"name" | "source" | "destination", string>> = {};
    if (!draft.name.trim()) e.name = "Give the job a name";
    if (!draft.source.trim()) e.source = "Source is required";
    else if (pathInfo.source && !pathInfo.source.exists) e.source = pathInfo.source.message ?? "Source not reachable";
    if (!draft.destination.trim()) e.destination = "Destination is required";
    const norm = (p: string) => p.replace(/\//g, "\\").replace(/\\+$/, "").toLowerCase();
    if (draft.source && draft.destination && !draft.sharepoint) {
      if (norm(draft.source) === norm(draft.destination)) e.destination = "Destination must differ from source";
      else if (norm(draft.destination).startsWith(norm(draft.source) + "\\")) e.destination = "Destination is inside the source tree";
      else if (norm(draft.source).startsWith(norm(draft.destination) + "\\")) e.destination = "Source is inside the destination tree. Mirroring would delete everything else in the destination";
    }
    return e;
  }, [draft, pathInfo]);
  const valid = Object.keys(errors).length === 0;
  const next = nextRun(draft.schedule, (draft as { lastRun?: { startedAt: string } }).lastRun?.startedAt);

  const save = async (then: "detail" | "preview") => {
    setTouched(true);
    if (!valid) return;
    setSaving(true);
    try {
      const job = await api.saveJob(draft);
      await refreshJobs();
      if (then === "preview") {
        await api.startRun(job.id, "preview");
        nav(`/jobs/${job.id}/preview`);
      } else nav(`/jobs/${job.id}`);
    } catch (e) {
      alert(String(e));
    } finally {
      setSaving(false);
    }
  };

  const remove = async () => {
    if (!id || !confirm(`Delete job "${draft.name}" and its run history? Files are not touched.`)) return;
    await api.deleteJob(id);
    await refreshJobs();
    nav("/");
  };

  const setSharePoint = (t: SpTarget | null) => setDraft((d) => ({ ...d, sharepoint: t, destination: t ? t.webUrl : "", options: t ? { ...d.options, threads: Math.min(d.options.threads, 8) } : d.options }));

  const pick = async (k: "source" | "destination") => {
    const p = await api.pickFolder(draft[k]);
    if (p) set(k, p);
  };

  return (
    <div>
      <PageHeader
        title={id ? `Edit · ${draft.name || "job"}` : "New sync job"}
        crumbs={[{ label: "Jobs", to: "/" }, ...(id ? [{ label: draft.name, to: `/jobs/${id}` }] : []), { label: id ? "Edit" : "New" }]}
        actions={
          <>
            {id && (
              <Button variant="ghost" icon={<Trash2 size={14} />} onClick={remove}>
                Delete
              </Button>
            )}
            <Button icon={<Save size={14} />} disabled={saving} onClick={() => save("detail")}>
              Save
            </Button>
            <Button variant="primary" icon={<Eye size={14} />} disabled={saving} onClick={() => save("preview")}>
              Save & preview
            </Button>
          </>
        }
      />
      <div className="p-7 grid grid-cols-[160px_minmax(0,1fr)_340px] gap-6 items-start">
        <nav className="sticky top-24 space-y-0.5">
          {SECTIONS.map((s) => (
            <a key={s.id} href={`#${s.id}`} onClick={(e) => (e.preventDefault(), document.getElementById(s.id)?.scrollIntoView({ behavior: "smooth", block: "start" }))} className="block h-7 leading-7 px-2.5 rounded-md text-[12.5px] text-fg-2 hover:text-fg hover:bg-surface-2">
              {s.label}
            </a>
          ))}
        </nav>

        <div className="space-y-5">
          <Section id="paths" title="Name & paths" desc="Local drives (D:\…) and UNC shares (\\server\share\…) are both supported. The destination can also be a SharePoint document library folder (upload only).">
            <Field label="Job name" error={touched && errors.name}>
              <input className={inputCls} value={draft.name} placeholder="e.g. Projects → NAS migration" onChange={(e) => set("name", e.target.value)} autoFocus={!id} />
            </Field>
            <div className="grid grid-cols-[1fr_auto_1fr] items-start gap-3">
              <PathField label="Source" value={draft.source} onChange={(v) => set("source", v)} onPick={() => pick("source")} info={pathInfo.source} cred={findCredential(smbCreds, draft.source)} error={(touched || draft.source) && errors.source} />
              <button
                type="button"
                disabled={sp}
                title={sp ? "A SharePoint folder can only be the destination" : "Swap source and destination"}
                onClick={() => setDraft((d) => ({ ...d, source: d.destination, destination: d.source }))}
                className="mt-[26px] h-8 w-8 grid place-items-center rounded-md border border-line text-fg-2 hover:text-fg hover:bg-surface-3 disabled:opacity-40 disabled:pointer-events-none"
              >
                <ArrowDownUp size={14} className="rotate-90" />
              </button>
              {draft.sharepoint ? (
                <SharePointField target={draft.sharepoint} onChange={() => setSpOpen(true)} onClear={() => setSharePoint(null)} />
              ) : (
                <PathField
                  label="Destination"
                  value={draft.destination}
                  onChange={(v) => set("destination", v)}
                  onPick={() => pick("destination")}
                  info={pathInfo.destination}
                  cred={findCredential(smbCreds, draft.destination)}
                  error={(touched || draft.destination) && errors.destination}
                  extra={
                    <Button variant="secondary" onClick={() => setSpOpen(true)} title="Choose a SharePoint folder" className="shrink-0 w-8 px-0">
                      <Cloud size={14} />
                    </Button>
                  }
                />
              )}
            </div>
            {spOpen && (
              <SharePointPicker
                initial={draft.sharepoint}
                onClose={() => setSpOpen(false)}
                onPick={(t) => {
                  setSharePoint(t);
                  setSpOpen(false);
                }}
              />
            )}
          </Section>

          <Section id="mode" title="Sync mode">
            <div className="grid grid-cols-2 gap-3">
              <ModeCard active={draft.mode === "copy"} onClick={() => set("mode", "copy")} title="One-way copy" flag="/E" desc="Copies new and changed files including subfolders. Never deletes anything in the destination." />
              <ModeCard active={draft.mode === "mirror"} onClick={() => set("mode", "mirror")} title="Mirror" flag="/MIR" desc={sp ? "Makes the SharePoint folder match the source. Items that exist only in SharePoint are deleted to the site recycle bin." : "Makes the destination identical to the source. Files and folders that exist only in the destination are deleted."} warn />
            </div>
            {draft.mode === "mirror" && (
              <div className="flex gap-2.5 rounded-md border border-[color-mix(in_srgb,var(--c-extra)_45%,transparent)] bg-[color-mix(in_srgb,var(--c-extra)_8%,transparent)] p-3 text-[12.5px] animate-in">
                <AlertTriangle size={15} className="shrink-0 mt-px text-[var(--c-extra)]" />
                <div>
                  Mirror deletes extras in the destination. Exclusions protect matching destination files from deletion too. Always review the <b>Extra</b> list in the dry-run preview before the first run.
                </div>
              </div>
            )}
          </Section>

          <Section id="filters" title="Filters" desc="Applied identically to preview and execution.">
            <Field label="Include file masks" hint="Leave empty to include all files (*.*).">
              <ChipInput values={draft.filters.includeMasks} onChange={(v) => setF("includeMasks", v)} placeholder="*.rvt  *.dwg  …" />
            </Field>
            <Field label="Exclude files" hint="Wildcard masks (/XF). AutoCAD lock files (*.dwl, *.dwl2) and Office owner files (~$*) are good defaults.">
              <ChipInput values={draft.filters.excludeFiles} onChange={(v) => setF("excludeFiles", v)} placeholder="*.dwl2  *.tmp  …" suggestions={["*.dwl", "*.dwl2", "~$*", "*.tmp", "*.bak", "Thumbs.db", "desktop.ini", "*.lnk"]} />
            </Field>
            <Field label="Exclude folders" hint="Folder names or full paths (/XD).">
              <ChipInput values={draft.filters.excludeDirs} onChange={(v) => setF("excludeDirs", v)} placeholder="Backup  _old  …" suggestions={["~snapshot", ".git", "node_modules", "Revit_temp", "_Backup"]} />
            </Field>
            <div className="grid grid-cols-3 gap-x-4">
              <Toggle checked={draft.filters.excludeHidden} onChange={(v) => setF("excludeHidden", v)} label="Exclude hidden files" hint="/XA:H" />
              <Toggle checked={draft.filters.excludeSystem} onChange={(v) => setF("excludeSystem", v)} label="Exclude system files" hint="/XA:S" />
              <Toggle checked={draft.filters.excludeSystemFolders} onChange={(v) => setF("excludeSystemFolders", v)} label="Exclude system folders" hint={SYSTEM_FOLDERS.slice(0, 2).join(", ") + "…"} />
            </div>
          </Section>

          <Section id="options" title="Copy options">
            {sp && (
              <div className="flex gap-2.5 rounded-md border border-line bg-surface-2 p-3 text-[12.5px] text-fg-2">
                <Info size={15} className="shrink-0 mt-px" />
                <div>Uploads keep each file's modified and created dates. NTFS permissions and attributes do not apply to SharePoint; files take the library's permissions.</div>
              </div>
            )}
            {sp && (
              <Toggle
                checked={!!draft.options.spBackupRead}
                onChange={(v) => setO("spBackupRead", v)}
                label="Backup mode: read folders this account is denied"
                hint="Reads the source with the backup privilege, like robocopy /B. Read-only: no permissions or owners change on the source."
              />
            )}
            {sp && draft.options.spBackupRead && (
              <div className="flex gap-2.5 rounded-md border border-line bg-surface-2 p-3 text-[12.5px] text-fg-2 animate-in">
                <ShieldAlert size={15} className="shrink-0 mt-px text-warn" />
                <div>
                  Needs Syncdeck run as administrator by an account with the <b>Back up files and directories</b> right; otherwise the run stops before uploading anything. Restricted files (HR, payroll…) then land in SharePoint with the <b>library's</b> permissions, not their NTFS ones: check who can open the target folder first.
                </div>
              </div>
            )}
            {!sp && (
            <div className="grid grid-cols-2 gap-x-6">
              <Toggle checked={draft.options.copyAttributes} onChange={(v) => setO("copyAttributes", v)} label="Copy attributes & timestamps" hint="/COPY:DAT /DCOPY:DAT" />
              <Toggle checked={draft.options.copySecurity} onChange={(v) => setO("copySecurity", v)} label="Copy NTFS permissions & owner" hint="/COPY:DATSO — needs rights on both ends. From a NAS (e.g. Synology), robocopy re-copies every file: change times never match" />
              <Toggle
                checked={draft.options.backupMode}
                onChange={(v) => setO("backupMode", v)}
                label={
                  <span className="inline-flex items-center gap-1.5">
                    Backup mode for locked / denied files
                  </span>
                }
                hint="/ZB — restartable, falls back to backup privilege"
              />
            </div>
            )}
            {!sp && draft.options.backupMode && (
              <div className="flex gap-2.5 rounded-md border border-line bg-surface-2 p-3 text-[12.5px] text-fg-2 animate-in">
                <ShieldAlert size={15} className="shrink-0 mt-px text-warn" />
                <div>
                  Backup mode requires the <b>SeBackupPrivilege</b>, which normally means running Syncdeck elevated (as Administrator or a Backup Operators member). Without it robocopy reports “You do not have the Backup and Restore Files user rights” and the run fails. Restartable mode also makes per-file progress less precise.
                </div>
              </div>
            )}
            <Toggle
              checked={!!draft.options.verifyAfterCopy}
              onChange={(v) => setO("verifyAfterCopy", v)}
              label="Verify after copy"
              hint={
                sp
                  ? "Hashes each uploaded file locally (quickXorHash) and compares it with the hash SharePoint stores. Nothing is downloaded. A mismatch fails the run."
                  : "Hashes each copied file on both sides (xxh3-128) and compares. Reads every copied byte twice more, so the run takes longer. A mismatch fails the run."
              }
            />
            <div className="grid grid-cols-4 gap-4 pt-2">
              <Field label={sp ? "Parallel uploads" : "Threads"} hint={sp ? "1–8 files at once; SharePoint throttles beyond that" : draft.options.threads > 1 ? "/MT for copying; previews scan single-threaded" : "Single-threaded"}>
                <NumberInput value={draft.options.threads} min={1} max={sp ? 8 : 128} onChange={(v) => setO("threads", v)} />
              </Field>
              <Field label="Retries" hint={sp ? "per request; throttling waits don't count" : "/R"}>
                <NumberInput value={draft.options.retries} min={0} max={1000} onChange={(v) => setO("retries", v)} />
              </Field>
              <Field label="Wait between retries" hint="/W">
                <NumberInput value={draft.options.waitSeconds} min={0} max={3600} suffix="sec" onChange={(v) => setO("waitSeconds", v)} />
              </Field>
              <Field label="Logging">
                <select className={inputCls} value={draft.options.logLevel} onChange={(e) => setO("logLevel", e.target.value as LogLevel)}>
                  <option value="summary">Summary</option>
                  <option value="files">Changed files</option>
                  <option value="verbose">Verbose (incl. skipped)</option>
                </select>
              </Field>
            </div>
          </Section>

          <Section id="schedule" title="Schedule">
            <div className="flex items-center justify-between">
              <Segmented<ScheduleKind>
                value={draft.schedule.enabled ? draft.schedule.kind : "none"}
                onChange={(k) => setDraft((d) => ({ ...d, schedule: { ...d.schedule, kind: k, enabled: k !== "none" } }))}
                options={[
                  { value: "none", label: "Manual" },
                  { value: "interval", label: "Interval" },
                  { value: "daily", label: "Daily" },
                ]}
              />
              <NextRunPill next={next} />
            </div>
            {draft.schedule.enabled && draft.schedule.kind === "interval" && (
              <div className="grid grid-cols-[180px_1fr] gap-4 items-end animate-in">
                <Field label="Every">
                  <NumberInput value={draft.schedule.intervalMinutes} min={5} max={10080} suffix="min" onChange={(v) => setS("intervalMinutes", v)} />
                </Field>
                <div className="flex gap-1.5 pb-0.5">
                  {[15, 30, 60, 120, 240, 720].map((m) => (
                    <button key={m} type="button" onClick={() => setS("intervalMinutes", m)} className={clsx("h-7 px-2.5 rounded-md text-[12px] border transition", draft.schedule.intervalMinutes === m ? "border-accent text-accent bg-accent-soft" : "border-line text-fg-2 hover:text-fg")}>
                      {m < 60 ? `${m}m` : `${m / 60}h`}
                    </button>
                  ))}
                </div>
              </div>
            )}
            {draft.schedule.enabled && draft.schedule.kind === "daily" && (
              <div className="grid grid-cols-[140px_1fr] gap-4 items-end animate-in">
                <Field label="At">
                  <input type="time" className={inputCls} value={draft.schedule.dailyTime} onChange={(e) => setS("dailyTime", e.target.value)} />
                </Field>
                <Field label="On days" hint="None selected = every day">
                  <div className="flex gap-1">
                    {["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"].map((d, i) => {
                      const on = draft.schedule.days.includes(i);
                      return (
                        <button key={d} type="button" onClick={() => setS("days", on ? draft.schedule.days.filter((x) => x !== i) : [...draft.schedule.days, i].sort())} className={clsx("h-8 w-11 rounded-md text-[12px] border transition", on ? "border-accent text-accent bg-accent-soft font-semibold" : "border-line text-fg-2 hover:text-fg")}>
                          {d}
                        </button>
                      );
                    })}
                  </div>
                </Field>
              </div>
            )}
            {draft.schedule.enabled && <div className="text-[12px] text-fg-3">Scheduled runs execute directly (no preview). The app must be running; a run is skipped if the job is still busy.</div>}
          </Section>
        </div>

        <aside className="sticky top-24 space-y-4">
          <Card title="Summary">
            <dl className="text-[12.5px] space-y-2">
              <Row k="Engine" v={sp ? "SharePoint (Microsoft Graph)" : "robocopy"} />
              <Row k="Mode" v={draft.mode === "mirror" ? "Mirror (/MIR)" : "One-way copy (/E)"} />
              <Row k="Excludes" v={`${draft.filters.excludeFiles.length} file masks · ${draft.filters.excludeDirs.length + (draft.filters.excludeSystemFolders ? SYSTEM_FOLDERS.length : 0)} folders`} />
              <Row k="Attributes" v={[draft.filters.excludeHidden && "no hidden", draft.filters.excludeSystem && "no system"].filter(Boolean).join(", ") || "all files"} />
              <Row k="Threads" v={String(draft.options.threads)} />
              <Row k="Retries" v={`${draft.options.retries} × ${draft.options.waitSeconds}s`} />
              <Row k="Schedule" v={describeSchedule(draft.schedule)} />
            </dl>
          </Card>
          <Card
            title="Command"
            actions={
              <button
                className="text-fg-3 hover:text-fg"
                title="Copy command"
                onClick={() => {
                  navigator.clipboard.writeText(cmd);
                  setCopied(true);
                  setTimeout(() => setCopied(false), 1200);
                }}
              >
                {copied ? <Check size={14} /> : <Copy size={14} />}
              </button>
            }
          >
            <pre className="font-mono text-[11.5px] leading-[1.55] text-fg-2 whitespace-pre-wrap break-all selectable max-h-64 overflow-auto">{cmd}</pre>
            <div className="mt-2 text-[11.5px] text-fg-3 flex gap-1.5">
              <Info size={13} className="shrink-0 mt-px" />
              {sp
                ? "Preview reads the library's changes (Graph delta) and compares them with the source, using the same filters as the upload."
                : "Preview runs the same command with /L (list only), so the delta matches what will be copied."}
            </div>
          </Card>
        </aside>
      </div>
    </div>
  );
}

function Section({ id, title, desc, children }: { id: string; title: string; desc?: string; children: ReactNode }) {
  return (
    <section id={id} className="card p-5 space-y-4 scroll-mt-24 animate-in">
      <div>
        <h2 className="text-[14px] font-semibold">{title}</h2>
        {desc && <p className="text-[12px] text-fg-3 mt-0.5">{desc}</p>}
      </div>
      {children}
    </section>
  );
}

function Row({ k, v }: { k: string; v: string }) {
  return (
    <div className="flex justify-between gap-3">
      <dt className="text-fg-3">{k}</dt>
      <dd className="text-right">{v}</dd>
    </div>
  );
}

function SharePointField({ target, onChange, onClear }: { target: SpTarget; onChange: () => void; onClear: () => void }) {
  return (
    <Field
      label={
        <span className="flex items-center gap-2">
          Destination
          <span className="font-mono text-[10px] px-1 rounded bg-accent-soft text-accent">SHAREPOINT</span>
        </span>
      }
      hint={`${target.siteName} › ${target.driveName}${target.folderPath ? " › " + target.folderPath.split("/").join(" › ") : ""}`}
    >
      <div className="flex gap-1.5">
        <input className={clsx(inputCls, "font-mono text-[12.5px] text-fg-2")} value={target.webUrl} readOnly title={target.webUrl} />
        <Button variant="secondary" onClick={onChange} title="Change SharePoint folder" className="shrink-0 w-8 px-0">
          <Cloud size={14} />
        </Button>
        <Button variant="secondary" onClick={onClear} title="Use a local or UNC destination instead" className="shrink-0 w-8 px-0">
          <X size={14} />
        </Button>
      </div>
    </Field>
  );
}

function PathField({ label, value, onChange, onPick, info, error, extra, cred }: { label: string; value: string; onChange: (v: string) => void; onPick: () => void; info: { exists: boolean; isUnc: boolean; message?: string } | null; error?: string | false; extra?: ReactNode; cred?: SmbCredential }) {
  const reach = info?.exists ? "Reachable" : label === "Destination" ? "Created if missing" : undefined;
  return (
    <Field
      label={
        <span className="flex items-center gap-2">
          {label}
          {info && value && <span className="font-mono text-[10px] px-1 rounded bg-surface-3 text-fg-3">{info.isUnc ? "UNC" : "LOCAL"}</span>}
        </span>
      }
      error={error || undefined}
      hint={cred ? [`Using saved credential ${cred.username}`, reach].filter(Boolean).join(" · ") : reach}
    >
      <div className="flex gap-1.5">
        <input className={clsx(inputCls, "font-mono text-[12.5px]")} value={value} placeholder={label === "Source" ? "\\\\server\\share\\folder" : "E:\\Target"} onChange={(e) => onChange(e.target.value)} spellCheck={false} />
        <Button variant="secondary" onClick={onPick} title="Browse" className="shrink-0 w-8 px-0">
          <FolderOpen size={14} />
        </Button>
        {extra}
      </div>
    </Field>
  );
}

function ModeCard({ active, onClick, title, flag, desc, warn }: { active: boolean; onClick: () => void; title: string; flag: string; desc: string; warn?: boolean }) {
  return (
    <button
      type="button"
      onClick={onClick}
      className={clsx(
        "text-left rounded-lg border p-3.5 transition-all duration-150",
        active ? "border-accent bg-accent-soft ring-1 ring-accent" : "border-line hover:border-line-strong bg-surface-2",
      )}
    >
      <div className="flex items-center justify-between">
        <span className="font-semibold text-[13.5px]">{title}</span>
        <span className={clsx("font-mono text-[11px] px-1.5 rounded border", warn ? "text-[var(--c-extra)] border-[color-mix(in_srgb,var(--c-extra)_40%,transparent)]" : "text-fg-2 border-line-strong")}>{flag}</span>
      </div>
      <p className="text-[12px] text-fg-2 mt-1.5 leading-relaxed">{desc}</p>
    </button>
  );
}

function NextRunPill({ next }: { next: Date | null }) {
  if (!next) return <span className="text-[12px] text-fg-3">Runs only when started manually</span>;
  return (
    <span className="inline-flex items-center gap-1.5 rounded-full bg-accent-soft text-accent px-2.5 h-7 text-[12px] font-medium animate-in">
      <CalendarClock size={13} />
      Next run {fmtRelative(next.toISOString())} · {fmtDateTime(next.toISOString())}
    </span>
  );
}
