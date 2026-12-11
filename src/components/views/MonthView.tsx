import { useEffect, useMemo, useRef, useState, type MouseEvent } from "react";
import {
  addDays,
  format,
  isSameMonth,
  isToday,
  setHours,
  setMinutes,
  startOfDay,
  startOfMonth,
  startOfWeek,
} from "date-fns";
import { es } from "date-fns/locale/es";
import { X } from "lucide-react";
import { useTouchpadNavigation } from "@/hooks/useTouchpadNavigation";
import type { Calendar, CalendarEvent } from "@/types/contracts";
import type { PopoverAnchor } from "@/types/ui";
import { hexToRgba, resolveEventCalendars } from "@/utils/colorUtils";
import {
  capitalizeFirst,
  eventOverlapsDay,
  formatEventTimeRange,
  formatTime,
  getEventKey,
  getWeekdayHeaders,
  normalizeWeekStartsOn,
  parseUtcToLocal,
} from "@/utils/dateUtils";

interface MonthViewProps {
  date: Date;
  events: CalendarEvent[];
  calendars: Calendar[];
  selectedEventKey: string | null;
  weekStartsOn: number;
  use24hTime: boolean;
  isDark: boolean;
  isInteractionBlocked?: boolean;
  onPrevPeriod?: () => void;
  onNextPeriod?: () => void;
  onSelectEvent: (event: CalendarEvent, anchor: PopoverAnchor) => void;
  onFocusEvent: (event: CalendarEvent) => void;
  onEventContextMenu: (
    event: CalendarEvent,
    clientX: number,
    clientY: number,
  ) => void;
  onCreateAtSlot: (startLocal: Date, anchor: PopoverAnchor) => void;
}

const MAX_VISIBLE_EVENTS = 3;

