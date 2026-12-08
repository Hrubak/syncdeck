import { useState } from "react";
import clsx from "clsx";
import { AlertTriangle, CheckCircle2, RefreshCw, XCircle } from "lucide-react";
import { api } from "../api";
import { Button, Card, PathText } from "./ui";
import { fmtDateTime } from "../lib/format";
import type { GpoDriveMap, GpoDriveReport, GpoDrives, GpoMapClass, Migration } from "../lib/types";

const CLASS_LABEL: Record<GpoMapClass, string> = { oldServer: "Old server", namespace: "Namespace", unresolved: "Variable path", other: "Other" };
const ACTION_LABEL: Record<string, string> = { C: "Create", R: "Replace", U: "Update", D: "Delete" };

/** Group Policy Preferences drive maps that still point at the migration's old server. Read-only report. */
export function GpoDrivesCard({ migration, onChange }: { migration: Migration; onChange: (m: Migration) => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const r = migration.gpoDriveReport;

  const check = async () => {
    setBusy(true);
    setError(null);
    try {
      onChange(await api.migrationGpoDriveCheck(migration.id));
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Card
      title="GPO Drive Maps"
      actions={
        <Button size="sm" variant={r ? "ghost" : "primary"} icon={<RefreshCw size={13} className={busy ? "animate-spin" : undefined} />} onClick={check} disabled={busy}>
          {r ? "Check again" : "Check drive maps"}
        </Button>
      }
    >
      <p className="text-[12.5px] text-fg-2 mb-3">
        Reads the Group Policy Preferences drive maps of every GPO in the domain and lists the ones that point at the old server, at the namespace folder, or at a path with a variable. An enabled map to the old server blocks the step; a disabled item or a GPO with user settings disabled does not. Item-level targeting is shown, not evaluated. Logon scripts and maps users made themselves are not checked. Read-only: no GPO is changed.
      </p>
      {busy && <div className="text-[12.5px] text-fg-2">Reading the domain's GPOs… this can take a minute.</div>}
      {error && <div className="text-[12px] text-crit selectable">{error}</div>}
      {!r && !busy && <div className="text-[12.5px] text-fg-3">Not checked yet.</div>}
      {r && !busy && <Report r={r} />}
    </Card>
  );
}

function Report({ r }: { r: GpoDriveReport }) {
  const ok = r.noOldDriveMaps;
  const blocking = r.gpos.flatMap((g) => g.maps).filter((m) => m.blocks).length;
  return (
    <div className="space-y-4">
      <div
        className={clsx(
          "rounded-md px-3 py-2.5 text-[12.5px]",
          ok ? "bg-[color-mix(in_srgb,var(--s-good)_14%,transparent)] text-good-text" : "bg-[color-mix(in_srgb,var(--s-crit)_12%,transparent)] text-crit",
        )}
      >
        <div className="flex items-center gap-2 font-medium text-[13px]">
          {ok ? <CheckCircle2 size={16} /> : <XCircle size={16} />}
          {ok ? "No drive maps to the old server" : r.error ? "Drive maps not checked" : blocking > 0 ? `${blocking} drive map(s) still point at the old server` : "Some drive maps could not be read"}
        </div>
        {!ok && r.reasons.length > 0 && (
          <ul className="mt-1.5 ml-6 list-disc space-y-0.5 selectable">
            {r.reasons.map((x) => (
              <li key={x}>{x}</li>
            ))}
          </ul>
        )}
      </div>
      {r.warnings.length > 0 && (
        <div className="flex items-start gap-2 rounded-md px-3 py-2 text-[12px] bg-[color-mix(in_srgb,var(--s-warn)_14%,transparent)] text-warn-text">
          <AlertTriangle size={14} className="mt-0.5 shrink-0" />
          <ul className="space-y-0.5 selectable">
            {r.warnings.map((x) => (
              <li key={x}>{x}</li>
            ))}
          </ul>
        </div>
      )}
      <div className="text-[11.5px] text-fg-3">
        Checked {fmtDateTime(r.checkedAt)} · old server <span className="font-mono selectable">{r.oldServer}</span>
        {r.domain && <> · domain {r.domain}</>}
        {!r.error && <> · {r.gpoCount} GPOs, {r.driveGpoCount} with drive maps</>}
      </div>
      {r.error ? (
        <ErrorDetail r={r} />
      ) : r.gpos.length === 0 ? (
        <div className="text-[12.5px] text-fg-3">No GPO maps a drive to the old server, the namespace folder or a variable path.</div>
      ) : (
        <table className="w-full text-[12.5px]">
          <thead className="text-left text-fg-3 text-[11px] uppercase tracking-wider">
            <tr>
              <th className="font-semibold pb-1">Drive</th>
              <th className="font-semibold pb-1">Action</th>
              <th className="font-semibold pb-1">Path</th>
              <th className="font-semibold pb-1">Points at</th>
              <th className="font-semibold pb-1">Notes</th>
            </tr>
          </thead>
          {r.gpos.map((g) => (
            <GpoRows key={g.id} g={g} />
          ))}
        </table>
      )}
    </div>
  );
}

function linkText(g: GpoDrives): string {
  if (g.linksError) return "links unknown";
  if (g.links.length === 0) return "not linked";
  return "linked to " + g.links.map((l) => `${l.somName || l.somPath}${l.enabled ? "" : " (link disabled)"}${l.enforced ? " (enforced)" : ""}`).join(", ");
}

function GpoRows({ g }: { g: GpoDrives }) {
  return (
    <tbody>
      <tr className="border-t border-line">
        <td colSpan={5} className="pt-2 pb-1">
          <span className="font-medium">{g.name}</span>
          <span className={clsx("ml-2 text-[11.5px]", g.userDisabled ? "text-warn-text" : "text-fg-3")}>
            {g.status !== "AllSettingsEnabled" && <>{g.status} · </>}
            {linkText(g)}
          </span>
          {g.linksError && <div className="text-[11.5px] text-fg-3 selectable">{g.linksError}</div>}
          {g.readError && <div className="text-[12px] text-crit selectable">{g.readError}</div>}
        </td>
      </tr>
      {g.maps.map((m) => (
        <MapRow key={m.uid || m.path} m={m} gpoOff={g.userDisabled} />
      ))}
    </tbody>
  );
}

function MapRow({ m, gpoOff }: { m: GpoDriveMap; gpoOff: boolean }) {
  const notes = [m.disabled && "item disabled", gpoOff && "user settings disabled", m.itemLevelTargeting && "item-level targeting (not evaluated)", m.label && `label "${m.label}"`].filter(Boolean);
  return (
    <tr className={clsx(m.disabled || gpoOff ? "text-fg-3" : undefined)}>
      <td className="py-1 pl-3 font-mono">{m.letter ? `${m.letter}:` : "first free"}</td>
      <td className="py-1">{ACTION_LABEL[m.action] ?? (m.action || "—")}</td>
      <td className="py-1 min-w-0"><PathText path={m.path} /></td>
      <td className={clsx("py-1", m.blocks ? "text-crit font-medium" : m.class === "namespace" ? "text-good-text" : m.class === "unresolved" ? "text-warn-text" : undefined)}>{CLASS_LABEL[m.class]}</td>
      <td className="py-1 text-[11.5px] text-fg-2">{notes.length ? notes.join(" · ") : "—"}</td>
    </tr>
  );
}

function ErrorDetail({ r }: { r: GpoDriveReport }) {
  const code = r.error!.code;
  const hint =
    code === "moduleMissing"
      ? "Install the Group Policy Management tools on this server (see the Prerequisites card), then check again."
      : code === "sysvolUnreachable"
        ? "This server must reach the domain's SYSVOL share (\\\\domain\\SYSVOL). Check DNS and that a domain controller is reachable; run Syncdeck as a domain account."
        : code === "queryFailed"
          ? "This server must be domain-joined and able to reach a domain controller; run Syncdeck as a domain account."
          : null;
  if (!hint) return null;
  return (
    <div className="flex items-start gap-2 rounded-md px-3 py-2 text-[12px] bg-[color-mix(in_srgb,var(--s-warn)_14%,transparent)] text-warn-text">
      <AlertTriangle size={14} className="mt-0.5 shrink-0" />
      <div>{hint}</div>
    </div>
  );
}
