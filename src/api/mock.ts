import type { Backend, Unsubscribe } from "./backend";
import type { AclEntry, DfsrBacklog, DfsrConnection, DfsrMember, DfsrReport, GpoDriveMap, GpoDriveReport, GpoDrives, GpoMapClass, GpoRedirect, GpoShortcut, Migration, NamespaceAction, NamespaceActionTarget, NamespacePlan, NamespaceReport, RemovableTarget, ExistingShare, ShareAccessRaw, ShareAction, ShareGrant, SharePermissionMode, SharePlan, ShareRight, SkippedGrant, NamespaceTarget, PermissionReport, PrereqReport, Principal, SmbCredential, SmbCredentialInput, SpNode, SpProfile, SpProfileInput } from "../lib/types";
import { checklist, seedJobDraft } from "../lib/migration";
import { shareRoot } from "../lib/smb";
import {
  emptyClassStats,
  emptyTotals,
  FILE_CLASSES,
  type ActionClass,
  type ActionItem,
  type ItemPage,
  type ItemQuery,
  type Job,
  type JobDraft,
  type Progress,
  type RunFinished,
  type RunKind,
  type RunSummary,
  type SpeedSample,
  defaultDraft,
} from "../lib/types";
import { commandLine } from "../lib/robocopyArgs";
import { nextRun } from "../lib/schedule";

/* ------------------------------------------------------------------ */
/* Deterministic procedural dataset: 1M+ virtual rows without storing them. */

function hash(n: number): number {
  n = (n ^ 61) ^ (n >>> 16);
  n = (n + (n << 3)) | 0;
  n = n ^ (n >>> 4);
  n = Math.imul(n, 0x27d4eb2d);
  n = n ^ (n >>> 15);
  return n >>> 0;
}
const rnd = (i: number, salt: number) => hash(i * 7919 + salt * 104729) / 4294967296;

const CLIENTS = ["ACME Tower", "Harbor Point", "Northgate Campus", "Riverside Clinic", "Metro Line 4", "Oakridge School", "Cedar Lofts", "Westfield Depot"];
const DISCIPLINES = ["Architecture", "Structural", "MEP", "Civil", "Landscape", "Interiors"];
const STAGES = ["01_Concept", "02_Schematic", "03_DD", "04_CD", "05_CA", "Archive"];
const KINDS = [
  { dir: "Revit", ext: [".rvt", ".rfa"], min: 1e6, max: 700e6 },
  { dir: "CAD", ext: [".dwg", ".dxf"], min: 2e5, max: 40e6 },
  { dir: "PDF", ext: [".pdf"], min: 1e5, max: 60e6 },
  { dir: "Images", ext: [".jpg", ".png", ".tif"], min: 3e5, max: 30e6 },
  { dir: "Docs", ext: [".docx", ".xlsx", ".msg"], min: 2e4, max: 5e6 },
  { dir: "Renders", ext: [".exr", ".png", ".mp4"], min: 2e6, max: 1.6e9 },
];
const WORDS = ["Level", "Section", "Detail", "Plan", "Elevation", "Facade", "Core", "Roof", "Site", "Stair", "Lobby", "Podium", "Grid", "Model", "Schedule", "Sheet", "Markup", "RFI", "Submittal", "Příloha"];

function itemPath(root: string, i: number): string {
  const c = CLIENTS[Math.floor(rnd(i >> 9, 1) * CLIENTS.length)];
  const d = DISCIPLINES[Math.floor(rnd(i >> 7, 2) * DISCIPLINES.length)];
  const st = STAGES[Math.floor(rnd(i >> 6, 3) * STAGES.length)];
  const k = KINDS[Math.floor(rnd(i >> 4, 4) * KINDS.length)];
  const w1 = WORDS[Math.floor(rnd(i, 5) * WORDS.length)];
  const w2 = WORDS[Math.floor(rnd(i, 6) * WORDS.length)];
  const ext = k.ext[Math.floor(rnd(i, 7) * k.ext.length)];
  const year = 2019 + Math.floor(rnd(i >> 9, 8) * 7);
  return `${root}\\${year}\\${c}\\${d}\\${st}\\${k.dir}\\${w1}_${w2}_${String(i % 9973).padStart(4, "0")}${ext}`;
}

function itemSize(i: number): number {
  const k = KINDS[Math.floor(rnd(i >> 4, 4) * KINDS.length)];
  const r = rnd(i, 9);
  // log-uniform between min and max, skewed toward small files
  return Math.round(Math.exp(Math.log(k.min) + Math.pow(r, 4.5) * (Math.log(k.max) - Math.log(k.min))));
}

interface Dataset {
  count: number;
  cls: Uint8Array;
  size: Float64Array;
  root: string;
  dstRoot: string;
  error: Uint16Array;
}

const CLS_ORDER: ActionClass[] = ["new", "newer", "changed", "older", "extra", "failed", "modified"];

/** Class mix depends on job: migrations are mostly "new", incremental mirrors are mostly newer/extra. */
function buildDataset(seed: number, count: number, mix: number[], root: string, dstRoot: string): Dataset {
  const cls = new Uint8Array(count);
  const size = new Float64Array(count);
  const error = new Uint16Array(count);
  const cum: number[] = [];
  mix.reduce((a, b, idx) => ((cum[idx] = a + b), a + b), 0);
  for (let i = 0; i < count; i++) {
    const r = rnd(i, seed);
    let c = 0;
    while (c < cum.length - 1 && r > cum[c]) c++;
    cls[i] = c;
    size[i] = itemSize(i + seed * 1000);
  }
  return { count, cls, size, root, dstRoot, error };
}

/* ------------------------------------------------------------------ */

interface MockJobRecord {
  job: Job;
  dataset: { seed: number; count: number; mix: number[] };
}

interface Store {
  jobs: MockJobRecord[];
  runs: RunSummary[];
}

const STORE_KEY = "syncdeck.mock.v5";

function iso(offsetMs: number) {
  return new Date(Date.now() + offsetMs).toISOString();
}

function uid(prefix: string) {
  return `${prefix}_${Math.random().toString(36).slice(2, 10)}`;
}

function speedCurve(durationSec: number, avg: number, seed: number, bytesTotal: number): SpeedSample[] {
  const n = Math.min(240, Math.max(20, Math.round(durationSec / 5)));
  const out: SpeedSample[] = [];
  let bytes = 0;
  const raw: number[] = [];
  for (let k = 0; k < n; k++) {
    const x = k / n;
    const ramp = Math.min(1, x * 12);
    const wave = 1 + 0.18 * Math.sin(x * 23 + seed) + 0.12 * Math.sin(x * 61 + seed * 2);
    const dip = rnd(k, seed) > 0.93 ? 0.35 : 1;
    raw.push(Math.max(0.05, ramp * wave * dip));
  }
  const mean = raw.reduce((a, b) => a + b, 0) / n;
  const dt = durationSec / n;
  for (let k = 0; k < n; k++) {
    const bps = (raw[k] / mean) * avg;
    bytes = Math.min(bytesTotal, bytes + bps * dt);
    out.push({ t: (k + 1) * dt, bps, bytes });
  }
  out[out.length - 1].bytes = bytesTotal;
  return out;
}

function summarize(ds: Dataset, job: Job, kind: RunKind, status: RunSummary["status"], startedAt: string, durationSec: number, scale = 1): RunSummary {
  const byClass = emptyClassStats();
  for (let i = 0; i < ds.count; i++) {
    const c = CLS_ORDER[ds.cls[i]];
    if (c === "extra" && job.mode !== "mirror") continue;
    if (c === "failed" && kind === "preview") continue;
    byClass[c].files++;
    byClass[c].bytes += ds.size[i];
  }
  if (scale !== 1) {
    for (const k of Object.keys(byClass) as ActionClass[]) {
      byClass[k].files = Math.round(byClass[k].files * scale);
      byClass[k].bytes = Math.round(byClass[k].bytes * scale);
    }
  }
  const copyFiles = byClass.new.files + byClass.newer.files + byClass.changed.files + byClass.older.files + byClass.modified.files;
  const copyBytes = byClass.new.bytes + byClass.newer.bytes + byClass.changed.bytes + byClass.older.bytes + byClass.modified.bytes;
  const sameFiles = Math.round(ds.count * (scale === 1 ? 0.6 : 1.4));
  const sameBytes = sameFiles * 2.4e6;
  const files = emptyTotals();
  files.total = copyFiles + sameFiles + byClass.failed.files;
  files.copied = copyFiles;
  files.skipped = sameFiles;
  files.failed = byClass.failed.files;
  files.extras = byClass.extra.files;
  const bytes = emptyTotals();
  bytes.total = copyBytes + sameBytes + byClass.failed.bytes;
  bytes.copied = copyBytes;
  bytes.skipped = sameBytes;
  bytes.failed = byClass.failed.bytes;
  bytes.extras = byClass.extra.bytes;
  const dirs = { ...emptyTotals(), total: Math.round(ds.count / 18), copied: Math.round(byClass.new.files / 30), extras: job.mode === "mirror" ? Math.round(byClass.extra.files / 25) : 0 };
  byClass.newDir.files = dirs.copied;
  byClass.extraDir.files = dirs.extras;
  const avg = kind === "execute" ? copyBytes / Math.max(1, durationSec) : 0;
  const samples = kind === "execute" ? speedCurve(durationSec, avg, ds.count % 17, copyBytes) : [];
  const flags: string[] = [];
  if (copyFiles) flags.push("files-copied");
  if (byClass.extra.files) flags.push("extras");
  if (byClass.changed.files) flags.push("mismatches");
  if (byClass.failed.files) flags.push("failures");
  return {
    id: uid("run"),
    jobId: job.id,
    jobName: job.name,
    kind,
    mode: job.mode,
    status,
    startedAt,
    endedAt: new Date(new Date(startedAt).getTime() + durationSec * 1000).toISOString(),
    durationSec,
    exitCode: (copyFiles ? 1 : 0) | (byClass.extra.files ? 2 : 0) | (byClass.changed.files ? 4 : 0) | (byClass.failed.files ? 8 : 0),
    exitFlags: flags,
    byClass,
    dirs,
    files,
    bytes,
    bytesPlanned: copyBytes,
    bytesDone: kind === "execute" ? copyBytes : 0,
    filesPlanned: copyFiles,
    filesDone: kind === "execute" ? copyFiles : 0,
    avgBps: avg,
    peakBps: samples.reduce((m, s) => Math.max(m, s.bps), 0),
    speedSamples: samples,
    itemsStored: "all",
    commandLine: commandLine(job, kind),
    logPath: `C:\\ProgramData\\Syncdeck\\logs\\${job.id}\\${startedAt.slice(0, 10)}.log`,
  };
}

function seed(): Store {
  const base = defaultDraft();
  const mk = (over: Partial<JobDraft>, ds: MockJobRecord["dataset"], createdDays: number): MockJobRecord => {
    const draft = { ...base, ...over, filters: { ...base.filters, ...(over.filters ?? {}) }, options: { ...base.options, ...(over.options ?? {}) }, schedule: { ...base.schedule, ...(over.schedule ?? {}) } };
    const job: Job = { ...draft, id: uid("job"), createdAt: iso(-createdDays * 86400e3), updatedAt: iso(-2 * 86400e3) };
    return { job, dataset: ds };
  };
  const jobs: MockJobRecord[] = [
    mk({ name: "Projects → NAS migration", source: "\\\\fs01\\Projects", destination: "\\\\nas02\\Projects", mode: "mirror", options: { ...base.options, threads: 32, backupMode: true, copySecurity: true }, schedule: { kind: "daily", dailyTime: "22:30", days: [1, 2, 3, 4, 5], enabled: true, intervalMinutes: 60 } }, { seed: 11, count: 1_250_000, mix: [0.52, 0.2, 0.03, 0.01, 0.235, 0.005] }, 40),
    mk({ name: "CAD Standards", source: "D:\\CAD\\Standards", destination: "\\\\nas02\\CAD\\Standards", mode: "mirror", schedule: { kind: "interval", intervalMinutes: 120, dailyTime: "00:00", days: [], enabled: true } }, { seed: 23, count: 18_400, mix: [0.2, 0.55, 0.05, 0.0, 0.2, 0.0] }, 20),
    mk({ name: "Renders archive", source: "R:\\Renders", destination: "\\\\archive01\\Renders\\2026", mode: "copy", options: { ...base.options, threads: 8 } }, { seed: 37, count: 92_000, mix: [0.9, 0.07, 0.01, 0.0, 0.0, 0.02] }, 12),
    mk({ name: "Finance share backup", source: "\\\\fs01\\Finance", destination: "E:\\Backup\\Finance", mode: "copy", schedule: { kind: "daily", dailyTime: "02:00", days: [], enabled: true, intervalMinutes: 60 } }, { seed: 41, count: 64_000, mix: [0.5, 0.45, 0.02, 0.0, 0.0, 0.03] }, 60),
  ];
  const runs: RunSummary[] = [];
  const statuses: RunSummary["status"][] = ["success", "warning", "success", "success", "failed", "success", "success", "warning"];
  jobs.forEach((rec, ji) => {
    const ds = getDataset(rec);
    const histN = [8, 14, 3, 10][ji];
    for (let k = histN; k >= 1; k--) {
      const scale = k === histN ? 1 : 0.01 + rnd(k, ji + 7) * 0.07;
      const durationSec = Math.max(30, [5400 * 8, 140, 3200, 600][ji] * scale * (0.7 + rnd(k, ji) * 0.6) * (k === histN ? 1 : 3));
      const status = ji === 2 && k === 1 ? "warning" : ji === 3 && k === 1 ? "failed" : statuses[(k + ji) % statuses.length];
      const r = summarize(ds, rec.job, "execute", status, iso(-k * 86400e3 - ji * 3600e3), durationSec, scale);
      if (status !== "failed") {
        // keep demo history internally consistent: success only when nothing failed
        r.status = r.files.failed > 0 && rnd(k, ji + 3) > 0.35 ? "warning" : "success";
        if (r.status === "success") {
          r.byClass.failed = { files: 0, bytes: 0 };
          r.files.failed = 0;
          r.bytes.failed = 0;
          r.exitFlags = r.exitFlags.filter((f) => f !== "failures");
          r.exitCode = (r.exitCode ?? 0) & 7;
        }
      }
      if (status === "failed") {
        r.error = ji === 3 ? "ERROR 53: The network path was not found. (\\\\fs01\\Finance)" : "Retry limit exceeded on 412 files";
      }
      runs.push(r);
    }
  });
  return { jobs, runs };
}

