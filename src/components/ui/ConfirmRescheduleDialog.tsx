import { useEffect } from "react";
import { ArrowRight, Users } from "lucide-react";

interface ConfirmRescheduleDialogProps {
  isOpen: boolean;
  eventTitle: string;
  oldRangeLabel: string;
  newRangeLabel: string;
  externalAttendeeCount: number;
  onConfirm: () => void;
  onCancel: () => void;
}

export function ConfirmRescheduleDialog({
  isOpen,
  eventTitle,
  oldRangeLabel,
  newRangeLabel,
  externalAttendeeCount,
  onConfirm,
  onCancel,
}: ConfirmRescheduleDialogProps) {
  useEffect(() => {
    if (!isOpen) return;
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        onCancel();
      } else if (e.key === "Enter") {
        e.preventDefault();
        e.stopPropagation();
        onConfirm();
      }
    };
    window.addEventListener("keydown", handleKeyDown, true);
    return () => window.removeEventListener("keydown", handleKeyDown, true);
  }, [isOpen, onCancel, onConfirm]);

  if (!isOpen) return null;

  return (
    <div
      data-popover-portal="true"
      role="dialog"
      aria-modal="true"
      aria-label="Confirmar reprogramación"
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
        className="animate-apple-popover w-full max-w-[360px] overflow-hidden rounded-2xl border border-black/[0.08] bg-white/95 p-4 shadow-2xl backdrop-blur-2xl dark:border-white/[0.12] dark:bg-neutral-900/95"
      >
        <div className="mb-3 flex items-start gap-2.5">
          <div className="flex h-8 w-8 shrink-0 items-center justify-center rounded-xl bg-amber-500/15 text-amber-600 dark:text-amber-400">
            <Users className="h-4 w-4" />
          </div>
          <div className="min-w-0 flex-1">
            <h3 className="text-sm font-semibold tracking-tight text-neutral-900 dark:text-neutral-100">
              ¿Reprogramar reunión con invitados?
            </h3>
            <p className="truncate text-xs text-neutral-500 dark:text-neutral-400">
              {eventTitle.trim() || "Evento sin título"}
            </p>
          </div>
        </div>

        <div className="space-y-2 rounded-xl border border-black/[0.06] bg-neutral-50/80 p-3 text-xs dark:border-white/[0.07] dark:bg-white/[0.04]">
          <div className="text-neutral-500 line-through tabular-nums dark:text-neutral-400">
            {oldRangeLabel}
          </div>
          <div className="flex items-center gap-1.5 font-semibold text-neutral-900 tabular-nums dark:text-neutral-100">
            <ArrowRight className="h-3.5 w-3.5 shrink-0 text-blue-500" />
            <span>{newRangeLabel}</span>
          </div>
        </div>

        <p className="mt-2.5 text-[11px] leading-relaxed text-neutral-500 dark:text-neutral-400">
          Este evento tiene{" "}
          <span className="font-semibold text-neutral-700 dark:text-neutral-200">
            {externalAttendeeCount}{" "}
            {externalAttendeeCount === 1
              ? "invitado externo"
              : "invitados externos"}
          </span>
          . Se enviará la actualización del horario al sincronizar.
        </p>

        <div className="mt-4 flex items-center justify-end gap-2">
          <button
            type="button"
            onClick={onCancel}
            className="rounded-lg px-3 py-1.5 text-xs font-medium text-neutral-600 transition-colors hover:bg-black/[0.06] dark:text-neutral-300 dark:hover:bg-white/[0.08]"
          >
            Cancelar
          </button>
          <button
            type="button"
            onClick={onConfirm}
            className="rounded-lg bg-blue-500 px-3.5 py-1.5 text-xs font-semibold text-white shadow-sm transition-colors hover:bg-blue-600"
          >
            Reprogramar
          </button>
        </div>
      </div>
    </div>
  );
}
