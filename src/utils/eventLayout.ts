import { endOfDay, startOfDay } from "date-fns";
import type { CalendarEvent } from "@/types/contracts";
import { getEventLocalBounds } from "@/utils/dateUtils";

export interface PositionedEvent {
  event: CalendarEvent;
  startMinutes: number;
  endMinutes: number;
  column: number;
  totalColumns: number;
  topPct: number;
  heightPct: number;
  leftPct: number;
  widthPct: number;
}

interface EventSegment {
  event: CalendarEvent;
  startMinutes: number;
  visualEndMinutes: number;
  actualEndMinutes: number;
}

const MINUTES_IN_DAY = 24 * 60;
const MIN_VISUAL_MINUTES = 26;

/**
 * Computes side-by-side column layout for overlapping timed events on a single day
 * using a sweep-line connected-component grouping + greedy column packing.
 */
export function computeDayEventLayout(
  events: CalendarEvent[],
  day: Date,
): PositionedEvent[] {
  const dayStartMs = startOfDay(day).getTime();
  const dayEndMs = endOfDay(day).getTime();

  const segments: EventSegment[] = [];

  for (const event of events) {
    if (event.isAllDay) continue;
    const { start, end } = getEventLocalBounds(event);
    const startMs = start.getTime();
    const endMs = end.getTime();

    if (endMs <= dayStartMs || startMs > dayEndMs) continue;

    const clampedStart = Math.max(startMs, dayStartMs);
    const clampedEnd = Math.min(endMs, dayStartMs + MINUTES_IN_DAY * 60 * 1000);

    const startMinutes = Math.max(
      0,
      Math.min(
        MINUTES_IN_DAY - MIN_VISUAL_MINUTES,
        (clampedStart - dayStartMs) / 60000,
      ),
    );
    const rawEndMinutes = Math.min(
      MINUTES_IN_DAY,
      (clampedEnd - dayStartMs) / 60000,
    );

    if (rawEndMinutes <= startMinutes && endMs === dayStartMs) {
      continue;
    }

    const visualEndMinutes = Math.min(
      MINUTES_IN_DAY,
      Math.max(startMinutes + MIN_VISUAL_MINUTES, rawEndMinutes),
    );

    segments.push({
      event,
      startMinutes,
      visualEndMinutes,
      actualEndMinutes: Math.max(startMinutes + 15, rawEndMinutes),
    });
  }

  if (segments.length === 0) return [];

  // Sort by start time ascending, then longer duration first
  segments.sort((a, b) => {
    if (a.startMinutes !== b.startMinutes) {
      return a.startMinutes - b.startMinutes;
    }
    return b.visualEndMinutes - a.visualEndMinutes;
  });

  // Group overlapping events into connected components via sweep-line
  const components: EventSegment[][] = [];
  let currentComponent: EventSegment[] = [];
  let currentMaxEnd = -1;

  for (const seg of segments) {
    if (currentComponent.length === 0 || seg.startMinutes < currentMaxEnd) {
      currentComponent.push(seg);
      currentMaxEnd = Math.max(currentMaxEnd, seg.visualEndMinutes);
    } else {
      components.push(currentComponent);
      currentComponent = [seg];
      currentMaxEnd = seg.visualEndMinutes;
    }
  }
  if (currentComponent.length > 0) {
    components.push(currentComponent);
  }

  const results: PositionedEvent[] = [];

  for (const component of components) {
    // Track end minute of last event placed in each column
    const columnEndMinutes: number[] = [];
    const assigned: Array<{ seg: EventSegment; col: number }> = [];

    for (const seg of component) {
      let placedCol = -1;
      for (let c = 0; c < columnEndMinutes.length; c++) {
        if (columnEndMinutes[c] <= seg.startMinutes) {
          placedCol = c;
          columnEndMinutes[c] = seg.visualEndMinutes;
          break;
        }
      }
      if (placedCol === -1) {
        placedCol = columnEndMinutes.length;
        columnEndMinutes.push(seg.visualEndMinutes);
      }
      assigned.push({ seg, col: placedCol });
    }

    const totalColumns = Math.max(1, columnEndMinutes.length);
    const widthPct = 100 / totalColumns;

    for (const { seg, col } of assigned) {
      const topPct = (seg.startMinutes / MINUTES_IN_DAY) * 100;
      const durationMinutes = Math.max(
        MIN_VISUAL_MINUTES,
        seg.actualEndMinutes - seg.startMinutes,
      );
      const heightPct = Math.min(
        100 - topPct,
        (durationMinutes / MINUTES_IN_DAY) * 100,
      );

      results.push({
        event: seg.event,
        startMinutes: seg.startMinutes,
        endMinutes: seg.actualEndMinutes,
        column: col,
        totalColumns,
        topPct,
        heightPct,
        leftPct: col * widthPct,
        widthPct,
      });
    }
  }

  return results;
}
