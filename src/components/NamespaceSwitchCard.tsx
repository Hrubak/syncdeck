import { useState } from "react";
import clsx from "clsx";
import { CheckCircle2, CircleDashed, Eye, Info, PlusCircle, Power, PowerOff, Trash2, Undo2, XCircle } from "lucide-react";
import { api } from "../api";
import { Button, Card, Field, inputCls } from "./ui";
import { Banner, ConfirmPanel } from "./confirm";
import { fmtDateTime } from "../lib/format";
import type { Migration, NamespaceAction, NamespaceActionKind, NamespaceActionTarget, RemovableTarget } from "../lib/types";

const norm = (p: string | null | undefined) => (p ?? "").trim().replace(/\\+$/, "").toLowerCase();

const KIND_LABEL: Record<NamespaceActionKind, string> = {
  addTarget: "Added the new target",
  bringOnline: "Brought the new target online",
  takeOldOffline: "Took the old target offline",
  removeOldTargets: "Removed the old target",
};

const priority = (t: { priorityClass?: string | null; priorityRank?: number | null }) => `priority ${t.priorityClass ?? "unknown"}, rank ${t.priorityRank ?? "unknown"}`;

function actionTargetText(t: NamespaceActionTarget): string {
  if (t.newState === "Removed") return `${t.previousState ?? "Offline"} → removed (${priority(t)})`;
  return t.previousState ? `${t.previousState} → ${t.newState}` : `added ${t.newState}`;
}

function RemoveList({ targets }: { targets: RemovableTarget[] }) {
  return (
    <ul className="list-disc ml-5 mb-2 selectable">
      {targets.map((t) => (
        <li key={t.targetPath}>
          <span className="font-mono">{t.targetPath}</span>: {t.state || "unknown state"}, {priority(t)},{" "}
          {t.offlineSince ? `taken offline by Syncdeck ${fmtDateTime(t.offlineSince)}` : "taken offline outside Syncdeck"}
        </li>
      ))}
    </ul>
  );
}

const CACHE_NOTE =
  "Clients keep the old referral until their referral cache expires (the folder's referral TTL, 1800 seconds by default). To switch a client sooner, run dfsutil cache referral flush on that client. Syncdeck never changes clients.";

type Busy = null | "plan" | NamespaceActionKind | "undo";
type Confirm = null | NamespaceActionKind | { undo: number };

/**
 * Namespace target changes (slices 8 and 9): add this server's share as a folder target, bring it
 * online, take the old server's target offline, then remove it once every checklist step is done
 * from its check and it has been Offline 7 days. The preview only reads; each change and each undo
 * asks to confirm first.
 */
