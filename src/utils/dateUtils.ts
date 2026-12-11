import {
  addDays,
  endOfDay,
  endOfWeek,
  endOfYear,
  format,
  isSameDay,
  parseISO,
  startOfDay,
  startOfMonth,
  startOfWeek,
  startOfYear,
  subDays,
} from "date-fns";
import { es } from "date-fns/locale/es";
import { tz } from "@date-fns/tz";
import type { CalendarEvent } from "@/types/contracts";
import type { CalendarViewType } from "@/types/ui";

export function getLocalTimezone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
  } catch {
    return "UTC";
  }
}

/**
 * Parses an ISO-8601 UTC timestamp into a local-zoned Date via @date-fns/tz.
 */
export function parseUtcToLocal(isoUtc: string): Date {
  const localTz = getLocalTimezone();
  const zoned = tz(localTz)(isoUtc);
  return new Date(zoned.getTime());
}

/**
 * Parses a YYYY-MM-DD prefix from an ISO string into a local Date at 00:00:00.
 * Used for all-day events so UTC midnight dates do not shift by local offset.
 */
export function parseAllDayStart(isoUtc: string): Date {
  const datePart = isoUtc.slice(0, 10);
  const parts = datePart.split("-").map(Number);
  if (parts.length === 3 && parts.every((n) => !Number.isNaN(n))) {
    return new Date(parts[0], parts[1] - 1, parts[2], 0, 0, 0, 0);
  }
  return startOfDay(parseISO(isoUtc));
}

/**
 * Parses the inclusive last local day of an all-day event.
 * All-day events typically use an exclusive end date (e.g., May 10 -> May 11).
 */
export function parseAllDayInclusiveEnd(startUtc: string, endUtc: string): Date {
  const start = parseAllDayStart(startUtc);
  const rawEnd = parseAllDayStart(endUtc);
  if (rawEnd.getTime() > start.getTime()) {
    return subDays(rawEnd, 1);
  }
  return start;
}

/**
 * Returns local start/end Date bounds for an event.
 */
export function getEventLocalBounds(event: CalendarEvent): {
  start: Date;
  end: Date;
} {
  if (event.isAllDay) {
    const start = parseAllDayStart(event.startUtc);
    const inclusiveEnd = parseAllDayInclusiveEnd(event.startUtc, event.endUtc);
    return {
      start,
      end: endOfDay(inclusiveEnd),
    };
  }
  return {
    start: parseUtcToLocal(event.startUtc),
    end: parseUtcToLocal(event.endUtc),
  };
}

/**
 * Checks whether an event falls on or spans across a given local calendar day.
 */
export function eventOverlapsDay(event: CalendarEvent, day: Date): boolean {
  const dayStart = startOfDay(day);
  const dayEnd = endOfDay(day);
  const { start, end } = getEventLocalBounds(event);
  if (event.isAllDay) {
    return start.getTime() <= dayEnd.getTime() && end.getTime() >= dayStart.getTime();
  }
  // Timed events ending exactly at 00:00 of `day` do not visually belong to `day`
  if (end.getTime() === dayStart.getTime() && start.getTime() < dayStart.getTime()) {
    return false;
  }
  return start.getTime() <= dayEnd.getTime() && end.getTime() > dayStart.getTime();
}

/**
 * Stable unique React key for CalendarEvent including expanded RRULE occurrences.
 */
export function getEventKey(event: CalendarEvent): string {
  return `${event.id}::${event.recurrenceId ?? event.startUtc}`;
}

export function normalizeWeekStartsOn(weekStartsOn: number): 0 | 1 {
  return weekStartsOn === 0 ? 0 : 1;
}

export function getViewDateRange(
  view: CalendarViewType,
  anchorDate: Date,
  weekStartsOn: number,
): { start: Date; end: Date; startUtc: string; endUtc: string } {
  const ws = normalizeWeekStartsOn(weekStartsOn);
  let start: Date;
  let end: Date;

  switch (view) {
    case "day":
      start = startOfDay(anchorDate);
      end = endOfDay(anchorDate);
      break;
    case "week":
      start = startOfWeek(anchorDate, { weekStartsOn: ws });
      end = endOfWeek(anchorDate, { weekStartsOn: ws });
      break;
    case "month": {
      const monthStart = startOfMonth(anchorDate);
      start = startOfWeek(monthStart, { weekStartsOn: ws });
      // Always cover 6 rows (42 days) for a uniform Apple month grid
      end = endOfDay(addDays(start, 41));
      break;
    }
    case "year":
      start = startOfYear(anchorDate);
      end = endOfYear(anchorDate);
      break;
  }

  // Pad +/- 1 day in UTC query so all-day/timezone boundary events are never clipped
  const queryStart = subDays(start, 1);
  const queryEnd = addDays(end, 1);

  return {
    start,
    end,
    startUtc: queryStart.toISOString(),
    endUtc: queryEnd.toISOString(),
  };
}