export function MonthView({
  date,
  events,
  calendars,
  selectedEventKey,
  weekStartsOn,
  use24hTime,
  isDark,
  isInteractionBlocked = false,
  onPrevPeriod,
  onNextPeriod,
  onSelectEvent,
  onFocusEvent,
  onEventContextMenu,
  onCreateAtSlot,
}: MonthViewProps) {
  const [overflowDay, setOverflowDay] = useState<{
    day: Date;
    anchor: PopoverAnchor;
  } | null>(null);
  const containerRef = useRef<HTMLDivElement>(null);
  const overflowRef = useRef<HTMLDivElement>(null);

  useTouchpadNavigation({
    containerRef,
    enabled: !isInteractionBlocked && !overflowDay,
    mode: "both",
    onPrev: () => onPrevPeriod?.(),
    onNext: () => onNextPeriod?.(),
  });

  const calendarMap = useMemo(
    () => new Map(calendars.map((c) => [c.id, c])),
    [calendars],
  );

  useEffect(() => {
    const handleOutside = (e: globalThis.MouseEvent) => {
      if (
        overflowDay &&
        overflowRef.current &&
        !overflowRef.current.contains(e.target as Node)
      ) {
        setOverflowDay(null);
      }
    };
    document.addEventListener("mousedown", handleOutside);
    return () => document.removeEventListener("mousedown", handleOutside);
  }, [overflowDay]);

  const ws = normalizeWeekStartsOn(weekStartsOn);
  const weekdays = useMemo(() => getWeekdayHeaders(ws, "short"), [ws]);

  const days = useMemo(() => {
    const monthStart = startOfMonth(date);
    const gridStart = startOfWeek(monthStart, { weekStartsOn: ws });
    return Array.from({ length: 42 }, (_, i) => addDays(gridStart, i));
  }, [date, ws]);

  const eventsByDay = useMemo(() => {
    return days.map((day) => {
      const list = events.filter((ev) => eventOverlapsDay(ev, day));
      list.sort((a, b) => {
        if (a.isAllDay !== b.isAllDay) return a.isAllDay ? -1 : 1;
        return a.startUtc.localeCompare(b.startUtc);
      });
      return list;
    });
  }, [days, events]);

  const overflowEvents = useMemo(() => {
    if (!overflowDay) return [];
    const list = events.filter((ev) => eventOverlapsDay(ev, overflowDay.day));
    list.sort((a, b) => {
      if (a.isAllDay !== b.isAllDay) return a.isAllDay ? -1 : 1;
      return a.startUtc.localeCompare(b.startUtc);
    });
    return list;
  }, [overflowDay, events]);

  const handleCellClick = (day: Date, e: MouseEvent<HTMLDivElement>) => {
    const rect = e.currentTarget.getBoundingClientRect();
    const slotStart = setMinutes(setHours(startOfDay(day), 9), 0);
    onCreateAtSlot(slotStart, {
      x: e.clientX,
      y: e.clientY,
      rect: {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
        width: rect.width,
        height: rect.height,
      },
    });
  };

  return (
    <div
      ref={containerRef}
      className="relative flex h-full flex-col overflow-hidden bg-white/80 dark:bg-neutral-950/80"
    >
      {/* Weekday Header */}
      <div className="grid shrink-0 grid-cols-7 border-b border-black/[0.08] bg-white/75 backdrop-blur-xl dark:border-white/[0.08] dark:bg-neutral-900/75">
        {weekdays.map((wd, idx) => (
          <div
            key={`${wd}-${idx}`}
            className="py-2 pr-2.5 text-right text-[11px] font-semibold uppercase tracking-wide text-neutral-500 dark:text-neutral-400"
          >
            {wd}
          </div>
        ))}
      </div>

      {/* 6-Row Month Grid */}
      <div className="grid flex-1 grid-cols-7 grid-rows-6">
        {days.map((day, idx) => {
          const inMonth = isSameMonth(day, date);
          const today = isToday(day);
          const isWeekend = day.getDay() === 0 || day.getDay() === 6;
          const dayEvents = eventsByDay[idx];
          const visible = dayEvents.slice(0, MAX_VISIBLE_EVENTS);
          const hiddenCount = dayEvents.length - visible.length;

          return (
            <div
              key={format(day, "yyyy-MM-dd")}
              onClick={(e) => handleCellClick(day, e)}
              className={`flex min-h-0 cursor-pointer flex-col border-b border-r border-black/[0.06] p-1 transition-colors hover:bg-black/[0.015] dark:border-white/[0.06] dark:hover:bg-white/[0.02] ${
                isWeekend ? "bg-black/[0.015] dark:bg-white/[0.015]" : ""
              }`}
            >
              {/* Day Number */}
              <div className="mb-1 flex items-center justify-end px-1">
                <span
                  className={`flex h-6 min-w-[24px] items-center justify-center rounded-full px-1 text-xs font-medium tabular-nums ${
                    today
                      ? "bg-[#FF3B30] font-semibold text-white"
                      : inMonth
                        ? "text-neutral-800 dark:text-neutral-100"
                        : "text-neutral-400 dark:text-neutral-600"
                  }`}
                >
                  {day.getDate() === 1
                    ? `${format(day, "d")} ${format(day, "MMM", { locale: es })}`
                    : format(day, "d")}
                </span>
              </div>

              {/* Event Rows */}
              <div className="flex min-h-0 flex-1 flex-col gap-0.5 overflow-hidden">
                {visible.map((ev) => {
                  const evKey = getEventKey(ev);
                  const isSelected = evKey === selectedEventKey;
                  const { primaryColor: color, linkedCalendars, tooltip } =
                    resolveEventCalendars(ev, calendarMap);

                  if (ev.isAllDay) {
                    return (
                      <button
                        key={evKey}
                        type="button"
                        title={linkedCalendars.length > 1 ? tooltip : undefined}
                        onClick={(e) => {
                          e.stopPropagation();
                          onFocusEvent(ev);
                          const rect = e.currentTarget.getBoundingClientRect();
                          onSelectEvent(ev, {
                            x: e.clientX,
                            y: e.clientY,
                            rect: {
                              left: rect.left,
                              top: rect.top,
                              right: rect.right,
                              bottom: rect.bottom,
                              width: rect.width,
                              height: rect.height,
                            },
                          });
                        }}
                        onContextMenu={(e) => {
                          e.preventDefault();
                          e.stopPropagation();
                          onFocusEvent(ev);
                          onEventContextMenu(ev, e.clientX, e.clientY);
                        }}
                        className={`flex w-full items-center justify-between gap-1 rounded-[4px] px-1.5 py-0.5 text-left text-[11px] font-medium leading-tight transition-opacity hover:opacity-85 ${
                          isSelected
                            ? "ring-2 ring-blue-500/80 dark:ring-blue-400/80"
                            : ""
                        }`}
                        style={{
                          backgroundColor: hexToRgba(
                            color,
                            isDark ? 0.32 : 0.18,
                          ),
                          color: isDark ? "#F5F5F5" : "#171717",
                        }}
                      >
                        <span className="truncate">{ev.title}</span>
                        {linkedCalendars.length > 1 && (
                          <span className="flex shrink-0 items-center gap-0.5">
                            {linkedCalendars.map((c) => (
                              <span
                                key={c.id}
                                className="h-1.5 w-1.5 rounded-full ring-1 ring-white/70 dark:ring-black/50"
                                style={{ backgroundColor: c.color }}
                              />
                            ))}
                          </span>
                        )}
                      </button>
                    );
                  }

                  const localStart = parseUtcToLocal(ev.startUtc);
                  return (
                    <button
                      key={evKey}
                      type="button"
                      title={linkedCalendars.length > 1 ? tooltip : undefined}
                      onClick={(e) => {
                        e.stopPropagation();
                        onFocusEvent(ev);
                        const rect = e.currentTarget.getBoundingClientRect();
                        onSelectEvent(ev, {
                          x: e.clientX,
                          y: e.clientY,
                          rect: {
                            left: rect.left,
                            top: rect.top,
                            right: rect.right,
                            bottom: rect.bottom,
                            width: rect.width,
                            height: rect.height,
                          },
                        });
                      }}
                      onContextMenu={(e) => {
                        e.preventDefault();
                        e.stopPropagation();
                        onFocusEvent(ev);
                        onEventContextMenu(ev, e.clientX, e.clientY);
                      }}
                      className={`flex w-full items-center gap-1 rounded-[4px] px-1 py-0.5 text-left text-[11px] leading-tight transition-colors hover:bg-black/[0.05] dark:hover:bg-white/[0.08] ${
                        isSelected
                          ? "ring-2 ring-blue-500/80 dark:ring-blue-400/80"
                          : ""
                      }`}
                    >
                      {linkedCalendars.length > 1 ? (
                        <span className="flex shrink-0 items-center -space-x-0.5">
                          {linkedCalendars.map((c) => (
                            <span
                              key={c.id}
                              className="h-2 w-2 rounded-full ring-1 ring-white dark:ring-neutral-900"
                              style={{ backgroundColor: c.color }}
                            />
                          ))}
                        </span>
                      ) : (
                        <span
                          className="h-2 w-2 shrink-0 rounded-full"
                          style={{ backgroundColor: color }}
                        />
                      )}
                      <span className="truncate font-medium text-neutral-800 dark:text-neutral-100">
                        {ev.title}
                      </span>
                      <span className="ml-auto shrink-0 text-[10px] text-neutral-400 tabular-nums dark:text-neutral-500">
                        {formatTime(localStart, use24hTime)}
                      </span>
                    </button>
                  );
                })}

                {hiddenCount > 0 && (
                  <button
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation();
                      setOverflowDay({
                        day,
                        anchor: { x: e.clientX, y: e.clientY },
                      });
                    }}
                    className="px-1.5 text-left text-[10px] font-semibold text-neutral-500 hover:text-neutral-800 dark:text-neutral-400 dark:hover:text-neutral-200"
                  >
                    +{hiddenCount} más
                  </button>
                )}
              </div>
            </div>
          );
        })}
      </div>

      {/* "+N más" Floating Overflow Popover */}
      {overflowDay && (
        <div
          ref={overflowRef}
          data-touchpad-ignore="true"
          style={{
            left: `${Math.min(window.innerWidth - 280, Math.max(12, overflowDay.anchor.x - 130))}px`,
            top: `${Math.min(window.innerHeight - 300, Math.max(56, overflowDay.anchor.y - 20))}px`,
          }}
          className="animate-popover-in fixed z-40 w-64 overflow-hidden rounded-xl border border-black/[0.08] bg-white/95 shadow-2xl backdrop-blur-2xl dark:border-white/[0.10] dark:bg-neutral-900/95"
        >
          <div className="flex items-center justify-between border-b border-black/[0.06] px-3 py-2 dark:border-white/[0.06]">
            <span className="text-xs font-semibold text-neutral-800 dark:text-neutral-100">
              {capitalizeFirst(
                format(overflowDay.day, "EEEE d 'de' MMMM", { locale: es }),
              )}
            </span>
            <button
              type="button"
              onClick={() => setOverflowDay(null)}
              className="rounded p-0.5 text-neutral-400 hover:bg-black/[0.06] hover:text-neutral-700 dark:hover:bg-white/[0.08] dark:hover:text-neutral-200"
            >
              <X className="h-3.5 w-3.5" />
            </button>
          </div>
          <div className="max-h-64 space-y-1 overflow-y-auto p-2">
            {overflowEvents.map((ev) => {
              const { primaryColor: color, linkedCalendars, tooltip } =
                resolveEventCalendars(ev, calendarMap);
              return (
                <button
                  key={getEventKey(ev)}
                  type="button"
                  title={linkedCalendars.length > 1 ? tooltip : undefined}
                  onClick={(e) => {
                    const rect = e.currentTarget.getBoundingClientRect();
                    onFocusEvent(ev);
                    setOverflowDay(null);
                    onSelectEvent(ev, {
                      x: e.clientX,
                      y: e.clientY,
                      rect: {
                        left: rect.left,
                        top: rect.top,
                        right: rect.right,
                        bottom: rect.bottom,
                        width: rect.width,
                        height: rect.height,
                      },
                    });
                  }}
                  onContextMenu={(e) => {
                    e.preventDefault();
                    e.stopPropagation();
                    onFocusEvent(ev);
                    setOverflowDay(null);
                    onEventContextMenu(ev, e.clientX, e.clientY);
                  }}
                  className="flex w-full items-start gap-2 rounded-lg px-2 py-1.5 text-left transition-colors hover:bg-black/[0.05] dark:hover:bg-white/[0.08]"
                >
                  {linkedCalendars.length > 1 ? (
                    <span className="mt-1 flex shrink-0 items-center -space-x-0.5">
                      {linkedCalendars.map((c) => (
                        <span
                          key={c.id}
                          className="h-2 w-2 rounded-full ring-1 ring-white dark:ring-neutral-900"
                          style={{ backgroundColor: c.color }}
                        />
                      ))}
                    </span>
                  ) : (
                    <span
                      className="mt-1 h-2 w-2 shrink-0 rounded-full"
                      style={{ backgroundColor: color }}
                    />
                  )}
                  <div className="min-w-0 flex-1">
                    <div className="truncate text-xs font-medium text-neutral-900 dark:text-neutral-100">
                      {ev.title}
                    </div>
                    <div className="text-[10px] text-neutral-500 dark:text-neutral-400">
                      {formatEventTimeRange(ev, use24hTime)}
                    </div>
                  </div>
                </button>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
}
