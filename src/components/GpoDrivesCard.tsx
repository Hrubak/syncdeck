import { useState } from "react";
import clsx from "clsx";
import { AlertTriangle, CheckCircle2, RefreshCw, XCircle } from "lucide-react";
import { api } from "../api";
import { Button, Card, PathText } from "./ui";
import { fmtDateTime } from "../lib/format";
import type { GpoDriveMap, GpoDriveReport, GpoDrives, GpoMapClass, GpoRedirect, GpoShortcut, Migration } from "../lib/types";

const CLASS_LABEL: Record<GpoMapClass, string> = { oldServer: "Old server", namespace: "Namespace", unresolved: "Variable path", other: "Other" };
const ACTION_LABEL: Record<string, string> = { C: "Create", R: "Replace", U: "Update", D: "Delete" };

/**
 * GPO settings that still point at the migration's old server: GPP drive maps, GPP shortcuts and
 * folder redirection. Read-only report; feeds two checklist steps.
 */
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
      title="GPO Paths"
      actions={
        <Button size="sm" variant={r ? "ghost" : "primary"} icon={<RefreshCw size={13} className={busy ? "animate-spin" : undefined} />} onClick={check} disabled={busy}>
          {r ? "Check again" : "Check GPO paths"}
        </Button>
      }
    >
      <p className="text-[12.5px] text-fg-2 mb-3">
        Reads every GPO in the domain and lists the Group Policy Preferences drive maps, the GPP shortcuts (user and computer) and the folder redirections that point at the old server, at the namespace folder, or at a path with a variable. An enabled item pointing at the old server blocks its step; a disabled item or a GPO with that side's settings disabled does not. Shortcuts to a URL or shell object, local paths, and redirections to the local profile, the home directory or a parent folder are not counted. Item-level targeting is shown, not evaluated. Logon scripts and maps users made themselves are not checked. Read-only: no GPO is changed.
      </p>
      {busy && <div className="text-[12.5px] text-fg-2">Reading the domain's GPOs… this can take a minute.</div>}
      {error && <div className="text-[12px] text-crit selectable">{error}</div>}
      {!r && !busy && <div className="text-[12.5px] text-fg-3">Not checked yet.</div>}
      {r && !busy && <Report r={r} />}
    </Card>
  );
}

