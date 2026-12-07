import { AlertTriangle, CheckCircle2, Download, Loader2, RefreshCw, X } from "lucide-react";
import { Button, ProgressBar } from "./ui";
import { useUpdater } from "../lib/updater";
import { useApp } from "../store/app";
import { fmtBytes, fmtDateTime, fmtRelative } from "../lib/format";

export function UpdateDialog() {
  const u = useUpdater();
  const running = Object.keys(useApp((s) => s.live)).length;
  if (!u.dialogOpen) return null;
  const close = () => u.status !== "downloading" && u.status !== "installing" && u.openDialog(false);
  const pct = u.total ? (u.downloaded / u.total) * 100 : 0;

  return (
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/45 backdrop-blur-[2px] animate-in" onClick={close}>
      <div className="card w-[520px] p-5" onClick={(e) => e.stopPropagation()} role="dialog" aria-label="Software update">
        <div className="flex items-start justify-between gap-4">
          <div className="text-[15px] font-semibold">
            {u.status === "available" || u.status === "downloading" || u.status === "installing" ? `Syncdeck ${u.version} is available` : "Software update"}
          </div>
          <button onClick={close} className="text-fg-3 hover:text-fg" aria-label="Close">
            <X size={16} />
          </button>
        </div>
        <div className="mt-1 text-[12px] text-fg-3 num">
          {u.current ? `Installed: v${u.current}` : ""}
          {u.date && (u.status === "available" || u.status === "downloading") ? ` · released ${fmtDateTime(u.date)}` : ""}
          {u.lastChecked ? ` · checked ${fmtRelative(new Date(u.lastChecked).toISOString())}` : ""}
        </div>

        <div className="mt-4 text-[13px]">
          {u.status === "unsupported" && <p className="text-fg-2">Updates are installed by the desktop app. This browser view runs on demo data.</p>}
          {(u.status === "checking" || u.status === "idle") && (
            <p className="flex items-center gap-2 text-fg-2">
              <Loader2 size={15} className="animate-spin" /> Checking GitHub for a newer release…
            </p>
          )}
          {u.status === "uptodate" && (
            <p className="flex items-center gap-2 text-fg-2">
              <CheckCircle2 size={15} className="text-good" /> You have the latest version.
            </p>
          )}
          {u.status === "error" && (
            <p className="flex items-start gap-2 text-fg-2">
              <AlertTriangle size={15} className="text-warn shrink-0 mt-0.5" />
              <span>
                Could not check for updates. <span className="text-fg-3 break-all">{u.error}</span>
              </span>
            </p>
          )}
          {(u.status === "available" || u.status === "downloading" || u.status === "installing") && (
            <>
              {u.notes && <div className="max-h-56 overflow-y-auto whitespace-pre-wrap rounded-md border border-line bg-surface-2 p-3 text-[12.5px] text-fg-2 selectable">{u.notes}</div>}
              {u.status !== "available" && (
                <div className="mt-3">
                  <ProgressBar value={pct} indeterminate={!u.total || u.status === "installing"} color="var(--accent)" height={6} />
                  <div className="mt-1 text-[11.5px] text-fg-3 num">
                    {u.status === "installing" ? "Installing… Syncdeck will restart." : `Downloading ${fmtBytes(u.downloaded)}${u.total ? ` of ${fmtBytes(u.total)}` : ""}`}
                  </div>
                </div>
              )}
              {u.error && <p className="mt-3 text-[12px] text-crit">{u.error}</p>}
              {running > 0 && u.status === "available" && (
                <p className="mt-3 flex items-center gap-2 text-[12px] text-fg-2">
                  <AlertTriangle size={14} className="text-warn" /> A sync is running. Install after it finishes: updating closes the app.
                </p>
              )}
            </>
          )}
        </div>

        <div className="mt-5 flex justify-end gap-2">
          {u.status === "available" ? (
            <>
              <Button onClick={close}>Later</Button>
              <Button variant="primary" icon={<Download size={14} />} disabled={running > 0} onClick={() => u.install()}>
                Install and restart
              </Button>
            </>
          ) : u.status === "downloading" || u.status === "installing" ? null : (
            <>
              {u.status !== "unsupported" && (
                <Button icon={<RefreshCw size={14} />} disabled={u.status === "checking"} onClick={() => u.check(true)}>
                  Check again
                </Button>
              )}
              <Button variant="primary" onClick={close}>
                Close
              </Button>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