const datasetCache = new Map<string, Dataset>();
function getDataset(rec: MockJobRecord): Dataset {
  let d = datasetCache.get(rec.job.id);
  if (!d) {
    d = buildDataset(rec.dataset.seed, rec.dataset.count, rec.dataset.mix, rec.job.source, rec.job.destination);
    datasetCache.set(rec.job.id, d);
  }
  return d;
}

function load(): Store {
  try {
    const raw = localStorage.getItem(STORE_KEY);
    if (raw) return JSON.parse(raw);
  } catch {
    /* ignore */
  }
  const s = seed();
  save(s);
  return s;
}

function save(s: Store) {
  try {
    localStorage.setItem(STORE_KEY, JSON.stringify(s));
  } catch {
    /* quota: drop samples of old runs */
  }
}

/* ------------------------------------------------------------------ */

interface ActiveRun {
  progress: Progress;
  job: Job;
  ds: Dataset;
  timer: number;
  started: number;
  order: Int32Array; // indices of items to process, in order
  cursor: number;
  carry: number;
  cancelled: boolean;
  targetAvg: number;
  /** performance.now() when the simulated post-copy verification began */
  verifyStart?: number;
}

export function createMockBackend(): Backend {
  const store = load();
  const active = new Map<string, ActiveRun>();
  const progressSubs = new Set<(p: Progress) => void>();
  const finishedSubs = new Set<(f: RunFinished) => void>();
  const runDatasets = new Map<string, { jobId: string; failedUpTo?: number }>();
  const pausedSubs = new Set<(paused: boolean) => void>();
  let paused = false;

  const rec = (id: string) => {
    const r = store.jobs.find((j) => j.job.id === id);
    if (!r) throw new Error(`Job not found: ${id}`);
    return r;
  };

  const decorate = (r: MockJobRecord): Job => {
    const runs = store.runs.filter((x) => x.jobId === r.job.id);
    const exec = runs.filter((x) => x.kind === "execute").sort((a, b) => b.startedAt.localeCompare(a.startedAt));
    const prev = runs.filter((x) => x.kind === "preview").sort((a, b) => b.startedAt.localeCompare(a.startedAt));
    const lastRun = exec[0] ?? null;
    const nr = nextRun(r.job.schedule, lastRun?.startedAt);
    return { ...r.job, lastRun: lastRun ? { ...lastRun, speedSamples: lastRun.speedSamples.filter((_, i) => i % 4 === 0) } : null, lastPreview: prev[0] ?? null, nextRunAt: nr?.toISOString() ?? null };
  };

  /** Namespace check + plan with the migration's seed job (for the removal gate). */
  const nsRefresh = (list: Migration[], m: Migration, requested: string | null) => {
    const r = m.seedJobId ? store.jobs.find((j) => j.job.id === m.seedJobId) : undefined;
    const running = !!r && [...active.values()].some((a) => a.job.id === r.job.id);
    return mockNsRefresh(list, m, requested, r ? decorate(r) : null, running);
  };

  const finish = (a: ActiveRun, status: RunSummary["status"]) => {
    window.clearInterval(a.timer);
    active.delete(a.progress.runId);
    const elapsed = (performance.now() - a.started) / 1000;
    const base = summarize(a.ds, a.job, a.progress.kind, status, new Date(Date.now() - elapsed * 1000).toISOString(), elapsed);
    const summary: RunSummary = { ...base, id: a.progress.runId };
    if (a.progress.kind === "execute") {
      summary.speedSamples = a.progress.samples;
      summary.bytesDone = a.progress.bytesDone;
      summary.filesDone = a.progress.filesDone;
      summary.avgBps = a.progress.bytesDone / Math.max(1, elapsed);
      summary.peakBps = a.progress.samples.reduce((m, s) => Math.max(m, s.bps), 0);
      if (status === "cancelled") summary.exitFlags = [...summary.exitFlags, "cancelled"];
      if (a.progress.verify) summary.verify = { ...a.progress.verify };
    }
    store.runs.push(summary);
    save(store);
    finishedSubs.forEach((cb) => cb({ runId: summary.id, jobId: summary.jobId, summary }));
  };

  const tick = (a: ActiveRun) => {
    const p = a.progress;
    const now = performance.now();
    const elapsed = (now - a.started) / 1000;
    p.elapsedSec = elapsed;
    if (a.cancelled) return finish(a, "cancelled");

    if (p.kind === "preview") {
      // Scanning: walk the dataset quickly, report counts.
      p.phase = "scanning";
      const step = Math.max(500, Math.ceil(a.ds.count / 48)); // ~12 s scan, so the scan view is visible in the demo
      const end = Math.min(a.ds.count, a.cursor + step);
      for (let i = a.cursor; i < end; i++) {
        const c = CLS_ORDER[a.ds.cls[i]];
        if (c === "extra" && a.job.mode !== "mirror") continue;
        p.counts[c]++;
        // Like the engine: "changes" are files to copy; extras are counted separately.
        if (c !== "extra") {
          p.filesDone++;
          p.bytesDone += a.ds.size[i];
        }
      }
      p.currentFile = itemPath(a.ds.root, end - 1);
      p.currentDir = p.currentFile.slice(0, p.currentFile.lastIndexOf("\\") + 1);
      p.filesScanned = end;
      p.dirsScanned = Math.ceil(end / 38);
      a.cursor = end;
      p.bytesTotal = p.bytesDone;
      p.filesTotal = p.filesDone;
      progressSubs.forEach((cb) => cb({ ...p }));
      if (a.cursor >= a.ds.count) finish(a, "success");
      return;
    }

    // Simulated verification (~8 s): every file matches, a few are skipped.
    if (p.phase === "verifying" && p.verify && a.verifyStart !== undefined) {
      const v = p.verify;
      const f = Math.min(1, (now - a.verifyStart) / 8000);
      v.bytesDone = Math.round(v.bytesTotal * f);
      v.durationSec = (now - a.verifyStart) / 1000;
      const checked = Math.round(v.filesTotal * f);
      v.filesSkipped = Math.min(2, Math.floor(checked / 400));
      v.filesVerified = checked - v.filesSkipped;
      p.currentFile = itemPath(a.ds.root, a.order[Math.min(a.order.length - 1, Math.floor(a.order.length * f))]);
      progressSubs.forEach((cb) => cb({ ...p, verify: { ...v } }));
      if (f >= 1) finish(a, p.failed > 0 ? "warning" : "success");
      return;
    }

    // Execute: simulate throughput with ramps, waves, dips.
    p.phase = "copying";
    const x = elapsed;
    const wave = 1 + 0.2 * Math.sin(x / 3.1) + 0.1 * Math.sin(x / 0.9);
    const dip = Math.floor(x / 7) % 5 === 3 ? 0.45 : 1;
    const ramp = Math.min(1, x / 2.5);
    const bps = a.targetAvg * wave * dip * ramp * (0.92 + Math.random() * 0.16);
    const dt = 0.25;
    let budget = bps * dt + a.carry;
    while (a.cursor < a.order.length) {
      const i = a.order[a.cursor];
      const sz = a.ds.size[i];
      const c = CLS_ORDER[a.ds.cls[i]];
      if (c === "extra") {
        p.counts.extra++;
        a.cursor++;
        continue;
      }
      const remainingOfFile = sz - p.currentFilePct * sz;
      if (budget >= remainingOfFile) {
        budget -= remainingOfFile;
        p.bytesDone += remainingOfFile;
        p.counts[c]++;
        if (c === "failed") p.failed++;
        p.filesDone++;
        p.currentFilePct = 0;
        a.cursor++;
      } else {
        p.bytesDone += budget;
        p.currentFilePct += budget / sz;
        p.currentFile = itemPath(a.ds.root, i);
        p.currentFileSize = sz;
        budget = 0;
        break;
      }
    }
    a.carry = budget;
    p.bps = bps;
    const remaining = p.bytesTotal - p.bytesDone;
    p.etaSec = bps > 0 ? remaining / (p.bytesDone / Math.max(0.5, elapsed)) : null;
    p.samples = [...p.samples, { t: elapsed, bps, bytes: p.bytesDone }];
    if (p.samples.length > 1200) p.samples = p.samples.filter((_, k) => k % 2 === 0);
    progressSubs.forEach((cb) => cb({ ...p, samples: p.samples }));
    if (a.cursor >= a.order.length) {
      p.bytesDone = p.bytesTotal;
      if (a.job.options.verifyAfterCopy) {
        p.phase = "verifying";
        a.verifyStart = now;
        const files = Math.max(0, p.filesDone - p.failed);
        p.verify = { algorithm: a.job.sharepoint ? "quickXorHash" : "xxh3-128", filesTotal: files, filesVerified: 0, filesMismatched: 0, filesSkipped: 0, bytesTotal: p.bytesDone, bytesDone: 0, durationSec: 0 };
        return;
      }
      finish(a, p.failed > 0 ? "warning" : "success");
    }
  };

  const backend: Backend = {
    kind: "mock",
    async listJobs() {
      return store.jobs.map(decorate);
    },
    async getJob(id) {
      return decorate(rec(id));
    },
    async saveJob(draft) {
      const now = new Date().toISOString();
      if (draft.id) {
        const r = rec(draft.id);
        r.job = { ...r.job, ...draft, id: r.job.id, updatedAt: now };
        datasetCache.delete(r.job.id);
        save(store);
        return decorate(r);
      }
      const job: Job = { ...draft, id: uid("job"), createdAt: now, updatedAt: now };
      // A new job gets a modest dataset so the live run finishes in about a minute.
      const r: MockJobRecord = { job, dataset: { seed: 50 + store.jobs.length, count: 42_000, mix: [0.7, 0.15, 0.02, 0.01, 0.11, 0.01] } };
      store.jobs.push(r);
      save(store);
      return decorate(r);
    },
    async deleteJob(id) {
      store.jobs = store.jobs.filter((j) => j.job.id !== id);
      store.runs = store.runs.filter((r) => r.jobId !== id);
      save(store);
    },
    async startRun(jobId, kind) {
      const r = rec(jobId);
      for (const a of active.values()) if (a.job.id === jobId) throw new Error("This job is already running.");
      const ds = getDataset(r);
      const runId = uid("run");
      runDatasets.set(runId, { jobId });
      const counts = Object.fromEntries([...FILE_CLASSES, "newDir", "extraDir"].map((c) => [c, 0])) as Progress["counts"];
      let bytesTotal = 0;
      let filesTotal = 0;
      const idx: number[] = [];
      if (kind === "execute") {
        for (let i = 0; i < ds.count; i++) {
          const c = CLS_ORDER[ds.cls[i]];
          if (c === "extra" && r.job.mode !== "mirror") continue;
          idx.push(i);
          if (c !== "extra") {
            bytesTotal += ds.size[i];
            filesTotal++;
          }
        }
      }
      const progress: Progress = {
        runId,
        jobId,
        kind,
        phase: "starting",
        bytesDone: 0,
        bytesTotal,
        filesDone: 0,
        filesTotal,
        currentFile: "",
        currentFileSize: 0,
        currentFilePct: 0,
        bps: 0,
        etaSec: null,
        elapsedSec: 0,
        counts,
        failed: 0,
        samples: [],
        dirsScanned: 0,
        filesScanned: 0,
        currentDir: "",
        // Like the engine: the last completed preview of this job sizes the new scan.
        expectedDirs: store.runs.some((x) => x.jobId === jobId && x.kind === "preview") ? Math.ceil(ds.count / 38) : null,
        expectedFiles: store.runs.some((x) => x.jobId === jobId && x.kind === "preview") ? ds.count : null,
      };
      const a: ActiveRun = {
        progress,
        job: r.job,
        ds,
        started: performance.now(),
        order: Int32Array.from(idx),
        cursor: 0,
        carry: 0,
        cancelled: false,
        // Simulate ~75 s runs regardless of dataset size, at realistic-looking speeds.
        targetAvg: Math.min(1.15e9, Math.max(180e6, bytesTotal / 75)),
        timer: 0,
      };
      a.timer = window.setInterval(() => tick(a), 250);
      active.set(runId, a);
      return runId;
    },
    async cancelRun(runId) {
      const a = active.get(runId);
      if (a) a.cancelled = true;
    },
    async activeRuns() {
      return [...active.values()].map((a) => ({ ...a.progress }));
    },
    async getRun(runId) {
      const r = store.runs.find((x) => x.id === runId);
      if (!r) throw new Error(`Run not found: ${runId}`);
      return r;
    },
    async listRuns(jobId, limit) {
      return store.runs
        .filter((r) => !jobId || r.jobId === jobId)
        .sort((a, b) => b.startedAt.localeCompare(a.startedAt))
        .slice(0, limit);
    },
    async queryItems(runId, q: ItemQuery): Promise<ItemPage> {
      const run = store.runs.find((x) => x.id === runId);
      const jobId = run?.jobId ?? runDatasets.get(runId)?.jobId;
      if (!jobId) return { total: 0, items: [], partial: false };
      const r = rec(jobId);
      const ds = getDataset(r);
      const want = new Set(q.classes.map((c) => CLS_ORDER.indexOf(c)).filter((c) => c >= 0));
      const s = q.search.trim().toLowerCase();
      const mirror = r.job.mode === "mirror";
      const extraIdx = CLS_ORDER.indexOf("extra");
      const items: ActionItem[] = [];
      let total = 0;
      for (let i = 0; i < ds.count; i++) {
        const c = ds.cls[i];
        if (c === extraIdx && !mirror) continue;
        if (want.size && !want.has(c)) continue;
        const root = c === extraIdx ? ds.dstRoot : ds.root;
        if (s) {
          const p = itemPath(root, i);
          if (!p.toLowerCase().includes(s)) continue;
          if (total >= q.offset && items.length < q.limit) items.push(mkItem(i, c, p, ds));
          total++;
          continue;
        }
        if (total >= q.offset && items.length < q.limit) items.push(mkItem(i, c, itemPath(root, i), ds));
        total++;
      }
      return { total, items, partial: false };
    },
    async folderBreakdown(runId, depth, limit) {
      const run = store.runs.find((x) => x.id === runId);
      if (!run) return [];
      const r = rec(run.jobId);
      const ds = getDataset(r);
      const agg = new Map<string, { bytes: number; files: number }>();
      const extraIdx = CLS_ORDER.indexOf("extra");
      for (let i = 0; i < ds.count; i++) {
        if (ds.cls[i] === extraIdx) continue;
        const rel = itemPath("", i).split("\\").slice(1, 1 + depth).join("\\");
        const a = agg.get(rel) ?? { bytes: 0, files: 0 };
        a.bytes += ds.size[i];
        a.files++;
        agg.set(rel, a);
      }
      return [...agg.entries()].map(([folder, v]) => ({ folder, ...v })).sort((a, b) => b.bytes - a.bytes).slice(0, limit);
    },
    async readLog(runId) {
      const r = store.runs.find((x) => x.id === runId);
      if (!r) return "";
      const lines = [
        "-------------------------------------------------------------------------------",
        "   ROBOCOPY     ::     Robust File Copy for Windows",
        "-------------------------------------------------------------------------------",
        `  Started : ${new Date(r.startedAt).toString()}`,
        `   Command: ${r.commandLine}`,
        "",
        ...Array.from({ length: 40 }, (_, k) => `\t    New File  \t\t${Math.round(itemSize(k))}\t${itemPath("\\\\fs01\\Projects", k)}`),
        "",
        "               Total    Copied   Skipped  Mismatch    FAILED    Extras",
        `    Dirs :  ${r.dirs.total}  ${r.dirs.copied}  ${r.dirs.skipped}  0  ${r.dirs.failed}  ${r.dirs.extras}`,
        `   Files :  ${r.files.total}  ${r.files.copied}  ${r.files.skipped}  0  ${r.files.failed}  ${r.files.extras}`,
        `   Bytes :  ${r.bytes.total}  ${r.bytes.copied}  ${r.bytes.skipped}  0  ${r.bytes.failed}  ${r.bytes.extras}`,
        `   Ended : ${new Date(r.endedAt ?? r.startedAt).toString()}`,
      ];
      return lines.join("\n");
    },
    async commandLine(job, kind) {
      return commandLine(job, kind);
    },
    async pickFolder() {
      return window.prompt("Folder path (mock picker):", "D:\\Data") || null;
    },
    async validatePath(path) {
      if (/^https:\/\//i.test(path.trim())) return { exists: true, isUnc: false };
      const isUnc = path.startsWith("\\\\");
      const ok = /^([a-zA-Z]:\\|\\\\[^\\]+\\[^\\]+)/.test(path);
      return { exists: ok, isUnc, message: ok ? undefined : "Not a drive or UNC path" };
    },
    ...mockSharePoint(),
    ...mockSmb(),
    async listMigrations() {
      return migLoad();
    },
    async getMigration(id) {
      const m = migLoad().find((x) => x.id === id);
      if (!m) throw new Error("Migration not found");
      return m;
    },
    async saveMigration(d) {
      if (!d.name.trim()) throw new Error("Migration name is required");
      if (!/^\\\\[^\\]+\\[^\\]+/.test(d.sourceShare.trim())) throw new Error("Source share must be a UNC path like \\\\oldfs\\Projects");
      if (!d.targetPath.trim()) throw new Error("Target path is required");
      const list = migLoad();
      const now = new Date().toISOString();
      const namespacePath = d.namespacePath?.trim() || null;
      const existing = d.id ? list.find((x) => x.id === d.id) : undefined;
      const m: Migration = existing
        ? { ...existing, ...d, namespacePath, id: existing.id, dfsrHealth: existing.dfsrHealth ?? null, namespaceReport: existing.namespaceReport ?? null, gpoDriveReport: existing.gpoDriveReport ?? null, sharePlan: existing.sharePlan ?? null, shareAction: existing.shareAction ?? null, namespacePlan: existing.namespacePlan ?? null, namespaceActions: existing.namespaceActions ?? [], updatedAt: now }
        : { ...d, namespacePath, id: uid("mig"), dfsrHealth: null, namespaceReport: null, gpoDriveReport: null, sharePlan: null, shareAction: null, namespacePlan: null, namespaceActions: [], createdAt: now, updatedAt: now };
      migSave(existing ? list.map((x) => (x.id === m.id ? m : x)) : [...list, m]);
      return m;
    },
    async deleteMigration(id) {
      migSave(migLoad().filter((x) => x.id !== id));
    },
    async createSeedJob(migrationId) {
      const list = migLoad();
      const m = list.find((x) => x.id === migrationId);
      if (!m) throw new Error("Migration not found");
      if (m.seedJobId && store.jobs.some((j) => j.job.id === m.seedJobId)) throw new Error("This migration already has a seed job");
      const job = await backend.saveJob(seedJobDraft(m));
      // Demo: a small, clean dataset so the seed run finishes quickly without failures.
      rec(job.id).dataset = { seed: 90 + store.jobs.length, count: 6_000, mix: [0.96, 0.03, 0.01, 0, 0, 0] };
      save(store);
      const next = { ...m, seedJobId: job.id, updatedAt: new Date().toISOString() };
      migSave(list.map((x) => (x.id === m.id ? next : x)));
      return next;
    },
    async migrationPermissions(migrationId, includeSubfolders) {
      const m = migLoad().find((x) => x.id === migrationId);
      if (!m) throw new Error("Migration not found");
      await new Promise((r) => setTimeout(r, 900));
      return mockPermissions(m.sourceShare, includeSubfolders);
    },
    async migrationDfsrHealth(migrationId) {
      const list = migLoad();
      const m = list.find((x) => x.id === migrationId);
      if (!m) throw new Error("Migration not found");
      await new Promise((r) => setTimeout(r, 1200));
      const next: Migration = { ...m, dfsrHealth: mockDfsr(m.sourceShare, m.targetPath), updatedAt: new Date().toISOString() };
      migSave(list.map((x) => (x.id === m.id ? next : x)));
      return next;
    },
    async migrationNamespaceCheck(migrationId) {
      const list = migLoad();
      const m = list.find((x) => x.id === migrationId);
      if (!m) throw new Error("Migration not found");
      if (!m.namespacePath?.trim()) throw new Error("Set the DFS namespace folder on this migration first");
      await new Promise((r) => setTimeout(r, 800));
      const next: Migration = { ...m, namespaceReport: mockNamespace(m.sourceShare, m.targetPath, m.namespacePath, list), updatedAt: new Date().toISOString() };
      migSave(list.map((x) => (x.id === m.id ? next : x)));
      return next;
    },
    async migrationNamespacePlan(migrationId, newTargetPath) {
      const list = migLoad();
      const m = list.find((x) => x.id === migrationId);
      if (!m) throw new Error("Migration not found");
      await new Promise((r) => setTimeout(r, 700));
      return nsRefresh(list, m, newTargetPath);
    },
    async migrationNamespaceChange(migrationId, kind, newTargetPath, fingerprint) {
      const list = migLoad();
      const m = list.find((x) => x.id === migrationId);
      if (!m) throw new Error("Migration not found");
      await new Promise((r) => setTimeout(r, 900));
      const fresh = nsRefresh(list, m, newTargetPath);
      const p = fresh.namespacePlan!;
      const blockers = { addTarget: p.addBlockers, bringOnline: p.onlineBlockers, takeOldOffline: p.offlineBlockers, removeOldTargets: p.removeBlockers }[kind];
      if (blockers.length) throw new Error(`Nothing was changed: ${blockers[0]}`);
      if (p.fingerprint !== fingerprint) throw new Error("Something changed in the namespace, the share or the DFS Replication check since the preview. Nothing was changed: review the new preview and confirm again.");
      const ns = p.namespacePath;
      const q = (v: string) => `'${v.replace(/'/g, "''")}'`;
      const setState = (tp: string, s: string) => `Set-DfsnFolderTarget -Path ${q(ns)} -TargetPath ${q(tp)} -State ${s}`;
      const base = { kind, computer: p.computer, namespacePath: ns, fingerprint: p.fingerprint, doneAt: new Date().toISOString(), doneBy: "CORP\\admin", undoneAt: null, undoneBy: null, undoNote: null };
      let rec: NamespaceAction;
      if (kind === "addTarget") {
        mockNsApply(ns, (ts) => ts.push({ targetPath: p.newTargetPath, state: p.newTargetState, priorityClass: "SiteCostNormal", priorityRank: 0 }));
        rec = { ...base, targets: [{ targetPath: p.newTargetPath, previousState: null, newState: p.newTargetState }], undoCommands: [`Remove-DfsnFolderTarget -Path ${q(ns)} -TargetPath ${q(p.newTargetPath)}`] };
      } else if (kind === "bringOnline") {
        const tp = p.onlineTarget!;
        mockNsApply(ns, (ts) => ts.filter((t) => nsNorm(t.targetPath) === nsNorm(tp)).forEach((t) => (t.state = "Online")));
        rec = { ...base, targets: [{ targetPath: tp, previousState: "Offline", newState: "Online" }], undoCommands: [setState(tp, "Offline")] };
      } else if (kind === "takeOldOffline") {
        const olds = p.oldOnlineTargets;
        mockNsApply(ns, (ts) => ts.filter((t) => olds.some((o) => nsNorm(o) === nsNorm(t.targetPath))).forEach((t) => (t.state = "Offline")));
        // Demo hook: on an "aged…" namespace the take-offline is recorded 8 days ago, so the
        // 7-day wait before removal is already over.
        const aged = ns.replace(/^\\+/, "").toLowerCase().startsWith("aged");
        const doneAt = aged ? new Date(Date.now() - 8 * 86_400_000).toISOString() : base.doneAt;
        rec = { ...base, doneAt, targets: olds.map((t) => ({ targetPath: t, previousState: "Online", newState: "Offline" })), undoCommands: olds.map((t) => setState(t, "Online")) };
      } else {
        const gone = p.removeTargets;
        mockNsApply(ns, (ts) => {
          for (const g of gone) ts.splice(ts.findIndex((t) => nsNorm(t.targetPath) === nsNorm(g.targetPath)), 1);
        });
        const targets: NamespaceActionTarget[] = gone.map((t) => ({ targetPath: t.targetPath, previousState: t.state, newState: "Removed", priorityClass: t.priorityClass, priorityRank: t.priorityRank }));
        rec = { ...base, targets, undoCommands: gone.map((t) => mockAddBack(ns, t)) };
      }
      const all = migLoad();
      const withRec = migPut(all, { ...fresh, namespaceActions: [...(fresh.namespaceActions ?? []), rec] });
      return nsRefresh(migLoad(), withRec, newTargetPath);
    },
    async migrationNamespaceUndo(migrationId, index) {
      const list = migLoad();
      const m = list.find((x) => x.id === migrationId);
      if (!m) throw new Error("Migration not found");
      await new Promise((r) => setTimeout(r, 900));
      const requested = m.namespacePlan?.newTargetPath || null;
      const fresh = nsRefresh(list, m, requested);
      const acts = fresh.namespaceActions ?? [];
      const rec = acts[index];
      if (!rec) throw new Error("This change is not recorded.");
      if (rec.undoneAt) throw new Error("This change was already undone.");
      if (acts.slice(index + 1).some((a) => !a.undoneAt)) throw new Error("Undo the later namespace change first: changes are undone newest first.");
      const r = fresh.namespaceReport!;
      if (nsNorm(rec.namespacePath) !== nsNorm(r.namespacePath)) throw new Error(`The migration's namespace folder changed since this change was made on ${rec.namespacePath}. Undo it by hand.`);
      if (r.error) throw new Error(`Nothing was changed: the namespace could not be read: ${r.error.message}`);
      const ns = rec.namespacePath;
      const find = (tp: string) => r.targets.find((t) => nsNorm(t.targetPath) === nsNorm(tp));
      const onlineOthers = (tp: string) => r.targets.filter((t) => t.online && nsNorm(t.targetPath) !== nsNorm(tp)).length;
      let note: string | null = null;
      let by: string | null = "CORP\\admin";
      const first = rec.targets[0];
      if (rec.kind === "addTarget") {
        const t = find(first.targetPath);
        if (!t) [note, by] = ["The added target was already gone.", null];
        else {
          if (t.state !== first.newState) throw new Error(`${t.targetPath} is now ${t.state}, not ${first.newState} as Syncdeck added it. Nothing was changed: change it back or remove it by hand.`);
          if (t.online && !onlineOthers(t.targetPath)) throw new Error(`${t.targetPath} is the only Online target of ${ns}. Nothing was changed.`);
          mockNsApply(ns, (ts) => ts.splice(ts.findIndex((x) => nsNorm(x.targetPath) === nsNorm(t.targetPath)), 1));
        }
      } else if (rec.kind === "bringOnline") {
        const t = find(first.targetPath);
        if (!t) [note, by] = ["The target was already gone.", null];
        else if (!t.online) [note, by] = ["The target was already Offline.", null];
        else {
          if (!onlineOthers(t.targetPath)) throw new Error(`${t.targetPath} is the only Online target of ${ns}. Nothing was changed.`);
          mockNsApply(ns, (ts) => ts.filter((x) => nsNorm(x.targetPath) === nsNorm(t.targetPath)).forEach((x) => (x.state = "Offline")));
        }
      } else if (rec.kind === "takeOldOffline") {
        const back: string[] = [];
        const skipped: string[] = [];
        for (const x of rec.targets) {
          const t = find(x.targetPath);
          if (!t) skipped.push(`${x.targetPath} is gone`);
          else if (t.online) skipped.push(`${x.targetPath} is already Online`);
          else back.push(t.targetPath);
        }
        note = skipped.length ? `Skipped: ${skipped.join("; ")}.` : null;
        if (!back.length) by = null;
        else mockNsApply(ns, (ts) => ts.filter((x) => back.some((b) => nsNorm(b) === nsNorm(x.targetPath))).forEach((x) => (x.state = "Online")));
      } else {
        // Undo of a removal: re-add each target that is still gone, Offline, with its priority.
        const back = rec.targets.filter((x) => !find(x.targetPath));
        const skipped = rec.targets.filter((x) => find(x.targetPath)).map((x) => `${x.targetPath} is a target again (${find(x.targetPath)!.state || "unknown state"})`);
        note = skipped.length ? `Skipped: ${skipped.join("; ")}.` : null;
        if (back.some((x) => !x.priorityClass || x.priorityRank == null)) throw new Error("The record has no usable referral priority. Nothing was changed: re-add it by hand.");
        if (!back.length) by = null;
        else mockNsApply(ns, (ts) => ts.push(...back.map((x) => ({ targetPath: x.targetPath, state: "Offline", priorityClass: x.priorityClass ?? null, priorityRank: x.priorityRank ?? null }))));
      }
      const all = migLoad();
      const undone = acts.map((a, i) => (i === index ? { ...a, undoneAt: new Date().toISOString(), undoneBy: by, undoNote: note } : a));
      const saved = migPut(all, { ...fresh, namespaceActions: undone });
      return nsRefresh(migLoad(), saved, requested);
    },
    async migrationGpoDriveCheck(migrationId) {
      const list = migLoad();
      const m = list.find((x) => x.id === migrationId);
      if (!m) throw new Error("Migration not found");
      await new Promise((r) => setTimeout(r, 1000));
      const next: Migration = { ...m, gpoDriveReport: mockGpoDrives(m.sourceShare, m.namespacePath), updatedAt: new Date().toISOString() };
      migSave(list.map((x) => (x.id === m.id ? next : x)));
      return next;
    },
    async migrationSharePlan(migrationId, shareName, permissionMode) {
      const list = migLoad();
      const m = list.find((x) => x.id === migrationId);
      if (!m) throw new Error("Migration not found");
      const name = (shareName ?? "").trim() || uncShareName(m.sourceShare);
      const bad = shareNameError(name);
      if (bad) throw new Error(bad);
      await new Promise((r) => setTimeout(r, 900));
      return migPut(list, { ...m, sharePlan: mockSharePlan(m, name, permissionMode, list), updatedAt: new Date().toISOString() });
    },
    async migrationShareCreate(migrationId, shareName, permissionMode, fingerprint) {
      const list = migLoad();
      const m = list.find((x) => x.id === migrationId);
      if (!m) throw new Error("Migration not found");
      if (m.shareAction && !m.shareAction.removedAt) throw new Error("Syncdeck already created a share for this migration. Remove it first to create it again.");
      await new Promise((r) => setTimeout(r, 1100));
      const plan = mockSharePlan(m, shareName.trim(), permissionMode, list);
      const refuse = plan.blockers[0]
        ? `The share was not created: ${plan.blockers[0]}`
        : plan.fingerprint !== fingerprint
          ? "Something changed since the preview (the old share, the target folder or the shares on this server). Nothing was created: review the new preview and confirm again."
          : null;
      if (refuse) {
        migPut(list, { ...m, sharePlan: plan });
        throw new Error(refuse);
      }
      const action: ShareAction = {
        computer: plan.computer, shareName: plan.shareName, path: plan.targetPath, description: plan.description, folderEnumerationMode: plan.folderEnumerationMode,
        cachingMode: plan.cachingMode, permissionMode: plan.permissionMode, grants: plan.grants, fingerprint: plan.fingerprint, createdAt: new Date().toISOString(), createdBy: "CORP\\admin",
      };
      const withAction: Migration = { ...m, shareAction: action };
      const all = list.map((x) => (x.id === m.id ? withAction : x));
      return migPut(all, { ...withAction, sharePlan: mockSharePlan(withAction, plan.shareName, permissionMode, all), updatedAt: new Date().toISOString() });
    },
    async migrationShareRemove(migrationId) {
      const list = migLoad();
      const m = list.find((x) => x.id === migrationId);
      if (!m) throw new Error("Migration not found");
      const rec = m.shareAction;
      if (!rec || rec.removedAt) throw new Error("Syncdeck has not created a share for this migration");
      await new Promise((r) => setTimeout(r, 900));
      const plan = mockSharePlan(m, rec.shareName, rec.permissionMode, list);
      const e = plan.existing.find((x) => x.name.toLowerCase() === rec.shareName.toLowerCase());
      if (e && (e.currentUsers || e.openFiles)) {
        migPut(list, { ...m, sharePlan: plan });
        throw new Error(`The share ${rec.shareName} is in use (${e.currentUsers} connected user(s), ${e.openFiles} open file(s)). Nothing was removed: try again when it is free.`);
      }
      const done: ShareAction = { ...rec, removedAt: new Date().toISOString(), removedBy: e ? "CORP\\admin" : null, removeNote: e ? null : "The share was already gone when you rolled back." };
      const gone: Migration = { ...m, shareAction: done };
      const all = list.map((x) => (x.id === m.id ? gone : x));
      return migPut(all, { ...gone, sharePlan: mockSharePlan(gone, rec.shareName, rec.permissionMode, all), updatedAt: new Date().toISOString() });
    },
    async migrationPrereqs(): Promise<PrereqReport> {
      await new Promise((r) => setTimeout(r, 600));
      return {
        isServer: true,
        osCaption: "Microsoft Windows Server 2022 Standard (demo)",
        modules: [
          { name: "DFSR", installed: true, version: "2.0.0.0" },
          { name: "DFSN", installed: true, version: "1.0.0.0" },
          { name: "GroupPolicy", installed: false, version: null },
        ],
        installCommand: "Install-WindowsFeature GPMC",
      };
    },
    async getSettings() {
      const raw = localStorage.getItem("syncdeck.mock.settings");
      return { runInBackground: true, ...(raw ? JSON.parse(raw) : {}) };
    },
    async saveSettings(settings) {
      localStorage.setItem("syncdeck.mock.settings", JSON.stringify(settings));
      return settings;
    },
    async getSchedulesPaused() {
      return paused;
    },
    async setSchedulesPaused(v) {
      paused = v;
      pausedSubs.forEach((cb) => cb(v));
    },
    onSchedulesPaused(cb): Unsubscribe {
      pausedSubs.add(cb);
      return () => pausedSubs.delete(cb);
    },
    onProgress(cb): Unsubscribe {
      progressSubs.add(cb);
      return () => progressSubs.delete(cb);
    },
    onFinished(cb): Unsubscribe {
      finishedSubs.add(cb);
      return () => finishedSubs.delete(cb);
    },
  };
  return backend;
}

function mkItem(i: number, c: number, path: string, ds: Dataset): ActionItem {
  const cls = CLS_ORDER[c];
  return {
    cls,
    path,
    size: ds.size[i],
    error: cls === "failed" ? [32, 5, 1920][i % 3] : null,
    message: cls === "failed" ? ["The process cannot access the file because it is being used by another process.", "Access is denied.", "The file cannot be accessed by the system."][i % 3] : null,
  };
}

// ---- SharePoint (simulated tenant) ----

const SP_KEY = "syncdeck.mock.sp.v1";
const SP_HOST = "https://contoso.sharepoint.com";
const SP_SITES = [
  { id: "site_projects", name: "Projects", path: "/sites/Projects", detail: "Project delivery" },
  { id: "site_finance", name: "Finance", path: "/sites/Finance", detail: "Finance team" },
  { id: "site_archive", name: "Archive 2019–2023", path: "/sites/Archive", detail: "Closed projects" },
  { id: "site_hr", name: "HR", path: "/teams/HR", detail: "People team" },
];
const SP_DRIVES: Record<string, string[]> = {
  site_projects: ["Documents", "Drawings", "Handover"],
  site_finance: ["Documents", "Invoices"],
  site_archive: ["Documents"],
  site_hr: ["Documents"],
};

interface SpMockState {
  profiles: SpProfile[];
  /** folderId -> child folders */
  folders: Record<string, SpNode[]>;
}

function spLoad(): SpMockState {
  try {
    const raw = localStorage.getItem(SP_KEY);
    if (raw) return JSON.parse(raw);
  } catch {
    /* fall through */
  }
  return {
    profiles: [{ id: "sp_demo", label: "Contoso (demo)", tenant: "contoso.onmicrosoft.com", clientId: "00000000-0000-0000-0000-000000000000", mode: "delegated", account: "admin@contoso.com", hasCredential: true }],
    folders: {},
  };
}
function spSave(st: SpMockState) {
  localStorage.setItem(SP_KEY, JSON.stringify(st));
}
const spDelay = <T,>(v: T, ms = 250) => new Promise<T>((r) => setTimeout(() => r(v), ms));

function spDriveUrl(driveId: string): string {
  const [siteId, name] = driveId.split("::");
  const site = SP_SITES.find((x) => x.id === siteId)!;
  return `${SP_HOST}${site.path}/${encodeURIComponent(name === "Documents" ? "Shared Documents" : name)}`;
}

function spChildren(st: SpMockState, folderId: string, webUrl: string): SpNode[] {
  if (!st.folders[folderId]) {
    const depth = folderId.split("/").length;
    const names = depth > 4 ? [] : CLIENTS.slice(0, 6 - depth).map((c, i) => (depth % 2 ? c : STAGES[i % STAGES.length]));
    st.folders[folderId] = names.map((n) => ({ id: `${folderId}/${n}`, name: n, webUrl: `${webUrl}/${encodeURIComponent(n)}`, detail: `${depth > 3 ? 0 : 4} items`, hasChildren: depth <= 3 }));
    spSave(st);
  }
  return st.folders[folderId];
}

/** Demo permission report. A source server named "offline…" shows the unreachable case. */
function mockPermissions(sourceShare: string, includeSubfolders: boolean): PermissionReport {
  const [server = "fs01", shareName = "Projects"] = sourceShare.replace(/^\\+/, "").split("\\");
  const base = { server, shareName, shareAccess: [], subfolders: [], subfoldersScanned: 0, subfoldersTruncated: false, includeSubfolders, scannedAt: new Date().toISOString() };
  if (server.toLowerCase().startsWith("offline")) {
    return {
      ...base,
      shareError: `Could not read the share definition from ${server}: The WinRM client cannot process the request. (demo)`,
      folderError: `The source folder ${sourceShare} is not reachable or you have no access to it.`,
    };
  }
  const P = (name: string | null, kind: Principal["kind"], sid: string): Principal => ({ name, kind, sid });
  const dom = "S-1-5-21-3623811015-3361044348-30300820";
  const rw = P("CORP\\Projects-RW", "domainGroup", `${dom}-1105`);
  const ro = P("CORP\\Projects-RO", "domainGroup", `${dom}-1106`);
  const mgr = P("CORP\\Projects-Managers", "domainGroup", `${dom}-1107`);
  const admins = P("BUILTIN\\Administrators", "builtin", "S-1-5-32-544");
  const system = P("NT AUTHORITY\\SYSTEM", "wellKnown", "S-1-5-18");
  const creator = P("CREATOR OWNER", "wellKnown", "S-1-3-0");
  const user = P("CORP\\jsmith", "domainUser", `${dom}-2231`);
  const local = P(`${server.toUpperCase()}\\Scanners`, "localGroup", "S-1-5-21-1004336348-1177238915-682003330-1009");
  const orphan = P(null, "orphaned", `${dom}-1874`);
  const e = (principal: Principal, rights: string, opts: Partial<AclEntry> = {}): AclEntry => ({
    principal, allow: true, rights, mask: 0, inherited: false, inheritanceFlags: 3, propagationFlags: 0, appliesTo: "This folder, subfolders and files", ...opts,
  });
  const subs: PermissionReport["subfolders"] = includeSubfolders
    ? [
        { path: `${sourceShare}\\HR`, protected: true, owner: admins, entries: [e(admins, "Full Control"), e(system, "Full Control"), e(mgr, "Modify"), e(user, "Modify")] },
        { path: `${sourceShare}\\Scans`, protected: false, owner: admins, entries: [e(local, "Modify")] },
        { path: `${sourceShare}\\Archive`, protected: false, owner: admins, entries: [e(rw, "Write", { allow: false, appliesTo: "This folder, subfolders and files" })] },
      ]
    : [];
  return {
    ...base,
    share: { name: shareName, path: `D:\\Shares\\${shareName}`, description: "Project files (demo)" },
    shareMethod: "Get-SmbShare",
    shareAccess: [
      { principal: P("Everyone", "wellKnown", "S-1-1-0"), allow: true, right: "Full Control" },
      { principal: rw, allow: true, right: "Change" },
      { principal: user, allow: true, right: "Read" },
    ],
    folder: {
      path: sourceShare,
      protected: true,
      owner: admins,
      entries: [
        e(admins, "Full Control"),
        e(system, "Full Control"),
        e(creator, "Full Control", { appliesTo: "Subfolders and files only", propagationFlags: 2 }),
        e(rw, "Modify"),
        e(ro, "Read & Execute"),
        e(mgr, "Modify"),
        e(user, "Modify"),
        e(local, "Read & Execute", { appliesTo: "This folder and subfolders", inheritanceFlags: 1 }),
        e(orphan, "Modify"),
      ],
    },
    subfolders: subs,
    subfoldersScanned: includeSubfolders ? 14 : 0,
  };
}

/**
 * Demo DFSR report for this server "FS02" (verdicts written out; the real app computes them in
 * dfsr.rs). Source "fs01…" is healthy, "offline…" is unreachable, a target outside D:\Shares
 * has no replicated folder, anything else shows an unhealthy folder still in initial sync.
 */
function mockDfsr(sourceShare: string, targetPath: string): DfsrReport {
  const old = (sourceShare.replace(/^\\+/, "").split("\\")[0] || "fs01").toUpperCase();
  const oldName = old.split(".")[0];
  const folder = targetPath.replace(/\\+$/, "").split("\\").pop() || "Projects";
  const me = "FS02";
  const base: DfsrReport = {
    computer: me, oldServer: old, localPaths: ["D:\\Shares\\Projects", "D:\\Shares\\Finance"], members: [], connections: [], backlog: [],
    serviceStatus: "Running", state: "unknown", threshold: 50, healthy: false, reasons: [], checkedAt: new Date().toISOString(),
  };
  if (!/^D:\\Shares\\/i.test(targetPath)) {
    const message = `No replicated folder on ${me} has the content path ${targetPath.replace(/\\+$/, "")}.`;
    return { ...base, error: { code: "noReplicatedFolder", message }, reasons: [message] };
  }
  const mem = (computer: string, role: DfsrMember["role"], extra: Partial<DfsrMember> = {}): DfsrMember => ({
    computer, role, contentPath: targetPath, enabled: true, readOnly: false, primaryMember: role === "old", ...extra,
  });
  const conn = (source: string, destination: string, enabled = true): DfsrConnection => ({ source, destination, found: true, enabled });
  const bl = (source: string, destination: string, count: number | null, sample: string[] = [], error: string | null = null): DfsrBacklog => ({
    source, destination, records: Math.min(count ?? 0, 100), verboseCount: count, sample, error, count, countAtLeast: false,
  });
  const topo = {
    groupName: `${folder} RG`, folderName: folder, domain: "corp.local", oldMember: oldName,
    members: [mem(oldName, "old"), mem(me, "this"), mem("BRANCH01", "other", { contentPath: `E:\\${folder}`, readOnly: true })],
  };
  if (old.toLowerCase().startsWith("offline")) {
    const err = `${old} does not answer on RPC (TCP 135): name, DNS or firewall.`;
    return {
      ...base, ...topo, oldReachable: false, stateCode: 4, state: "normal", initialSyncDone: true,
      connections: [conn(oldName, me), conn(me, oldName)], backlog: [bl(oldName, me, null, [], err), bl(me, oldName, null, [], err)],
      reasons: [`The old server ${oldName} does not answer on RPC (TCP 135).`],
    };
  }
  if (old.toLowerCase().startsWith("fs01")) {
    return {
      ...base, ...topo, oldReachable: true, stateCode: 4, state: "normal", initialSyncDone: true, healthy: true,
      connections: [conn(oldName, me), conn(me, oldName)],
      backlog: [bl(oldName, me, 7, [`\\Plans\\2027 budget.xlsx`, `\\Plans\\site-survey.pdf`]), bl(me, oldName, 0)],
    };
  }
  const sample = Array.from({ length: 10 }, (_, i) => `\\Ledgers\\2026\\batch-${String(i + 1).padStart(3, "0")}.csv`);
  return {
    ...base, ...topo, oldReachable: true, stateCode: 2, state: "initialSync", initialSyncDone: false,
    connections: [conn(oldName, me), conn(me, oldName, false)],
    backlog: [bl(oldName, me, 12431, sample), bl(me, oldName, 3)],
    reasons: [
      "This server's replication state is Initial sync, not Normal.",
      "Initial sync has not finished on this server.",
      `Connection ${me} → ${oldName} is disabled.`,
      `Backlog ${oldName} → ${me} is 12431 files (limit 50).`,
    ],
  };
}

/**
 * Demo namespace for this server "FS02", stateful per namespace folder (key NS_KEY) so slice 8
 * changes and undo can be tried; verdicts and plans are written out again here (the real app
 * computes them in dfsn.rs / dfsn/switch.rs). Seeds: a namespace host starting "nomodule" has no
 * DFSN module; a root path (no folder) is not a folder. A folder starting "eng" is before
 * cutover with two old targets (short and DNS name); old server "fs01…" is cut over (FS02 online,
 * old offline); folder "Finance" has an FS02 target on the wrong folder and the old target
 * online; anything else has no FS02 target yet. Changes: a namespace host starting "denied"
 * refuses with access denied; "busy" flips a branch target on every read (stale preview).
 */
interface MockNsTarget {
  targetPath: string;
  state: string;
  priorityClass?: string | null;
  priorityRank?: number | null;
  /** Fixed share path for seeded FS02 targets; others look up FS02's shares. */
  sharePath?: string | null;
}
const NS_ME = "FS02";
const NS_KEY = "syncdeck.mock.dfsn.v2";
const short = (h: string) => h.trim().split(".")[0].toLowerCase();
const uncHost = (p: string) => p.trim().replace(/^\\+/, "").split("\\")[0] ?? "";
const nsNorm = (p: string | null | undefined) => (p ?? "").trim().replace(/\\+$/, "").toLowerCase();
function nsLoad(): Record<string, MockNsTarget[]> {
  try {
    return JSON.parse(localStorage.getItem(NS_KEY) ?? "{}");
  } catch {
    return {};
  }
}
function nsSave(v: Record<string, MockNsTarget[]>) {
  localStorage.setItem(NS_KEY, JSON.stringify(v));
}
function nsSeed(old: string, folder: string, target: string): MockNsTarget[] {
  const t = (host: string, online: boolean, extra: Partial<MockNsTarget> = {}): MockNsTarget => ({
    targetPath: `\\\\${host}\\${folder}`, state: online ? "Online" : "Offline", priorityClass: "SiteCostNormal", priorityRank: 0, ...extra,
  });
  if (folder.toLowerCase().startsWith("eng")) return [t(`${old.toLowerCase()}.corp.local`, true), t(old, true), t("BRANCH01", true, { priorityClass: "GlobalLow" })];
  if (old.toLowerCase().startsWith("fs01")) return [t(old, false), t(NS_ME, true, { sharePath: target }), t("BRANCH01", true, { priorityClass: "GlobalLow" })];
  if (folder.toLowerCase() === "finance") return [t(old, true), t(NS_ME, true, { sharePath: `E:\\Old\\${folder}` })];
  return [t(old, true)];
}
/** FS02's shares in the demo: the hand-made ones plus every active share a demo migration created. */
function mockFs02Shares(all: Migration[]): { name: string; path: string }[] {
  const made = all.filter((x) => x.shareAction && !x.shareAction.removedAt).map((x) => ({ name: x.shareAction!.shareName, path: x.shareAction!.path }));
  return [{ name: "Finance", path: "D:\\Shares\\Finance" }, { name: "Data", path: "E:\\Data" }, ...made];
}

function mockNamespace(sourceShare: string, targetPath: string, namespacePath: string, all: Migration[] = [], shareName: string | null = null): NamespaceReport {
  const me = NS_ME;
  const old = (sourceShare.replace(/^\\+/, "").split("\\")[0] || "fs01").toUpperCase();
  const ns = namespacePath.trim().replace(/\\+$/, "");
  const parts = ns.replace(/^\\+/, "").split("\\").filter(Boolean);
  const folder = parts[parts.length - 1] ?? "Projects";
  const shares = mockFs02Shares(all);
  const planned = shareName
    ? (() => {
        const s = shares.find((x) => x.name.toLowerCase() === shareName.toLowerCase());
        return { name: shareName, path: s?.path ?? null, error: s ? null : `No share ${shareName} on ${me}: No MSFT_SMBShare objects found with property 'Name' equal to '${shareName}'.` };
      })()
    : null;
  const base: NamespaceReport = {
    computer: me, computerFqdn: "fs02.corp.local", namespacePath: ns, oldServer: old, targetPath: targetPath.trim(), folderState: "Online", targets: [], plannedShare: planned,
    onNewTarget: false, newTargetReasons: [], oldTargetRemoved: false, oldTargetReasons: [], checkedAt: new Date().toISOString(),
  };
  const fatal = (code: "moduleMissing" | "notAFolder", message: string): NamespaceReport => ({
    ...base, folderState: null, error: { code, message }, newTargetReasons: [message], oldTargetReasons: [message],
  });
  if (parts[0]?.toLowerCase().startsWith("nomodule")) {
    return fatal("moduleMissing", "The DFS Namespaces PowerShell module is not installed on this server. Install RSAT-DFS-Mgmt-Con (see the Prerequisites card).");
  }
  if (parts.length < 3) return fatal("notAFolder", `${ns} is a namespace root, not a folder. Set the migration's namespace path to the folder that points at the share.`);
  const st = nsLoad();
  const key = ns.toLowerCase();
  st[key] ??= nsSeed(old, folder, targetPath.trim().replace(/\\+$/, ""));
  if (parts[0].toLowerCase().startsWith("busy")) {
    const b = st[key].find((t) => short(uncHost(t.targetPath)) === "branch01");
    if (b) b.state = b.state === "Online" ? "Offline" : "Online";
  }
  nsSave(st);
  const targets: NamespaceTarget[] = st[key].map((raw) => {
    const host = uncHost(raw.targetPath);
    const role: NamespaceTarget["role"] = short(host) === short(me) ? "this" : short(host) === short(old) ? "old" : "other";
    let sharePath: string | null = null;
    let shareError: string | null = null;
    if (role === "this") {
      const name = raw.targetPath.replace(/^\\+/, "").split("\\")[1] ?? "";
      sharePath = raw.sharePath ?? shares.find((s) => s.name.toLowerCase() === name.toLowerCase())?.path ?? null;
      if (!sharePath) shareError = `No share ${name} on ${me}: No MSFT_SMBShare objects found`;
    }
    return { ...raw, sharePath, shareError, host, role, online: raw.state === "Online", localPath: sharePath };
  });
  const mine = targets.filter((t) => t.role === "this");
  const problem = (t: NamespaceTarget) =>
    !t.online ? `The target ${t.targetPath} is ${t.state}, not Online.` : t.shareError ? t.shareError : nsNorm(t.localPath) !== nsNorm(targetPath) ? `The target ${t.targetPath} points at ${t.localPath}, not the migration's target folder ${targetPath.trim()}.` : null;
  const problems = mine.map(problem).filter((x): x is string => !!x);
  const newTargetReasons = mine.length === 0 ? [`${ns} has no target on ${me}.`] : problems.length === mine.length ? problems : [];
  const oldTargetReasons = targets.filter((t) => t.role === "old" && t.online).map((t) => `The old server's target ${t.targetPath} is still Online.`);
  return { ...base, targets, onNewTarget: newTargetReasons.length === 0, newTargetReasons, oldTargetRemoved: oldTargetReasons.length === 0, oldTargetReasons };
}

/** Same as dfsn/switch.rs `planned_share_name`. */
function mockPlannedShareName(m: Migration): string | null {
  if (m.shareAction && !m.shareAction.removedAt) return m.shareAction.shareName;
  const p = m.sharePlan;
  return p && p.shareReady && nsNorm(p.targetPath) === nsNorm(m.targetPath) ? p.shareName : null;
}

/** Same rules and messages as dfsn/switch.rs `dfsr_gate`. */
function mockDfsrGate(h: DfsrReport | null | undefined): string | null {
  if (!h) return "DFS Replication has not been checked yet.";
  if (!h.healthy) return "The last DFS Replication check is not Healthy.";
  const t = Date.parse(h.checkedAt);
  if (Number.isNaN(t)) return "The time of the last DFS Replication check is unknown.";
  const hours = (Date.now() - t) / 3_600_000;
  if (hours > 24) return `The last DFS Replication check is ${Math.floor(hours)} hours old (limit 24).`;
  if (hours < -5 / 60) return "The last DFS Replication check is dated in the future.";
  return null;
}

/** Undo of a removal, for display (dfsn/switch.rs `add_back_command`). */
function mockAddBack(ns: string, t: RemovableTarget): string {
  const q = (v: string) => `'${v.replace(/'/g, "''")}'`;
  return `New-DfsnFolderTarget -Path ${q(ns)} -TargetPath ${q(t.targetPath)} -State Offline -ReferralPriorityClass ${q(t.priorityClass ?? "")} -ReferralPriorityRank ${t.priorityRank ?? 0}`;
}

const SOAK_DAYS = 7;
const PRIORITY_CLASSES = ["globalhigh", "sitecosthigh", "sitecostnormal", "sitecostlow", "globallow"];
const utcText = (ms: number) => new Date(ms).toISOString().slice(0, 16).replace("T", " ") + " UTC";

/**
 * Demo of dfsn/switch.rs `plan_removal`. The checklist gate uses the real `checklist()` with
 * overrides cleared and the fresh namespace check (the app mirrors it in migration.rs).
 */
function mockRemoval(m: Migration, r: NamespaceReport, fatal: string | null, seedJob: Job | null, running: boolean) {
  const ns = r.namespacePath;
  const old = r.targets.filter((t) => t.role === "old");
  const since = (tp: string) =>
    [...(m.namespaceActions ?? [])].reverse().find((a) => !a.undoneAt && a.kind === "takeOldOffline" && nsNorm(a.namespacePath) === nsNorm(ns) && a.targets.some((t) => nsNorm(t.targetPath) === nsNorm(tp)))?.doneAt ?? null;
  const removeTargets: RemovableTarget[] = old.filter((t) => !t.online).map((t) => ({ targetPath: t.targetPath, state: t.state, priorityClass: t.priorityClass ?? null, priorityRank: t.priorityRank ?? null, offlineSince: since(t.targetPath) }));
  const rm: string[] = [];
  const warn: string[] = [];
  if (fatal) rm.push(fatal);
  else {
    if (!removeTargets.length) rm.push("The old server has no Offline target to remove.");
    for (const t of old.filter((t) => t.online)) rm.push(`${t.targetPath} is still Online: take the old target offline first (step 3), then wait ${SOAK_DAYS} days.`);
    if (removeTargets.length) {
      if (!r.onNewTarget) rm.push(`The new target must be Online and point at the target folder. ${r.newTargetReasons[0] ?? ""}`.trim());
      const none = { dfsrHealthyOverride: null, shareCreatedOverride: null, namespaceOnNewTargetOverride: null, oldTargetRemovedOverride: null, noOldDriveMapsOverride: null, noOldGpoPathsOverride: null };
      const notDone = checklist({ ...m, namespaceReport: r, checklist: none }, seedJob, running)
        .steps.filter((s) => s.state !== "done" && s.key !== "namespaceOnNewTarget" && s.key !== "oldTargetRemoved")
        .map((s) => `${s.label}: ${(s.detail ?? "not done").replace(/\.$/, "")}.`);
      if (notDone.length) rm.push("Removal needs every cutover checklist step done from its own check (Safe to remove old server); overrides do not count.", ...notDone);
      for (const t of removeTargets) {
        if (t.state !== "Offline") rm.push(`${t.targetPath} is ${t.state || "in an unknown state"}, not Offline.`);
        const classOk = !!t.priorityClass && PRIORITY_CLASSES.includes(t.priorityClass.replace(/[^A-Za-z0-9]/g, "").toLowerCase());
        if (!classOk || t.priorityRank == null || t.priorityRank < 0 || t.priorityRank > 31) {
          rm.push(`The referral priority of ${t.targetPath} could not be read (${t.priorityClass ?? "no class"} rank ${t.priorityRank ?? "none"}), so undo could not re-add it as it was. Remove it by hand if you need to.`);
        }
        if (!t.offlineSince) {
          warn.push(`${t.targetPath} was taken offline outside Syncdeck, so Syncdeck cannot tell how long it has been Offline. Remove it only once clients have used the new target for at least ${SOAK_DAYS} days.`);
        } else {
          const s = Date.parse(t.offlineSince);
          const until = s + SOAK_DAYS * 86_400_000;
          if (Number.isNaN(s)) rm.push(`The time Syncdeck took ${t.targetPath} offline is unknown.`);
          else if (Date.now() < until) rm.push(`Syncdeck took ${t.targetPath} offline on ${utcText(s)}: remove it from ${utcText(until)} (${SOAK_DAYS} days Offline first).`);
        }
      }
    }
  }
  const q = (v: string) => `'${v.replace(/'/g, "''")}'`;
  return {
    removeTargets, canRemoveOld: !rm.length, removeBlockers: rm, removeWarnings: warn,
    removeCommands: removeTargets.map((t) => `Remove-DfsnFolderTarget -Path ${q(ns)} -TargetPath ${q(t.targetPath)}`),
  };
}

/** Demo of dfsn/switch.rs `build_plan` (same blockers and messages, simplified validation). */
function mockNamespacePlan(m: Migration, r: NamespaceReport, requested: string | null, seedJob: Job | null = null, running = false): NamespacePlan {
  const me = r.computer;
  const ns = r.namespacePath;
  const q = (v: string) => `'${v.replace(/'/g, "''")}'`;
  const setState = (tp: string, s: string) => `Set-DfsnFolderTarget -Path ${q(ns)} -TargetPath ${q(tp)} -State ${s}`;
  const share = mockPlannedShareName(m);
  const gate = mockDfsrGate(m.dfsrHealth);
  const fatal = r.error ? `The namespace could not be read: ${r.error.message}` : null;
  const notes: string[] = [];
  const oldFqdn = r.targets.some((t) => t.role === "old" && t.host.includes("."));
  const suggested = share ? `\\\\${oldFqdn && r.computerFqdn ? r.computerFqdn : me}\\${share}` : "";
  const newTargetPath = requested?.trim() || suggested;
  const newTargetState = gate ? "Offline" : "Online";
  const add: string[] = [];
  if (fatal) add.push(fatal);
  else if (!share) add.push("Create the share on this server first (Share on this server), then preview again.");
  else {
    const s = r.plannedShare;
    if (!s || s.name.toLowerCase() !== share.toLowerCase()) add.push(`The share ${share} on ${me} was not checked. Preview again.`);
    else if (s.error) add.push(s.error);
    else if (nsNorm(s.path) !== nsNorm(r.targetPath)) add.push(`The share ${share} on ${me} points at ${s.path}, not the target folder ${r.targetPath.trim()}.`);
    const p = newTargetPath.replace(/^\\+/, "").split("\\");
    if (!/^\\\\[^\\]+\\[^\\]+$/.test(newTargetPath)) add.push("The new target must be the share itself, like \\\\server\\share, without a subfolder or trailing backslash.");
    else if (short(p[0]) !== short(me)) add.push(`The new target must be on this server (${me}), not ${p[0]}.`);
    else if (p[1].toLowerCase() !== share.toLowerCase()) add.push(`The new target must use the share ${share}.`);
    const dup = r.targets.find((t) => t.role === "this" && t.targetPath.replace(/^\\+/, "").split("\\").length === 2 && t.targetPath.split("\\").pop()!.toLowerCase() === share.toLowerCase());
    if (dup) add.push(`${dup.targetPath} is already a target of this folder (${dup.state || "unknown state"}).`);
  }
  const offlineMine = r.targets.filter((t) => t.role === "this" && !t.online);
  const good = offlineMine.find((t) => !t.shareError && nsNorm(t.localPath) === nsNorm(r.targetPath));
  const onlineTarget = (good ?? offlineMine[0])?.targetPath ?? null;
  const online: string[] = [];
  if (fatal) online.push(fatal);
  else if (!offlineMine.length) online.push("There is no Offline target on this server to bring online.");
  else {
    if (r.onNewTarget) online.push("A target on this server is already Online on the target folder.");
    if (!good) {
      const t = offlineMine[0];
      online.push(t.shareError ?? `The target ${t.targetPath} points at ${t.localPath}, not the target folder ${r.targetPath.trim()}.`);
    }
    if (gate) online.push(`Bringing it online needs a Healthy DFS Replication check from the last 24 hours. ${gate} Check DFS Replication again.`);
  }
  const oldOnline = r.targets.filter((t) => t.role === "old" && t.online).map((t) => t.targetPath);
  const off: string[] = [];
  if (fatal) off.push(fatal);
  else if (!oldOnline.length) off.push("The old server has no Online target: nothing to take offline.");
  else if (!r.onNewTarget) off.push(`Take the old target offline only once the new target is Online and points at the target folder. ${r.newTargetReasons[0] ?? ""}`.trim());
  for (const t of r.targets.filter((t) => t.role === "old")) {
    if ((t.priorityClass && t.priorityClass !== "SiteCostNormal") || (t.priorityRank ?? 0) !== 0) {
      notes.push(`The old target ${t.targetPath} uses referral priority ${t.priorityClass} (rank ${t.priorityRank ?? 0}). The new target gets the default (SiteCostNormal); Syncdeck does not copy or change referral priority.`);
    }
  }
  const removal = mockRemoval(m, r, fatal, seedJob, running);
  const fingerprint = String(hashStr(JSON.stringify([ns.toLowerCase(), share, r.plannedShare?.path, newTargetPath.toLowerCase(), newTargetState, r.targets.map((t) => [t.targetPath.toLowerCase(), t.state, t.localPath, t.priorityClass, t.priorityRank])])));
  return {
    computer: me, namespacePath: ns, oldServer: r.oldServer, targetPath: r.targetPath, shareName: share, reportCheckedAt: r.checkedAt,
    suggestedTargetPath: suggested, newTargetPath, newTargetState,
    newTargetStateReason: gate ? `Added Offline: ${gate} Bring it online once a DFS Replication check is Healthy.` : "The last DFS Replication check is Healthy and less than 24 hours old.",
    canAdd: !add.length, addBlockers: add, addCommand: `New-DfsnFolderTarget -Path ${q(ns)} -TargetPath ${q(newTargetPath)} -State ${newTargetState}`,
    onlineTarget, canBringOnline: !online.length, onlineBlockers: online, onlineCommand: onlineTarget ? setState(onlineTarget, "Online") : "",
    oldOnlineTargets: oldOnline, canTakeOldOffline: !off.length, offlineBlockers: off, offlineCommands: oldOnline.map((t) => setState(t, "Offline")),
    ...removal,
    notes, fingerprint, checkedAt: new Date().toISOString(),
  };
}

/** Runs the demo check + plan for `m` and stores both. */
function mockNsRefresh(list: Migration[], m: Migration, requested: string | null, seedJob: Job | null = null, running = false): Migration {
  if (!m.namespacePath?.trim()) throw new Error("Set the DFS namespace folder on this migration first");
  const report = mockNamespace(m.sourceShare, m.targetPath, m.namespacePath, list, mockPlannedShareName(m));
  return migPut(list, { ...m, namespaceReport: report, namespacePlan: mockNamespacePlan(m, report, requested, seedJob, running), updatedAt: new Date().toISOString() });
}

/** Demo of dfsn_apply.ps1: changes the stored demo namespace. */
function mockNsApply(ns: string, f: (targets: MockNsTarget[]) => void) {
  if (ns.replace(/^\\+/, "").toLowerCase().startsWith("denied")) {
    throw new Error(`Access denied: CORP\\helpdesk cannot change the namespace ${ns}. Run Syncdeck as an account with rights on the namespace (Domain Admins, or delegated management of this namespace). Nothing was changed.`);
  }
  const st = nsLoad();
  f((st[ns.toLowerCase()] ??= []));
  nsSave(st);
}

/**
 * Demo GPO report (verdicts written out; the real app computes them in gpo.rs), keyed on the old
 * server (source share host):
 * - "nomodule…": GroupPolicy module missing (both steps fail);
 * - "fs01…": maps, a shortcut and a redirection through the namespace only, plus items that
 *   still point at the old server but are disabled (item disabled, GPO user or computer settings
 *   disabled: shown, not blocking), and variable paths (warnings);
 * - "fs03…": enabled maps, a shortcut and a redirection on the old server (block), with
 *   item-level targeting, a links error and an unreadable Shortcuts.xml;
 * - anything else: clean, nothing relevant.
 * `legacyGpoReport` strips it to what slice 5 stored (no shortcuts or redirections).
 */
function mockGpoDrives(sourceShare: string, namespacePath: string | null | undefined): GpoDriveReport {
  const host = sourceShare.trim().replace(/^\\+/, "").split("\\")[0] || "fs01";
  const ns = (namespacePath ?? "").trim();
  const nsBase = ns.replace(/\\+$/, "") || "\\\\corp.local\\files\\Projects";
  const base: GpoDriveReport = {
    computer: "FS02", domain: "corp.local", oldServer: host, namespacePath: ns, gpoCount: 38, driveGpoCount: 4, shortcutGpoCount: 6, redirectGpoCount: 2, gpos: [],
    noOldDriveMaps: true, reasons: [], warnings: [], pathsChecked: true, noOldGpoPaths: true, pathReasons: [], pathWarnings: [], checkedAt: new Date().toISOString(),
  };
  const hostOf = (path: string) => (path.startsWith("\\\\") ? path.replace(/^\\+/, "").split("\\")[0] : "");
  const map = (letter: string, path: string, cls: GpoDriveMap["class"], extra: Partial<GpoDriveMap> = {}): GpoDriveMap => ({
    uid: `{${letter}-${path}}`, letter, action: "U", path, label: "", disabled: false, itemLevelTargeting: false,
    host: hostOf(path), class: cls, blocks: false, ...extra,
  });
  const sc = (name: string, side: GpoShortcut["side"], targetPath: string, cls: GpoMapClass, extra: Partial<GpoShortcut> = {}): GpoShortcut => ({
    uid: `{sc-${name}}`, name, side, action: "U", targetType: "FILESYSTEM", targetPath, shortcutPath: `%DesktopDir%\\${name}`,
    disabled: false, itemLevelTargeting: false, host: hostOf(targetPath), class: cls, blocks: false, ...extra,
  });
  const rd = (folder: string, folderId: string, path: string, cls: GpoMapClass, extra: Partial<GpoRedirect> = {}): GpoRedirect => ({
    folder, folderId, sid: "S-1-1-0", group: "Everyone", path, flags: 0x1211, host: hostOf(path), class: cls, blocks: false, ...extra,
  });
  const DOCS = "{FDD39AD0-238F-46AF-ADB4-6C85480369C7}";
  const DESK = "{B4BFCC3A-DB2C-424C-B029-7FE99A87C641}";
  const gpo = (name: string, maps: GpoDriveMap[], extra: Partial<GpoDrives> = {}): GpoDrives => ({
    name, id: `${name.length}a1b2c3-0000-4000-8000-${name.length.toString().padStart(12, "0")}`, status: "AllSettingsEnabled",
    links: [{ somPath: "corp.local/Staff", somName: "Staff", enabled: true, enforced: false }], pathErrors: [], maps, shortcuts: [], redirects: [],
    redirectFile: null, userDisabled: false, machineDisabled: false, ...extra,
  });
  const h = host.toLowerCase();
  if (h.startsWith("nomodule")) {
    const message = "The GroupPolicy PowerShell module is not installed on this server. Install GPMC (see the Prerequisites card).";
    return {
      ...base, domain: null, gpoCount: 0, driveGpoCount: 0, shortcutGpoCount: 0, redirectGpoCount: 0, error: { code: "moduleMissing", message },
      noOldDriveMaps: false, reasons: [message], noOldGpoPaths: false, pathReasons: [message],
    };
  }
  if (h.startsWith("fs01")) {
    const variable = "\\\\%HOMESERVER%\\Home$\\%USERNAME%";
    const deskVar = "\\\\%HOMESERVER%\\Redirect\\%USERNAME%\\Desktop";
    return {
      ...base,
      gpos: [
        gpo("Drive maps - Staff", [
          map("P", nsBase, "namespace", { label: "Projects" }),
          map("H", `\\\\${host}\\Home$\\%USERNAME%`, "oldServer", { disabled: true, action: "R" }),
          map("U", variable, "unresolved"),
        ], {
          shortcuts: [
            sc("Projects", "user", nsBase, "namespace"),
            sc("Old projects", "user", `\\\\${host}\\Projects`, "oldServer", { disabled: true }),
          ],
        }),
        gpo("Legacy maps (retired)", [map("S", `\\\\${host}\\Shared`, "oldServer", { action: "C" })], { status: "UserSettingsDisabled", userDisabled: true, links: [] }),
        gpo("Kiosk tools", [], { status: "ComputerSettingsDisabled", machineDisabled: true, shortcuts: [sc("Tools", "machine", `\\\\${host}\\Tools\\menu.exe`, "oldServer")] }),
        gpo("Folder redirection - Staff", [], {
          redirectFile: "fdeploy1.ini",
          redirects: [
            rd("Documents", DOCS, `${nsBase}\\Users\\%USERNAME%\\Documents`, "namespace"),
            rd("Desktop", DESK, deskVar, "unresolved", { sid: "S-1-5-21-1004336348-1177238915-682003330-1105", group: "CORP\\Sales" }),
          ],
        }),
      ],
      warnings: [`GPO "Drive maps - Staff" maps U: to ${variable}: the variable is not resolved, check it by hand.`],
      pathWarnings: [`GPO "Folder redirection - Staff" redirects Desktop for CORP\\Sales to ${deskVar}: the variable is not resolved, check it by hand.`],
    };
  }
  if (h.startsWith("fs03")) {
    const folder = sourceShare.trim().replace(/^\\+/, "").split("\\")[1] || "Finance";
    const m1 = map("F", `\\\\${host}\\${folder}`, "oldServer", { blocks: true, label: folder });
    const m2 = map("R", `\\\\${host}.corp.local\\Reports`, "oldServer", { blocks: true, itemLevelTargeting: true, action: "R" });
    const s1 = sc(`${folder} app`, "user", `\\\\${host}\\Apps\\${folder}.exe`, "oldServer", { blocks: true, itemLevelTargeting: true });
    const r1 = rd("Documents", DOCS, `\\\\${host}\\Users$\\%USERNAME%\\Documents`, "oldServer", { blocks: true });
    const readErr = "Could not read the computer shortcuts of Kiosk - Finance: Access to the path is denied.";
    return {
      ...base,
      gpos: [
        gpo(`Drive maps - ${folder}`, [m1], { links: [{ somPath: `corp.local/${folder}`, somName: folder, enabled: true, enforced: true }], shortcuts: [s1] }),
        gpo("Drive maps - Managers", [m2], { linksError: "Could not read the links of Drive maps - Managers: The RPC server is unavailable.", links: [] }),
        gpo("Folder redirection - All users", [], { redirectFile: "fdeploy1.ini", redirects: [r1] }),
        gpo("Kiosk - Finance", [], { pathErrors: [readErr] }),
      ],
      noOldDriveMaps: false,
      reasons: [`GPO "Drive maps - ${folder}" maps F: to ${m1.path}.`, `GPO "Drive maps - Managers" maps R: to ${m2.path}.`],
      noOldGpoPaths: false,
      pathReasons: [
        `GPO "Drive maps - ${folder}" has a user shortcut "${s1.name}" to ${s1.targetPath}.`,
        `GPO "Folder redirection - All users" redirects Documents to ${r1.path}.`,
        readErr,
      ],
    };
  }
  return base;
}

/** A report as slice 5 stored it: drive maps only. */
function legacyGpoReport(r: GpoDriveReport): GpoDriveReport {
  const { shortcutGpoCount: _s, redirectGpoCount: _r, pathsChecked: _p, noOldGpoPaths: _n, pathReasons: _pr, pathWarnings: _pw, ...rest } = r;
  return {
    ...rest,
    gpos: r.gpos
      .filter((g) => g.maps.length > 0 || g.readError)
      .map(({ pathErrors: _e, shortcuts: _sc, redirects: _rd, redirectFile: _f, machineDisabled: _m, ...g }) => g),
  };
}

/** \\fs01\Projects -> "Projects". */
function uncShareName(p: string): string {
  return p.trim().replace(/^\\+/, "").split("\\").filter(Boolean)[1] ?? "";
}

/** Same rules as share.rs `validate_share_name`. */
function shareNameError(n: string): string | null {
  if (!n.trim()) return "Enter a share name";
  if (n.trim().length > 80) return "A share name can have at most 80 characters";
  if (n === "." || n === "..") return `${n} is not a valid share name`;
  const c = [...n].find((ch) => '\\/[]:|<>+=;,?*"'.includes(ch) || ch.charCodeAt(0) < 32);
  return c ? `A share name cannot contain '${c}'` : null;
}

/**
 * Demo share preview on this server "FS02" (rules written out again; the real app works them out
 * in share.rs). FS02 already has "Finance" on D:\Shares\Finance and "Data" on E:\Data, plus every
 * share a demo migration created. An old server starting "noadmin" means Syncdeck is not elevated;
 * "fs03…" is an older server (no ABE or caching mode). Targets outside D:\Shares do not exist.
 * A created share whose name contains "inuse" has users connected, so rollback refuses.
 */
function mockSharePlan(m: Migration, shareName: string, mode: SharePermissionMode, all: Migration[]): SharePlan {
  const me = "FS02";
  const old = (m.sourceShare.replace(/^\\+/, "").split("\\")[0] || "fs01").toLowerCase();
  const oldShort = old.split(".")[0];
  const srcName = uncShareName(m.sourceShare) || "Projects";
  const target = m.targetPath.trim();
  const norm = (p: string | null | undefined) => (p ?? "").trim().replace(/\\+$/, "").toLowerCase();
  const share = (name: string, path: string, extra: Partial<ExistingShare> = {}): ExistingShare => ({
    name, path, description: "", folderEnumerationMode: "Unrestricted", cachingMode: "Manual",
    access: [{ account: "Everyone", sid: "S-1-1-0", right: "Read", allow: true }], currentUsers: 0, openFiles: 0, ...extra,
  });
  const created = all
    .filter((x) => x.shareAction && !x.shareAction.removedAt)
    .map((x) => {
      const a = x.shareAction!;
      const busy = /inuse/i.test(a.shareName);
      return share(a.shareName, a.path, {
        description: a.description, folderEnumerationMode: a.folderEnumerationMode, cachingMode: a.cachingMode,
        access: a.grants.map((g) => ({ account: g.account, sid: g.sid, right: g.right[0].toUpperCase() + g.right.slice(1), allow: true })),
        currentUsers: busy ? 2 : 0, openFiles: busy ? 5 : 0,
      });
    });
  const onServer = [share("Finance", "D:\\Shares\\Finance", { description: "Finance (created by hand)", currentUsers: 14, openFiles: 37 }), share("Data", "E:\\Data"), ...created];
  const existing = onServer.filter((e) => e.name.toLowerCase() === shareName.toLowerCase() || norm(e.path) === norm(target));
  const win32 = oldShort.startsWith("fs03");
  const dom = "S-1-5-21-3623811015-3361044348-30300820";
  const sourceAccess: ShareAccessRaw[] = [
    { account: "BUILTIN\\Administrators", sid: "S-1-5-32-544", right: "Full", allow: true },
    { account: `CORP\\${srcName}-RW`, sid: `${dom}-1105`, right: "Change", allow: true },
    { account: `CORP\\${srcName}-RO`, sid: `${dom}-1106`, right: "Read", allow: true },
    { account: "CORP\\jsmith", sid: `${dom}-2231`, right: "Read", allow: true },
    { account: `${oldShort.toUpperCase()}\\Scanners`, sid: null, right: "Change", allow: true },
    { account: `${dom}-1874`, sid: null, right: "Read", allow: true },
    { account: "CORP\\Contractors", sid: `${dom}-1300`, right: "Full", allow: false },
  ];
  const p: SharePlan = {
    computer: me, sourceShare: m.sourceShare.trim(), targetPath: target, shareName, permissionMode: mode, error: null,
    elevated: !oldShort.startsWith("noadmin"), targetExists: /^D:\\Shares\\/i.test(target),
    source: { name: srcName, path: `D:\\Shares\\${srcName}`, description: `${srcName} files`, folderEnumerationMode: win32 ? null : "AccessBased", cachingMode: win32 ? null : "Manual" },
    sourceMethod: win32 ? "Win32_Share" : "Get-SmbShare", sourceError: null, sourceAccess, existing, existingError: null,
    description: `${srcName} files`, folderEnumerationMode: win32 ? "Unrestricted" : "AccessBased", cachingMode: "Manual",
    grants: [], skipped: [], notes: [], blockers: [], canCreate: false, shareReady: false, readyReasons: [], command: "", fingerprint: "", checkedAt: new Date().toISOString(),
  };
  if (win32) p.notes.push("The old server does not report access-based enumeration or the caching mode (Windows Server 2008 R2 or older): the defaults are used (ABE off, manual caching).");
  if (mode === "copy") {
    const rank: Record<ShareRight, number> = { read: 0, change: 1, full: 2 };
    for (const a of sourceAccess) {
      const skip = (reason: string) => p.skipped.push({ account: a.account, right: a.right, reason } satisfies SkippedGrant);
      const host = a.account.includes("\\") ? a.account.split("\\")[0].toLowerCase() : "";
      const right = (["Full", "Change", "Read"].includes(a.right) ? a.right.toLowerCase() : null) as ShareRight | null;
      if (!a.allow) skip("Deny entry: not copied. Add it by hand if you still need it.");
      else if (!right) skip("Custom share right: not copied.");
      else if (host && host === oldShort) skip("Local account on the old server: it does not exist on this server.");
      else if (a.account.startsWith("S-1-")) skip("Orphaned SID: the account no longer exists.");
      else if (!a.sid) skip("Does not resolve on this server.");
      else {
        const g = p.grants.find((x) => x.sid === a.sid);
        if (g) g.right = rank[right] > rank[g.right] ? right : g.right;
        else p.grants.push({ account: a.account, sid: a.sid, right } satisfies ShareGrant);
      }
    }
  } else {
    p.grants = [{ account: "NT AUTHORITY\\Authenticated Users", sid: "S-1-5-11", right: "full" }];
  }
  const same = existing.find((e) => e.name.toLowerCase() === shareName.toLowerCase());
  if (!/^[A-Za-z]:\\/.test(target)) p.blockers.push("The target folder must be a local path on this server, like D:\\Shares\\Projects.");
  else if (!p.targetExists) p.blockers.push(`The target folder ${target} does not exist on this server. Run the seed job first.`);
  if (same && norm(same.path) === norm(target)) p.blockers.push(`\\\\${me}\\${same.name} already exists on the target folder: nothing to create.`);
  else if (same) p.blockers.push(`A share named ${same.name} already exists on ${me} at ${same.path}.`);
  for (const e of existing.filter((e) => norm(e.path) === norm(target) && e.name.toLowerCase() !== shareName.toLowerCase())) {
    p.blockers.push(`The target folder is already shared as ${e.name}. To use that share, set the share name to ${e.name} and preview again.`);
  }
  if (!p.grants.length) p.blockers.push("No share permission can be copied from the old share. Choose Authenticated Users: Full Control, or fix the old share's permissions.");
  if (!p.elevated) p.blockers.push("Syncdeck is not running as administrator on this server. Restart it with Run as administrator to create the share.");
  p.canCreate = p.blockers.length === 0;
  p.readyReasons = same && norm(same.path) === norm(target) ? [] : same ? [`The share ${same.name} on ${me} points at ${same.path}, not the target folder.`] : [`There is no share named ${shareName} on ${me} yet.`];
  p.shareReady = p.readyReasons.length === 0;
  const q = (v: string) => `'${v.replace(/'/g, "''")}'`;
  const by = (r: ShareRight, param: string) => {
    const n = p.grants.filter((g) => g.right === r).map((g) => q(g.account));
    return n.length ? ` -${param} ${n.join(",")}` : "";
  };
  p.command = `New-SmbShare -Name ${q(shareName)} -Path ${q(target)}${p.description ? ` -Description ${q(p.description)}` : ""} -FolderEnumerationMode ${p.folderEnumerationMode} -CachingMode ${p.cachingMode}${by("full", "FullAccess")}${by("change", "ChangeAccess")}${by("read", "ReadAccess")}`;
  p.fingerprint = String(hashStr(JSON.stringify([shareName, mode, target, p.grants, existing.map((e) => [e.name, e.path]), p.elevated])));
  return p;
}

function hashStr(s: string): number {
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) h = Math.imul(h ^ s.charCodeAt(i), 16777619) >>> 0;
  return h;
}