export function NamespaceSwitchCard({ migration: m, onChange }: { migration: Migration; onChange: (m: Migration) => void }) {
  const plan = m.namespacePlan ?? null;
  const actions = m.namespaceActions ?? [];
  const ns = m.namespacePath?.trim();
  const [path, setPath] = useState(plan?.newTargetPath ?? "");
  const [busy, setBusy] = useState<Busy>(null);
  const [confirm, setConfirm] = useState<Confirm>(null);
  const [error, setError] = useState<string | null>(null);
  const [changed, setChanged] = useState(false);

  // The preview must be for the path the form shows and for the migration as it is now.
  const typed = path.trim();
  const planStale =
    !!plan && ((typed !== "" && norm(typed) !== norm(plan.newTargetPath)) || norm(plan.namespacePath) !== norm(ns) || norm(plan.targetPath) !== norm(m.targetPath));

  const run = async (kind: Exclude<Busy, null>, f: () => Promise<Migration>, writes: boolean) => {
    setBusy(kind);
    setError(null);
    setConfirm(null);
    try {
      const next = await f();
      onChange(next);
      if (!path.trim() && next.namespacePlan) setPath(next.namespacePlan.newTargetPath);
      if (writes) setChanged(true);
    } catch (e) {
      setError(String(e));
      // The server stores a fresh preview (and any partial change) when it refuses; show it.
      api.getMigration(m.id).then(onChange, () => {});
    } finally {
      setBusy(null);
    }
  };

  const preview = () => run("plan", () => api.migrationNamespacePlan(m.id, typed || null), false);
  const change = (kind: NamespaceActionKind) => run(kind, () => api.migrationNamespaceChange(m.id, kind, plan!.newTargetPath, plan!.fingerprint), true);
  const undo = (index: number) => run("undo", () => api.migrationNamespaceUndo(m.id, index), true);
  const latestActive = actions.map((a, i) => (a.undoneAt ? -1 : i)).reduce((x, y) => Math.max(x, y), -1);

  return (
    <Card
      title="Switch the namespace"
      actions={
        <Button size="sm" variant={plan ? "ghost" : "primary"} icon={<Eye size={13} />} onClick={preview} disabled={!!busy || !ns}>
          {plan ? "Preview again" : "Preview changes"}
        </Button>
      }
    >
      <p className="text-[12.5px] text-fg-2 mb-3">
        Points the namespace folder at this server in up to four steps, each confirmed on its own: add this server's share as a folder target, bring it online, take the old server's target offline, and finally remove it. The preview only reads. Changes are undone newest first. The old share and anything else on the old server stay manual. Needs an account with rights on the namespace.
      </p>
      {!ns && <div className="text-[12.5px] text-fg-3">Set the DFS namespace folder on this migration (Edit) to use this.</div>}

      {ns && (
        <div className="grid grid-cols-[1fr] gap-4 mb-4 max-w-[520px]">
          <Field label="New target" hint={plan?.suggestedTargetPath ? `Matches the old target's naming. Suggested: ${plan.suggestedTargetPath}` : "Preview to get the suggested path (this server and the share)."}>
            <input className={`${inputCls} font-mono`} value={path} placeholder="\\server\share" onChange={(e) => setPath(e.target.value)} disabled={!!busy} />
          </Field>
        </div>
      )}

      {busy === "plan" && <div className="text-[12.5px] text-fg-2">Reading the namespace and the share on this server…</div>}
      {busy && busy !== "plan" && <div className="text-[12.5px] text-fg-2">Checking again and changing the namespace…</div>}
      {error && <div className="mb-3 text-[12px] text-crit selectable">{error}</div>}
      {changed && !busy && !error && <Banner>{CACHE_NOTE}</Banner>}
      {ns && !plan && !busy && <div className="text-[12.5px] text-fg-3">No preview yet.</div>}

      {plan && busy !== "plan" && (
        <div className="space-y-3 mt-3">
          <div className="text-[11.5px] text-fg-3">
            Previewed {fmtDateTime(plan.checkedAt)} on {plan.computer || "this server"} · <span className="font-mono selectable">{plan.namespacePath}</span>
            {plan.shareName && (
              <>
                {" "}· share <span className="font-mono selectable">{plan.shareName}</span>
              </>
            )}
          </div>
          {planStale && <Banner>The new target path or the migration changed since this preview. Preview again before changing anything.</Banner>}
          {plan.notes.map((n) => (
            <Banner key={n}>{n}</Banner>
          ))}

          <Step
            n={1}
            title={`Add ${plan.newTargetPath || "the new target"} (${plan.newTargetState})`}
            ok={plan.canAdd}
            blockers={plan.addBlockers}
            detail={plan.canAdd ? plan.newTargetStateReason : null}
            commands={plan.canAdd ? [plan.addCommand] : []}
            button={
              <Button size="sm" variant="primary" icon={<PlusCircle size={13} />} onClick={() => setConfirm("addTarget")} disabled={!!busy || !plan.canAdd || planStale}>
                Add target…
              </Button>
            }
            confirming={confirm === "addTarget"}
          />
          {confirm === "addTarget" && (
            <ConfirmPanel title={`Add ${plan.newTargetPath} to ${plan.namespacePath}?`} action="Add target" busy={busy === "addTarget"} onConfirm={() => change("addTarget")} onCancel={() => setConfirm(null)}>
              <p>
                The target is added <span className="font-medium">{plan.newTargetState}</span>. {plan.newTargetStateReason} Referral priority stays at the default. Syncdeck reads the namespace again first and stops if anything changed since this preview.
              </p>
              <Commands lines={[plan.addCommand]} />
            </ConfirmPanel>
          )}

          {plan.onlineTarget && (
            <Step
              n={2}
              title={`Bring ${plan.onlineTarget} online`}
              ok={plan.canBringOnline}
              blockers={plan.onlineBlockers}
              commands={plan.canBringOnline ? [plan.onlineCommand] : []}
              button={
                <Button size="sm" variant="primary" icon={<Power size={13} />} onClick={() => setConfirm("bringOnline")} disabled={!!busy || !plan.canBringOnline || planStale}>
                  Bring online…
                </Button>
              }
              confirming={confirm === "bringOnline"}
            />
          )}
          {confirm === "bringOnline" && plan.onlineTarget && (
            <ConfirmPanel title={`Bring ${plan.onlineTarget} online?`} action="Bring online" busy={busy === "bringOnline"} onConfirm={() => change("bringOnline")} onCancel={() => setConfirm(null)}>
              <p>Clients start getting referrals to this server. Only the state changes. Syncdeck checks again first.</p>
              <Commands lines={[plan.onlineCommand]} />
            </ConfirmPanel>
          )}

          <Step
            n={3}
            title={plan.oldOnlineTargets.length > 1 ? `Take the old server's ${plan.oldOnlineTargets.length} targets offline` : "Take the old server's target offline"}
            ok={plan.canTakeOldOffline}
            blockers={plan.offlineBlockers}
            commands={plan.canTakeOldOffline ? plan.offlineCommands : []}
            button={
              <Button size="sm" variant="primary" icon={<PowerOff size={13} />} onClick={() => setConfirm("takeOldOffline")} disabled={!!busy || !plan.canTakeOldOffline || planStale}>
                Take old offline…
              </Button>
            }
            confirming={confirm === "takeOldOffline"}
          />
          {confirm === "takeOldOffline" && (
            <ConfirmPanel title={`Take ${plan.oldOnlineTargets.length} old target(s) offline?`} action="Take offline" danger busy={busy === "takeOldOffline"} onConfirm={() => change("takeOldOffline")} onCancel={() => setConfirm(null)}>
              <ul className="list-disc ml-5 mb-2 selectable">
                {plan.oldOnlineTargets.map((t) => (
                  <li key={t} className="font-mono">{t}</li>
                ))}
              </ul>
              <p>Set Offline, not removed: undo sets them back Online. Clients stop getting referrals to the old server once their cache expires. Syncdeck checks again first.</p>
              <Commands lines={plan.offlineCommands} />
            </ConfirmPanel>
          )}

          <Step
            n={4}
            title={plan.removeTargets.length > 1 ? `Remove the old server's ${plan.removeTargets.length} targets` : "Remove the old server's target"}
            ok={plan.canRemoveOld}
            danger
            blockers={plan.removeBlockers}
            detail={plan.canRemoveOld ? "Every checklist step is done from its check. Removes the Offline target(s) from the folder; the old share and server are not touched." : null}
            commands={plan.canRemoveOld ? plan.removeCommands : []}
            button={
              <Button size="sm" variant="danger" icon={<Trash2 size={13} />} onClick={() => setConfirm("removeOldTargets")} disabled={!!busy || !plan.canRemoveOld || planStale}>
                Remove old target…
              </Button>
            }
            confirming={confirm === "removeOldTargets"}
          />
          {plan.removeTargets.length > 0 && confirm !== "removeOldTargets" && (
            <div className="ml-6 text-[12px] text-fg-2">
              <RemoveList targets={plan.removeTargets} />
            </div>
          )}
          {plan.canRemoveOld && plan.removeWarnings.map((w) => <Banner key={w}>{w}</Banner>)}
          {confirm === "removeOldTargets" && (
            <ConfirmPanel title={`Remove ${plan.removeTargets.length} old target(s) from ${plan.namespacePath}?`} action="Remove" danger busy={busy === "removeOldTargets"} onConfirm={() => change("removeOldTargets")} onCancel={() => setConfirm(null)}>
              <RemoveList targets={plan.removeTargets} />
              <p>
                Only Offline targets on the old server are removed; clients already get no referral to them. Their referral priority is recorded: undo adds them back Offline with the same priority. Syncdeck checks again first and stops if anything changed since this preview.
              </p>
              {plan.removeWarnings.length > 0 && <p className="mt-1 text-warn-text">{plan.removeWarnings.join(" ")}</p>}
              <Commands lines={plan.removeCommands} />
            </ConfirmPanel>
          )}
        </div>
      )}

      {actions.length > 0 && (
        <div className="mt-5">
          <div className="text-[11px] uppercase tracking-wider font-semibold text-fg-3 mb-1">Changes made by Syncdeck</div>
          <div className="space-y-2">
            {actions
              .map((a, i) => [a, i] as const)
              .reverse()
              .map(([a, i]) => (
                <ActionRow
                  key={i}
                  a={a}
                  canUndo={i === latestActive}
                  busy={!!busy}
                  confirming={typeof confirm === "object" && confirm?.undo === i}
                  onUndo={() => setConfirm({ undo: i })}
                  onConfirm={() => undo(i)}
                  onCancel={() => setConfirm(null)}
                  undoing={busy === "undo"}
                />
              ))}
          </div>
        </div>
      )}
    </Card>
  );
}

