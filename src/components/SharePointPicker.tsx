import { useEffect, useMemo, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import clsx from "clsx";
import { ChevronRight, Cloud, Folder, FolderPlus, Globe, KeyRound, Library, Loader2, LogIn, Plus, Search, Trash2, X } from "lucide-react";
import { api } from "../api";
import { Button, Field, inputCls, Segmented } from "./ui";
import type { SpAuthMode, SpNode, SpProfile, SpProfileInput, SpTarget } from "../lib/types";

type Step = "connection" | "site" | "library" | "folder";

/**
 * Modal for choosing a SharePoint destination: connection -> site -> library -> folder.
 * Connections are Entra ID app registrations; their secrets/tokens stay in the backend.
 */
export function SharePointPicker({ initial, onPick, onClose }: { initial?: SpTarget | null; onPick: (t: SpTarget) => void; onClose: () => void }) {
  const [step, setStep] = useState<Step>("connection");
  const [profiles, setProfiles] = useState<SpProfile[] | null>(null);
  const [profile, setProfile] = useState<SpProfile | null>(null);
  const [site, setSite] = useState<SpNode | null>(null);
  const [drive, setDrive] = useState<SpNode | null>(null);
  /** Folder breadcrumb; [0] is the library root. */
  const [trail, setTrail] = useState<SpNode[]>([]);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const run = async <T,>(label: string, f: () => Promise<T>): Promise<T | undefined> => {
    setBusy(label);
    setError(null);
    try {
      return await f();
    } catch (e) {
      setError(String(e).replace(/^Error: /, ""));
      return undefined;
    } finally {
      setBusy(null);
    }
  };

  useEffect(() => {
    api.spListProfiles().then((ps) => {
      setProfiles(ps);
      const pre = ps.find((p) => p.id === initial?.profileId) ?? (ps.length === 1 ? ps[0] : null);
      if (pre) setProfile(pre);
    });
  }, [initial?.profileId]);

  const ready = !!profile?.hasCredential && !!profile.account;

  const signIn = async (p: SpProfile) => {
    const r = await run(p.mode === "delegated" ? "Waiting for sign-in in your browser…" : "Checking the client secret…", () => api.spSignIn(p.id));
    if (r) {
      setProfile(r);
      setProfiles((ps) => ps?.map((x) => (x.id === r.id ? r : x)) ?? [r]);
      setStep("site");
    }
  };

  const chooseSite = (s: SpNode) => {
    setSite(s);
    setDrive(null);
    setTrail([]);
    setStep("library");
  };

  const chooseDrive = async (d: SpNode) => {
    if (!profile) return;
    const root = await run("Opening library…", () => api.spDriveRoot(profile.id, d.id));
    if (root) {
      setDrive(d);
      setTrail([{ ...root, name: d.name }]);
      setStep("folder");
    }
  };

  const confirm = () => {
    if (!profile || !site || !drive || !trail.length) return;
    const here = trail[trail.length - 1];
    onPick({
      profileId: profile.id,
      siteId: site.id,
      siteName: site.name,
      driveId: drive.id,
      driveName: drive.name,
      folderId: here.id,
      folderPath: trail.slice(1).map((n) => n.name).join("/"),
      webUrl: here.webUrl || drive.webUrl,
    });
  };

  const crumbs: { label: string; step: Step; enabled: boolean }[] = [
    { label: profile?.label ?? "Connection", step: "connection", enabled: true },
    { label: site?.name ?? "Site", step: "site", enabled: ready },
    { label: drive?.name ?? "Library", step: "library", enabled: !!site },
    { label: "Folder", step: "folder", enabled: !!drive },
  ];

  // Portal: the editor's sections are transformed (animation), which would trap `fixed`.
  return createPortal(
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/45 backdrop-blur-[2px] animate-in" onClick={onClose}>
      <div className="card w-[640px] max-h-[86vh] flex flex-col" onClick={(e) => e.stopPropagation()} role="dialog" aria-label="Choose a SharePoint folder">
        <div className="flex items-center justify-between gap-4 px-5 pt-4">
          <div className="flex items-center gap-2 text-[15px] font-semibold">
            <Cloud size={16} className="text-accent" /> SharePoint destination
          </div>
          <button onClick={onClose} className="text-fg-3 hover:text-fg" aria-label="Close">
            <X size={16} />
          </button>
        </div>
        <nav className="flex items-center gap-1 px-5 mt-2 text-[12px] flex-wrap">
          {crumbs.map((c, i) => (
            <span key={c.step} className="flex items-center gap-1">
              {i > 0 && <ChevronRight size={12} className="text-fg-3" />}
              <button disabled={!c.enabled} onClick={() => setStep(c.step)} className={clsx("px-1.5 h-6 rounded", step === c.step ? "bg-accent-soft text-accent font-medium" : "text-fg-2 hover:text-fg disabled:opacity-40")}>
                {c.label}
              </button>
            </span>
          ))}
        </nav>

        <div className="px-5 py-4 overflow-auto min-h-[300px] flex-1">
          {step === "connection" && <ConnectionStep profiles={profiles} selected={profile} onSelect={setProfile} onChanged={setProfiles} onSignIn={signIn} onNext={() => setStep("site")} run={run} busy={!!busy} />}
          {step === "site" && profile && <SiteStep profile={profile} onPick={chooseSite} run={run} />}
          {step === "library" && profile && site && <LibraryStep profile={profile} site={site} onPick={chooseDrive} run={run} />}
          {step === "folder" && profile && drive && trail.length > 0 && <FolderStep profile={profile} drive={drive} trail={trail} setTrail={setTrail} run={run} />}
        </div>

        <div className="border-t border-line px-5 py-3 flex items-center gap-3">
          <div className="flex-1 min-w-0 text-[12px]">
            {busy ? (
              <span className="flex items-center gap-2 text-fg-2">
                <Loader2 size={13} className="animate-spin" /> {busy}
                {busy.startsWith("Waiting for sign-in") && (
                  <button className="underline text-fg-3 hover:text-fg" onClick={() => api.spCancelSignIn()}>
                    Cancel
                  </button>
                )}
              </span>
            ) : error ? (
              <span className="text-crit break-words selectable">{error}</span>
            ) : step === "folder" ? (
              <span className="font-mono text-fg-3 truncate block" title={trail[trail.length - 1]?.webUrl}>
                {trail[trail.length - 1]?.webUrl}
              </span>
            ) : null}
          </div>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" disabled={step !== "folder" || !!busy} onClick={confirm}>
            Use this folder
          </Button>
        </div>
      </div>
    </div>,
    document.body,
  );
}

type Runner = <T>(label: string, f: () => Promise<T>) => Promise<T | undefined>;

function Rows({ children }: { children: ReactNode }) {
  return <div className="rounded-md border border-line divide-y divide-line overflow-hidden">{children}</div>;
}

function Row({ icon, title, detail, onClick, right, active }: { icon: ReactNode; title: ReactNode; detail?: ReactNode; onClick?: () => void; right?: ReactNode; active?: boolean }) {
  return (
    <div onClick={onClick} className={clsx("flex items-center gap-3 px-3 py-2 text-[13px]", onClick && "cursor-pointer hover:bg-surface-2", active && "bg-accent-soft")}>
      <span className="text-fg-3 shrink-0">{icon}</span>
      <div className="min-w-0 flex-1">
        <div className="truncate">{title}</div>
        {detail && <div className="truncate text-[11.5px] text-fg-3">{detail}</div>}
      </div>
      {right}
    </div>
  );
}

function ConnectionStep({
  profiles,
  selected,
  onSelect,
  onChanged,
  onSignIn,
  onNext,
  run,
  busy,
}: {
  profiles: SpProfile[] | null;
  selected: SpProfile | null;
  onSelect: (p: SpProfile | null) => void;
  onChanged: (ps: SpProfile[]) => void;
  onSignIn: (p: SpProfile) => void;
  onNext: () => void;
  run: Runner;
  busy: boolean;
}) {
  const [adding, setAdding] = useState(false);
  const [form, setForm] = useState<SpProfileInput>({ label: "", tenant: "", clientId: "", mode: "delegated", clientSecret: "" });
  if (!profiles) return <div className="text-fg-3 text-[13px]">Loading connections…</div>;

  const save = async () => {
    const p = await run("Saving connection…", () => api.spSaveProfile(form));
    if (p) {
      onChanged([...profiles.filter((x) => x.id !== p.id), p]);
      onSelect(p);
      setAdding(false);
      setForm({ label: "", tenant: "", clientId: "", mode: "delegated", clientSecret: "" });
    }
  };
  const remove = async (p: SpProfile) => {
    if (!confirm(`Remove connection "${p.label}" and its stored sign-in?`)) return;
    const ok = await run("Removing…", async () => (await api.spDeleteProfile(p.id), true));
    if (ok) {
      onChanged(profiles.filter((x) => x.id !== p.id));
      if (selected?.id === p.id) onSelect(null);
    }
  };

  return (
    <div className="space-y-4">
      <p className="text-[12.5px] text-fg-2">A connection is an Entra ID app registration in your tenant. Tokens and secrets are kept in Windows Credential Manager. See docs/sharepoint-setup.md.</p>
      {profiles.length > 0 && (
        <Rows>
          {profiles.map((p) => (
            <Row
              key={p.id}
              active={selected?.id === p.id}
              onClick={() => onSelect(p)}
              icon={<KeyRound size={15} />}
              title={p.label}
              detail={`${p.mode === "delegated" ? "Signed-in user" : "App-only"} · ${p.tenant || "any tenant"} · ${p.account && p.hasCredential ? p.account : "not signed in"}`}
              right={
                <button className="text-fg-3 hover:text-crit" title="Remove connection" onClick={(e) => (e.stopPropagation(), remove(p))}>
                  <Trash2 size={14} />
                </button>
              }
            />
          ))}
        </Rows>
      )}
      {!adding ? (
        <div className="flex gap-2">
          <Button icon={<Plus size={14} />} onClick={() => setAdding(true)}>
            Add connection
          </Button>
          {selected && (
            <>
              <Button icon={<LogIn size={14} />} disabled={busy} onClick={() => onSignIn(selected)}>
                {selected.mode === "delegated" ? (selected.hasCredential ? "Sign in again" : "Sign in") : "Test secret"}
              </Button>
              <Button variant="primary" disabled={busy || !selected.hasCredential || !selected.account} onClick={onNext}>
                Continue
              </Button>
            </>
          )}
        </div>
      ) : (
        <div className="rounded-md border border-line p-4 space-y-3 animate-in">
          <div className="grid grid-cols-2 gap-3">
            <Field label="Name">
              <input className={inputCls} value={form.label} placeholder="e.g. Contoso" onChange={(e) => setForm({ ...form, label: e.target.value })} autoFocus />
            </Field>
            <Field label="Tenant" hint="Tenant ID or domain. Empty = any work account (signed-in user only).">
              <input className={clsx(inputCls, "font-mono text-[12.5px]")} value={form.tenant} placeholder="contoso.onmicrosoft.com" onChange={(e) => setForm({ ...form, tenant: e.target.value })} />
            </Field>
          </div>
          <Field label="Application (client) ID">
            <input className={clsx(inputCls, "font-mono text-[12.5px]")} value={form.clientId} placeholder="00000000-0000-0000-0000-000000000000" onChange={(e) => setForm({ ...form, clientId: e.target.value })} spellCheck={false} />
          </Field>
          <Field label="Authentication">
            <Segmented<SpAuthMode>
              value={form.mode}
              onChange={(mode) => setForm({ ...form, mode })}
              options={[
                { value: "delegated", label: "Signed-in user" },
                { value: "clientCredentials", label: "App-only (client secret)" },
              ]}
            />
          </Field>
          {form.mode === "clientCredentials" && (
            <Field label="Client secret" hint="Stored in Windows Credential Manager, never in the Syncdeck database.">
              <input type="password" className={inputCls} value={form.clientSecret} onChange={(e) => setForm({ ...form, clientSecret: e.target.value })} autoComplete="off" />
            </Field>
          )}
          <div className="flex gap-2 justify-end">
            <Button variant="ghost" onClick={() => setAdding(false)}>
              Cancel
            </Button>
            <Button variant="primary" disabled={busy || !form.clientId.trim()} onClick={save}>
              Save connection
            </Button>
          </div>
        </div>
      )}
    </div>
  );
}

function SiteStep({ profile, onPick, run }: { profile: SpProfile; onPick: (s: SpNode) => void; run: Runner }) {
  const [q, setQ] = useState("");
  const [sites, setSites] = useState<SpNode[] | null>(null);
  const isUrl = /^https:\/\//i.test(q.trim());

  const search = async (query: string) => {
    const r = await run("Searching sites…", () => api.spSearchSites(profile.id, query));
    if (r) setSites(r);
  };
  useEffect(() => {
    search("");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [profile.id]);

  const go = async () => {
    if (isUrl) {
      const s = await run("Resolving URL…", () => api.spSiteByUrl(profile.id, q.trim()));
      if (s) onPick(s);
    } else search(q);
  };

  return (
    <div className="space-y-3">
      <div className="flex gap-2">
        <input className={inputCls} value={q} placeholder="Search sites, or paste a site URL" onChange={(e) => setQ(e.target.value)} onKeyDown={(e) => e.key === "Enter" && go()} autoFocus />
        <Button icon={isUrl ? <Globe size={14} /> : <Search size={14} />} onClick={go}>
          {isUrl ? "Open" : "Search"}
        </Button>
      </div>
      {sites && sites.length === 0 && <div className="text-[12.5px] text-fg-3">No sites found. Paste the site URL instead (search can miss sites the account was never active on).</div>}
      {sites && sites.length > 0 && (
        <Rows>
          {sites.map((s) => (
            <Row key={s.id} icon={<Globe size={15} />} title={s.name} detail={s.detail} onClick={() => onPick(s)} right={<ChevronRight size={14} className="text-fg-3" />} />
          ))}
        </Rows>
      )}
    </div>
  );
}

function LibraryStep({ profile, site, onPick, run }: { profile: SpProfile; site: SpNode; onPick: (d: SpNode) => void; run: Runner }) {
  const [drives, setDrives] = useState<SpNode[] | null>(null);
  useEffect(() => {
    run("Loading libraries…", () => api.spListDrives(profile.id, site.id)).then((d) => d && setDrives(d));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [profile.id, site.id]);
  if (!drives) return null;
  if (!drives.length) return <div className="text-[12.5px] text-fg-3">This site has no document libraries the connection can see.</div>;
  return (
    <Rows>
      {drives.map((d) => (
        <Row key={d.id} icon={<Library size={15} />} title={d.name} detail={d.webUrl} onClick={() => onPick(d)} right={<ChevronRight size={14} className="text-fg-3" />} />
      ))}
    </Rows>
  );
}

function FolderStep({ profile, drive, trail, setTrail, run }: { profile: SpProfile; drive: SpNode; trail: SpNode[]; setTrail: (t: SpNode[]) => void; run: Runner }) {
  const here = trail[trail.length - 1];
  const [kids, setKids] = useState<SpNode[] | null>(null);
  const [newName, setNewName] = useState<string | null>(null);

  useEffect(() => {
    setKids(null);
    run("Loading folders…", () => api.spListFolders(profile.id, drive.id, here.id)).then((k) => k && setKids(k));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [profile.id, drive.id, here.id]);

  const sorted = useMemo(() => kids ?? [], [kids]);

  const create = async () => {
    const name = newName?.trim();
    if (!name) return;
    const n = await run("Creating folder…", () => api.spCreateFolder(profile.id, drive.id, here.id, name));
    if (n) {
      setNewName(null);
      setTrail([...trail, n]);
    }
  };

  return (
    <div className="space-y-3">
      <div className="flex items-center gap-1 text-[12.5px] flex-wrap">
        {trail.map((n, i) => (
          <span key={n.id} className="flex items-center gap-1">
            {i > 0 && <ChevronRight size={12} className="text-fg-3" />}
            <button onClick={() => setTrail(trail.slice(0, i + 1))} className={clsx("hover:underline", i === trail.length - 1 ? "font-semibold" : "text-fg-2")}>
              {n.name}
            </button>
          </span>
        ))}
      </div>
      {kids && (
        <Rows>
          {sorted.length === 0 && <div className="px-3 py-2 text-[12.5px] text-fg-3">No sub-folders. Files will be uploaded into this folder.</div>}
          {sorted.map((k) => (
            <Row key={k.id} icon={<Folder size={15} />} title={k.name} detail={k.detail} onClick={() => setTrail([...trail, k])} right={<ChevronRight size={14} className="text-fg-3" />} />
          ))}
        </Rows>
      )}
      {newName === null ? (
        <Button size="sm" icon={<FolderPlus size={13} />} onClick={() => setNewName("")}>
          New folder
        </Button>
      ) : (
        <div className="flex gap-2 animate-in">
          <input className={inputCls} value={newName} placeholder="Folder name" onChange={(e) => setNewName(e.target.value)} onKeyDown={(e) => e.key === "Enter" && create()} autoFocus />
          <Button onClick={create} disabled={!newName.trim()}>
            Create
          </Button>
          <Button variant="ghost" onClick={() => setNewName(null)}>
            Cancel
          </Button>
        </div>
      )}
    </div>
  );
}
