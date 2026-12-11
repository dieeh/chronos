import { addMinutes, startOfDay } from "date-fns";

export function snapMinutes15(rawMinutes: number): number {
  return Math.round(rawMinutes / 15) * 15;
}

export function clampMoveStartMinute(
  rawStartMin: number,
  durationMin: number,
): number {
  const effectiveDuration = Math.max(15, Math.min(1440, durationMin));
  const maxStart = Math.max(0, 1440 - effectiveDuration);
  return Math.max(0, Math.min(maxStart, snapMinutes15(rawStartMin)));
}

export function clampResizeEndMinute(
  startMin: number,
  rawEndMin: number,
): number {
  const minEnd = Math.min(1440, startMin + 15);
  return Math.max(minEnd, Math.min(1440, snapMinutes15(rawEndMin)));
}

export function computeSlotContextRange(
  day: Date,
  offsetY: number,
  hourHeight: number,
): { startLocal: Date; endLocal: Date } {
  const clampedY = Math.max(0, Math.min(24 * hourHeight - 1, offsetY));
  const rawMin = (clampedY / hourHeight) * 60;
  const startMin = Math.min(23 * 60 + 45, Math.floor(rawMin / 15) * 15);
  const endMin = Math.min(1440, startMin + 60);
  const dayStart = startOfDay(day);
  return {
    startLocal: addMinutes(dayStart, startMin),
    endLocal: addMinutes(dayStart, endMin),
  };
}
