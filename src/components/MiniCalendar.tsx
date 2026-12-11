import { useEffect, useState } from "react";
import {
  addDays,
  addMonths,
  format,
  isSameDay,
  isSameMonth,
  isToday,
  startOfMonth,
  startOfWeek,
  subMonths,
} from "date-fns";
import { es } from "date-fns/locale/es";
import { ChevronLeft, ChevronRight } from "lucide-react";
import {
  capitalizeFirst,
  getWeekdayHeaders,
  normalizeWeekStartsOn,
} from "@/utils/dateUtils";

interface MiniCalendarProps {
  selectedDate: Date;
  weekStartsOn: number;
  eventDayKeys: Set<string>;
  onSelectDate: (date: Date) => void;
}

export function MiniCalendar({
  selectedDate,
  weekStartsOn,
  eventDayKeys,
  onSelectDate,
}: MiniCalendarProps) {
  const [displayMonth, setDisplayMonth] = useState<Date>(() =>
    startOfMonth(selectedDate),
  );

  useEffect(() => {
    setDisplayMonth(startOfMonth(selectedDate));
  }, [selectedDate]);

  const ws = normalizeWeekStartsOn(weekStartsOn);
  const monthStart = startOfMonth(displayMonth);
  const gridStart = startOfWeek(monthStart, { weekStartsOn: ws });
  const days = Array.from({ length: 42 }, (_, idx) => addDays(gridStart, idx));
  const weekdays = getWeekdayHeaders(ws, "narrow");

  return (
    <div className="select-none px-3 pb-3 pt-2.5">
      <div className="mb-2 flex items-center justify-between px-1">
        <span className="text-[13px] font-semibold tracking-tight text-neutral-800 dark:text-neutral-100">
          {capitalizeFirst(format(displayMonth, "MMMM yyyy", { locale: es }))}
        </span>
        <div className="flex items-center gap-0.5">
          <button
            type="button"
            onClick={() => setDisplayMonth((m) => subMonths(m, 1))}
            title="Mes anterior"
            className="flex h-6 w-6 items-center justify-center rounded-md text-neutral-500 transition-colors hover:bg-black/[0.06] hover:text-neutral-800 dark:text-neutral-400 dark:hover:bg-white/[0.08] dark:hover:text-neutral-100"
          >
            <ChevronLeft className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            onClick={() => setDisplayMonth((m) => addMonths(m, 1))}
            title="Mes siguiente"
            className="flex h-6 w-6 items-center justify-center rounded-md text-neutral-500 transition-colors hover:bg-black/[0.06] hover:text-neutral-800 dark:text-neutral-400 dark:hover:bg-white/[0.08] dark:hover:text-neutral-100"
          >
            <ChevronRight className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>

      <div className="grid grid-cols-7 gap-y-0.5 text-center">
        {weekdays.map((wd, i) => (
          <div
            key={`${wd}-${i}`}
            className="py-1 text-[10px] font-semibold uppercase text-neutral-400 dark:text-neutral-500"
          >
            {wd}
          </div>
        ))}

        {days.map((day) => {
          const inMonth = isSameMonth(day, displayMonth);
          const today = isToday(day);
          const selected = isSameDay(day, selectedDate);
          const dayKey = format(day, "yyyy-MM-dd");
          const hasEvents = eventDayKeys.has(dayKey);

          return (
            <button
              key={dayKey}
              type="button"
              onClick={() => onSelectDate(day)}
              className="group relative flex h-7 flex-col items-center justify-center rounded-full text-[11px] tabular-nums transition-colors"
            >
              <span
                className={`flex h-5 w-5 items-center justify-center rounded-full font-medium transition-colors ${
                  today
                    ? "bg-[#FF3B30] font-semibold text-white"
                    : selected
                      ? "bg-blue-500/20 font-semibold text-blue-600 dark:bg-blue-500/30 dark:text-blue-300"
                      : inMonth
                        ? "text-neutral-700 group-hover:bg-black/[0.06] dark:text-neutral-200 dark:group-hover:bg-white/[0.08]"
                        : "text-neutral-400/70 group-hover:bg-black/[0.04] dark:text-neutral-600 dark:group-hover:bg-white/[0.05]"
                }`}
              >
                {format(day, "d")}
              </span>
              <span
                className={`mt-0.5 h-1 w-1 rounded-full ${
                  hasEvents
                    ? today
                      ? "bg-[#FF3B30]"
                      : "bg-neutral-400 dark:bg-neutral-500"
                    : "bg-transparent"
                }`}
              />
            </button>
          );
        })}
      </div>
    </div>
  );
}
