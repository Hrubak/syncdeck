import { useEffect, useState } from "react";
import clsx from "clsx";
import { KeyRound, Pencil, Plug, Plus, Trash2 } from "lucide-react";
import { api } from "../api";
import { Button, Card, Field, inputCls } from "./ui";
import type { SmbCredential } from "../lib/types";

type Draft = { id?: string; root: string; username: string; password: string };
const blank: Draft = { root: "", username: "", password: "" };

/** Settings card: saved credentials for network shares (SMB). Passwords are write-only. */
export function SmbCredentials() {
  const [list, setList] = useState<SmbCredential[]>([]);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [tests, setTests] = useState<Record<string, { ok: boolean; text: string } | "running">>({});

  const load = () => api.smbList().then(setList, (e) => setError(String(e)));
  useEffect(() => {
    load();
  }, []);

  const save = async () => {
    if (!draft) return;
    setBusy(true);
    try {
      await api.smbSave({ id: draft.id, root: draft.root, username: draft.username, password: draft.password || undefined });
      setDraft(null);
      setError(null);
      await load();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const remove = async (c: SmbCredential) => {
    if (!window.confirm(`Delete the saved credential for ${c.root}? Jobs on this share will run as the signed-in Windows user.`)) return;
    await api.smbDelete(c.id).catch((e) => setError(String(e)));
    await load();
  };

  const test = async (c: SmbCredential) => {
    setTests((t) => ({ ...t, [c.id]: "running" }));
    try {
      const text = await api.smbTest(c.id);
      setTests((t) => ({ ...t, [c.id]: { ok: true, text } }));
    } catch (e) {
      setTests((t) => ({ ...t, [c.id]: { ok: false, text: String(e) } }));
    }
  };

  return (
    <Card
      title="Network credentials"
      actions={
        !draft && (
          <Button size="sm" icon={<Plus size={13} />} onClick={() => setDraft(blank)}>
            Add
          </Button>
        )
      }
    >
      <p className="text-[12px] text-fg-2 mb-3 leading-relaxed">
        For shares that need a different account than your Windows sign-in (another domain, a workgroup server, a NAS). Syncdeck connects with these before each run and disconnects afterwards. Passwords are kept in Windows Credential Manager.
      </p>

      {list.length === 0 && !draft && <div className="text-[12.5px] text-fg-3">No saved credentials.</div>}

      <div className="divide-y divide-line">
        {list.map((c) => {
          const t = tests[c.id];
          return (
            <div key={c.id} className="py-2.5">
              <div className="flex items-center gap-3">
                <KeyRound size={14} className="text-fg-3 shrink-0" />
                <div className="min-w-0 flex-1">
                  <div className="font-mono text-[12.5px] truncate">{c.root}</div>
                  <div className="text-[12px] text-fg-2">
                    {c.username}
                    {!c.hasPassword && <span className="ml-2 text-crit">No password saved</span>}
                  </div>
                </div>
                <Button size="sm" variant="ghost" icon={<Plug size={13} />} disabled={t === "running"} onClick={() => test(c)}>
                  {t === "running" ? "Testing…" : "Test"}
                </Button>
                <Button size="sm" variant="ghost" title="Edit" onClick={() => setDraft({ id: c.id, root: c.root, username: c.username, password: "" })}>
                  <Pencil size={13} />
                </Button>
                <Button size="sm" variant="ghost" title="Delete" onClick={() => remove(c)}>
                  <Trash2 size={13} />
                </Button>
              </div>
              {t && t !== "running" && <div className={clsx("text-[12px] mt-1 ml-[26px]", t.ok ? "text-good-text" : "text-crit")}>{t.text}</div>}
            </div>
          );
        })}
      </div>

      {draft && (
        <div className="mt-3 rounded-lg border border-line p-3.5 space-y-3 bg-surface-2">
          <Field label="Share" hint="\\server\share — applies to every job path under this share">
            <input className={clsx(inputCls, "font-mono text-[12.5px]")} value={draft.root} placeholder="\\fs01\data" spellCheck={false} onChange={(e) => setDraft({ ...draft, root: e.target.value })} />
          </Field>
          <Field label="Username" hint="DOMAIN\user, SERVER\user or user@domain">
            <input className={inputCls} value={draft.username} placeholder="OLDDOMAIN\svc-migrate" spellCheck={false} onChange={(e) => setDraft({ ...draft, username: e.target.value })} />
          </Field>
          <Field label="Password" hint={draft.id ? "Leave blank to keep the saved password" : undefined}>
            <input className={inputCls} type="password" autoComplete="new-password" value={draft.password} onChange={(e) => setDraft({ ...draft, password: e.target.value })} />
          </Field>
          <div className="flex gap-2 justify-end">
            <Button variant="ghost" onClick={() => setDraft(null)}>
              Cancel
            </Button>
            <Button variant="primary" disabled={busy || !draft.root.trim() || !draft.username.trim() || (!draft.id && !draft.password)} onClick={save}>
              Save
            </Button>
          </div>
        </div>
      )}
      {error && <div className="text-[12px] text-crit mt-2">{error}</div>}
    </Card>
  );
}
