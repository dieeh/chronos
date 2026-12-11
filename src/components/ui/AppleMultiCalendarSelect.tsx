import { useEffect, useMemo, useRef, useState } from "react";
import { Check, ChevronDown, Lock } from "lucide-react";
import type { Account, Calendar } from "@/types/contracts";

interface AppleMultiCalendarSelectProps {
  calendars: Calendar[];
  accounts: Account[];
  selectedCalendarIds: string[];
  onChange: (nextIds: string[]) => void;
  disabled?: boolean;
  lockedReason?: string | null;
  ariaLabel?: string;
}

function getAccountSubtitle(
  cal: Calendar,
  accountMap: Map<string, Account>,
): string {
  if (cal.provider === "local") return "En mi PC";
  const acc = accountMap.get(cal.accountId);
  if (acc?.email) return acc.email;
  return cal.provider === "google" ? "Google" : "Microsoft 365";
}

export function AppleMultiCalendarSelect({
  calendars,
  accounts,
  selectedCalendarIds,
  onChange,
  disabled = false,
  lockedReason = null,
  ariaLabel = "Calendarios",
}: AppleMultiCalendarSelectProps) {
  const [open, setOpen] = useState(false);
  const containerRef = useRef<HTMLDivElement>(null);

  const accountMap = useMemo(
    () => new Map(accounts.map((a) => [a.id, a])),
    [accounts],
  );

  const selectedSet = useMemo(
    () => new Set(selectedCalendarIds),
    [selectedCalendarIds],
  );

  const selectedCalendars = useMemo(() => {
    const byId = new Map(calendars.map((c) => [c.id, c]));
    return selectedCalendarIds
      .map((id) => byId.get(id))
      .filter((c): c is Calendar => c !== undefined);
  }, [calendars, selectedCalendarIds]);

  const isLocked = disabled || Boolean(lockedReason);

  useEffect(() => {
    if (!open) return;
    const handleOutside = (e: MouseEvent) => {
      const containerEl = containerRef.current;
      const target = e.target as Node | null;
      if (
        containerEl &&
        target &&
        !containerEl.contains(target) &&
        !e.composedPath().includes(containerEl)
      ) {
        setOpen(false);
      }
    };
    const handleEsc = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        setOpen(false);
      }
    };
    document.addEventListener("mousedown", handleOutside);
    window.addEventListener("keydown", handleEsc, true);
    return () => {
      document.removeEventListener("mousedown", handleOutside);
      window.removeEventListener("keydown", handleEsc, true);
    };
  }, [open]);

  const toggleCalendar = (cal: Calendar) => {
    if (isLocked || cal.isReadOnly) return;
    const isChecked = selectedSet.has(cal.id);
    if (isChecked) {
      // Always keep at least one calendar checked
      if (selectedCalendarIds.length <= 1) return;
      onChange(selectedCalendarIds.filter((id) => id !== cal.id));
    } else {
      onChange([...selectedCalendarIds, cal.id]);
    }
  };

  const triggerLabel = (() => {
    if (selectedCalendars.length === 0) return "Seleccionar calendario";
    if (selectedCalendars.length === 1) return selectedCalendars[0].name;
    return `${selectedCalendars[0].name} +${selectedCalendars.length - 1}`;
  })();

  return (
    <div ref={containerRef} className="relative flex-1">
      <button
        type="button"
        disabled={isLocked}
        aria-label={ariaLabel}
        aria-haspopup="listbox"
        aria-expanded={open}
        onMouseDown={(e) => e.stopPropagation()}
        onClick={(e) => {
          e.stopPropagation();
          if (!isLocked) setOpen((v) => !v);
        }}
        className="flex w-full items-center justify-between gap-2 rounded-lg border border-black/[0.08] bg-white/90 px-2.5 py-1.5 text-left text-xs font-medium text-neutral-800 shadow-[0_1px_1px_rgba(0,0,0,0.03)] transition-colors duration-150 hover:bg-neutral-50 focus:border-blue-500/60 focus:outline-none focus:ring-2 focus:ring-blue-500/20 disabled:cursor-not-allowed disabled:opacity-70 dark:border-white/[0.10] dark:bg-neutral-800/90 dark:text-neutral-100 dark:hover:bg-neutral-700/80"
      >
        <span className="flex min-w-0 items-center gap-2 truncate">
          <span className="flex shrink-0 items-center -space-x-1">
            {selectedCalendars.slice(0, 4).map((cal) => (
              <span
                key={cal.id}
                className="h-2.5 w-2.5 rounded-full ring-[1.5px] ring-white dark:ring-neutral-800"
                style={{ backgroundColor: cal.color }}
              />
            ))}
          </span>
          <span className="truncate">{triggerLabel}</span>
          {selectedCalendars.length > 1 && (
            <span className="shrink-0 rounded-full bg-blue-500/12 px-1.5 py-0.2 text-[10px] font-semibold text-blue-600 dark:bg-blue-500/20 dark:text-blue-300">
              {selectedCalendars.length} calendarios
            </span>
          )}
        </span>

        {isLocked ? (
          <Lock className="h-3.5 w-3.5 shrink-0 text-neutral-400" />
        ) : (
          <ChevronDown
            className={`h-3.5 w-3.5 shrink-0 text-neutral-400 transition-transform duration-150 ease-apple ${
              open ? "rotate-180" : ""
            }`}
          />
        )}
      </button>

      {lockedReason && (
        <p className="mt-1.5 text-[10px] leading-snug text-neutral-500 dark:text-neutral-400">
          {lockedReason}
        </p>
      )}

      {open && !isLocked && (
        <div
          role="listbox"
          aria-multiselectable="true"
          aria-label={ariaLabel}
          data-popover-portal="true"
          onMouseDown={(e) => e.stopPropagation()}
          onPointerDown={(e) => e.stopPropagation()}
          className="animate-popover-in absolute left-0 right-0 top-[calc(100%+5px)] z-[70] max-h-56 overflow-y-auto rounded-xl border border-black/[0.10] bg-white/95 p-1 shadow-2xl backdrop-blur-2xl dark:border-white/[0.12] dark:bg-neutral-900/95"
        >
          {calendars.map((cal) => {
            const isChecked = selectedSet.has(cal.id);
            const isSoleChecked = isChecked && selectedCalendarIds.length <= 1;
            const isRowDisabled = cal.isReadOnly || isSoleChecked;
            const subtitle = getAccountSubtitle(cal, accountMap);

            return (
              <button
                key={cal.id}
                type="button"
                role="option"
                aria-selected={isChecked}
                disabled={cal.isReadOnly}
                title={
                  cal.isReadOnly
                    ? "Calendario de solo lectura"
                    : isSoleChecked
                      ? "Debe haber al menos un calendario seleccionado"
                      : `${cal.name} (${subtitle})`
                }
                onMouseDown={(e) => e.stopPropagation()}
                onClick={(e) => {
                  e.stopPropagation();
                  toggleCalendar(cal);
                }}
                className={`flex w-full items-center gap-2.5 rounded-lg px-2 py-1.5 text-left transition-colors duration-100 ${
                  cal.isReadOnly
                    ? "cursor-not-allowed opacity-50"
                    : "hover:bg-black/[0.05] dark:hover:bg-white/[0.08]"
                }`}
              >
                {/* Apple-style checkbox */}
                <span
                  className={`flex h-4 w-4 shrink-0 items-center justify-center rounded-[5px] border transition-colors ${
                    isChecked
                      ? "border-transparent bg-blue-500 text-white shadow-sm"
                      : "border-black/20 bg-white dark:border-white/25 dark:bg-neutral-800"
                  } ${isRowDisabled && isChecked ? "opacity-75" : ""}`}
                >
                  {isChecked && <Check className="h-3 w-3 stroke-[3]" />}
                </span>

                {/* Calendar color dot */}
                <span
                  className="h-2.5 w-2.5 shrink-0 rounded-full ring-1 ring-black/10 dark:ring-white/15"
                  style={{ backgroundColor: cal.color }}
                />

                {/* Calendar name + account subtitle */}
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-xs font-medium text-neutral-800 dark:text-neutral-100">
                    {cal.name}
                  </span>
                  <span className="block truncate text-[10px] text-neutral-500 dark:text-neutral-400">
                    {subtitle}
                  </span>
                </span>

                {cal.isReadOnly && (
                  <Lock className="h-3 w-3 shrink-0 text-neutral-400" />
                )}
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}
