import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent,
} from "react";
import {
  addDays,
  addMinutes,
  endOfDay,
  format,
  isSameDay,
  isToday,
  startOfDay,
  startOfWeek,
} from "date-fns";
import { es } from "date-fns/locale/es";
import { Repeat, Video } from "lucide-react";
import { useTouchpadNavigation } from "@/hooks/useTouchpadNavigation";
import type { Account, Calendar, CalendarEvent } from "@/types/contracts";
import type { AnchorRect, EventDraft, PopoverAnchor } from "@/types/ui";
import { hexToRgba, resolveEventCalendars } from "@/utils/colorUtils";
import {
  capitalizeFirst,
  eventOverlapsDay,
  formatHourLabel,
  formatTime,
  getEventKey,
  normalizeWeekStartsOn,
  parseUtcToLocal,
} from "@/utils/dateUtils";
import { computeDayEventLayout } from "@/utils/eventLayout";
import { getEventGridEditPermission } from "@/utils/eventPermissions";
import {
  clampMoveStartMinute,
  clampResizeEndMinute,
  computeSlotContextRange,
} from "@/utils/gridManipulation";

interface WeekViewProps {
  date: Date;
  events: CalendarEvent[];
  calendars: Calendar[];
  accounts: Account[];
  defaultCalendarId: string;
  draftEvent: EventDraft | null;
  selectedEventKey: string | null;
  isPopoverOpen: boolean;
  weekStartsOn: number;
  use24hTime: boolean;
  isDark: boolean;
  isInteractionBlocked?: boolean;
  onPrevPeriod?: () => void;
  onNextPeriod?: () => void;
  onSelectEvent: (event: CalendarEvent, anchor: PopoverAnchor) => void;
  onFocusEvent: (event: CalendarEvent) => void;
  onCreateRange: (
    startLocal: Date,
    endLocal: Date,
    anchor: PopoverAnchor,
  ) => void;
  onMoveEvent: (
    event: CalendarEvent,
    newStartLocal: Date,
    newEndLocal: Date,
  ) => void;
  onResizeEvent: (
    event: CalendarEvent,
    startLocal: Date,
    newEndLocal: Date,
  ) => void;
  onEventContextMenu: (
    event: CalendarEvent,
    clientX: number,
    clientY: number,
  ) => void;
  onSlotContextMenu: (
    startLocal: Date,
    endLocal: Date,
    clientX: number,
    clientY: number,
  ) => void;
  onDraftAnchorUpdate?: (anchor: PopoverAnchor) => void;
}

interface WeekDragState {
  day: Date;
  dayKey: string;
  anchorMinute: number;
  currentMinute: number;
  startClientY: number;
  hasDragged: boolean;
}

type WeekEventManipState =
  | {
      kind: "move";
      event: CalendarEvent;
      eventKey: string;
      color: string;
      origStartLocal: Date;
      origEndLocal: Date;
      durationMs: number;
      durationMin: number;
      pointerOffsetMin: number;
      startClientX: number;
      startClientY: number;
      targetDay: Date;
      targetDayKey: string;
      currentStartMin: number;
      hasDragged: boolean;
    }
  | {
      kind: "resize";
      event: CalendarEvent;
      eventKey: string;
      color: string;
      day: Date;
      dayKey: string;
      origStartLocal: Date;
      origEndLocal: Date;
      startMin: number;
      startClientY: number;
      currentEndMin: number;
      hasDragged: boolean;
    };

const HOUR_HEIGHT = 56;
const HOURS = Array.from({ length: 24 }, (_, i) => i);

function toAnchorRect(domRect: DOMRect): AnchorRect {
  return {
    left: domRect.left,
    top: domRect.top,
    right: domRect.right,
    bottom: domRect.bottom,
    width: domRect.width,
    height: domRect.height,
  };
}

