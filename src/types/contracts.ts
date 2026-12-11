// ============================================================================
// Single Source of Truth Mirror of src-tauri/src/models/contracts.rs
// ============================================================================

export const TAURI_EVENTS = {
  EVENTS_UPDATED: "events-updated",
  SYNC_STATUS_CHANGED: "sync-status-changed",
  AUTH_COMPLETED: "auth-completed",
  TRAY_QUICK_ADD: "tray-quick-add",
} as const;

export const TAURI_COMMANDS = {
  LIST_ACCOUNTS: "list_accounts",
  START_OAUTH_FLOW: "start_oauth_flow",
  DISCONNECT_ACCOUNT: "disconnect_account",
  LIST_CALENDARS: "list_calendars",
  CREATE_LOCAL_CALENDAR: "create_local_calendar",
  UPDATE_CALENDAR: "update_calendar",
  DELETE_LOCAL_CALENDAR: "delete_local_calendar",
  LIST_EVENTS_IN_RANGE: "list_events_in_range",
  GET_EVENT: "get_event",
  CREATE_EVENT: "create_event",
  UPDATE_EVENT: "update_event",
  UPSERT_EVENT_ACROSS_CALENDARS: "upsert_event_across_calendars",
  UPDATE_RECURRING_EVENT: "update_recurring_event",
  DELETE_RECURRING_EVENT: "delete_recurring_event",
  RESTORE_EVENTS_SNAPSHOT: "restore_events_snapshot",
  DELETE_EVENT: "delete_event",
  SEARCH_EVENTS: "search_events",
  GET_SYNC_STATUS: "get_sync_status",
  TRIGGER_SYNC: "trigger_sync",
  LIST_SYNC_OUTBOX: "list_sync_outbox",
  IMPORT_ICS_FILE: "import_ics_file",
  IMPORT_ICS_CONTENT: "import_ics_content",
  EXPORT_CALENDAR_ICS: "export_calendar_ics",
  EXPORT_EVENT_ICS: "export_event_ics",
  GET_APP_SETTINGS: "get_app_settings",
  UPDATE_APP_SETTINGS: "update_app_settings",
  OPEN_EXTERNAL_URL: "open_external_url",
} as const;

export interface AppErrorPayload {
  code:
    | "database"
    | "not_found"
    | "validation"
    | "auth"
    | "network"
    | "sync"
    | "ics"
    | "keyring"
    | "os"
    | "not_implemented";
  message: string;
}

export type ProviderType = "google" | "microsoft" | "local";

export type AccountStatus =
  | "connected"
  | "syncing"
  | "authRequired"
  | "error"
  | "offline";

export type EventStatus = "confirmed" | "tentative" | "cancelled";

export type MeetingProvider =
  | "googleMeet"
  | "microsoftTeams"
  | "zoom"
  | "other";

export type EventSyncState =
  | "synced"
  | "pendingCreate"
  | "pendingUpdate"
  | "pendingDelete"
  | "conflict";

export type AttendeeStatus =
  | "needsAction"
  | "accepted"
  | "declined"
  | "tentative";

export type ReminderMethod = "popup" | "email";

export type OutboxOperation = "create" | "update" | "delete";

export type SyncStateKind = "idle" | "syncing" | "error" | "offline";

export type ConflictResolutionStrategy =
  | "lastWriteWins"
  | "preferLocal"
  | "preferRemote";

export type DateFormat = "DD/MM/YYYY" | "MM/DD/YYYY" | "YYYY-MM-DD";

export type RecurrenceScope =
  | "singleOccurrence"
  | "thisAndFollowing"
  | "allEvents";

export interface Account {
  id: string;
  provider: ProviderType;
  email: string;
  displayName: string;
  avatarUrl: string | null;
  status: AccountStatus;
  lastSyncAt: string | null;
  lastError: string | null;
  createdAt: string;
}

export interface Calendar {
  id: string;
  accountId: string;
  provider: ProviderType;
  remoteId: string | null;
  name: string;
  color: string;
  isVisible: boolean;
  isPrimary: boolean;
  isReadOnly: boolean;
  timezone: string | null;
  syncToken: string | null;
  etag: string | null;
}

export interface Attendee {
  email: string;
  name: string | null;
  responseStatus: AttendeeStatus;
  isOrganizer: boolean;
}

export interface Reminder {
  minutesBefore: number;
  method: ReminderMethod;
}

export interface CalendarEvent {
  id: string;
  calendarId: string;
  accountId: string;
  remoteId: string | null;
  icalUid: string | null;
  etag: string | null;
  title: string;
  description: string | null;
  location: string | null;
  startUtc: string;
  endUtc: string;
  originalTimezone: string | null;
  isAllDay: boolean;
  rrule: string | null;
  recurrenceId: string | null;
  exdates: string[];
  status: EventStatus;
  meetingUrl: string | null;
  meetingProvider: MeetingProvider | null;
  attendees: Attendee[];
  reminders: Reminder[];
  colorOverride: string | null;
  linkedCalendarIds: string[];
  syncState: EventSyncState;
  localUpdatedAt: string;
  remoteUpdatedAt: string | null;
  createdAt: string;
}

export interface EventInput {
  calendarId: string;
  targetCalendarIds: string[];
  title: string;
  description: string | null;
  location: string | null;
  startUtc: string;
  endUtc: string;
  originalTimezone: string | null;
  isAllDay: boolean;
  rrule: string | null;
  meetingUrl: string | null;
  attendees: Attendee[];
  reminders: Reminder[];
  colorOverride: string | null;
}

export interface SyncOutboxItem {
  id: string;
  accountId: string;
  calendarId: string;
  eventId: string;
  remoteId: string | null;
  operation: OutboxOperation;
  payloadJson: string;
  attempts: number;
  maxAttempts: number;
  lastError: string | null;
  nextRetryAt: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface SyncStatus {
  state: SyncStateKind;
  pendingOutboxCount: number;
  lastSyncAt: string | null;
  activeAccountId: string | null;
  message: string | null;
}

export interface AppSettings {
  conflictStrategy: ConflictResolutionStrategy;
  autostartEnabled: boolean;
  defaultCalendarId: string | null;
  syncIntervalSecs: number;
  defaultReminderMinutes: number;
  weekStartsOn: number;
  use24hTime: boolean;
  dateFormat: DateFormat;
}

export interface CalendarUpdateInput {
  name: string | null;
  color: string | null;
  isVisible: boolean | null;
}

export interface CreateLocalCalendarInput {
  name: string;
  color: string;
}

export interface IcsImportResult {
  importedCount: number;
  skippedCount: number;
  calendarId: string;
  errors: string[];
}

export interface OAuthStartResult {
  provider: ProviderType;
  authUrl: string;
  state: string;
}

export interface SearchEventsQuery {
  query: string;
  calendarIds: string[] | null;
  limit: number | null;
}

export interface RecurrenceMutationResult {
  primaryEvent: CalendarEvent | null;
  createdEventIds: string[];
  modifiedEventIds: string[];
  previousSnapshots: CalendarEvent[];
  affectedCalendarIds: string[];
}

export interface EventsUpdatedPayload {
  calendarIds: string[];
  affectedEventIds: string[];
  reason: string;
}

export interface SyncStatusChangedPayload {
  status: SyncStatus;
}

export interface AuthCompletedPayload {
  success: boolean;
  account: Account | null;
  provider: ProviderType;
  error: string | null;
}
