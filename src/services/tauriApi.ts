import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import {
  TAURI_COMMANDS,
  TAURI_EVENTS,
  type Account,
  type AppSettings,
  type AuthCompletedPayload,
  type Calendar,
  type CalendarEvent,
  type CalendarUpdateInput,
  type CreateLocalCalendarInput,
  type EventInput,
  type EventsUpdatedPayload,
  type IcsImportResult,
  type OAuthStartResult,
  type ProviderType,
  type RecurrenceMutationResult,
  type RecurrenceScope,
  type SearchEventsQuery,
  type SyncOutboxItem,
  type SyncStatus,
  type SyncStatusChangedPayload,
} from "@/types/contracts";

export const tauriApi = {
  // Accounts & Auth
  listAccounts(): Promise<Account[]> {
    return invoke<Account[]>(TAURI_COMMANDS.LIST_ACCOUNTS);
  },

  startOAuthFlow(provider: ProviderType): Promise<OAuthStartResult> {
    return invoke<OAuthStartResult>(TAURI_COMMANDS.START_OAUTH_FLOW, {
      provider,
    });
  },

  disconnectAccount(accountId: string): Promise<void> {
    return invoke<void>(TAURI_COMMANDS.DISCONNECT_ACCOUNT, { accountId });
  },

  // Calendars
  listCalendars(): Promise<Calendar[]> {
    return invoke<Calendar[]>(TAURI_COMMANDS.LIST_CALENDARS);
  },

  createLocalCalendar(input: CreateLocalCalendarInput): Promise<Calendar> {
    return invoke<Calendar>(TAURI_COMMANDS.CREATE_LOCAL_CALENDAR, { input });
  },

  updateCalendar(
    calendarId: string,
    input: CalendarUpdateInput,
  ): Promise<Calendar> {
    return invoke<Calendar>(TAURI_COMMANDS.UPDATE_CALENDAR, {
      calendarId,
      input,
    });
  },

  deleteLocalCalendar(calendarId: string): Promise<void> {
    return invoke<void>(TAURI_COMMANDS.DELETE_LOCAL_CALENDAR, { calendarId });
  },

  // Events
  listEventsInRange(
    startUtc: string,
    endUtc: string,
    calendarIds?: string[],
  ): Promise<CalendarEvent[]> {
    return invoke<CalendarEvent[]>(TAURI_COMMANDS.LIST_EVENTS_IN_RANGE, {
      startUtc,
      endUtc,
      calendarIds: calendarIds ?? null,
    });
  },

  getEvent(eventId: string): Promise<CalendarEvent> {
    return invoke<CalendarEvent>(TAURI_COMMANDS.GET_EVENT, { eventId });
  },

  createEvent(input: EventInput): Promise<CalendarEvent> {
    return invoke<CalendarEvent>(TAURI_COMMANDS.CREATE_EVENT, { input });
  },

  updateEvent(eventId: string, input: EventInput): Promise<CalendarEvent> {
    return invoke<CalendarEvent>(TAURI_COMMANDS.UPDATE_EVENT, {
      eventId,
      input,
    });
  },

  upsertEventAcrossCalendars(
    eventId: string | null,
    input: EventInput,
  ): Promise<CalendarEvent> {
    return invoke<CalendarEvent>(
      TAURI_COMMANDS.UPSERT_EVENT_ACROSS_CALENDARS,
      {
        eventId,
        input,
      },
    );
  },

  updateRecurringEvent(
    eventId: string,
    occurrenceStartUtc: string,
    scope: RecurrenceScope,
    input: EventInput,
  ): Promise<RecurrenceMutationResult> {
    return invoke<RecurrenceMutationResult>(
      TAURI_COMMANDS.UPDATE_RECURRING_EVENT,
      {
        eventId,
        occurrenceStartUtc,
        scope,
        input,
      },
    );
  },

  deleteRecurringEvent(
    eventId: string,
    occurrenceStartUtc: string,
    scope: RecurrenceScope,
  ): Promise<RecurrenceMutationResult> {
    return invoke<RecurrenceMutationResult>(
      TAURI_COMMANDS.DELETE_RECURRING_EVENT,
      {
        eventId,
        occurrenceStartUtc,
        scope,
      },
    );
  },

  restoreEventsSnapshot(
    snapshots: CalendarEvent[],
    deleteEventIds: string[],
  ): Promise<void> {
    return invoke<void>(TAURI_COMMANDS.RESTORE_EVENTS_SNAPSHOT, {
      snapshots,
      deleteEventIds,
    });
  },

  deleteEvent(eventId: string): Promise<void> {
    return invoke<void>(TAURI_COMMANDS.DELETE_EVENT, { eventId });
  },

  searchEvents(query: SearchEventsQuery): Promise<CalendarEvent[]> {
    return invoke<CalendarEvent[]>(TAURI_COMMANDS.SEARCH_EVENTS, { query });
  },

  // Sync
  getSyncStatus(): Promise<SyncStatus> {
    return invoke<SyncStatus>(TAURI_COMMANDS.GET_SYNC_STATUS);
  },

  triggerSync(accountId?: string): Promise<SyncStatus> {
    return invoke<SyncStatus>(TAURI_COMMANDS.TRIGGER_SYNC, {
      accountId: accountId ?? null,
    });
  },

  listSyncOutbox(): Promise<SyncOutboxItem[]> {
    return invoke<SyncOutboxItem[]>(TAURI_COMMANDS.LIST_SYNC_OUTBOX);
  },

  // ICS Import / Export
  importIcsFile(
    filePath: string,
    calendarId: string,
  ): Promise<IcsImportResult> {
    return invoke<IcsImportResult>(TAURI_COMMANDS.IMPORT_ICS_FILE, {
      filePath,
      calendarId,
    });
  },

  importIcsContent(
    icsContent: string,
    calendarId: string,
  ): Promise<IcsImportResult> {
    return invoke<IcsImportResult>(TAURI_COMMANDS.IMPORT_ICS_CONTENT, {
      icsContent,
      calendarId,
    });
  },

  exportCalendarIcs(calendarId: string): Promise<string> {
    return invoke<string>(TAURI_COMMANDS.EXPORT_CALENDAR_ICS, { calendarId });
  },

  exportEventIcs(eventId: string): Promise<string> {
    return invoke<string>(TAURI_COMMANDS.EXPORT_EVENT_ICS, { eventId });
  },

  // Settings & System
  getAppSettings(): Promise<AppSettings> {
    return invoke<AppSettings>(TAURI_COMMANDS.GET_APP_SETTINGS);
  },

  updateAppSettings(settings: AppSettings): Promise<AppSettings> {
    return invoke<AppSettings>(TAURI_COMMANDS.UPDATE_APP_SETTINGS, {
      settings,
    });
  },

  openExternalUrl(url: string): Promise<void> {
    return invoke<void>(TAURI_COMMANDS.OPEN_EXTERNAL_URL, { url });
  },

  // Event Listeners
  onEventsUpdated(
    handler: (payload: EventsUpdatedPayload) => void,
  ): Promise<UnlistenFn> {
    return listen<EventsUpdatedPayload>(TAURI_EVENTS.EVENTS_UPDATED, (e) =>
      handler(e.payload),
    );
  },

  onSyncStatusChanged(
    handler: (payload: SyncStatusChangedPayload) => void,
  ): Promise<UnlistenFn> {
    return listen<SyncStatusChangedPayload>(
      TAURI_EVENTS.SYNC_STATUS_CHANGED,
      (e) => handler(e.payload),
    );
  },

  onAuthCompleted(
    handler: (payload: AuthCompletedPayload) => void,
  ): Promise<UnlistenFn> {
    return listen<AuthCompletedPayload>(TAURI_EVENTS.AUTH_COMPLETED, (e) =>
      handler(e.payload),
    );
  },

  onTrayQuickAdd(handler: () => void): Promise<UnlistenFn> {
    return listen<void>(TAURI_EVENTS.TRAY_QUICK_ADD, () => handler());
  },
};
