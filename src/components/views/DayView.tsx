import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent,
} from "react";
import {
  addMinutes,
  endOfDay,
  format,
  isToday,
  startOfDay,
} from "date-fns";
import { es } from "date-fns/locale/es";
import { MapPin, Repeat, Video } from "lucide-react";
import { useTouchpadNavigation } from "@/hooks/useTouchpadNavigation";
import type {
  Account,
  Calendar,
  CalendarEvent,
  DateFormat,
} from "@/types/contracts";
import type { AnchorRect, EventDraft, PopoverAnchor } from "@/types/ui";
import { hexToRgba, resolveEventCalendars } from "@/utils/colorUtils";
import { formatDateByPreference } from "@/utils/dateFormat";
import {
  capitalizeFirst,
  eventOverlapsDay,
  formatHourLabel,
  formatTime,
  getEventKey,
  parseUtcToLocal,
} from "@/utils/dateUtils";
import { computeDayEventLayout } from "@/utils/eventLayout";
import { getEventGridEditPermission } from "@/utils/eventPermissions";
import {
  clampMoveStartMinute,
  clampResizeEndMinute,
  computeSlotContextRange,
} from "@/utils/gridManipulation";

interface DayViewProps {
  date: Date;
  events: CalendarEvent[];
  calendars: Calendar[];
  accounts: Account[];
  defaultCalendarId: string;
  draftEvent: EventDraft | null;
  selectedEventKey: string | null;
  isPopoverOpen: boolean;
  dateFormat: DateFormat;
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

interface DayDragState {
  anchorMinute: number;
  currentMinute: number;
  startClientY: number;
  hasDragged: boolean;
}

type DayEventManipState =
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
      currentStartMin: number;
      hasDragged: boolean;
    }
  | {
      kind: "resize";
      event: CalendarEvent;
      eventKey: string;
      color: string;
      origStartLocal: Date;
      origEndLocal: Date;
      startMin: number;
      startClientY: number;
      currentEndMin: number;
      hasDragged: boolean;
    };

const HOUR_HEIGHT = 60;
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

