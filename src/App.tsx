import { useEffect } from "react";
import { HashRouter, NavLink, Route, Routes, useLocation } from "react-router-dom";
import clsx from "clsx";
import { Activity, ArrowRightLeft, ArrowUpCircle, FolderSync, History, LayoutGrid, Moon, Plus, Settings as SettingsIcon, Sun } from "lucide-react";
import { useApp, wireEvents } from "./store/app";
import { api } from "./api";
import Dashboard from "./pages/Dashboard";
import JobEditor from "./pages/JobEditor";
import JobDetail from "./pages/JobDetail";
import Preview from "./pages/Preview";
import LiveRun from "./pages/LiveRun";
import RunDetail from "./pages/RunDetail";
import HistoryPage from "./pages/History";
import SettingsPage from "./pages/Settings";
import MigrationsPage from "./pages/Migrations";
import MigrationEditor from "./pages/MigrationEditor";
import MigrationDetail from "./pages/MigrationDetail";
import { PausedBanner } from "./components/PausedBanner";
import { fmtSpeed } from "./lib/format";
import { startUpdateChecks, useUpdater } from "./lib/updater";
import { UpdateDialog } from "./components/UpdateDialog";

function Sidebar() {
  const { theme, toggleTheme, live, jobs } = useApp();
  const upd = useUpdater();
  const running = Object.values(live);
  const totalBps = running.reduce((a, p) => a + (p.kind === "execute" ? p.bps : 0), 0);
  const item = (to: string, icon: React.ReactNode, label: string, end = false) => (
    <NavLink
      to={to}
      end={end}
      className={({ isActive }) =>
        clsx(
          "flex items-center gap-2.5 h-8 px-2.5 rounded-md text-[13px] transition-colors",
          isActive ? "bg-surface-3 text-fg font-medium" : "text-fg-2 hover:text-fg hover:bg-surface-2",
        )
      }
    >
      {icon}
      {label}
    </NavLink>
  );
  return (
    <aside className="w-[220px] shrink-0 border-r border-line bg-surface flex flex-col">
      <div className="flex items-center gap-2.5 px-4 h-14 border-b border-line">
        <div className="h-7 w-7 rounded-lg bg-accent grid place-items-center text-white shadow-sm">
          <FolderSync size={16} />
        </div>
        <div>
          <div className="text-[14px] font-semibold leading-4">Syncdeck</div>
          <div className="text-[10.5px] text-fg-3 leading-4">robocopy job console</div>
        </div>
      </div>
      <nav className="p-2 space-y-0.5">
        {item("/", <LayoutGrid size={15} />, "Jobs", true)}
        {item("/history", <History size={15} />, "History")}
        {item("/jobs/new", <Plus size={15} />, "New job")}
        {item("/migrations", <ArrowRightLeft size={15} />, "Migrations")}
        {item("/settings", <SettingsIcon size={15} />, "Settings")}
      </nav>
      <div className="px-4 pt-4 pb-1 text-[10.5px] font-semibold uppercase tracking-wider text-fg-3">Jobs</div>
      <div className="px-2 space-y-0.5 overflow-y-auto flex-1">
        {jobs.map((j) => {
          const r = running.find((p) => p.jobId === j.id);
          return (
            <NavLink
              key={j.id}
              to={`/jobs/${j.id}`}
              className={({ isActive }) =>
                clsx("flex items-center gap-2 h-7 px-2.5 rounded-md text-[12.5px] truncate", isActive ? "bg-surface-3 text-fg" : "text-fg-2 hover:text-fg hover:bg-surface-2")
              }
            >
              <span
                className={clsx("h-1.5 w-1.5 rounded-full shrink-0", r && "pulse-dot")}
                style={{
                  background: r
                    ? "var(--s-run)"
                    : j.lastRun?.status === "failed"
                      ? "var(--s-crit)"
                      : j.lastRun?.status === "warning"
                        ? "var(--s-warn)"
                        : j.lastRun
                          ? "var(--s-good)"
                          : "var(--text-3)",
                }}
              />
              <span className="truncate">{j.name}</span>
            </NavLink>
          );
        })}
      </div>
      <div className="border-t border-line p-3 space-y-2">
        {(upd.status === "available" || upd.status === "downloading" || upd.status === "installing") && (
          <button
            onClick={() => upd.openDialog(true)}
            className="w-full flex items-center gap-2 rounded-md px-2.5 py-2 text-[12px] font-medium text-left bg-[color-mix(in_srgb,var(--accent)_14%,transparent)] text-accent hover:bg-[color-mix(in_srgb,var(--accent)_22%,transparent)]"
          >
            <ArrowUpCircle size={15} className="shrink-0" />
            <span className="truncate">{upd.status === "available" ? `Update available · v${upd.version}` : "Installing update…"}</span>
          </button>
        )}
        {running.length > 0 && (
          <div className="flex items-center gap-2 text-[12px] text-fg-2">
            <Activity size={14} className="text-run" />
            <span>
              {running.length} running{totalBps > 0 && <span className="num"> · {fmtSpeed(totalBps)}</span>}
            </span>
          </div>
        )}
        <div className="flex items-center justify-between">
          <span className={clsx("text-[10.5px] font-mono px-1.5 py-0.5 rounded", api.kind === "mock" ? "bg-[color-mix(in_srgb,var(--s-warn)_18%,transparent)] text-warn-text" : "bg-surface-3 text-fg-3")} title={api.kind === "mock" ? "Simulated backend with demo data" : "Rust engine (robocopy)"}>
            {api.kind === "mock" ? "DEMO DATA" : "ENGINE: ROBOCOPY"}
          </span>
          <div className="ml-auto mr-1 flex flex-col items-end leading-tight">
            <button onClick={() => upd.check(true)} className="text-[10.5px] font-mono text-fg-3 hover:text-fg num" title="Check for updates">
              {upd.current ? `v${upd.current}` : "Updates"}
            </button>
            <span className="text-[10px] text-fg-3">by Hrubak</span>
          </div>
          <button onClick={toggleTheme} className="h-7 w-7 grid place-items-center rounded-md text-fg-2 hover:text-fg hover:bg-surface-3" title="Toggle theme" aria-label="Toggle theme">
            {theme === "dark" ? <Sun size={15} /> : <Moon size={15} />}
          </button>
        </div>
      </div>
    </aside>
  );
}