export function capitalizeFirst(text: string): string {
  if (!text) return text;
  return text.charAt(0).toUpperCase() + text.slice(1);
}

export function formatPeriodTitle(
  view: CalendarViewType,
  anchorDate: Date,
  weekStartsOn: number,
): string {
  const ws = normalizeWeekStartsOn(weekStartsOn);
  switch (view) {
    case "day":
      return capitalizeFirst(
        format(anchorDate, "EEEE, d 'de' MMMM 'de' yyyy", { locale: es }),
      );
    case "week": {
      const start = startOfWeek(anchorDate, { weekStartsOn: ws });
      const end = endOfWeek(anchorDate, { weekStartsOn: ws });
      if (start.getMonth() === end.getMonth()) {
        return capitalizeFirst(format(start, "MMMM yyyy", { locale: es }));
      }
      if (start.getFullYear() === end.getFullYear()) {
        const m1 = capitalizeFirst(format(start, "MMM", { locale: es }));
        const m2 = capitalizeFirst(format(end, "MMM yyyy", { locale: es }));
        return `${m1} – ${m2}`;
      }
      return `${format(start, "MMM yyyy", { locale: es })} – ${format(end, "MMM yyyy", { locale: es })}`;
    }
    case "month":
      return capitalizeFirst(format(anchorDate, "MMMM 'de' yyyy", { locale: es }));
    case "year":
      return format(anchorDate, "yyyy");
  }
}

export function formatTime(date: Date, use24h: boolean): string {
  return format(date, use24h ? "HH:mm" : "h:mm a");
}

export function formatHourLabel(hour: number, use24h: boolean): string {
  if (use24h) {
    return `${String(hour).padStart(2, "0")}:00`;
  }
  if (hour === 0) return "12 AM";
  if (hour < 12) return `${hour} AM`;
  if (hour === 12) return "12 PM";
  return `${hour - 12} PM`;
}

export function toDateInputValue(date: Date): string {
  return format(date, "yyyy-MM-dd");
}

export function toTimeInputValue(date: Date): string {
  return format(date, "HH:mm");
}

/**
 * Converts local date input (YYYY-MM-DD) and optional time input (HH:mm) to UTC ISO string.
 */
export function localInputsToUtcRange(
  startDateStr: string,
  startTimeStr: string,
  endDateStr: string,
  endTimeStr: string,
  isAllDay: boolean,
): { startUtc: string; endUtc: string } {
  if (isAllDay) {
    const [sy, sm, sd] = startDateStr.split("-").map(Number);
    const [ey, em, ed] = endDateStr.split("-").map(Number);
    const startUtcDate = new Date(Date.UTC(sy, sm - 1, sd, 0, 0, 0, 0));
    // All-day end in UTC is exclusive next day
    const inclusiveEnd = new Date(Date.UTC(ey, em - 1, ed, 0, 0, 0, 0));
    const exclusiveEnd = new Date(inclusiveEnd.getTime() + 24 * 60 * 60 * 1000);
    return {
      startUtc: startUtcDate.toISOString(),
      endUtc: exclusiveEnd.toISOString(),
    };
  }

  const [sy, sm, sd] = startDateStr.split("-").map(Number);
  const [sh, smin] = startTimeStr.split(":").map(Number);
  const [ey, em, ed] = endDateStr.split("-").map(Number);
  const [eh, emin] = endTimeStr.split(":").map(Number);

  const startLocal = new Date(sy, sm - 1, sd, sh, smin, 0, 0);
  let endLocal = new Date(ey, em - 1, ed, eh, emin, 0, 0);
  if (endLocal.getTime() <= startLocal.getTime()) {
    endLocal = new Date(startLocal.getTime() + 30 * 60 * 1000);
  }
  return {
    startUtc: startLocal.toISOString(),
    endUtc: endLocal.toISOString(),
  };
}

export function getWeekdayHeaders(
  weekStartsOn: number,
  style: "short" | "narrow" = "short",
): string[] {
  const ws = normalizeWeekStartsOn(weekStartsOn);
  const baseSunday = new Date(2024, 0, 7); // Sunday Jan 7, 2024
  const start = ws === 0 ? baseSunday : addDays(baseSunday, 1);
  return Array.from({ length: 7 }, (_, i) => {
    const d = addDays(start, i);
    const label = format(d, style === "narrow" ? "EEEEE" : "EEE", { locale: es });
    return capitalizeFirst(label.replace(/\.$/, ""));
  });
}

export function formatEventTimeRange(
  event: CalendarEvent,
  use24h: boolean,
): string {
  if (event.isAllDay) return "Todo el día";
  const start = parseUtcToLocal(event.startUtc);
  const end = parseUtcToLocal(event.endUtc);
  if (isSameDay(start, end)) {
    return `${formatTime(start, use24h)} – ${formatTime(end, use24h)}`;
  }
  return `${format(start, "d MMM", { locale: es })} ${formatTime(start, use24h)} – ${format(end, "d MMM", { locale: es })} ${formatTime(end, use24h)}`;
}
