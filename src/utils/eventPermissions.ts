import type {
  Account,
  Calendar,
  CalendarEvent,
  EventInput,
} from "@/types/contracts";
import { getLocalTimezone } from "@/utils/dateUtils";

export type EventGridEditReason =
  | "ok"
  | "readOnly"
  | "thirdPartyOrganizer"
  | "externalAttendees";

export interface EventGridEditPermission {
  canEdit: boolean;
  canDrag: boolean;
  requiresConfirm: boolean;
  reason: EventGridEditReason;
}

export function getEventGridEditPermission(
  event: CalendarEvent,
  calendarMap: Map<string, Calendar>,
  accounts: Account[],
): EventGridEditPermission {
  const linkedIds =
    event.linkedCalendarIds.length > 0
      ? event.linkedCalendarIds
      : [event.calendarId];

  const linkedCalendars = linkedIds
    .map((id) => calendarMap.get(id))
    .filter((cal): cal is Calendar => cal !== undefined);

  const primaryCalendar = calendarMap.get(event.calendarId);
  const isAllReadOnly =
    linkedCalendars.length > 0
      ? linkedCalendars.every((cal) => cal.isReadOnly)
      : (primaryCalendar?.isReadOnly ?? false);

  if (isAllReadOnly) {
    return {
      canEdit: false,
      canDrag: false,
      requiresConfirm: false,
      reason: "readOnly",
    };
  }

  const userEmails = new Set(
    accounts.map((acc) => acc.email.trim().toLowerCase()).filter(Boolean),
  );

  if (
    event.attendees.length > 0 &&
    event.attendees.some(
      (att) =>
        att.isOrganizer && !userEmails.has(att.email.trim().toLowerCase()),
    )
  ) {
    return {
      canEdit: true,
      canDrag: false,
      requiresConfirm: false,
      reason: "thirdPartyOrganizer",
    };
  }

  if (
    event.attendees.some(
      (att) => !userEmails.has(att.email.trim().toLowerCase()),
    )
  ) {
    return {
      canEdit: true,
      canDrag: true,
      requiresConfirm: true,
      reason: "externalAttendees",
    };
  }

  return {
    canEdit: true,
    canDrag: true,
    requiresConfirm: false,
    reason: "ok",
  };
}

export function countExternalAttendees(
  event: CalendarEvent,
  accounts: Account[],
): number {
  const userEmails = new Set(
    accounts.map((acc) => acc.email.trim().toLowerCase()).filter(Boolean),
  );
  return event.attendees.filter(
    (att) => !userEmails.has(att.email.trim().toLowerCase()),
  ).length;
}

export function buildEventInputFromEvent(
  event: CalendarEvent,
  overrides: Partial<EventInput> = {},
): EventInput {
  const targetCalendarIds =
    event.linkedCalendarIds.length > 0
      ? event.linkedCalendarIds
      : [event.calendarId];

  return {
    calendarId: event.calendarId,
    targetCalendarIds,
    title: event.title,
    description: event.description,
    location: event.location,
    startUtc: event.startUtc,
    endUtc: event.endUtc,
    originalTimezone: event.originalTimezone ?? getLocalTimezone(),
    isAllDay: event.isAllDay,
    rrule: event.rrule,
    meetingUrl: event.meetingUrl,
    attendees: event.attendees,
    reminders: event.reminders,
    colorOverride: event.colorOverride,
    ...overrides,
  };
}