function Step({ n, title, ok, danger, blockers, detail, commands, button, confirming }: { n: number; title: string; ok: boolean; danger?: boolean; blockers: string[]; detail?: string | null; commands: string[]; button: React.ReactNode; confirming: boolean }) {
  return (
    <div className={clsx("rounded-md px-3 py-2.5 text-[12.5px]", ok ? "bg-surface-3 text-fg" : "bg-[color-mix(in_srgb,var(--s-crit)_8%,transparent)]", ok && danger && "border border-crit")}>
      <div className="flex items-center gap-2 font-medium text-[13px]">
        {ok ? danger ? <Trash2 size={16} className="text-crit" /> : <CircleDashed size={16} /> : <XCircle size={16} className="text-crit" />}
        <span className="selectable">
          {n}. {title}
        </span>
      </div>
      {!ok && blockers.length > 0 && (
        <ul className="mt-1.5 ml-6 list-disc space-y-0.5 text-crit selectable">
          {blockers.map((b) => (
            <li key={b}>{b}</li>
          ))}
        </ul>
      )}
      {detail && <div className="mt-1 ml-6 text-fg-2">{detail}</div>}
      {commands.length > 0 && (
        <div className="mt-1.5 ml-6">
          <Commands lines={commands} />
        </div>
      )}
      {ok && !confirming && <div className="mt-2 ml-6">{button}</div>}
    </div>
  );
}

