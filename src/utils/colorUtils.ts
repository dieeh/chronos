import type { Calendar, CalendarEvent } from "@/types/contracts";

/**
 * Converts a #RRGGBB hex color into an rgba(...) string.
 */
export function hexToRgba(hex: string, alpha: number): string {
  const clean = hex.replace("#", "").trim();
  if (clean.length === 3) {
    const r = Number.parseInt(clean[0] + clean[0], 16);
    const g = Number.parseInt(clean[1] + clean[1], 16);
    const b = Number.parseInt(clean[2] + clean[2], 16);
    return `rgba(${r}, ${g}, ${b}, ${alpha})`;
  }
  if (clean.length === 6) {
    const r = Number.parseInt(clean.slice(0, 2), 16);
    const g = Number.parseInt(clean.slice(2, 4), 16);
    const b = Number.parseInt(clean.slice(4, 6), 16);
    if (!Number.isNaN(r) && !Number.isNaN(g) && !Number.isNaN(b)) {
      return `rgba(${r}, ${g}, ${b}, ${alpha})`;
    }
  }
  return `rgba(10, 132, 255, ${alpha})`;
}

export interface ResolvedEventCalendars {
  primaryColor: string;
  linkedCalendars: Calendar[];
  tooltip: string;
}

/**
 * Resolves the primary display color (preferring visible linked calendars) and full list
 * of linked calendars for an event so multi-calendar cards can render color dots.
 */
export function resolveEventCalendars(
  event: CalendarEvent,
  calendarMap: Map<string, Calendar>,
): ResolvedEventCalendars {
  const rawIds =
    event.linkedCalendarIds.length > 0
      ? event.linkedCalendarIds
      : [event.calendarId];
  const seen = new Set<string>();
  const linkedCalendars: Calendar[] = [];
  for (const id of rawIds) {
    if (seen.has(id)) continue;
    seen.add(id);
    const cal = calendarMap.get(id);
    if (cal) linkedCalendars.push(cal);
  }

  const primaryCal =
    linkedCalendars.find((c) => c.isVisible) ??
    linkedCalendars[0] ??
    calendarMap.get(event.calendarId);

  return {
    primaryColor: event.colorOverride ?? primaryCal?.color ?? "#0A84FF",
    linkedCalendars,
    tooltip: linkedCalendars.map((c) => c.name).join(" · "),
  };
}
