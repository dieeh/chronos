import type { AppSettings, CalendarEvent } from "@/types/contracts";

export type CalendarViewType = "day" | "week" | "month" | "year";

export type ThemeMode = "system" | "light" | "dark";

export interface AnchorRect {
  left: number;
  top: number;
  right: number;
  bottom: number;
  width: number;
  height: number;
}

export interface PopoverAnchor {
  x: number;
  y: number;
  rect?: AnchorRect;
}

export interface EventDraft {
  title: string;
  calendarId: string;
  startLocal: Date;
  endLocal: Date;
  isAllDay: boolean;
  location: string;
  meetingUrl: string;
  description: string;
  rrule: string | null;
  reminderMinutes: number | null;
}

export interface EventPopoverState {
  sessionId: number;
  mode: "create" | "edit";
  anchor: PopoverAnchor;
  event?: CalendarEvent;
  draft?: EventDraft;
}

export interface ToastMessage {
  id: string;
  kind: "info" | "success" | "error";
  text: string;
  actionLabel?: string;
  onAction?: () => void;
  durationMs?: number;
}

export interface NextMeetingInfo {
  event: CalendarEvent;
  calendarColor: string;
  statusLabel: string;
  isInProgress: boolean;
}

export type GridContextMenuState =
  | { kind: "event"; x: number; y: number; event: CalendarEvent }
  | { kind: "slot"; x: number; y: number; startLocal: Date; endLocal: Date };

export const APPLE_CALENDAR_PALETTE = [
  "#0A84FF",
  "#FF453A",
  "#FF9F0A",
  "#30D158",
  "#BF5AF2",
  "#FF375F",
  "#64D2FF",
  "#AC8E68",
] as const;

export const DEFAULT_APP_SETTINGS: AppSettings = {
  conflictStrategy: "lastWriteWins",
  autostartEnabled: false,
  defaultCalendarId: null,
  syncIntervalSecs: 300,
  defaultReminderMinutes: 15,
  weekStartsOn: 1,
  use24hTime: true,
  dateFormat: "DD/MM/YYYY",
};

export const REMINDER_OPTIONS = [
  { label: "Sin recordatorio", value: -1 },
  { label: "En el momento del evento", value: 0 },
  { label: "5 min antes", value: 5 },
  { label: "10 min antes", value: 10 },
  { label: "15 min antes", value: 15 },
  { label: "30 min antes", value: 30 },
  { label: "1 hora antes", value: 60 },
  { label: "2 horas antes", value: 120 },
  { label: "1 día antes", value: 1440 },
  { label: "2 días antes", value: 2880 },
  { label: "1 semana antes", value: 10080 },
] as const;

export const RRULE_PRESETS = [
  { label: "Nunca", value: "" },
  { label: "Cada día", value: "FREQ=DAILY" },
  { label: "Cada semana", value: "FREQ=WEEKLY" },
  { label: "Cada 2 semanas", value: "FREQ=WEEKLY;INTERVAL=2" },
  { label: "Cada mes", value: "FREQ=MONTHLY" },
  { label: "Cada año", value: "FREQ=YEARLY" },
  { label: "Personalizado", value: "__CUSTOM__" },
] as const;
