import clsx from "clsx";
import { AlertTriangle } from "lucide-react";
import { Button } from "./ui";

/** Inline confirm for an action that changes a server (share, namespace). */
export function ConfirmPanel({
  title,
  action,
  danger,
  busy,
  onConfirm,
  onCancel,
  children,
}: {
  title: string;
  action: string;
  danger?: boolean;
  busy: boolean;
  onConfirm: () => void;
  onCancel: () => void;
  children: React.ReactNode;
}) {
  return (
    <div className={clsx("mb-4 rounded-md border px-3 py-3 text-[12.5px]", danger ? "border-crit" : "border-accent")}>
      <div className="font-medium text-[13px] mb-2 selectable">{title}</div>
      <div className="text-fg-2">{children}</div>
      <div className="mt-3 flex gap-2">
        <Button size="sm" variant={danger ? "danger" : "primary"} onClick={onConfirm} disabled={busy}>
          {action}
        </Button>
        <Button size="sm" variant="ghost" onClick={onCancel} disabled={busy}>
          Cancel
        </Button>
      </div>
    </div>
  );
}

export function Banner({ children }: { children: React.ReactNode }) {
  return (
    <div className="flex items-start gap-2 rounded-md px-3 py-2 text-[12px] bg-[color-mix(in_srgb,var(--s-warn)_14%,transparent)] text-warn-text">
      <AlertTriangle size={14} className="mt-0.5 shrink-0" />
      <div>{children}</div>
    </div>
  );
}