function migPut(list: Migration[], next: Migration): Migration {
  migSave(list.map((x) => (x.id === next.id ? next : x)));
  return next;
}

const MIG_KEY = "syncdeck.mock.migrations.v8";
function migLoad(): Migration[] {
  try {
    const raw = localStorage.getItem(MIG_KEY);
    if (raw) return JSON.parse(raw);
  } catch {
    /* ignore */
  }
  const now = new Date().toISOString();
  const demo: Migration[] = [
    {
      id: "mig_demo",
      name: "Projects (FS01 → FS02)",
      sourceShare: "\\\\fs01\\Projects",
      targetPath: "D:\\Shares\\Projects",
      namespacePath: "\\\\corp.local\\files\\Projects",
      seedJobId: null,
      checklist: { dfsrHealthyOverride: null, shareCreatedOverride: null, namespaceOnNewTargetOverride: null, oldTargetRemovedOverride: null, noOldDriveMapsOverride: null, noOldGpoPathsOverride: null },
      dfsrHealth: mockDfsr("\\\\fs01\\Projects", "D:\\Shares\\Projects"),
      namespaceReport: mockNamespace("\\\\fs01\\Projects", "D:\\Shares\\Projects", "\\\\corp.local\\files\\Projects"),
      gpoDriveReport: mockGpoDrives("\\\\fs01\\Projects", "\\\\corp.local\\files\\Projects"),
      createdAt: now,
      updatedAt: now,
    },
    {
      id: "mig_demo_finance",
      name: "Finance (FS03 → FS02)",
      sourceShare: "\\\\fs03\\Finance",
      targetPath: "D:\\Shares\\Finance",
      namespacePath: "\\\\corp.local\\files\\Finance",
      seedJobId: null,
      checklist: { dfsrHealthyOverride: null, shareCreatedOverride: null, namespaceOnNewTargetOverride: null, oldTargetRemovedOverride: null, noOldDriveMapsOverride: null, noOldGpoPathsOverride: null },
      dfsrHealth: mockDfsr("\\\\fs03\\Finance", "D:\\Shares\\Finance"),
      // Checked before slice 6: drive maps only, so "No redirects/shortcuts" asks to check again.
      gpoDriveReport: legacyGpoReport(mockGpoDrives("\\\\fs03\\Finance", "\\\\corp.local\\files\\Finance")),
      createdAt: now,
      updatedAt: now,
    },
    {
      // Slice 8 demo: before cutover, old targets by short and DNS name, no share on FS02 yet,
      // DFSR not checked (so a new target is added Offline until DFSR is checked).
      id: "mig_demo_eng",
      name: "Engineering (FS01 → FS02)",
      sourceShare: "\\\\fs01\\Engineering",
      targetPath: "D:\\Shares\\Engineering",
      namespacePath: "\\\\corp.local\\files\\Engineering",
      seedJobId: null,
      checklist: { dfsrHealthyOverride: null, shareCreatedOverride: null, namespaceOnNewTargetOverride: null, oldTargetRemovedOverride: null, noOldDriveMapsOverride: null, noOldGpoPathsOverride: null },
      createdAt: now,
      updatedAt: now,
    },
  ];
  // FS02 already has a hand-made Finance share on the target folder: the step is done (adopted).
  demo[1].sharePlan = mockSharePlan(demo[1], "Finance", "copy", demo);
  migSave(demo);
  return demo;
}
function migSave(v: Migration[]) {
  localStorage.setItem(MIG_KEY, JSON.stringify(v));
}