function Commands({ lines }: { lines: string[] }) {
  return (
    <code className="block font-mono text-[11.5px] bg-surface-2 rounded-md px-2.5 py-1.5 selectable break-all whitespace-pre-wrap">{lines.join("\n")}</code>
  );
}

function ActionRow({
  a,
  canUndo,
  busy,
  confirming,
  undoing,
  onUndo,
  onConfirm,
  onCancel,
}: {
  a: NamespaceAction;
  canUndo: boolean;
  busy: boolean;
  confirming: boolean;
  undoing: boolean;
  onUndo: () => void;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const active = !a.undoneAt;
  return (
    <div className={clsx("rounded-md border border-line px-3 py-2 text-[12.5px]", !active && "opacity-70")}>
      <div className="flex items-center gap-2">
        {active ? <CheckCircle2 size={14} className="text-good-text" /> : <Undo2 size={14} className="text-fg-3" />}
        <span className="font-medium">{KIND_LABEL[a.kind]}</span>
        <span className="text-fg-3">
          · {fmtDateTime(a.doneAt)} by <span className="selectable">{a.doneBy || "unknown"}</span>
        </span>
        {active && canUndo && !confirming && (
          <Button size="sm" variant="ghost" icon={<Undo2 size={13} />} onClick={onUndo} disabled={busy} className="ml-auto">
            Undo…
          </Button>
        )}
      </div>
      <ul className="ml-6 mt-1 text-fg-2 selectable">
        {a.targets.map((t) => (
          <li key={t.targetPath}>
            <span className="font-mono">{t.targetPath}</span>: {actionTargetText(t)}
          </li>
        ))}
      </ul>
      {!active && (
        <div className="ml-6 mt-1 text-fg-3">
          Undone {fmtDateTime(a.undoneAt!)}
          {a.undoneBy ? ` by ${a.undoneBy}` : ""}. {a.undoNote}
        </div>
      )}
      {active && a.undoNote && <div className="ml-6 mt-1 text-fg-3">{a.undoNote}</div>}
      {active && !canUndo && (
        <div className="ml-6 mt-1 text-[11.5px] text-fg-3 flex items-center gap-1">
          <Info size={12} /> Undo the later change first.
        </div>
      )}
      {confirming && (
        <div className="mt-2">
          <ConfirmPanel title={`Undo: ${KIND_LABEL[a.kind].toLowerCase()}?`} action="Undo" danger busy={undoing} onConfirm={onConfirm} onCancel={onCancel}>
            <p>
              {a.kind === "removeOldTargets"
                ? "Adds each removed target back Offline with its recorded referral priority, unless it is already a target again. Bring it online by undoing the take-offline next."
                : "Only the targets on this record change, and only if they still look the way Syncdeck left them. Syncdeck never leaves the folder without an Online target."}
            </p>
            <Commands lines={a.undoCommands} />
          </ConfirmPanel>
        </div>
      )}
    </div>
  );
}

