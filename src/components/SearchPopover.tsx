import { useEffect, useState } from "react";
import { Loader2, MapPin, SearchX } from "lucide-react";
import { tauriApi } from "@/services/tauriApi";
import type { Calendar, CalendarEvent, DateFormat } from "@/types/contracts";
import { formatDateWithWeekday } from "@/utils/dateFormat";
import {
  formatEventTimeRange,
  getEventKey,
  parseAllDayStart,
  parseUtcToLocal,
} from "@/utils/dateUtils";
import { isTauriRuntime } from "@/utils/tauriEnv";

interface SearchPopoverProps {
  query: string;
  isOpen: boolean;
  calendars: Calendar[];
  dateFormat: DateFormat;
  use24hTime: boolean;
  fallbackEvents: CalendarEvent[];
  onSelectEvent: (event: CalendarEvent) => void;
  onClose: () => void;
}

export function SearchPopover({
  query,
  isOpen,
  calendars,
  dateFormat,
  use24hTime,
  fallbackEvents,
  onSelectEvent,
}: SearchPopoverProps) {
  const [results, setResults] = useState<CalendarEvent[]>([]);
  const [isLoading, setIsLoading] = useState(false);

  const calendarMap = new Map(calendars.map((c) => [c.id, c]));

  useEffect(() => {
    const trimmed = query.trim();
    if (!isOpen || trimmed.length === 0) {
      setResults([]);
      setIsLoading(false);
      return;
    }

    let cancelled = false;
    setIsLoading(true);

    const timer = window.setTimeout(async () => {
      try {
        if (isTauriRuntime()) {
          const found = await tauriApi.searchEvents({
            query: trimmed,
            calendarIds: null,
            limit: 30,
          });
          if (!cancelled) {
            setResults(found);
          }
        } else {
          const lower = trimmed.toLowerCase();
          const filtered = fallbackEvents.filter(
            (ev) =>
              ev.title.toLowerCase().includes(lower) ||
              (ev.location?.toLowerCase().includes(lower) ?? false) ||
              (ev.description?.toLowerCase().includes(lower) ?? false),
          );
          if (!cancelled) {
            setResults(filtered.slice(0, 30));
          }
        }
      } catch {
        if (!cancelled) {
          setResults([]);
        }
      } finally {
        if (!cancelled) {
          setIsLoading(false);
        }
      }
    }, 200);

    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [query, isOpen, fallbackEvents]);

  if (!isOpen || query.trim().length === 0) return null;

  return (
    <div
      className="animate-popover-in absolute right-0 top-[calc(100%+6px)] z-50 w-80 overflow-hidden rounded-xl border border-black/[0.08] bg-white/95 shadow-2xl backdrop-blur-2xl dark:border-white/[0.10] dark:bg-neutral-900/95"
      role="listbox"
      aria-label="Resultados de búsqueda"
    >
      <div className="border-b border-black/[0.06] px-3 py-2 text-[11px] font-medium uppercase tracking-wider text-neutral-500 dark:border-white/[0.06] dark:text-neutral-400">
        Resultados de búsqueda
      </div>

      <div className="max-h-80 overflow-y-auto p-1.5">
        {isLoading ? (
          <div className="flex items-center justify-center gap-2 py-8 text-xs text-neutral-500 dark:text-neutral-400">
            <Loader2 className="h-4 w-4 animate-spin" />
            <span>Buscando eventos...</span>
          </div>
        ) : results.length === 0 ? (
          <div className="flex flex-col items-center justify-center gap-1.5 py-8 text-center">
            <SearchX className="h-5 w-5 text-neutral-400" />
            <p className="text-xs font-medium text-neutral-600 dark:text-neutral-300">
              Sin coincidencias para &ldquo;{query.trim()}&rdquo;
            </p>
          </div>
        ) : (
          results.map((ev) => {
            const cal = calendarMap.get(ev.calendarId);
            const dotColor = ev.colorOverride ?? cal?.color ?? "#0A84FF";
            const eventDate = ev.isAllDay
              ? parseAllDayStart(ev.startUtc)
              : parseUtcToLocal(ev.startUtc);

            return (
              <button
                key={getEventKey(ev)}
                type="button"
                onClick={() => onSelectEvent(ev)}
                className="flex w-full items-start gap-2.5 rounded-lg px-2.5 py-2 text-left transition-colors hover:bg-black/[0.05] dark:hover:bg-white/[0.08]"
              >
                <span
                  className="mt-1.5 h-2.5 w-2.5 shrink-0 rounded-full"
                  style={{ backgroundColor: dotColor }}
                />
                <div className="min-w-0 flex-1">
                  <p className="truncate text-[13px] font-medium text-neutral-900 dark:text-neutral-100">
                    {ev.title}
                  </p>
                  <p className="mt-0.5 text-[11px] text-neutral-500 tabular-nums dark:text-neutral-400">
                    {formatDateWithWeekday(eventDate, dateFormat)} ·{" "}
                    {formatEventTimeRange(ev, use24hTime)}
                  </p>
                  {ev.location && (
                    <p className="mt-0.5 flex items-center gap-1 truncate text-[11px] text-neutral-400 dark:text-neutral-500">
                      <MapPin className="h-3 w-3 shrink-0" />
                      <span className="truncate">{ev.location}</span>
                    </p>
                  )}
                </div>
              </button>
            );
          })
        )}
      </div>
    </div>
  );
}