function Main() {
  const loc = useLocation();
  return (
    <main className="flex-1 min-h-0 min-w-0 overflow-y-auto" key={loc.pathname}>
      <Routes>
        <Route path="/" element={<Dashboard />} />
        <Route path="/history" element={<HistoryPage />} />
        <Route path="/jobs/new" element={<JobEditor />} />
        <Route path="/jobs/:id" element={<JobDetail />} />
        <Route path="/jobs/:id/edit" element={<JobEditor />} />
        <Route path="/jobs/:id/preview" element={<Preview />} />
        <Route path="/jobs/:id/run" element={<LiveRun />} />
        <Route path="/runs/:runId" element={<RunDetail />} />
        <Route path="/migrations" element={<MigrationsPage />} />
        <Route path="/migrations/new" element={<MigrationEditor />} />
        <Route path="/migrations/:id" element={<MigrationDetail />} />
        <Route path="/migrations/:id/edit" element={<MigrationEditor />} />
        <Route path="/settings" element={<SettingsPage />} />
      </Routes>
    </main>
  );
}

export default function App() {
  const refreshJobs = useApp((s) => s.refreshJobs);
  useEffect(() => {
    wireEvents();
    startUpdateChecks();
    refreshJobs();
    const t = setInterval(refreshJobs, 30_000);
    return () => clearInterval(t);
  }, [refreshJobs]);
  return (
    <HashRouter>
      <div className="flex h-full">
        <Sidebar />
        <div className="flex-1 min-w-0 flex flex-col">
          <PausedBanner />
          <Main />
        </div>
      </div>
      <UpdateDialog />
    </HashRouter>
  );
}