export function WeekView({
  date,
  events,
  calendars,
  accounts,
  defaultCalendarId,
  draftEvent,
  selectedEventKey,
  isPopoverOpen,
  weekStartsOn,
  use24hTime,
  isDark,
  isInteractionBlocked = false,
  onPrevPeriod,
  onNextPeriod,
  onSelectEvent,
  onFocusEvent,
  onCreateRange,
  onMoveEvent,
  onResizeEvent,
  onEventContextMenu,
  onSlotContextMenu,
  onDraftAnchorUpdate,
}: WeekViewProps) {
  const containerRef = useRef<HTMLDivElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const columnRefs = useRef<Record<string, HTMLDivElement | null>>({});
  const draftBlockRef = useRef<HTMLDivElement>(null);
  const dragRef = useRef<WeekDragState | null>(null);
  const eventManipRef = useRef<WeekEventManipState | null>(null);
  const suppressClickRef = useRef(false);
  const prevDraftBoundsKeyRef = useRef<string | null>(null);

  const [now, setNow] = useState<Date>(() => new Date());
  const [dragState, setDragState] = useState<WeekDragState | null>(null);
  const [eventManip, setEventManip] = useState<WeekEventManipState | null>(null);

  const calendarMap = useMemo(
    () => new Map(calendars.map((c) => [c.id, c])),
    [calendars],
  );

  const ws = normalizeWeekStartsOn(weekStartsOn);
  const weekDays = useMemo(() => {
    const start = startOfWeek(date, { weekStartsOn: ws });
    return Array.from({ length: 7 }, (_, i) => addDays(start, i));
  }, [date, ws]);

  useEffect(() => {
    const timer = window.setInterval(() => setNow(new Date()), 30_000);
    return () => window.clearInterval(timer);
  }, []);

  useEffect(() => {
    if (!scrollRef.current) return;
    const targetHour = Math.max(0, new Date().getHours() - 2);
    scrollRef.current.scrollTop = targetHour * HOUR_HEIGHT;
  }, []);

  const isDraggingCreate = dragState !== null;

  useEffect(() => {
    if (!isDraggingCreate) return;

    const handleWindowMouseMove = (e: globalThis.MouseEvent) => {
      const curr = dragRef.current;
      if (!curr) return;
      const colEl = columnRefs.current[curr.dayKey];
      if (!colEl) return;

      const colRect = colEl.getBoundingClientRect();
      const offsetY = Math.max(
        0,
        Math.min(24 * HOUR_HEIGHT, e.clientY - colRect.top),
      );
      const rawMinutes = (offsetY / HOUR_HEIGHT) * 60;
      const hasDragged =
        curr.hasDragged || Math.abs(e.clientY - curr.startClientY) >= 5;

      const nextMinute =
        rawMinutes >= curr.anchorMinute
          ? Math.min(
              1440,
              Math.max(curr.anchorMinute + 15, Math.ceil(rawMinutes / 15) * 15),
            )
          : Math.max(0, Math.floor(rawMinutes / 15) * 15);

      const updated: WeekDragState = {
        ...curr,
        currentMinute: nextMinute,
        hasDragged,
      };
      dragRef.current = updated;
      setDragState(updated);
    };

    const handleWindowMouseUp = (e: globalThis.MouseEvent) => {
      const curr = dragRef.current;
      dragRef.current = null;
      setDragState(null);

      if (!curr) return;
      const colEl = columnRefs.current[curr.dayKey];
      if (!colEl) return;

      let startMin: number;
      let endMin: number;

      if (!curr.hasDragged) {
        startMin = curr.anchorMinute;
        endMin = Math.min(1440, startMin + 60);
      } else {
        startMin = Math.min(curr.anchorMinute, curr.currentMinute);
        endMin = Math.max(curr.anchorMinute, curr.currentMinute);
        if (endMin - startMin < 15) {
          endMin = Math.min(1440, startMin + 15);
        }
      }

      const dayStart = startOfDay(curr.day);
      const startLocal = addMinutes(dayStart, startMin);
      const endLocal = addMinutes(dayStart, endMin);

      const colRect = colEl.getBoundingClientRect();
      const scrollRect = scrollRef.current?.getBoundingClientRect();
      const rawTop = colRect.top + (startMin / 60) * HOUR_HEIGHT;
      const rawBottom = colRect.top + (endMin / 60) * HOUR_HEIGHT;
      const visTop = scrollRect
        ? Math.max(scrollRect.top, Math.min(scrollRect.bottom - 24, rawTop))
        : rawTop;
      const visBottom = scrollRect
        ? Math.max(visTop + 20, Math.min(scrollRect.bottom, rawBottom))
        : rawBottom;

      const left = colRect.left + 2;
      const right = colRect.right - 2;

      onCreateRange(startLocal, endLocal, {
        x: e.clientX,
        y: visTop,
        rect: {
          left,
          top: visTop,
          right,
          bottom: visBottom,
          width: Math.max(0, right - left),
          height: visBottom - visTop,
        },
      });
    };

    window.addEventListener("mousemove", handleWindowMouseMove);
    window.addEventListener("mouseup", handleWindowMouseUp);
    return () => {
      window.removeEventListener("mousemove", handleWindowMouseMove);
      window.removeEventListener("mouseup", handleWindowMouseUp);
    };
  }, [isDraggingCreate, onCreateRange]);

  const isManipulatingEvent = eventManip !== null;

  useEffect(() => {
    if (!isManipulatingEvent) return;

    const resolveDayColumnFromX = (clientX: number, fallbackDay: Date, fallbackKey: string) => {
      for (let i = 0; i < weekDays.length; i++) {
        const d = weekDays[i];
        const key = format(d, "yyyy-MM-dd");
        const el = columnRefs.current[key];
        if (!el) continue;
        const rect = el.getBoundingClientRect();
        if (i === 0 && clientX <= rect.right) {
          return { day: d, dayKey: key, rect };
        }
        if (i === weekDays.length - 1 && clientX >= rect.left) {
          return { day: d, dayKey: key, rect };
        }
        if (clientX >= rect.left && clientX <= rect.right) {
          return { day: d, dayKey: key, rect };
        }
      }
      const fallbackEl = columnRefs.current[fallbackKey];
      return fallbackEl
        ? {
            day: fallbackDay,
            dayKey: fallbackKey,
            rect: fallbackEl.getBoundingClientRect(),
          }
        : null;
    };

    const handleWindowMouseMove = (e: globalThis.MouseEvent) => {
      const curr = eventManipRef.current;
      if (!curr) return;

      if (curr.kind === "move") {
        const hasDragged =
          curr.hasDragged ||
          Math.hypot(e.clientX - curr.startClientX, e.clientY - curr.startClientY) >= 5;
        const resolved = resolveDayColumnFromX(
          e.clientX,
          curr.targetDay,
          curr.targetDayKey,
        );
        if (!resolved) return;

        const offsetY = Math.max(
          0,
          Math.min(24 * HOUR_HEIGHT, e.clientY - resolved.rect.top),
        );
        const pointerMin = (offsetY / HOUR_HEIGHT) * 60;
        const currentStartMin = hasDragged
          ? clampMoveStartMinute(pointerMin - curr.pointerOffsetMin, curr.durationMin)
          : curr.currentStartMin;

        const updated: WeekEventManipState = {
          ...curr,
          targetDay: hasDragged ? resolved.day : curr.targetDay,
          targetDayKey: hasDragged ? resolved.dayKey : curr.targetDayKey,
          currentStartMin,
          hasDragged,
        };
        eventManipRef.current = updated;
        setEventManip(updated);
        return;
      }

      const colEl = columnRefs.current[curr.dayKey];
      if (!colEl) return;
      const colRect = colEl.getBoundingClientRect();
      const offsetY = Math.max(
        0,
        Math.min(24 * HOUR_HEIGHT, e.clientY - colRect.top),
      );
      const pointerMin = (offsetY / HOUR_HEIGHT) * 60;
      const hasDragged =
        curr.hasDragged || Math.abs(e.clientY - curr.startClientY) >= 5;
      const currentEndMin = hasDragged
        ? clampResizeEndMinute(curr.startMin, pointerMin)
        : curr.currentEndMin;

      const updated: WeekEventManipState = {
        ...curr,
        currentEndMin,
        hasDragged,
      };
      eventManipRef.current = updated;
      setEventManip(updated);
    };

    const handleWindowMouseUp = () => {
      const curr = eventManipRef.current;
      eventManipRef.current = null;
      setEventManip(null);

      if (!curr || !curr.hasDragged) return;

      suppressClickRef.current = true;
      window.setTimeout(() => {
        suppressClickRef.current = false;
      }, 60);

      if (curr.kind === "move") {
        const dayStart = startOfDay(curr.targetDay);
        const newStartLocal = addMinutes(dayStart, curr.currentStartMin);
        const newEndLocal = new Date(newStartLocal.getTime() + curr.durationMs);
        if (newStartLocal.getTime() !== curr.origStartLocal.getTime()) {
          onMoveEvent(curr.event, newStartLocal, newEndLocal);
        }
        return;
      }

      const dayStart = startOfDay(curr.day);
      const newEndLocal = addMinutes(dayStart, curr.currentEndMin);
      if (newEndLocal.getTime() !== curr.origEndLocal.getTime()) {
        onResizeEvent(curr.event, curr.origStartLocal, newEndLocal);
      }
    };

    window.addEventListener("mousemove", handleWindowMouseMove);
    window.addEventListener("mouseup", handleWindowMouseUp);
    return () => {
      window.removeEventListener("mousemove", handleWindowMouseMove);
      window.removeEventListener("mouseup", handleWindowMouseUp);
    };
  }, [isManipulatingEvent, weekDays, onMoveEvent, onResizeEvent]);

  const draftStartMs = draftEvent?.startLocal.getTime() ?? null;
  const draftEndMs = draftEvent?.endLocal.getTime() ?? null;
  const draftIsAllDay = draftEvent?.isAllDay ?? null;

  useLayoutEffect(() => {
    if (draftStartMs === null || draftEndMs === null || draftIsAllDay === null) {
      prevDraftBoundsKeyRef.current = null;
      return;
    }
    const nextKey = `${draftStartMs}-${draftEndMs}-${draftIsAllDay}`;
    const prevKey = prevDraftBoundsKeyRef.current;
    prevDraftBoundsKeyRef.current = nextKey;

    if (prevKey === null || prevKey === nextKey) return;
    if (!draftBlockRef.current || !onDraftAnchorUpdate) return;

    const rect = draftBlockRef.current.getBoundingClientRect();
    if (rect.width > 0 && rect.height > 0) {
      onDraftAnchorUpdate({
        x: rect.right,
        y: rect.top,
        rect: toAnchorRect(rect),
      });
    }
  }, [draftStartMs, draftEndMs, draftIsAllDay, onDraftAnchorUpdate]);

  const allDayByDay = useMemo(() => {
    return weekDays.map((day) =>
      events.filter((ev) => ev.isAllDay && eventOverlapsDay(ev, day)),
    );
  }, [weekDays, events]);

  const draftAllDayByDay = useMemo(() => {
    return weekDays.map((day) => {
      if (!draftEvent || !draftEvent.isAllDay) return false;
      const dStart = startOfDay(day).getTime();
      const dEnd = endOfDay(day).getTime();
      return (
        startOfDay(draftEvent.startLocal).getTime() <= dEnd &&
        endOfDay(draftEvent.endLocal).getTime() >= dStart
      );
    });
  }, [weekDays, draftEvent]);

  const hasAnyAllDay =
    allDayByDay.some((list) => list.length > 0) ||
    draftAllDayByDay.some(Boolean);

  const timedLayoutsByDay = useMemo(() => {
    return weekDays.map((day) => {
      const dayEvents = events.filter((ev) => eventOverlapsDay(ev, day));
      return computeDayEventLayout(dayEvents, day);
    });
  }, [weekDays, events]);

  const nowMinutes = now.getHours() * 60 + now.getMinutes();
  const nowTopPx = (nowMinutes / 60) * HOUR_HEIGHT;

  const handleColumnMouseDown = (
    day: Date,
    dayKey: string,
    e: MouseEvent<HTMLDivElement>,
  ) => {
    if (e.button !== 0 || isPopoverOpen) return;
    const colEl = columnRefs.current[dayKey];
    if (!colEl) return;

    const colRect = colEl.getBoundingClientRect();
    const offsetY = Math.max(
      0,
      Math.min(24 * HOUR_HEIGHT - 1, e.clientY - colRect.top),
    );
    const rawMinutes = (offsetY / HOUR_HEIGHT) * 60;
    const anchorMinute = Math.min(
      23 * 60 + 45,
      Math.floor(rawMinutes / 15) * 15,
    );

    const nextDrag: WeekDragState = {
      day,
      dayKey,
      anchorMinute,
      currentMinute: Math.min(1440, anchorMinute + 15),
      startClientY: e.clientY,
      hasDragged: false,
    };
    dragRef.current = nextDrag;
    setDragState(nextDrag);
  };

  const defaultCalColor =
    calendarMap.get(defaultCalendarId)?.color ?? "#0A84FF";
  const draftCalColor =
    calendarMap.get(draftEvent?.calendarId ?? defaultCalendarId)?.color ??
    "#0A84FF";

  const isAnyDragging = isDraggingCreate || (eventManip?.hasDragged ?? false);

  useTouchpadNavigation({
    containerRef,
    enabled: !isInteractionBlocked && !isAnyDragging,
    mode: "horizontal",
    onPrev: () => onPrevPeriod?.(),
    onNext: () => onNextPeriod?.(),
  });

  return (
    <div
      ref={containerRef}
      className={`flex h-full flex-col overflow-hidden bg-white/80 dark:bg-neutral-950/80 ${
        isAnyDragging ? "select-none" : ""
      }`}
    >
      {/* Sticky Day Column Headers */}
      <div className="flex shrink-0 border-b border-black/[0.08] bg-white/75 backdrop-blur-xl dark:border-white/[0.08] dark:bg-neutral-900/75">
        <div className="w-16 shrink-0" />
        <div className="grid flex-1 grid-cols-7">
          {weekDays.map((day) => {
            const today = isToday(day);
            const weekday = capitalizeFirst(
              format(day, "EEE", { locale: es }).replace(/\.$/, ""),
            );
            return (
              <div
                key={format(day, "yyyy-MM-dd")}
                className="flex items-center justify-center gap-1.5 border-l border-black/[0.06] py-2 dark:border-white/[0.06]"
              >
                <span
                  className={`text-xs font-medium ${
                    today
                      ? "text-[#FF3B30]"
                      : "text-neutral-500 dark:text-neutral-400"
                  }`}
                >
                  {weekday}
                </span>
                <span
                  className={`flex h-6 w-6 items-center justify-center rounded-full text-xs font-semibold tabular-nums ${
                    today
                      ? "bg-[#FF3B30] text-white"
                      : "text-neutral-800 dark:text-neutral-100"
                  }`}
                >
                  {format(day, "d")}
                </span>
              </div>
            );
          })}
        </div>
      </div>

      {/* Sticky All-Day Strip */}
      {hasAnyAllDay && (
        <div className="flex shrink-0 border-b border-black/[0.08] bg-neutral-50/75 dark:border-white/[0.08] dark:bg-neutral-900/55">
          <div className="flex w-16 shrink-0 items-center justify-end pr-2 text-[10px] font-medium text-neutral-400 dark:text-neutral-500">
            todo el día
          </div>
          <div className="grid flex-1 grid-cols-7">
            {weekDays.map((day, idx) => (
              <div
                key={format(day, "yyyy-MM-dd")}
                className="flex flex-col gap-0.5 border-l border-black/[0.06] p-1 dark:border-white/[0.06]"
              >
                {allDayByDay[idx].map((ev) => {
                  const evKey = getEventKey(ev);
                  const isSelected = evKey === selectedEventKey;
                  const { primaryColor: color, linkedCalendars, tooltip } =
                    resolveEventCalendars(ev, calendarMap);
                  return (
                    <button
                      key={evKey}
                      type="button"
                      title={linkedCalendars.length > 1 ? tooltip : undefined}
                      onMouseDown={(e) => e.stopPropagation()}
                      onClick={(e) => {
                        onFocusEvent(ev);
                        const rect = e.currentTarget.getBoundingClientRect();
                        onSelectEvent(ev, {
                          x: e.clientX,
                          y: e.clientY,
                          rect: toAnchorRect(rect),
                        });
                      }}
                      onContextMenu={(e) => {
                        e.preventDefault();
                        e.stopPropagation();
                        onFocusEvent(ev);
                        onEventContextMenu(ev, e.clientX, e.clientY);
                      }}
                      className={`flex items-center justify-between gap-1 rounded border-l-[3px] px-1.5 py-0.5 text-left text-[11px] font-medium transition-opacity hover:opacity-90 ${
                        isSelected
                          ? "ring-2 ring-blue-500/80 dark:ring-blue-400/80"
                          : ""
                      }`}
                      style={{
                        borderLeftColor: color,
                        backgroundColor: hexToRgba(color, isDark ? 0.24 : 0.14),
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
                })}

                {draftAllDayByDay[idx] && draftEvent && (
                  <div
                    ref={
                      isSameDay(day, draftEvent.startLocal)
                        ? draftBlockRef
                        : undefined
                    }
                    data-chronos-draft-block="true"
                    onMouseDown={(e) => e.stopPropagation()}
                    className="truncate rounded border-l-[3px] px-1.5 py-0.5 text-left text-[11px] font-semibold shadow-sm"
                    style={{
                      borderLeftColor: draftCalColor,
                      backgroundColor: hexToRgba(
                        draftCalColor,
                        isDark ? 0.34 : 0.22,
                      ),
                      boxShadow: `0 0 0 1.5px ${hexToRgba(draftCalColor, 0.78)}`,
                      color: isDark ? "#FFFFFF" : "#111827",
                    }}
                  >
                    {draftEvent.title.trim() || "(Sin título)"}
                  </div>
                )}
              </div>
            ))}
          </div>
        </div>
      )}

      {/* Scrollable 24-Hour Week Grid */}
      <div ref={scrollRef} className="flex-1 overflow-y-auto">
        <div
          className="relative flex"
          style={{ height: `${HOURS.length * HOUR_HEIGHT}px` }}
        >
          {/* Left Time Gutter */}
          <div className="relative w-16 shrink-0 select-none">
            {HOURS.map((hour) => (
              <div
                key={hour}
                className="relative pr-2 text-right text-[10px] font-medium text-neutral-400 tabular-nums dark:text-neutral-500"
                style={{ height: `${HOUR_HEIGHT}px` }}
              >
                {hour > 0 && (
                  <span className="relative -top-2">
                    {formatHourLabel(hour, use24hTime)}
                  </span>
                )}
              </div>
            ))}
          </div>

          {/* 7 Columns */}
          <div className="grid flex-1 grid-cols-7">
            {weekDays.map((day, dayIdx) => {
              const dayKey = format(day, "yyyy-MM-dd");
              const today = isToday(day);
              const isWeekend = day.getDay() === 0 || day.getDay() === 6;
              const positioned = timedLayoutsByDay[dayIdx];
              const dayStart = startOfDay(day);
              const dayEnd = addMinutes(dayStart, 1440);

              let columnDraft: {
                startMin: number;
                endMin: number;
                startLocal: Date;
                endLocal: Date;
                title: string;
                color: string;
                isActiveDrag: boolean;
                isPrimaryDay: boolean;
              } | null = null;

              if (dragState && dragState.hasDragged && dragState.dayKey === dayKey) {
                const startMin = Math.min(
                  dragState.anchorMinute,
                  dragState.currentMinute,
                );
                const endMin = Math.max(
                  startMin + 15,
                  Math.max(dragState.anchorMinute, dragState.currentMinute),
                );
                columnDraft = {
                  startMin,
                  endMin,
                  startLocal: addMinutes(dayStart, startMin),
                  endLocal: addMinutes(dayStart, endMin),
                  title: "",
                  color: defaultCalColor,
                  isActiveDrag: true,
                  isPrimaryDay: true,
                };
              } else if (
                draftEvent &&
                !draftEvent.isAllDay &&
                draftEvent.startLocal.getTime() < dayEnd.getTime() &&
                draftEvent.endLocal.getTime() > dayStart.getTime()
              ) {
                const startMin = Math.max(
                  0,
                  (draftEvent.startLocal.getTime() - dayStart.getTime()) /
                    60_000,
                );
                const endMin = Math.min(
                  1440,
                  (draftEvent.endLocal.getTime() - dayStart.getTime()) / 60_000,
                );
                const visualEndMin = Math.min(
                  1440,
                  Math.max(startMin + 15, endMin),
                );
                columnDraft = {
                  startMin,
                  endMin: visualEndMin,
                  startLocal: draftEvent.startLocal,
                  endLocal: draftEvent.endLocal,
                  title: draftEvent.title,
                  color: draftCalColor,
                  isActiveDrag: false,
                  isPrimaryDay: isSameDay(day, draftEvent.startLocal),
                };
              }

              let columnManipGhost: {
                startMin: number;
                endMin: number;
                startLocal: Date;
                endLocal: Date;
                title: string;
                color: string;
              } | null = null;

              if (eventManip && eventManip.hasDragged) {
                if (
                  eventManip.kind === "move" &&
                  eventManip.targetDayKey === dayKey
                ) {
                  const startMin = eventManip.currentStartMin;
                  const endMin = Math.min(
                    1440,
                    startMin + Math.max(15, eventManip.durationMin),
                  );
                  const startLocal = addMinutes(dayStart, startMin);
                  const endLocal = new Date(
                    startLocal.getTime() + eventManip.durationMs,
                  );
                  columnManipGhost = {
                    startMin,
                    endMin,
                    startLocal,
                    endLocal,
                    title: eventManip.event.title,
                    color: eventManip.color,
                  };
                } else if (
                  eventManip.kind === "resize" &&
                  eventManip.dayKey === dayKey
                ) {
                  columnManipGhost = {
                    startMin: eventManip.startMin,
                    endMin: eventManip.currentEndMin,
                    startLocal: eventManip.origStartLocal,
                    endLocal: addMinutes(dayStart, eventManip.currentEndMin),
                    title: eventManip.event.title,
                    color: eventManip.color,
                  };
                }
              }

              return (
                <div
                  key={dayKey}
                  ref={(el) => {
                    columnRefs.current[dayKey] = el;
                  }}
                  onMouseDown={(e) => handleColumnMouseDown(day, dayKey, e)}
                  onContextMenu={(e) => {
                    e.preventDefault();
                    const colEl = columnRefs.current[dayKey];
                    if (!colEl) return;
                    const colRect = colEl.getBoundingClientRect();
                    const { startLocal, endLocal } = computeSlotContextRange(
                      day,
                      e.clientY - colRect.top,
                      HOUR_HEIGHT,
                    );
                    onSlotContextMenu(startLocal, endLocal, e.clientX, e.clientY);
                  }}
                  className={`relative border-l border-black/[0.06] dark:border-white/[0.06] ${
                    eventManip?.hasDragged && eventManip.kind === "move"
                      ? "cursor-grabbing"
                      : isAnyDragging
                        ? "cursor-ns-resize"
                        : "cursor-pointer"
                  } ${
                    isWeekend ? "bg-black/[0.015] dark:bg-white/[0.015]" : ""
                  }`}
                >
                  {HOURS.map((hour) => (
                    <div
                      key={hour}
                      className="border-b border-black/[0.05] dark:border-white/[0.05]"
                      style={{ height: `${HOUR_HEIGHT}px` }}
                    >
                      <div className="h-1/2 border-b border-dashed border-black/[0.025] dark:border-white/[0.025]" />
                    </div>
                  ))}

                  {/* Current Time Red Line */}
                  {today && (
                    <div
                      className="pointer-events-none absolute left-0 right-0 z-20 flex items-center"
                      style={{ top: `${nowTopPx}px` }}
                    >
                      <span className="-ml-1.5 h-2.5 w-2.5 rounded-full bg-[#FF3B30] shadow-sm" />
                      <div className="h-[1.5px] flex-1 bg-[#FF3B30]" />
                    </div>
                  )}

                  {/* Timed Events */}
                  {positioned.map((pos) => {
                    const ev = pos.event;
                    const evKey = getEventKey(ev);
                    const { primaryColor: color, linkedCalendars, tooltip } =
                      resolveEventCalendars(ev, calendarMap);
                    const startLocal = parseUtcToLocal(ev.startUtc);
                    const endLocal = parseUtcToLocal(ev.endUtc);
                    const durationMin = pos.endMinutes - pos.startMinutes;
                    const perm = getEventGridEditPermission(
                      ev,
                      calendarMap,
                      accounts,
                    );
                    const isSelected = evKey === selectedEventKey;
                    const isBeingManipulated =
                      Boolean(eventManip?.hasDragged) &&
                      eventManip?.eventKey === evKey;

                    return (
                      <div
                        key={evKey}
                        role="button"
                        tabIndex={0}
                        title={linkedCalendars.length > 1 ? tooltip : undefined}
                        onMouseDown={(e) => {
                          e.stopPropagation();
                          if (e.button !== 0 || isPopoverOpen) return;
                          onFocusEvent(ev);
                          if (!perm.canDrag) return;
                          const colEl = columnRefs.current[dayKey];
                          if (!colEl) return;
                          const colRect = colEl.getBoundingClientRect();
                          const pointerMin =
                            ((e.clientY - colRect.top) / HOUR_HEIGHT) * 60;
                          const durationMs = Math.max(
                            15 * 60_000,
                            endLocal.getTime() - startLocal.getTime(),
                          );
                          const totalDurMin = Math.max(
                            15,
                            Math.round(durationMs / 60_000),
                          );
                          const nextManip: WeekEventManipState = {
                            kind: "move",
                            event: ev,
                            eventKey: evKey,
                            color,
                            origStartLocal: startLocal,
                            origEndLocal: endLocal,
                            durationMs,
                            durationMin: totalDurMin,
                            pointerOffsetMin: Math.max(
                              0,
                              pointerMin - pos.startMinutes,
                            ),
                            startClientX: e.clientX,
                            startClientY: e.clientY,
                            targetDay: day,
                            targetDayKey: dayKey,
                            currentStartMin: Math.round(pos.startMinutes / 15) * 15,
                            hasDragged: false,
                          };
                          eventManipRef.current = nextManip;
                          setEventManip(nextManip);
                        }}
                        onClick={(e) => {
                          e.stopPropagation();
                          if (suppressClickRef.current) {
                            suppressClickRef.current = false;
                            return;
                          }
                          onFocusEvent(ev);
                          const rect = e.currentTarget.getBoundingClientRect();
                          onSelectEvent(ev, {
                            x: e.clientX,
                            y: e.clientY,
                            rect: toAnchorRect(rect),
                          });
                        }}
                        onKeyDown={(e) => {
                          if (e.key === "Enter" || e.key === " ") {
                            e.preventDefault();
                            onFocusEvent(ev);
                            const rect = e.currentTarget.getBoundingClientRect();
                            onSelectEvent(ev, {
                              x: rect.right,
                              y: rect.top,
                              rect: toAnchorRect(rect),
                            });
                          }
                        }}
                        onContextMenu={(e) => {
                          e.preventDefault();
                          e.stopPropagation();
                          onFocusEvent(ev);
                          onEventContextMenu(ev, e.clientX, e.clientY);
                        }}
                        style={{
                          top: `${pos.topPct}%`,
                          height: `calc(${pos.heightPct}% - 2px)`,
                          left: `calc(${pos.leftPct}% + 2px)`,
                          width: `calc(${pos.widthPct}% - 4px)`,
                          borderLeftColor: color,
                          backgroundColor: hexToRgba(
                            color,
                            isDark ? 0.25 : 0.14,
                          ),
                        }}
                        className={`group absolute z-10 flex flex-col overflow-hidden rounded-[5px] border-l-[3px] px-1.5 py-0.5 text-left shadow-sm transition-all hover:brightness-95 dark:hover:brightness-110 ${
                          perm.canDrag
                            ? "cursor-grab active:cursor-grabbing"
                            : "cursor-pointer"
                        } ${
                          isSelected
                            ? "ring-2 ring-blue-500/80 dark:ring-blue-400/80"
                            : ""
                        } ${isBeingManipulated ? "opacity-35" : ""}`}
                      >
                        <div className="flex items-center justify-between gap-0.5">
                          <span className="truncate text-[11px] font-semibold leading-tight text-neutral-900 dark:text-neutral-100">
                            {ev.title}
                          </span>
                          {(linkedCalendars.length > 1 ||
                            ev.meetingUrl ||
                            ev.rrule) && (
                            <span className="flex shrink-0 items-center gap-0.5 text-neutral-500 dark:text-neutral-300">
                              {linkedCalendars.length > 1 &&
                                linkedCalendars.map((c) => (
                                  <span
                                    key={c.id}
                                    className="h-1.5 w-1.5 rounded-full ring-1 ring-white/70 dark:ring-black/50"
                                    style={{ backgroundColor: c.color }}
                                  />
                                ))}
                              {ev.meetingUrl && <Video className="h-2.5 w-2.5" />}
                              {ev.rrule && <Repeat className="h-2.5 w-2.5" />}
                            </span>
                          )}
                        </div>
                        {durationMin >= 36 && (
                          <span className="text-[10px] leading-tight text-neutral-600 tabular-nums dark:text-neutral-300">
                            {formatTime(startLocal, use24hTime)}
                          </span>
                        )}

                        {perm.canDrag && (
                          <div
                            onMouseDown={(e) => {
                              e.stopPropagation();
                              if (e.button !== 0 || isPopoverOpen) return;
                              onFocusEvent(ev);
                              const startMin =
                                Math.round(pos.startMinutes / 15) * 15;
                              const nextManip: WeekEventManipState = {
                                kind: "resize",
                                event: ev,
                                eventKey: evKey,
                                color,
                                day,
                                dayKey,
                                origStartLocal: startLocal,
                                origEndLocal: endLocal,
                                startMin,
                                startClientY: e.clientY,
                                currentEndMin: Math.min(
                                  1440,
                                  Math.max(
                                    startMin + 15,
                                    Math.round(pos.endMinutes / 15) * 15,
                                  ),
                                ),
                                hasDragged: false,
                              };
                              eventManipRef.current = nextManip;
                              setEventManip(nextManip);
                            }}
                            className="absolute inset-x-0 bottom-0 h-[7px] cursor-ns-resize opacity-0 transition-opacity group-hover:opacity-100"
                          >
                            <div className="mx-auto mt-[2px] h-[3px] w-6 rounded-full bg-current opacity-35" />
                          </div>
                        )}
                      </div>
                    );
                  })}

                  {/* Live Move / Resize Ghost Block */}
                  {columnManipGhost && (
                    <div
                      style={{
                        top: `${(columnManipGhost.startMin / 1440) * 100}%`,
                        height: `calc(${((columnManipGhost.endMin - columnManipGhost.startMin) / 1440) * 100}% - 2px)`,
                        left: "2px",
                        width: "calc(100% - 4px)",
                        borderLeftColor: columnManipGhost.color,
                        backgroundColor: hexToRgba(
                          columnManipGhost.color,
                          isDark ? 0.36 : 0.24,
                        ),
                        boxShadow: `0 6px 18px ${hexToRgba(columnManipGhost.color, 0.28)}, inset 0 0 0 1.5px ${hexToRgba(columnManipGhost.color, 0.85)}`,
                      }}
                      className="pointer-events-none absolute z-30 flex flex-col overflow-hidden rounded-[5px] border-l-[3px] px-1.5 py-0.5 text-left backdrop-blur-md"
                    >
                      <span className="truncate text-[11px] font-semibold leading-tight text-neutral-900 dark:text-white">
                        {columnManipGhost.title || "(Sin título)"}
                      </span>
                      {columnManipGhost.endMin - columnManipGhost.startMin >= 25 && (
                        <span className="truncate text-[10px] font-medium leading-tight text-neutral-700 tabular-nums dark:text-neutral-200">
                          {formatTime(columnManipGhost.startLocal, use24hTime)} –{" "}
                          {formatTime(columnManipGhost.endLocal, use24hTime)}
                        </span>
                      )}
                    </div>
                  )}

                  {/* Live Draft Block */}
                  {columnDraft && (
                    <div
                      ref={
                        !columnDraft.isActiveDrag && columnDraft.isPrimaryDay
                          ? draftBlockRef
                          : undefined
                      }
                      data-chronos-draft-block="true"
                      onMouseDown={(e) => e.stopPropagation()}
                      style={{
                        top: `${(columnDraft.startMin / 1440) * 100}%`,
                        height: `calc(${((columnDraft.endMin - columnDraft.startMin) / 1440) * 100}% - 2px)`,
                        left: "2px",
                        width: "calc(100% - 4px)",
                        borderLeftColor: columnDraft.color,
                        backgroundColor: hexToRgba(
                          columnDraft.color,
                          isDark ? 0.36 : 0.22,
                        ),
                        boxShadow: `0 4px 14px ${hexToRgba(columnDraft.color, 0.24)}, inset 0 0 0 1.5px ${hexToRgba(columnDraft.color, 0.8)}`,
                      }}
                      className={`absolute z-30 flex flex-col overflow-hidden rounded-[5px] border-l-[3px] px-1.5 py-0.5 text-left backdrop-blur-md transition-colors duration-100 ${
                        columnDraft.isActiveDrag ? "pointer-events-none" : ""
                      }`}
                    >
                      <span
                        className={`truncate text-[11px] font-semibold leading-tight ${
                          columnDraft.title.trim()
                            ? "text-neutral-900 dark:text-white"
                            : "italic text-neutral-700 dark:text-neutral-200"
                        }`}
                      >
                        {columnDraft.title.trim() || "(Sin título)"}
                      </span>
                      {columnDraft.endMin - columnDraft.startMin >= 25 && (
                        <span className="truncate text-[10px] font-medium leading-tight text-neutral-700 tabular-nums dark:text-neutral-200">
                          {formatTime(columnDraft.startLocal, use24hTime)} –{" "}
                          {formatTime(columnDraft.endLocal, use24hTime)}
                        </span>
                      )}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        </div>
      </div>
    </div>
  );
}