export function DayView({
  date,
  events,
  calendars,
  accounts,
  defaultCalendarId,
  draftEvent,
  selectedEventKey,
  isPopoverOpen,
  dateFormat,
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
}: DayViewProps) {
  const containerRef = useRef<HTMLDivElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const columnRef = useRef<HTMLDivElement>(null);
  const draftBlockRef = useRef<HTMLDivElement>(null);
  const dragRef = useRef<DayDragState | null>(null);
  const eventManipRef = useRef<DayEventManipState | null>(null);
  const suppressClickRef = useRef(false);
  const prevDraftBoundsKeyRef = useRef<string | null>(null);

  const [now, setNow] = useState<Date>(() => new Date());
  const [dragState, setDragState] = useState<DayDragState | null>(null);
  const [eventManip, setEventManip] = useState<DayEventManipState | null>(null);

  const calendarMap = useMemo(
    () => new Map(calendars.map((c) => [c.id, c])),
    [calendars],
  );

  useEffect(() => {
    const timer = window.setInterval(() => setNow(new Date()), 30_000);
    return () => window.clearInterval(timer);
  }, []);

  useEffect(() => {
    if (!scrollRef.current) return;
    const targetHour = isToday(date) ? Math.max(0, new Date().getHours() - 2) : 8;
    scrollRef.current.scrollTop = targetHour * HOUR_HEIGHT;
  }, [date]);

  const isDraggingCreate = dragState !== null;

  useEffect(() => {
    if (!isDraggingCreate) return;

    const handleWindowMouseMove = (e: globalThis.MouseEvent) => {
      const curr = dragRef.current;
      const colEl = columnRef.current;
      if (!curr || !colEl) return;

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

      const updated: DayDragState = {
        ...curr,
        currentMinute: nextMinute,
        hasDragged,
      };
      dragRef.current = updated;
      setDragState(updated);
    };

    const handleWindowMouseUp = (e: globalThis.MouseEvent) => {
      const curr = dragRef.current;
      const colEl = columnRef.current;
      dragRef.current = null;
      setDragState(null);

      if (!curr || !colEl) return;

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

      const dayStart = startOfDay(date);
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

      const left = colRect.left + 3;
      const right = colRect.right - 3;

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
  }, [isDraggingCreate, date, onCreateRange]);

  const isManipulatingEvent = eventManip !== null;

  useEffect(() => {
    if (!isManipulatingEvent) return;

    const handleWindowMouseMove = (e: globalThis.MouseEvent) => {
      const curr = eventManipRef.current;
      const colEl = columnRef.current;
      if (!curr || !colEl) return;

      const colRect = colEl.getBoundingClientRect();
      const offsetY = Math.max(
        0,
        Math.min(24 * HOUR_HEIGHT, e.clientY - colRect.top),
      );
      const pointerMin = (offsetY / HOUR_HEIGHT) * 60;

      if (curr.kind === "move") {
        const hasDragged =
          curr.hasDragged ||
          Math.hypot(e.clientX - curr.startClientX, e.clientY - curr.startClientY) >= 5;
        const currentStartMin = hasDragged
          ? clampMoveStartMinute(pointerMin - curr.pointerOffsetMin, curr.durationMin)
          : curr.currentStartMin;

        const updated: DayEventManipState = {
          ...curr,
          currentStartMin,
          hasDragged,
        };
        eventManipRef.current = updated;
        setEventManip(updated);
        return;
      }

      const hasDragged =
        curr.hasDragged || Math.abs(e.clientY - curr.startClientY) >= 5;
      const currentEndMin = hasDragged
        ? clampResizeEndMinute(curr.startMin, pointerMin)
        : curr.currentEndMin;

      const updated: DayEventManipState = {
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

      const dayStart = startOfDay(date);
      if (curr.kind === "move") {
        const newStartLocal = addMinutes(dayStart, curr.currentStartMin);
        const newEndLocal = new Date(newStartLocal.getTime() + curr.durationMs);
        if (newStartLocal.getTime() !== curr.origStartLocal.getTime()) {
          onMoveEvent(curr.event, newStartLocal, newEndLocal);
        }
        return;
      }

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
  }, [isManipulatingEvent, date, onMoveEvent, onResizeEvent]);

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

  const dayEvents = useMemo(
    () => events.filter((ev) => eventOverlapsDay(ev, date)),
    [events, date],
  );

  const allDayEvents = useMemo(
    () => dayEvents.filter((ev) => ev.isAllDay),
    [dayEvents],
  );

  const positionedTimedEvents = useMemo(
    () => computeDayEventLayout(dayEvents, date),
    [dayEvents, date],
  );

  const today = isToday(date);
  const nowMinutes = now.getHours() * 60 + now.getMinutes();
  const nowTopPx = (nowMinutes / 60) * HOUR_HEIGHT;

  const handleGridMouseDown = (e: MouseEvent<HTMLDivElement>) => {
    if (e.button !== 0 || isPopoverOpen) return;
    const colEl = columnRef.current;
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

    const nextDrag: DayDragState = {
      anchorMinute,
      currentMinute: Math.min(1440, anchorMinute + 15),
      startClientY: e.clientY,
      hasDragged: false,
    };
    dragRef.current = nextDrag;
    setDragState(nextDrag);
  };

  const draftAllDayMatch = useMemo(() => {
    if (!draftEvent || !draftEvent.isAllDay) return false;
    const dStart = startOfDay(date).getTime();
    const dEnd = endOfDay(date).getTime();
    return (
      startOfDay(draftEvent.startLocal).getTime() <= dEnd &&
      endOfDay(draftEvent.endLocal).getTime() >= dStart
    );
  }, [draftEvent, date]);

  const timedDraftBlock = useMemo(() => {
    const dayStart = startOfDay(date);
    const dayEnd = addMinutes(dayStart, 1440);

    if (dragState && dragState.hasDragged) {
      const startMin = Math.min(dragState.anchorMinute, dragState.currentMinute);
      const endMin = Math.max(
        startMin + 15,
        Math.max(dragState.anchorMinute, dragState.currentMinute),
      );
      const cal = calendarMap.get(defaultCalendarId);
      return {
        startMin,
        endMin,
        startLocal: addMinutes(dayStart, startMin),
        endLocal: addMinutes(dayStart, endMin),
        title: "",
        color: cal?.color ?? "#0A84FF",
        isActiveDrag: true,
      };
    }

    if (draftEvent && !draftEvent.isAllDay) {
      if (
        draftEvent.startLocal.getTime() < dayEnd.getTime() &&
        draftEvent.endLocal.getTime() > dayStart.getTime()
      ) {
        const startMin = Math.max(
          0,
          (draftEvent.startLocal.getTime() - dayStart.getTime()) / 60_000,
        );
        const endMin = Math.min(
          1440,
          (draftEvent.endLocal.getTime() - dayStart.getTime()) / 60_000,
        );
        const visualEndMin = Math.min(1440, Math.max(startMin + 15, endMin));
        const cal = calendarMap.get(draftEvent.calendarId);
        return {
          startMin,
          endMin: visualEndMin,
          startLocal: draftEvent.startLocal,
          endLocal: draftEvent.endLocal,
          title: draftEvent.title,
          color: cal?.color ?? "#0A84FF",
          isActiveDrag: false,
        };
      }
    }

    return null;
  }, [dragState, draftEvent, date, calendarMap, defaultCalendarId]);

  const manipGhostBlock = useMemo(() => {
    if (!eventManip || !eventManip.hasDragged) return null;
    const dayStart = startOfDay(date);
    if (eventManip.kind === "move") {
      const startMin = eventManip.currentStartMin;
      const endMin = Math.min(
        1440,
        startMin + Math.max(15, eventManip.durationMin),
      );
      const startLocal = addMinutes(dayStart, startMin);
      const endLocal = new Date(startLocal.getTime() + eventManip.durationMs);
      return {
        startMin,
        endMin,
        startLocal,
        endLocal,
        title: eventManip.event.title,
        color: eventManip.color,
      };
    }
    const startMin = eventManip.startMin;
    const endMin = eventManip.currentEndMin;
    return {
      startMin,
      endMin,
      startLocal: eventManip.origStartLocal,
      endLocal: addMinutes(dayStart, endMin),
      title: eventManip.event.title,
      color: eventManip.color,
    };
  }, [eventManip, date]);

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
      {/* Day Header */}
      <div className="shrink-0 border-b border-black/[0.08] bg-white/70 px-5 py-2.5 backdrop-blur-xl dark:border-white/[0.08] dark:bg-neutral-900/70">
        <div className="flex items-center gap-3">
          <span
            className={`flex h-9 w-9 items-center justify-center rounded-full text-lg font-semibold tabular-nums ${
              today
                ? "bg-[#FF3B30] text-white"
                : "bg-black/[0.05] text-neutral-900 dark:bg-white/[0.08] dark:text-neutral-100"
            }`}
          >
            {format(date, "d")}
          </span>
          <div>
            <div className="text-sm font-semibold text-neutral-900 dark:text-neutral-100">
              {capitalizeFirst(format(date, "EEEE", { locale: es }))}
            </div>
            <div className="text-xs text-neutral-500 tabular-nums dark:text-neutral-400">
              {capitalizeFirst(format(date, "MMMM yyyy", { locale: es }))} ·{" "}
              {formatDateByPreference(date, dateFormat)}
            </div>
          </div>
        </div>
      </div>

      {/* Sticky All-Day Row */}
      {(allDayEvents.length > 0 || draftAllDayMatch) && (
        <div className="flex shrink-0 border-b border-black/[0.08] bg-neutral-50/70 dark:border-white/[0.08] dark:bg-neutral-900/50">
          <div className="flex w-16 shrink-0 items-center justify-end pr-2.5 text-[10px] font-medium text-neutral-400 dark:text-neutral-500">
            todo el día
          </div>
          <div className="flex flex-1 flex-wrap gap-1 border-l border-black/[0.06] px-2 py-1.5 dark:border-white/[0.06]">
            {allDayEvents.map((ev) => {
              const evKey = getEventKey(ev);
              const isSelected = evKey === selectedEventKey;
              const { primaryColor: color, linkedCalendars, tooltip } =
                resolveEventCalendars(ev, calendarMap);
              return (
                <button
                  key={evKey}
                  type="button"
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
                  title={linkedCalendars.length > 1 ? tooltip : undefined}
                  className={`flex items-center gap-1.5 rounded-md border-l-[3px] px-2 py-0.5 text-xs font-medium transition-opacity hover:opacity-90 ${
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
                          className="h-2 w-2 rounded-full ring-1 ring-white/70 dark:ring-black/50"
                          style={{ backgroundColor: c.color }}
                        />
                      ))}
                    </span>
                  )}
                </button>
              );
            })}

            {draftAllDayMatch && draftEvent && (
              <div
                ref={draftBlockRef}
                data-chronos-draft-block="true"
                onMouseDown={(e) => e.stopPropagation()}
                className="flex items-center gap-1.5 rounded-md border-l-[3px] px-2 py-0.5 text-xs font-semibold shadow-sm ring-1"
                style={{
                  borderLeftColor: draftCalColor,
                  backgroundColor: hexToRgba(draftCalColor, isDark ? 0.34 : 0.22),
                  boxShadow: `0 0 0 1.5px ${hexToRgba(draftCalColor, 0.75)}`,
                  color: isDark ? "#FFFFFF" : "#111827",
                }}
              >
                <span className="truncate">
                  {draftEvent.title.trim() || "(Sin título)"}
                </span>
              </div>
            )}
          </div>
        </div>
      )}

      {/* Scrollable 24-Hour Time Grid */}
      <div ref={scrollRef} className="flex-1 overflow-y-auto">
        <div
          className="relative flex"
          style={{ height: `${HOURS.length * HOUR_HEIGHT}px` }}
        >
          {/* Time Gutter */}
          <div className="relative w-16 shrink-0 select-none">
            {HOURS.map((hour) => (
              <div
                key={hour}
                className="relative pr-2.5 text-right text-[10px] font-medium text-neutral-400 tabular-nums dark:text-neutral-500"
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

          {/* Day Column Grid */}
          <div
            ref={columnRef}
            onMouseDown={handleGridMouseDown}
            onContextMenu={(e) => {
              e.preventDefault();
              const colEl = columnRef.current;
              if (!colEl) return;
              const colRect = colEl.getBoundingClientRect();
              const { startLocal, endLocal } = computeSlotContextRange(
                date,
                e.clientY - colRect.top,
                HOUR_HEIGHT,
              );
              onSlotContextMenu(startLocal, endLocal, e.clientX, e.clientY);
            }}
            className={`relative flex-1 border-l border-black/[0.06] dark:border-white/[0.06] ${
              eventManip?.hasDragged && eventManip.kind === "move"
                ? "cursor-grabbing"
                : isAnyDragging
                  ? "cursor-ns-resize"
                  : "cursor-pointer"
            }`}
          >
            {HOURS.map((hour) => (
              <div
                key={hour}
                className="border-b border-black/[0.05] dark:border-white/[0.05]"
                style={{ height: `${HOUR_HEIGHT}px` }}
              >
                <div className="h-1/2 border-b border-dashed border-black/[0.03] dark:border-white/[0.03]" />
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

            {/* Positioned Timed Events */}
            {positionedTimedEvents.map((pos) => {
              const ev = pos.event;
              const evKey = getEventKey(ev);
              const { primaryColor: color, linkedCalendars, tooltip } =
                resolveEventCalendars(ev, calendarMap);
              const startLocal = parseUtcToLocal(ev.startUtc);
              const endLocal = parseUtcToLocal(ev.endUtc);
              const durationMin = pos.endMinutes - pos.startMinutes;
              const perm = getEventGridEditPermission(ev, calendarMap, accounts);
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
                    const colEl = columnRef.current;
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
                    const nextManip: DayEventManipState = {
                      kind: "move",
                      event: ev,
                      eventKey: evKey,
                      color,
                      origStartLocal: startLocal,
                      origEndLocal: endLocal,
                      durationMs,
                      durationMin: totalDurMin,
                      pointerOffsetMin: Math.max(0, pointerMin - pos.startMinutes),
                      startClientX: e.clientX,
                      startClientY: e.clientY,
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
                    left: `calc(${pos.leftPct}% + 3px)`,
                    width: `calc(${pos.widthPct}% - 6px)`,
                    borderLeftColor: color,
                    backgroundColor: hexToRgba(color, isDark ? 0.25 : 0.14),
                  }}
                  className={`group absolute z-10 flex flex-col overflow-hidden rounded-md border-l-[3px] px-2 py-1 text-left shadow-sm backdrop-blur-sm transition-all hover:brightness-95 dark:hover:brightness-110 ${
                    perm.canDrag ? "cursor-grab active:cursor-grabbing" : "cursor-pointer"
                  } ${
                    isSelected
                      ? "ring-2 ring-blue-500/80 dark:ring-blue-400/80"
                      : ""
                  } ${isBeingManipulated ? "opacity-35" : ""}`}
                >
                  <div className="flex items-center justify-between gap-1">
                    <span className="truncate text-xs font-semibold text-neutral-900 dark:text-neutral-100">
                      {ev.title}
                    </span>
                    <div className="flex shrink-0 items-center gap-1 text-neutral-500 dark:text-neutral-300">
                      {linkedCalendars.length > 1 && (
                        <span className="flex items-center gap-0.5">
                          {linkedCalendars.map((c) => (
                            <span
                              key={c.id}
                              className="h-2 w-2 rounded-full ring-1 ring-white/70 dark:ring-black/50"
                              style={{ backgroundColor: c.color }}
                            />
                          ))}
                        </span>
                      )}
                      {ev.meetingUrl && <Video className="h-3 w-3" />}
                      {ev.rrule && <Repeat className="h-2.5 w-2.5" />}
                    </div>
                  </div>

                  {durationMin >= 35 && (
                    <span className="text-[11px] text-neutral-600 tabular-nums dark:text-neutral-300">
                      {formatTime(startLocal, use24hTime)} –{" "}
                      {formatTime(endLocal, use24hTime)}
                    </span>
                  )}

                  {durationMin >= 55 && ev.location && (
                    <span className="mt-0.5 flex items-center gap-1 truncate text-[11px] text-neutral-500 dark:text-neutral-400">
                      <MapPin className="h-3 w-3 shrink-0" />
                      <span className="truncate">{ev.location}</span>
                    </span>
                  )}

                  {perm.canDrag && (
                    <div
                      onMouseDown={(e) => {
                        e.stopPropagation();
                        if (e.button !== 0 || isPopoverOpen) return;
                        onFocusEvent(ev);
                        const startMin = Math.round(pos.startMinutes / 15) * 15;
                        const nextManip: DayEventManipState = {
                          kind: "resize",
                          event: ev,
                          eventKey: evKey,
                          color,
                          origStartLocal: startLocal,
                          origEndLocal: endLocal,
                          startMin,
                          startClientY: e.clientY,
                          currentEndMin: Math.min(
                            1440,
                            Math.max(startMin + 15, Math.round(pos.endMinutes / 15) * 15),
                          ),
                          hasDragged: false,
                        };
                        eventManipRef.current = nextManip;
                        setEventManip(nextManip);
                      }}
                      className="absolute inset-x-0 bottom-0 h-[7px] cursor-ns-resize opacity-0 transition-opacity group-hover:opacity-100"
                    >
                      <div className="mx-auto mt-[2px] h-[3px] w-7 rounded-full bg-current opacity-35" />
                    </div>
                  )}
                </div>
              );
            })}

            {/* Live Move / Resize Ghost Block */}
            {manipGhostBlock && (
              <div
                style={{
                  top: `${(manipGhostBlock.startMin / 1440) * 100}%`,
                  height: `calc(${((manipGhostBlock.endMin - manipGhostBlock.startMin) / 1440) * 100}% - 2px)`,
                  left: "3px",
                  width: "calc(100% - 6px)",
                  borderLeftColor: manipGhostBlock.color,
                  backgroundColor: hexToRgba(
                    manipGhostBlock.color,
                    isDark ? 0.36 : 0.24,
                  ),
                  boxShadow: `0 6px 18px ${hexToRgba(manipGhostBlock.color, 0.28)}, inset 0 0 0 1.5px ${hexToRgba(manipGhostBlock.color, 0.85)}`,
                }}
                className="pointer-events-none absolute z-30 flex flex-col overflow-hidden rounded-md border-l-[3px] px-2.5 py-1 text-left backdrop-blur-md"
              >
                <span className="truncate text-xs font-semibold text-neutral-900 dark:text-white">
                  {manipGhostBlock.title || "(Sin título)"}
                </span>
                {manipGhostBlock.endMin - manipGhostBlock.startMin >= 25 && (
                  <span className="text-[11px] font-medium text-neutral-700 tabular-nums dark:text-neutral-200">
                    {formatTime(manipGhostBlock.startLocal, use24hTime)} –{" "}
                    {formatTime(manipGhostBlock.endLocal, use24hTime)}
                  </span>
                )}
              </div>
            )}

            {/* Live Draft Block (during drag or while creation popover is open) */}
            {timedDraftBlock && (
              <div
                ref={timedDraftBlock.isActiveDrag ? undefined : draftBlockRef}
                data-chronos-draft-block="true"
                onMouseDown={(e) => e.stopPropagation()}
                style={{
                  top: `${(timedDraftBlock.startMin / 1440) * 100}%`,
                  height: `calc(${((timedDraftBlock.endMin - timedDraftBlock.startMin) / 1440) * 100}% - 2px)`,
                  left: "3px",
                  width: "calc(100% - 6px)",
                  borderLeftColor: timedDraftBlock.color,
                  backgroundColor: hexToRgba(
                    timedDraftBlock.color,
                    isDark ? 0.36 : 0.22,
                  ),
                  boxShadow: `0 4px 14px ${hexToRgba(timedDraftBlock.color, 0.22)}, inset 0 0 0 1.5px ${hexToRgba(timedDraftBlock.color, 0.78)}`,
                }}
                className={`absolute z-30 flex flex-col overflow-hidden rounded-md border-l-[3px] px-2.5 py-1 text-left backdrop-blur-md transition-colors duration-100 ${
                  timedDraftBlock.isActiveDrag ? "pointer-events-none" : ""
                }`}
              >
                <span
                  className={`truncate text-xs font-semibold ${
                    timedDraftBlock.title.trim()
                      ? "text-neutral-900 dark:text-white"
                      : "italic text-neutral-700 dark:text-neutral-200"
                  }`}
                >
                  {timedDraftBlock.title.trim() || "(Sin título)"}
                </span>
                {timedDraftBlock.endMin - timedDraftBlock.startMin >= 25 && (
                  <span className="text-[11px] font-medium text-neutral-700 tabular-nums dark:text-neutral-200">
                    {formatTime(timedDraftBlock.startLocal, use24hTime)} –{" "}
                    {formatTime(timedDraftBlock.endLocal, use24hTime)}
                  </span>
                )}
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