function Verdict({ ok, title, reasons, muted }: { ok: boolean; title: string; reasons: string[]; muted?: boolean }) {
  return (
    <div
      className={clsx(
        "rounded-md px-3 py-2.5 text-[12.5px]",
        muted
          ? "bg-[color-mix(in_srgb,var(--s-warn)_14%,transparent)] text-warn-text"
          : ok
            ? "bg-[color-mix(in_srgb,var(--s-good)_14%,transparent)] text-good-text"
            : "bg-[color-mix(in_srgb,var(--s-crit)_12%,transparent)] text-crit",
      )}
    >
      <div className="flex items-center gap-2 font-medium text-[13px]">
        {muted ? <AlertTriangle size={16} /> : ok ? <CheckCircle2 size={16} /> : <XCircle size={16} />}
        {title}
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

function Report({ r }: { r: GpoDriveReport }) {
  const blockingMaps = r.gpos.flatMap((g) => g.maps).filter((m) => m.blocks).length;
  const blockingPaths = r.gpos.flatMap((g) => [...(g.shortcuts ?? []), ...(g.redirects ?? [])]).filter((x) => x.blocks).length;
  const pathsOk = !!r.noOldGpoPaths;
  const warnings = [...r.warnings, ...(r.pathWarnings ?? [])];
  return (
    <div className="space-y-4">
      <Verdict
        ok={r.noOldDriveMaps}
        reasons={r.reasons}
        title={r.noOldDriveMaps ? "No drive maps to the old server" : r.error ? "Drive maps not checked" : blockingMaps > 0 ? `${blockingMaps} drive map(s) still point at the old server` : "Some drive maps could not be read"}
      />
      {r.pathsChecked ? (
        <Verdict
          ok={pathsOk}
          reasons={r.pathReasons ?? []}
          title={pathsOk ? "No folder redirection or shortcuts to the old server" : r.error ? "Redirects and shortcuts not checked" : blockingPaths > 0 ? `${blockingPaths} redirect(s)/shortcut(s) still point at the old server` : "Some shortcut or redirection files could not be read"}
        />
      ) : (
        <Verdict ok={false} muted reasons={[]} title="Redirects and shortcuts not checked: this report is from an earlier version. Check again." />
      )}
      {warnings.length > 0 && (
        <div className="flex items-start gap-2 rounded-md px-3 py-2 text-[12px] bg-[color-mix(in_srgb,var(--s-warn)_14%,transparent)] text-warn-text">
          <AlertTriangle size={14} className="mt-0.5 shrink-0" />
          <ul className="space-y-0.5 selectable">
            {warnings.map((x) => (
              <li key={x}>{x}</li>
            ))}
          </ul>
        </div>
      )}
      <div className="text-[11.5px] text-fg-3">
        Checked {fmtDateTime(r.checkedAt)} · old server <span className="font-mono selectable">{r.oldServer}</span>
        {r.domain && <> · domain {r.domain}</>}
        {!r.error && (
          <>
            {" "}
            · {r.gpoCount} GPOs: {r.driveGpoCount} with drive maps
            {r.pathsChecked && <>, {r.shortcutGpoCount ?? 0} with shortcuts, {r.redirectGpoCount ?? 0} with folder redirection</>}
          </>
        )}
      </div>
      {r.error ? (
        <ErrorDetail r={r} />
      ) : r.gpos.length === 0 ? (
        <div className="text-[12.5px] text-fg-3">No GPO has a drive map, shortcut or folder redirection to the old server, the namespace folder or a variable path.</div>
      ) : (
        <table className="w-full text-[12.5px]">
          <thead className="text-left text-fg-3 text-[11px] uppercase tracking-wider">
            <tr>
              <th className="font-semibold pb-1 pr-3">Item</th>
              <th className="font-semibold pb-1 pr-3">Action</th>
              <th className="font-semibold pb-1 pr-3">Path</th>
              <th className="font-semibold pb-1 pr-3">Points at</th>
              <th className="font-semibold pb-1 pr-3">Notes</th>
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
          <span className={clsx("ml-2 text-[11.5px]", g.userDisabled || g.machineDisabled ? "text-warn-text" : "text-fg-3")}>
            {g.status !== "AllSettingsEnabled" && <>{g.status} · </>}
            {linkText(g)}
          </span>
          {g.linksError && <div className="text-[11.5px] text-fg-3 selectable">{g.linksError}</div>}
          {g.readError && <div className="text-[12px] text-crit selectable">{g.readError}</div>}
          {(g.pathErrors ?? []).map((e) => (
            <div key={e} className="text-[12px] text-crit selectable">
              {e}
            </div>
          ))}
        </td>
      </tr>
      {g.maps.map((m) => (
        <MapRow key={m.uid || m.path} m={m} gpoOff={g.userDisabled} />
      ))}
      {(g.shortcuts ?? []).map((s) => (
        <ShortcutRow key={s.uid || s.side + s.targetPath} s={s} gpoOff={s.side === "machine" ? !!g.machineDisabled : g.userDisabled} />
      ))}
      {(g.redirects ?? []).map((d) => (
        <RedirectRow key={d.folderId + d.sid} d={d} gpoOff={g.userDisabled} file={g.redirectFile} />
      ))}
    </tbody>
  );
}

function ClassCell({ x }: { x: { class: GpoMapClass; blocks: boolean } }) {
  return <td className={clsx("py-1 pr-3", x.blocks ? "text-crit font-medium" : x.class === "namespace" ? "text-good-text" : x.class === "unresolved" ? "text-warn-text" : undefined)}>{CLASS_LABEL[x.class]}</td>;
}

function NotesCell({ notes }: { notes: (string | false | null | undefined)[] }) {
  const n = notes.filter(Boolean);
  return <td className="py-1 text-[11.5px] text-fg-2">{n.length ? n.join(" · ") : "—"}</td>;
}

function MapRow({ m, gpoOff }: { m: GpoDriveMap; gpoOff: boolean }) {
  return (
    <tr className={clsx(m.disabled || gpoOff ? "text-fg-3" : undefined)}>
      <td className="py-1 pl-3 font-mono">{m.letter ? `${m.letter}:` : "first free"}</td>
      <td className="py-1 pr-3">{ACTION_LABEL[m.action] ?? (m.action || "—")}</td>
      <td className="py-1 pr-3 min-w-0"><PathText path={m.path} /></td>
      <ClassCell x={m} />
      <NotesCell notes={[m.disabled && "item disabled", gpoOff && "user settings disabled", m.itemLevelTargeting && "item-level targeting (not evaluated)", m.label && `label "${m.label}"`]} />
    </tr>
  );
}

function ShortcutRow({ s, gpoOff }: { s: GpoShortcut; gpoOff: boolean }) {
  const computer = s.side === "machine";
  return (
    <tr className={clsx(s.disabled || gpoOff ? "text-fg-3" : undefined)}>
      <td className="py-1 pl-3 pr-3">Shortcut “{s.name}”</td>
      <td className="py-1 pr-3">{ACTION_LABEL[s.action] ?? (s.action || "—")}</td>
      <td className="py-1 pr-3 min-w-0"><PathText path={s.targetPath} /></td>
      <ClassCell x={s} />
      <NotesCell
        notes={[
          computer ? "computer" : "user",
          s.disabled && "item disabled",
          gpoOff && `${computer ? "computer" : "user"} settings disabled`,
          s.itemLevelTargeting && "item-level targeting (not evaluated)",
          s.shortcutPath && `at ${s.shortcutPath}`,
        ]}
      />
    </tr>
  );
}

function RedirectRow({ d, gpoOff, file }: { d: GpoRedirect; gpoOff: boolean; file?: string | null }) {
  return (
    <tr className={clsx(gpoOff ? "text-fg-3" : undefined)}>
      <td className="py-1 pl-3 pr-3">Redirect {d.folder}</td>
      <td className="py-1 pr-3">—</td>
      <td className="py-1 pr-3 min-w-0"><PathText path={d.path} /></td>
      <ClassCell x={d} />
      <NotesCell notes={[d.sid === "S-1-1-0" ? "everyone" : `for ${d.group || d.sid}`, gpoOff && "user settings disabled", file]} />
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
