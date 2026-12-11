import { useEffect } from "react";
import { Repeat } from "lucide-react";
import type { RecurrenceScope } from "@/types/contracts";

interface RecurrenceScopeDialogProps {
  isOpen: boolean;
  mode: "update" | "delete";
  eventTitle: string;
  onSelect: (scope: RecurrenceScope) => void;
  onCancel: () => void;
}

const SCOPE_OPTIONS: ReadonlyArray<{
  scope: RecurrenceScope;
  label: string;
  descriptionUpdate: string;
  descriptionDelete: string;
}> = [
  {
    scope: "singleOccurrence",
    label: "Solo este evento",
    descriptionUpdate: "Cambia únicamente esta fecha de la serie.",
    descriptionDelete: "Elimina únicamente esta fecha de la serie.",
  },
  {
    scope: "thisAndFollowing",
    label: "Este y los siguientes",
    descriptionUpdate: "Aplica desde esta fecha en adelante.",
    descriptionDelete: "Elimina esta fecha y todas las futuras.",
  },
  {
    scope: "allEvents",
    label: "Todos los eventos",
    descriptionUpdate: "Actualiza toda la serie periódica.",
    descriptionDelete: "Elimina toda la serie periódica.",
  },
];

export function RecurrenceScopeDialog({
  isOpen,
  mode,
  eventTitle,
  onSelect,
  onCancel,
}: RecurrenceScopeDialogProps) {
  useEffect(() => {
    if (!isOpen) return;
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        onCancel();
      }
    };
    window.addEventListener("keydown", handleKeyDown, true);
    return () => window.removeEventListener("keydown", handleKeyDown, true);
  }, [isOpen, onCancel]);

  if (!isOpen) return null;

  const isDelete = mode === "delete";
  const heading = isDelete
    ? "¿Eliminar evento periódico?"
    : "Estás cambiando un evento periódico";
  const subtitle = eventTitle.trim()
    ? `«${eventTitle.trim()}»`
    : "Evento sin título";

  return (
    <div
      data-popover-portal="true"
      role="dialog"
      aria-modal="true"
      aria-label={heading}
      onMouseDown={(e) => {
        e.stopPropagation();
        if (e.target === e.currentTarget) {
          onCancel();
        }
      }}
      className="fixed inset-0 z-[70] flex items-center justify-center bg-black/25 p-4 backdrop-blur-[2px]"
    >
      <div
        data-popover-portal="true"
        className="animate-apple-popover w-full max-w-[340px] overflow-hidden rounded-2xl border border-black/[0.08] bg-white/95 p-4 shadow-2xl backdrop-blur-2xl dark:border-white/[0.12] dark:bg-neutral-900/95"
      >
        <div className="mb-3 flex items-start gap-2.5">
          <div
            className={`flex h-8 w-8 shrink-0 items-center justify-center rounded-xl ${
              isDelete
                ? "bg-red-500/15 text-red-600 dark:text-red-400"
                : "bg-blue-500/15 text-blue-600 dark:text-blue-400"
            }`}
          >
            <Repeat className="h-4 w-4" />
          </div>
          <div className="min-w-0 flex-1">
            <h3 className="text-sm font-semibold tracking-tight text-neutral-900 dark:text-neutral-100">
              {heading}
            </h3>
            <p className="truncate text-xs text-neutral-500 dark:text-neutral-400">
              {subtitle}
            </p>
          </div>
        </div>

        <div className="space-y-1.5">
          {SCOPE_OPTIONS.map((opt) => (
            <button
              key={opt.scope}
              type="button"
              onClick={() => onSelect(opt.scope)}
              className={`flex w-full flex-col rounded-xl border px-3 py-2 text-left transition-colors ${
                isDelete
                  ? "border-black/[0.06] bg-neutral-50/80 hover:border-red-500/35 hover:bg-red-500/10 dark:border-white/[0.07] dark:bg-white/[0.04] dark:hover:border-red-400/40 dark:hover:bg-red-500/15"
                  : "border-black/[0.06] bg-neutral-50/80 hover:border-blue-500/35 hover:bg-blue-500/10 dark:border-white/[0.07] dark:bg-white/[0.04] dark:hover:border-blue-400/40 dark:hover:bg-blue-500/15"
              }`}
            >
              <span
                className={`text-xs font-semibold ${
                  isDelete && opt.scope === "allEvents"
                    ? "text-red-600 dark:text-red-400"
                    : "text-neutral-900 dark:text-neutral-100"
                }`}
              >
                {opt.label}
              </span>
              <span className="text-[11px] text-neutral-500 dark:text-neutral-400">
                {isDelete ? opt.descriptionDelete : opt.descriptionUpdate}
              </span>
            </button>
          ))}
        </div>

        <div className="mt-3 flex justify-end">
          <button
            type="button"
            onClick={onCancel}
            className="rounded-lg px-3 py-1.5 text-xs font-medium text-neutral-600 transition-colors hover:bg-black/[0.06] dark:text-neutral-300 dark:hover:bg-white/[0.08]"
          >
            Cancelar
          </button>
        </div>
      </div>
    </div>
  );
}
