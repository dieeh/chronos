import { format } from "date-fns";
import { es } from "date-fns/locale/es";
import type { DateFormat } from "@/types/contracts";

export const DATE_FORMAT_OPTIONS: Array<{
  value: DateFormat;
  label: string;
  example: string;
}> = [
  { value: "DD/MM/YYYY", label: "DD/MM/AAAA", example: "11/12/2026" },
  { value: "MM/DD/YYYY", label: "MM/DD/AAAA", example: "12/11/2026" },
  { value: "YYYY-MM-DD", label: "AAAA-MM-DD", example: "2026-12-11" },
];

/**
 * Formats a JS Date strictly according to the user's configured `DateFormat`.
 */
export function formatDateByPreference(
  date: Date,
  dateFormat: DateFormat,
): string {
  if (Number.isNaN(date.getTime())) return "";
  switch (dateFormat) {
    case "DD/MM/YYYY":
      return format(date, "dd/MM/yyyy");
    case "MM/DD/YYYY":
      return format(date, "MM/dd/yyyy");
    case "YYYY-MM-DD":
      return format(date, "yyyy-MM-dd");
  }
}

/**
 * Formats a short weekday prefix + date in the user's preferred format (e.g. "vie, 11/12/2026").
 */
export function formatDateWithWeekday(
  date: Date,
  dateFormat: DateFormat,
): string {
  if (Number.isNaN(date.getTime())) return "";
  const weekday = format(date, "EEE", { locale: es }).replace(/\.$/, "");
  return `${weekday}, ${formatDateByPreference(date, dateFormat)}`;
}

/**
 * Formats date + local time according to `dateFormat` and `use24hTime`.
 */
export function formatDateTimeByPreference(
  date: Date,
  dateFormat: DateFormat,
  use24hTime: boolean,
): string {
  if (Number.isNaN(date.getTime())) return "";
  const datePart = formatDateByPreference(date, dateFormat);
  const timePart = format(date, use24hTime ? "HH:mm" : "h:mm a");
  return `${datePart} ${timePart}`;
}

/**
 * Parses an internal `YYYY-MM-DD` date string into a local midday Date to avoid DST shifts.
 */
export function parseIsoDateToLocal(isoDate: string): Date {
  const parts = isoDate.split("-").map(Number);
  if (parts.length === 3 && !parts.some((n) => Number.isNaN(n))) {
    return new Date(parts[0], parts[1] - 1, parts[2], 12, 0, 0, 0);
  }
  const now = new Date();
  return new Date(now.getFullYear(), now.getMonth(), now.getDate(), 12, 0, 0, 0);
}

/**
 * Serializes a local Date back to internal `YYYY-MM-DD`.
 */
export function localDateToIsoDate(date: Date): string {
  return format(date, "yyyy-MM-dd");
}
