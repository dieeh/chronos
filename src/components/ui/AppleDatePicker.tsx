import { useEffect, useMemo, useRef, useState } from "react";
import {
  addMonths,
  eachDayOfInterval,
  endOfMonth,
  endOfWeek,
  format,
  isSameDay,
  isSameMonth,
  isToday,
  startOfMonth,
  startOfWeek,
  subMonths,
} from "date-fns";
import { es } from "date-fns/locale/es";
import { Calendar as CalendarIcon, ChevronLeft, ChevronRight } from "lucide-react";
import type { DateFormat } from "@/types/contracts";
import {
  formatDateByPreference,
  localDateToIsoDate,
  parseIsoDateToLocal,
} from "@/utils/dateFormat";
import { capitalizeFirst } from "@/utils/dateUtils";

interface AppleDatePickerProps {
  /** Internal date string in `YYYY-MM-DD` format. */
  value: string;
  dateFormat: DateFormat;
  weekStartsOn: number;
  disabled?: boolean;
  ariaLabel?: string;
  onChange: (nextIsoDate: string) => void;
}

const WEEKDAYS_MON = ["L", "M", "X", "J", "V", "S", "D"];
const WEEKDAYS_SUN = ["D", "L", "M", "X", "J", "V", "S"];

export function AppleDatePicker({
  value,
  dateFormat,
  weekStartsOn,
  disabled = false,
  ariaLabel,
  onChange,
}: AppleDatePickerProps) {
  const selectedDate = useMemo(() => parseIsoDateToLocal(value), [value]);
  const [open, setOpen] = useState(false);
  const [viewMonth, setViewMonth] = useState<Date>(() =>
    startOfMonth(selectedDate),
  );
  const containerRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (open) {
      setViewMonth(startOfMonth(selectedDate));
    }
  }, [open, selectedDate]);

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

  const ws = (weekStartsOn === 0 ? 0 : 1) as 0 | 1;
  const weekdayHeaders = ws === 0 ? WEEKDAYS_SUN : WEEKDAYS_MON;

  const days = useMemo(() => {
    const start = startOfWeek(startOfMonth(viewMonth), { weekStartsOn: ws });
    const end = endOfWeek(endOfMonth(viewMonth), { weekStartsOn: ws });
    return eachDayOfInterval({ start, end });
  }, [viewMonth, ws]);

  const displayLabel = formatDateByPreference(selectedDate, dateFormat);

  return (
    <div ref={containerRef} className="relative">
      <button
        type="button"
        disabled={disabled}
        aria-label={ariaLabel}
        aria-haspopup="dialog"
        aria-expanded={open}
        onClick={() => {
          if (!disabled) setOpen((v) => !v);
        }}
        className="flex w-full items-center justify-between gap-2 rounded-lg border border-black/[0.08] bg-white/90 px-2.5 py-1.5 text-xs font-medium text-neutral-800 tabular-nums shadow-[0_1px_1px_rgba(0,0,0,0.03)] transition-colors duration-150 hover:bg-neutral-50 focus:border-blue-500/60 focus:outline-none focus:ring-2 focus:ring-blue-500/20 disabled:cursor-not-allowed disabled:opacity-60 dark:border-white/[0.10] dark:bg-neutral-800/90 dark:text-neutral-100 dark:hover:bg-neutral-700/80"
      >
        <span>{displayLabel}</span>
        <CalendarIcon className="h-3.5 w-3.5 shrink-0 text-neutral-400" />
      </button>

      {open && (
        <div
          role="dialog"
          aria-label={ariaLabel ?? "Seleccionar fecha"}
          data-popover-portal="true"
          onMouseDown={(e) => e.stopPropagation()}
          onPointerDown={(e) => e.stopPropagation()}
          className="animate-popover-in absolute left-0 top-[calc(100%+6px)] z-[70] w-[236px] rounded-xl border border-black/[0.10] bg-white/95 p-2.5 shadow-2xl backdrop-blur-2xl dark:border-white/[0.12] dark:bg-neutral-900/95"
        >
          <div className="mb-2 flex items-center justify-between px-1">
            <span className="text-xs font-semibold text-neutral-800 dark:text-neutral-100">
              {capitalizeFirst(format(viewMonth, "MMMM yyyy", { locale: es }))}
            </span>
            <div className="flex items-center gap-0.5">
              <button
                type="button"
                onClick={() => setViewMonth((m) => subMonths(m, 1))}
                aria-label="Mes anterior"
                className="flex h-6 w-6 items-center justify-center rounded-md text-neutral-500 transition-colors hover:bg-black/[0.06] hover:text-neutral-800 dark:text-neutral-400 dark:hover:bg-white/[0.08] dark:hover:text-neutral-100"
              >
                <ChevronLeft className="h-3.5 w-3.5" />
              </button>
              <button
                type="button"
                onClick={() => setViewMonth((m) => addMonths(m, 1))}
                aria-label="Mes siguiente"
                className="flex h-6 w-6 items-center justify-center rounded-md text-neutral-500 transition-colors hover:bg-black/[0.06] hover:text-neutral-800 dark:text-neutral-400 dark:hover:bg-white/[0.08] dark:hover:text-neutral-100"
              >
                <ChevronRight className="h-3.5 w-3.5" />
              </button>
            </div>
          </div>

          <div className="mb-1 grid grid-cols-7 text-center">
            {weekdayHeaders.map((wd, idx) => (
              <span
                key={`${wd}-${idx}`}
                className="py-0.5 text-[10px] font-semibold text-neutral-400 dark:text-neutral-500"
              >
                {wd}
              </span>
            ))}
          </div>

          <div className="grid grid-cols-7 gap-y-0.5 text-center">
            {days.map((day) => {
              const inMonth = isSameMonth(day, viewMonth);
              const selected = isSameDay(day, selectedDate);
              const today = isToday(day);
              return (
                <button
                  key={day.toISOString()}
                  type="button"
                  onMouseDown={(e) => e.stopPropagation()}
                  onClick={(e) => {
                    e.stopPropagation();
                    onChange(localDateToIsoDate(day));
                    setOpen(false);
                  }}
                  className={`mx-auto flex h-7 w-7 items-center justify-center rounded-full text-[11px] font-medium tabular-nums transition-colors duration-100 ${
                    selected
                      ? "bg-blue-500 font-semibold text-white shadow-sm"
                      : today
                        ? "bg-[#FF3B30]/15 font-semibold text-[#FF3B30] hover:bg-[#FF3B30]/25"
                        : inMonth
                          ? "text-neutral-800 hover:bg-black/[0.06] dark:text-neutral-100 dark:hover:bg-white/[0.10]"
                          : "text-neutral-400/70 hover:bg-black/[0.04] dark:text-neutral-600 dark:hover:bg-white/[0.05]"
                  }`}
                >
                  {format(day, "d")}
                </button>
              );
            })}
          </div>

          <div className="mt-2 flex items-center justify-between border-t border-black/[0.06] pt-2 dark:border-white/[0.06]">
            <button
              type="button"
              onMouseDown={(e) => e.stopPropagation()}
              onClick={(e) => {
                e.stopPropagation();
                const now = new Date();
                onChange(localDateToIsoDate(now));
                setOpen(false);
              }}
              className="rounded-md px-2 py-0.5 text-[11px] font-medium text-blue-600 transition-colors hover:bg-blue-500/10 dark:text-blue-400"
            >
              Hoy
            </button>
            <span className="text-[10px] text-neutral-400 tabular-nums dark:text-neutral-500">
              {displayLabel}
            </span>
          </div>
        </div>
      )}
    </div>
  );
}