function mockSharePoint() {
  return {
    async spListProfiles() {
      return spDelay(spLoad().profiles, 80);
    },
    async spSaveProfile(p: SpProfileInput) {
      const st = spLoad();
      const existing = st.profiles.find((x) => x.id === p.id);
      const prof: SpProfile = { id: existing?.id ?? uid("sp"), label: p.label || p.tenant, tenant: p.tenant, clientId: p.clientId, mode: p.mode, account: existing?.account ?? null, hasCredential: p.mode === "clientCredentials" ? !!p.clientSecret || !!existing?.hasCredential : !!existing?.hasCredential };
      st.profiles = existing ? st.profiles.map((x) => (x.id === prof.id ? prof : x)) : [...st.profiles, prof];
      spSave(st);
      return spDelay(prof);
    },
    async spDeleteProfile(id: string) {
      const st = spLoad();
      st.profiles = st.profiles.filter((p) => p.id !== id);
      spSave(st);
    },
    async spSignIn(profileId: string) {
      const st = spLoad();
      const p = st.profiles.find((x) => x.id === profileId);
      if (!p) throw new Error("Connection not found");
      p.hasCredential = true;
      p.account = p.mode === "delegated" ? "admin@contoso.com" : "app-only";
      spSave(st);
      return spDelay(p, 900);
    },
    async spCancelSignIn() {},
    async spSearchSites(_profileId: string, query: string) {
      const q = query.trim().toLowerCase();
      return spDelay(SP_SITES.filter((x) => !q || q === "*" || x.name.toLowerCase().includes(q)).map((x) => ({ id: x.id, name: x.name, webUrl: SP_HOST + x.path, detail: SP_HOST + x.path, hasChildren: true })));
    },
    async spSiteByUrl(_profileId: string, url: string) {
      const site = SP_SITES.find((x) => url.toLowerCase().includes(x.path.toLowerCase()));
      if (!site) throw new Error("Site not found (mock knows /sites/Projects, /sites/Finance, /sites/Archive, /teams/HR)");
      return spDelay({ id: site.id, name: site.name, webUrl: SP_HOST + site.path, detail: SP_HOST + site.path, hasChildren: true });
    },
    async spListDrives(_profileId: string, siteId: string) {
      return spDelay((SP_DRIVES[siteId] ?? []).map((n) => ({ id: `${siteId}::${n}`, name: n, webUrl: spDriveUrl(`${siteId}::${n}`), detail: "Document library", hasChildren: true })));
    },
    async spDriveRoot(_profileId: string, driveId: string) {
      return spDelay({ id: `${driveId}::root`, name: "root", webUrl: spDriveUrl(driveId), detail: null, hasChildren: true }, 120);
    },
    async spListFolders(_profileId: string, driveId: string, itemId: string) {
      const st = spLoad();
      const url = itemId.endsWith("::root") ? spDriveUrl(driveId) : (Object.values(st.folders).flat().find((f) => f.id === itemId)?.webUrl ?? spDriveUrl(driveId));
      return spDelay(spChildren(st, itemId, url));
    },
    async spCreateFolder(_profileId: string, driveId: string, parentId: string, name: string) {
      if (/["*:<>?|#]/.test(name)) throw new Error(`Name contains a character SharePoint does not allow: ${name}`);
      const st = spLoad();
      const parentUrl = parentId.endsWith("::root") ? spDriveUrl(driveId) : (Object.values(st.folders).flat().find((f) => f.id === parentId)?.webUrl ?? spDriveUrl(driveId));
      const kids = spChildren(st, parentId, parentUrl);
      const node: SpNode = { id: `${parentId}/${name}`, name, webUrl: `${parentUrl}/${encodeURIComponent(name)}`, detail: "0 items", hasChildren: false };
      st.folders[parentId] = [...kids, node].sort((a, b) => a.name.localeCompare(b.name));
      st.folders[node.id] = [];
      spSave(st);
      return spDelay(node);
    },
  };
}

let smbCreds: SmbCredential[] = [{ id: "smb_demo", root: "\\\\nas01\\archive", username: "NAS01\\syncsvc", hasPassword: true }];

function mockSmb() {
  return {
    async smbList() {
      return spDelay([...smbCreds], 60);
    },
    async smbSave(c: SmbCredentialInput) {
      const root = shareRoot(c.root);
      if (!root) throw new Error("Enter a share as \\\\server\\share");
      if (!c.username.trim()) throw new Error("Username is required");
      if (smbCreds.some((x) => x.root === root && x.id !== c.id)) throw new Error(`${root} already has a saved credential`);
      const existing = smbCreds.find((x) => x.id === c.id);
      const saved: SmbCredential = { id: existing?.id ?? uid("smb"), root, username: c.username.trim(), hasPassword: !!c.password || !!existing?.hasPassword };
      smbCreds = existing ? smbCreds.map((x) => (x.id === saved.id ? saved : x)) : [...smbCreds, saved];
      return spDelay(saved);
    },
    async smbDelete(id: string) {
      smbCreds = smbCreds.filter((x) => x.id !== id);
    },
    async smbTest(id: string) {
      const c = smbCreds.find((x) => x.id === id);
      if (!c) throw new Error("Credential not found");
      if (c.root.includes("bad")) throw new Error(`Wrong username or password for ${c.root}`);
      return spDelay(`Connected to ${c.root} as ${c.username}`, 400);
    },
  };
}
