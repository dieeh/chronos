import { useMemo, useRef } from "react";
import {
  addDays,
  eachDayOfInterval,
  endOfMonth,
  format,
  isSameMonth,
  isToday,
  startOfMonth,
  startOfWeek,
} from "date-fns";
import { es } from "date-fns/locale/es";
import { useTouchpadNavigation } from "@/hooks/useTouchpadNavigation";
import type { CalendarEvent } from "@/types/contracts";
import {
  capitalizeFirst,
  getEventLocalBounds,
  getWeekdayHeaders,
  normalizeWeekStartsOn,
} from "@/utils/dateUtils";

interface YearViewProps {
  date: Date;
  events: CalendarEvent[];
  weekStartsOn: number;
  isInteractionBlocked?: boolean;
  onPrevPeriod?: () => void;
  onNextPeriod?: () => void;
  onSelectMonth: (monthDate: Date) => void;
  onSelectDay: (dayDate: Date) => void;
}

const MONTHS = Array.from({ length: 12 }, (_, i) => i);

export function YearView({
  date,
  events,
  weekStartsOn,
  isInteractionBlocked = false,
  onPrevPeriod,
  onNextPeriod,
  onSelectMonth,
  onSelectDay,
}: YearViewProps) {
  const containerRef = useRef<HTMLDivElement>(null);

  useTouchpadNavigation({
    containerRef,
    enabled: !isInteractionBlocked,
    mode: "both",
    checkVerticalBoundary: true,
    onPrev: () => onPrevPeriod?.(),
    onNext: () => onNextPeriod?.(),
  });
  const year = date.getFullYear();
  const ws = normalizeWeekStartsOn(weekStartsOn);
  const weekdays = useMemo(() => getWeekdayHeaders(ws, "narrow"), [ws]);

  // Precompute event counts per YYYY-MM-DD in this year
  const eventCountByDay = useMemo(() => {
    const counts = new Map<string, number>();
    const yearStart = new Date(year, 0, 1);
    const yearEnd = new Date(year, 11, 31, 23, 59, 59, 999);

    for (const ev of events) {
      const { start, end } = getEventLocalBounds(ev);
      if (end.getTime() < yearStart.getTime() || start.getTime() > yearEnd.getTime()) {
        continue;
      }
      const clampedStart = start < yearStart ? yearStart : start;
      const clampedEnd = end > yearEnd ? yearEnd : end;
      if (clampedStart.getTime() > clampedEnd.getTime()) continue;
      const spanDays = eachDayOfInterval({
        start: clampedStart,
        end: clampedEnd,
      });
      for (const d of spanDays) {
        const key = format(d, "yyyy-MM-dd");
        counts.set(key, (counts.get(key) ?? 0) + 1);
      }
    }
    return counts;
  }, [events, year]);

  return (
    <div
      ref={containerRef}
      className="h-full overflow-y-auto bg-white/80 p-5 dark:bg-neutral-950/80"
    >
      <div className="mx-auto grid max-w-6xl grid-cols-1 gap-6 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">
        {MONTHS.map((monthIndex) => {
          const monthDate = new Date(year, monthIndex, 1);
          const monthStart = startOfMonth(monthDate);
          const monthEnd = endOfMonth(monthDate);
          const gridStart = startOfWeek(monthStart, { weekStartsOn: ws });
          const cells = Array.from({ length: 42 }, (_, i) =>
            addDays(gridStart, i),
          );

          return (
            <div
              key={monthIndex}
              className="rounded-xl border border-black/[0.06] bg-white/70 p-3 shadow-sm dark:border-white/[0.06] dark:bg-neutral-900/60"
            >
              <button
                type="button"
                onClick={() => onSelectMonth(monthStart)}
                className="mb-2 block text-left text-sm font-semibold text-[#FF3B30] hover:underline"
              >
                {capitalizeFirst(format(monthDate, "MMMM", { locale: es }))}
              </button>

              <div className="grid grid-cols-7 gap-y-0.5 text-center">
                {weekdays.map((wd, idx) => (
                  <div
                    key={`${wd}-${idx}`}
                    className="pb-1 text-[10px] font-semibold text-neutral-400 dark:text-neutral-500"
                  >
                    {wd}
                  </div>
                ))}

                {cells.map((day) => {
                  const inMonth = isSameMonth(day, monthEnd);
                  if (!inMonth) {
                    return (
                      <div key={format(day, "yyyy-MM-dd")} className="h-6" />
                    );
                  }

                  const dayKey = format(day, "yyyy-MM-dd");
                  const count = eventCountByDay.get(dayKey) ?? 0;
                  const today = isToday(day);

                  let heatClass =
                    "text-neutral-700 hover:bg-black/[0.06] dark:text-neutral-300 dark:hover:bg-white/[0.08]";
                  if (today) {
                    heatClass = "bg-[#FF3B30] font-semibold text-white";
                  } else if (count >= 4) {
                    heatClass =
                      "bg-blue-500/35 font-semibold text-blue-900 dark:bg-blue-500/45 dark:text-blue-100";
                  } else if (count === 3) {
                    heatClass =
                      "bg-blue-500/25 font-medium text-blue-900 dark:bg-blue-500/35 dark:text-blue-100";
                  } else if (count === 2) {
                    heatClass =
                      "bg-blue-500/15 font-medium text-blue-800 dark:bg-blue-500/25 dark:text-blue-200";
                  } else if (count === 1) {
                    heatClass =
                      "bg-blue-500/8 text-blue-700 dark:bg-blue-500/15 dark:text-blue-300";
                  }

                  return (
                    <button
                      key={dayKey}
                      type="button"
                      onClick={() => onSelectDay(day)}
                      title={
                        count > 0
                          ? `${format(day, "d 'de' MMMM", { locale: es })}: ${count} ${count === 1 ? "evento" : "eventos"}`
                          : format(day, "d 'de' MMMM", { locale: es })
                      }
                      className="flex h-6 items-center justify-center"
                    >
                      <span
                        className={`flex h-5 w-5 items-center justify-center rounded-full text-[11px] tabular-nums transition-colors ${heatClass}`}
                      >
                        {format(day, "d")}
                      </span>
                    </button>
                  );
                })}
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}
