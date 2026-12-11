import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type DragEvent,
} from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import {
  addDays,
  addMonths,
  addWeeks,
  addYears,
  eachDayOfInterval,
  endOfDay,
  format,
  isSameDay,
  startOfDay,
  subDays,
  subMonths,
  subWeeks,
  subYears,
} from "date-fns";
import { Upload } from "lucide-react";
import { EventPopover, type LiveDraftPatch } from "@/components/EventPopover";
import { QuickEventPopover } from "@/components/QuickEventPopover";
import { SettingsModal, type SettingsTab } from "@/components/SettingsModal";
import { Sidebar } from "@/components/Sidebar";
import { TopBar } from "@/components/TopBar";
import { ConfirmRescheduleDialog } from "@/components/ui/ConfirmRescheduleDialog";
import { GridContextMenu } from "@/components/ui/GridContextMenu";
import { RecurrenceScopeDialog } from "@/components/ui/RecurrenceScopeDialog";
import { DayView } from "@/components/views/DayView";
import { MonthView } from "@/components/views/MonthView";
import { WeekView } from "@/components/views/WeekView";
import { YearView } from "@/components/views/YearView";
import { useKeyboardShortcuts } from "@/hooks/useKeyboardShortcuts";
import { useTheme } from "@/hooks/useTheme";
import { useUndoManager, type DeleteCommitResult } from "@/hooks/useUndoManager";
import { tauriApi } from "@/services/tauriApi";
import type {
  Account,
  AppSettings,
  Calendar,
  CalendarEvent,
  EventInput,
  RecurrenceMutationResult,
  RecurrenceScope,
  SyncStatus,
} from "@/types/contracts";
import {
  DEFAULT_APP_SETTINGS,
  type CalendarViewType,
  type EventDraft,
  type EventPopoverState,
  type GridContextMenuState,
  type NextMeetingInfo,
  type PopoverAnchor,
  type ToastMessage,
} from "@/types/ui";
import { resolveEventCalendars } from "@/utils/colorUtils";
import { formatDateTimeByPreference } from "@/utils/dateFormat";
import {
  formatPeriodTitle,
  formatTime,
  getEventKey,
  getEventLocalBounds,
  getViewDateRange,
  localInputsToUtcRange,
  parseAllDayInclusiveEnd,
  parseAllDayStart,
  parseUtcToLocal,
  toDateInputValue,
} from "@/utils/dateUtils";
import {
  buildEventInputFromEvent,
  countExternalAttendees,
  getEventGridEditPermission,
} from "@/utils/eventPermissions";
import { downloadIcsContent } from "@/utils/icsDownload";
import { formatErrorMessage, isTauriRuntime } from "@/utils/tauriEnv";

const PREVIEW_LOCAL_CALENDAR: Calendar = {
  id: "local-default",
  accountId: "local",
  provider: "local",
  remoteId: null,
  name: "Personal",
  color: "#0A84FF",
  isVisible: true,
  isPrimary: true,
  isReadOnly: false,
  timezone: null,
  syncToken: null,
  etag: null,
};

interface ToastOptions {
  actionLabel?: string;
  onAction?: () => void;
  durationMs?: number;
}

function formatLocalRangeLabel(
  startLocal: Date,
  endLocal: Date,
  dateFormat: AppSettings["dateFormat"],
  use24hTime: boolean,
): string {
  const startPart = formatDateTimeByPreference(startLocal, dateFormat, use24hTime);
  if (isSameDay(startLocal, endLocal)) {
    return `${startPart} – ${formatTime(endLocal, use24hTime)}`;
  }
  return `${startPart} – ${formatDateTimeByPreference(endLocal, dateFormat, use24hTime)}`;
}

export default function App() {
  const { themeMode, setThemeMode, isDark } = useTheme();

  const [sidebarOpen, setSidebarOpen] = useState(true);
  const [view, setView] = useState<CalendarViewType>("week");
  const [selectedDate, setSelectedDate] = useState<Date>(() => new Date());
  const [navDirection, setNavDirection] = useState<
    "fade" | "forward" | "backward"
  >("fade");

  const [accounts, setAccounts] = useState<Account[]>([]);
  const [calendars, setCalendars] = useState<Calendar[]>([
    PREVIEW_LOCAL_CALENDAR,
  ]);
  const [events, setEvents] = useState<CalendarEvent[]>([]);
  const [upcomingTodayEvents, setUpcomingTodayEvents] = useState<
    CalendarEvent[]
  >([]);
  const [nowTick, setNowTick] = useState<number>(() => Date.now());
  const [settings, setSettings] = useState<AppSettings>(DEFAULT_APP_SETTINGS);
  const [syncStatus, setSyncStatus] = useState<SyncStatus | null>(null);

  const [searchQuery, setSearchQuery] = useState("");
  const [searchOpen, setSearchOpen] = useState(false);
  const searchInputRef = useRef<HTMLInputElement>(null);

  const [quickEventOpen, setQuickEventOpen] = useState(false);
  const [quickEventAnchor, setQuickEventAnchor] = useState<PopoverAnchor>({
    x: 160,
    y: 52,
  });

  const [eventPopover, setEventPopover] = useState<EventPopoverState | null>(
    null,
  );
  const popoverSessionCounterRef = useRef(0);
  const nextPopoverSessionId = useCallback(() => {
    popoverSessionCounterRef.current += 1;
    return popoverSessionCounterRef.current;
  }, []);

  const [selectedEvent, setSelectedEvent] = useState<CalendarEvent | null>(
    null,
  );
  const [copiedEvent, setCopiedEvent] = useState<CalendarEvent | null>(null);
  const [contextMenu, setContextMenu] = useState<GridContextMenuState | null>(
    null,
  );

  const [recurrenceDialog, setRecurrenceDialog] = useState<{
    mode: "update" | "delete";
    eventTitle: string;
    resolve: (scope: RecurrenceScope | null) => void;
  } | null>(null);

  const [rescheduleConfirm, setRescheduleConfirm] = useState<{
    event: CalendarEvent;
    newStartLocal: Date;
    newEndLocal: Date;
    oldRangeLabel: string;
    newRangeLabel: string;
    externalAttendeeCount: number;
  } | null>(null);

  const [settingsOpen, setSettingsOpen] = useState(false);
  const [settingsTab, setSettingsTab] = useState<SettingsTab>("general");

  const [isDraggingIcs, setIsDraggingIcs] = useState(false);
  const [toasts, setToasts] = useState<ToastMessage[]>([]);

  const dismissToast = useCallback((id: string) => {
    setToasts((prev) => prev.filter((t) => t.id !== id));
  }, []);

  const pushToast = useCallback(
    (
      kind: ToastMessage["kind"],
      text: string,
      options?: ToastOptions,
    ) => {
      const id = `${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
      const durationMs =
        options?.durationMs ?? (options?.actionLabel ? 5500 : 4000);
      setToasts((prev) => [
        ...prev.slice(-2),
        {
          id,
          kind,
          text,
          actionLabel: options?.actionLabel,
          onAction: options?.onAction,
          durationMs,
        },
      ]);
      window.setTimeout(() => {
        setToasts((prev) => prev.filter((t) => t.id !== id));
      }, durationMs);
    },
    [],
  );

  const loadMetadata = useCallback(async () => {
    if (!isTauriRuntime()) return;
    try {
      const [accs, cals, appSettings, status] = await Promise.all([
        tauriApi.listAccounts(),
        tauriApi.listCalendars(),
        tauriApi.getAppSettings(),
        tauriApi.getSyncStatus(),
      ]);
      setAccounts(accs);
      setCalendars(cals.length > 0 ? cals : [PREVIEW_LOCAL_CALENDAR]);
      setSettings(appSettings);
      setSyncStatus(status);
    } catch (err) {
      pushToast("error", formatErrorMessage(err));
    }
  }, [pushToast]);

  const loadEventsInView = useCallback(async () => {
    if (!isTauriRuntime()) return;
    const range = getViewDateRange(view, selectedDate, settings.weekStartsOn);
    try {
      const list = await tauriApi.listEventsInRange(
        range.startUtc,
        range.endUtc,
      );
      setEvents(list);
    } catch (err) {
      pushToast("error", formatErrorMessage(err));
    }
  }, [view, selectedDate, settings.weekStartsOn, pushToast]);

  const loadUpcomingTodayEvents = useCallback(async () => {
    if (!isTauriRuntime()) return;
    const now = new Date();
    try {
      const list = await tauriApi.listEventsInRange(
        startOfDay(now).toISOString(),
        endOfDay(now).toISOString(),
      );
      setUpcomingTodayEvents(list);
    } catch {
      // Non-critical background poll
    }
  }, []);

  const refreshAfterMutation = useCallback(async () => {
    await Promise.all([loadEventsInView(), loadUpcomingTodayEvents()]);
  }, [loadEventsInView, loadUpcomingTodayEvents]);

  const handleRestoreSnapshots = useCallback(
    async (snapshots: CalendarEvent[], deleteEventIds: string[]) => {
      if (!isTauriRuntime()) {
        const deleteSet = new Set(deleteEventIds);
        const snapMap = new Map(snapshots.map((s) => [s.id, s]));
        setEvents((prev) => {
          const remaining = prev.filter(
            (ev) => !deleteSet.has(ev.id) && !snapMap.has(ev.id),
          );
          return [...remaining, ...snapshots];
        });
        return;
      }

      await tauriApi.restoreEventsSnapshot(snapshots, deleteEventIds);
      await refreshAfterMutation();
    },
    [refreshAfterMutation],
  );

  const undoManager = useUndoManager({
    onRestoreSnapshots: handleRestoreSnapshots,
    onAfterDeleteCommit: refreshAfterMutation,
    onError: (err) => {
      pushToast("error", formatErrorMessage(err));
    },
  });

  const handlePerformUndo = useCallback(async () => {
    const res = await undoManager.undo();
    if (res.performed) {
      pushToast(
        "info",
        res.wasGraceCancel
          ? "Eliminación deshecha."
          : `Deshecho: ${res.label ?? "acción"}`,
      );
    }
  }, [undoManager, pushToast]);

  const handlePerformRedo = useCallback(async () => {
    const res = await undoManager.redo();
    if (res.performed) {
      pushToast("info", `Rehecho: ${res.label ?? "acción"}`);
    }
  }, [undoManager, pushToast]);

  useEffect(() => {
    void loadMetadata();
  }, [loadMetadata]);

  useEffect(() => {
    void loadEventsInView();
  }, [loadEventsInView]);

  useEffect(() => {
    void loadUpcomingTodayEvents();
    const pollTimer = window.setInterval(() => {
      void loadUpcomingTodayEvents();
    }, 60_000);
    return () => window.clearInterval(pollTimer);
  }, [loadUpcomingTodayEvents]);

  useEffect(() => {
    const tickTimer = window.setInterval(() => {
      setNowTick(Date.now());
    }, 30_000);
    return () => window.clearInterval(tickTimer);
  }, []);

  const calendarMap = useMemo(
    () => new Map(calendars.map((c) => [c.id, c])),
    [calendars],
  );

  const defaultTargetCalendarId = useMemo(() => {
    if (
      settings.defaultCalendarId &&
      calendars.some(
        (c) => c.id === settings.defaultCalendarId && !c.isReadOnly,
      )
    ) {
      return settings.defaultCalendarId;
    }
    return (
      calendars.find((c) => !c.isReadOnly)?.id ??
      calendars[0]?.id ??
      "local-default"
    );
  }, [calendars, settings.defaultCalendarId]);

  // Listen to Tauri backend real-time events
  useEffect(() => {
    if (!isTauriRuntime()) return;

    const unlisteners: Array<() => void> = [];
    let cancelled = false;

    const bindListeners = async () => {
      try {
        const u1 = await tauriApi.onEventsUpdated(() => {
          void loadMetadata();
          void loadEventsInView();
          void loadUpcomingTodayEvents();
        });
        const u2 = await tauriApi.onSyncStatusChanged((payload) => {
          setSyncStatus(payload.status);
        });
        const u3 = await tauriApi.onAuthCompleted((payload) => {
          if (payload.success) {
            pushToast(
              "success",
              `Cuenta ${payload.account?.email ?? payload.provider} conectada.`,
            );
            void loadMetadata();
            void loadEventsInView();
            void loadUpcomingTodayEvents();
          } else {
            pushToast(
              "error",
              payload.error ?? "No se pudo completar la autenticación.",
            );
          }
        });
        const u4 = await tauriApi.onTrayQuickAdd(() => {
          setQuickEventAnchor({
            x: Math.max(80, window.innerWidth / 2 - 180),
            y: 56,
          });
          setQuickEventOpen(true);
        });

        if (cancelled) {
          u1();
          u2();
          u3();
          u4();
          return;
        }
        unlisteners.push(u1, u2, u3, u4);
      } catch {
        // Ignore outside Tauri
      }
    };

    void bindListeners();
    return () => {
      cancelled = true;
      for (const fn of unlisteners) fn();
    };
  }, [loadMetadata, loadEventsInView, loadUpcomingTodayEvents, pushToast]);

  // Global Tauri OS drag-and-drop listener for .ics files
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let unlisten: (() => void) | undefined;

    const setupDrop = async () => {
      try {
        unlisten = await getCurrentWebview().onDragDropEvent(async (ev) => {
          if (ev.payload.type === "enter") {
            const hasIcs = ev.payload.paths.some((p) =>
              p.toLowerCase().endsWith(".ics"),
            );
            if (hasIcs) setIsDraggingIcs(true);
          } else if (ev.payload.type === "leave") {
            setIsDraggingIcs(false);
          } else if (ev.payload.type === "drop") {
            setIsDraggingIcs(false);
            const icsPaths = ev.payload.paths.filter((p) =>
              p.toLowerCase().endsWith(".ics"),
            );
            for (const path of icsPaths) {
              try {
                const result = await tauriApi.importIcsFile(
                  path,
                  defaultTargetCalendarId,
                );
                pushToast(
                  "success",
                  `Importados ${result.importedCount} eventos (.ics).`,
                );
                void loadEventsInView();
                void loadUpcomingTodayEvents();
              } catch (err) {
                pushToast("error", formatErrorMessage(err));
              }
            }
          }
        });
      } catch {
        // Ignore if webview drag-drop event is unavailable
      }
    };

    void setupDrop();
    return () => {
      if (unlisten) unlisten();
    };
  }, [
    defaultTargetCalendarId,
    loadEventsInView,
    loadUpcomingTodayEvents,
    pushToast,
  ]);

  // Visible calendar filtering + pending delete grace-window filtering
  const visibleCalendarIds = useMemo(
    () => new Set(calendars.filter((c) => c.isVisible).map((c) => c.id)),
    [calendars],
  );

  const visibleEvents = useMemo(
    () =>
      events.filter((ev) => {
        if (undoManager.isEventHidden(ev)) return false;
        const linked =
          ev.linkedCalendarIds.length > 0
            ? ev.linkedCalendarIds
            : [ev.calendarId];
        return linked.some((id) => visibleCalendarIds.has(id));
      }),
    [events, visibleCalendarIds, undoManager],
  );

  const eventDayKeys = useMemo(() => {
    const keys = new Set<string>();
    for (const ev of visibleEvents) {
      const { start, end } = getEventLocalBounds(ev);
      if (start.getTime() > end.getTime()) continue;
      const days = eachDayOfInterval({ start, end });
      for (const d of days) {
        keys.add(format(d, "yyyy-MM-dd"));
      }
    }
    return keys;
  }, [visibleEvents]);

  const nextMeeting = useMemo<NextMeetingInfo | null>(() => {
    const source = isTauriRuntime() ? upcomingTodayEvents : events;
    const windowEndMs = nowTick + 30 * 60_000;

    const candidates = source
      .filter((ev) => {
        if (undoManager.isEventHidden(ev)) return false;
        if (ev.isAllDay || ev.status === "cancelled") return false;
        const linked =
          ev.linkedCalendarIds.length > 0
            ? ev.linkedCalendarIds
            : [ev.calendarId];
        if (!linked.some((id) => visibleCalendarIds.has(id))) return false;
        const startMs = new Date(ev.startUtc).getTime();
        const endMs = new Date(ev.endUtc).getTime();
        if (Number.isNaN(startMs) || Number.isNaN(endMs)) return false;
        return startMs <= windowEndMs && endMs > nowTick;
      })
      .sort((a, b) => {
        const aStart = new Date(a.startUtc).getTime();
        const bStart = new Date(b.startUtc).getTime();
        if (aStart !== bStart) return aStart - bStart;
        return new Date(a.endUtc).getTime() - new Date(b.endUtc).getTime();
      });

    const chosen = candidates[0];
    if (!chosen) return null;

    const startMs = new Date(chosen.startUtc).getTime();
    const diffMs = startMs - nowTick;
    const isInProgress = startMs <= nowTick;
    let statusLabel: string;
    if (isInProgress) {
      statusLabel = "Ahora";
    } else if (diffMs < 60_000) {
      statusLabel = "En <1 min";
    } else {
      statusLabel = `En ${Math.floor(diffMs / 60_000)} min`;
    }

    const { primaryColor } = resolveEventCalendars(chosen, calendarMap);

    return {
      event: chosen,
      calendarColor: primaryColor,
      statusLabel,
      isInProgress,
    };
  }, [
    upcomingTodayEvents,
    events,
    nowTick,
    undoManager,
    visibleCalendarIds,
    calendarMap,
  ]);

  // Navigation handlers
  const handleChangeView = useCallback((nextView: CalendarViewType) => {
    setNavDirection("fade");
    setView(nextView);
  }, []);

  const handlePrev = useCallback(() => {
    setNavDirection("backward");
    setSelectedDate((d) => {
      switch (view) {
        case "day":
          return subDays(d, 1);
        case "week":
          return subWeeks(d, 1);
        case "month":
          return subMonths(d, 1);
        case "year":
          return subYears(d, 1);
      }
    });
  }, [view]);

  const handleNext = useCallback(() => {
    setNavDirection("forward");
    setSelectedDate((d) => {
      switch (view) {
        case "day":
          return addDays(d, 1);
        case "week":
          return addWeeks(d, 1);
        case "month":
          return addMonths(d, 1);
        case "year":
          return addYears(d, 1);
      }
    });
  }, [view]);

  const handleToday = useCallback(() => {
    setNavDirection("fade");
    setSelectedDate(new Date());
  }, []);

  const handleTriggerSync = useCallback(async () => {
    if (!isTauriRuntime()) {
      pushToast("info", "Sincronización disponible en la app de escritorio.");
      return;
    }
    try {
      const status = await tauriApi.triggerSync();
      setSyncStatus(status);
      await loadMetadata();
      await refreshAfterMutation();
    } catch (err) {
      pushToast("error", formatErrorMessage(err));
    }
  }, [loadMetadata, pushToast, refreshAfterMutation]);

  const requestRecurrenceScope = useCallback(
    (mode: "update" | "delete", eventTitle: string) =>
      new Promise<RecurrenceScope | null>((resolve) => {
        setRecurrenceDialog({
          mode,
          eventTitle,
          resolve,
        });
      }),
    [],
  );

  const resolveEventsByMutationResult = useCallback(
    async (res: RecurrenceMutationResult): Promise<CalendarEvent[]> => {
      const idSet = new Set<string>([
        ...(res.primaryEvent ? [res.primaryEvent.id] : []),
        ...res.createdEventIds,
        ...res.modifiedEventIds,
      ]);
      const resolved: CalendarEvent[] = [];
      for (const id of idSet) {
        if (res.primaryEvent && res.primaryEvent.id === id) {
          resolved.push(res.primaryEvent);
          continue;
        }
        try {
          const fetched = await tauriApi.getEvent(id);
          resolved.push(fetched);
        } catch {
          // Row may have been deleted
        }
      }
      return resolved;
    },
    [],
  );

  const showUndoToast = useCallback(
    (message: string) => {
      pushToast("success", message, {
        actionLabel: "Deshacer",
        durationMs: 5500,
        onAction: () => {
          void handlePerformUndo();
        },
      });
    },
    [pushToast, handlePerformUndo],
  );

  const applyCreateEventWithUndo = useCallback(
    async (input: EventInput, actionLabel: string, toastMessage: string) => {
      if (!isTauriRuntime()) {
        const nowIso = new Date().toISOString();
        const linkedIds =
          input.targetCalendarIds.length > 0
            ? input.targetCalendarIds
            : [input.calendarId];
        const created: CalendarEvent = {
          id: `preview-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
          calendarId: input.calendarId,
          accountId: "local",
          remoteId: null,
          icalUid: null,
          etag: null,
          title: input.title,
          description: input.description,
          location: input.location,
          startUtc: input.startUtc,
          endUtc: input.endUtc,
          originalTimezone: input.originalTimezone,
          isAllDay: input.isAllDay,
          rrule: input.rrule,
          recurrenceId: null,
          exdates: [],
          status: "confirmed",
          meetingUrl: input.meetingUrl,
          meetingProvider: null,
          attendees: input.attendees,
          reminders: input.reminders,
          colorOverride: input.colorOverride,
          linkedCalendarIds: linkedIds,
          syncState: "synced",
          localUpdatedAt: nowIso,
          remoteUpdatedAt: null,
          createdAt: nowIso,
        };
        setEvents((prev) => [...prev, created]);
        undoManager.recordAction({
          label: actionLabel,
          beforeSnapshots: [],
          afterSnapshots: [created],
          createdEventIds: [created.id],
          deleteEventIdsOnRedo: [],
        });
        showUndoToast(toastMessage);
        return created;
      }

      const created = await tauriApi.upsertEventAcrossCalendars(null, input);
      await refreshAfterMutation();
      undoManager.recordAction({
        label: actionLabel,
        beforeSnapshots: [],
        afterSnapshots: [created],
        createdEventIds: [created.id],
        deleteEventIdsOnRedo: [],
      });
      showUndoToast(toastMessage);
      return created;
    },
    [refreshAfterMutation, undoManager, showUndoToast],
  );

  const applyUpdateEventWithUndo = useCallback(
    async (
      existingEvent: CalendarEvent,
      input: EventInput,
      actionLabel: string,
      toastMessage: string,
      recurrenceScope?: RecurrenceScope,
    ) => {
      if (!isTauriRuntime()) {
        const nowIso = new Date().toISOString();
        const linkedIds =
          input.targetCalendarIds.length > 0
            ? input.targetCalendarIds
            : [input.calendarId];
        const updated: CalendarEvent = {
          ...existingEvent,
          ...input,
          linkedCalendarIds: linkedIds,
          localUpdatedAt: nowIso,
        };
        setEvents((prev) =>
          prev.map((ev) => (ev.id === existingEvent.id ? updated : ev)),
        );
        undoManager.recordAction({
          label: actionLabel,
          beforeSnapshots: [existingEvent],
          afterSnapshots: [updated],
          createdEventIds: [],
          deleteEventIdsOnRedo: [],
        });
        showUndoToast(toastMessage);
        return;
      }

      if (recurrenceScope) {
        const occUtc = existingEvent.recurrenceId ?? existingEvent.startUtc;
        const res = await tauriApi.updateRecurringEvent(
          existingEvent.id,
          occUtc,
          recurrenceScope,
          input,
        );
        const afterSnapshots = await resolveEventsByMutationResult(res);
        const afterIds = new Set(afterSnapshots.map((s) => s.id));
        const deleteEventIdsOnRedo = res.previousSnapshots
          .map((s) => s.id)
          .filter((id) => !afterIds.has(id));
        await refreshAfterMutation();
        undoManager.recordAction({
          label: actionLabel,
          beforeSnapshots: res.previousSnapshots,
          afterSnapshots,
          createdEventIds: res.createdEventIds,
          deleteEventIdsOnRedo,
        });
        showUndoToast(toastMessage);
        return;
      }

      const beforeSnapshot = await tauriApi
        .getEvent(existingEvent.id)
        .catch(() => existingEvent);
      const updated = await tauriApi.upsertEventAcrossCalendars(
        existingEvent.id,
        input,
      );
      await refreshAfterMutation();
      undoManager.recordAction({
        label: actionLabel,
        beforeSnapshots: [beforeSnapshot],
        afterSnapshots: [updated],
        createdEventIds: [],
        deleteEventIdsOnRedo: [],
      });
      showUndoToast(toastMessage);
    },
    [
      refreshAfterMutation,
      resolveEventsByMutationResult,
      showUndoToast,
      undoManager,
    ],
  );

  // Event CRUD handlers
  const handleSaveEvent = useCallback(
    async (
      input: EventInput,
      existingEvent?: CalendarEvent,
    ): Promise<boolean> => {
      try {
        if (existingEvent) {
          let scope: RecurrenceScope | undefined;
          if (existingEvent.rrule) {
            const chosen = await requestRecurrenceScope(
              "update",
              existingEvent.title,
            );
            if (!chosen) return false;
            scope = chosen;
          }
          await applyUpdateEventWithUndo(
            existingEvent,
            input,
            "Editar evento",
            "Evento actualizado.",
            scope,
          );
          return true;
        }

        await applyCreateEventWithUndo(
          input,
          "Crear evento",
          "Evento creado.",
        );
        return true;
      } catch (err) {
        pushToast("error", formatErrorMessage(err));
        return false;
      }
    },
    [
      applyCreateEventWithUndo,
      applyUpdateEventWithUndo,
      pushToast,
      requestRecurrenceScope,
    ],
  );

  const handleDeleteEvent = useCallback(
    async (event: CalendarEvent): Promise<boolean> => {
      const occUtc = event.recurrenceId ?? event.startUtc;
      let scope: RecurrenceScope | undefined;

      if (event.rrule) {
        const chosen = await requestRecurrenceScope("delete", event.title);
        if (!chosen) return false;
        scope = chosen;
      }

      const occMs = new Date(occUtc).getTime();
      const predicate = (ev: CalendarEvent): boolean => {
        if (ev.id !== event.id) return false;
        if (!scope || scope === "allEvents") return true;
        const evOcc = ev.recurrenceId ?? ev.startUtc;
        if (scope === "singleOccurrence") {
          return evOcc === occUtc;
        }
        return new Date(evOcc).getTime() >= occMs;
      };

      const token = undoManager.scheduleDelete({
        label: "Eliminar evento",
        predicate,
        commit: async (): Promise<DeleteCommitResult> => {
          if (!isTauriRuntime()) {
            setEvents((prev) => prev.filter((ev) => !predicate(ev)));
            return {
              beforeSnapshots: [event],
              afterSnapshots: [],
              createdEventIds: [],
              deleteEventIdsOnRedo: [event.id],
            };
          }

          if (scope) {
            const res = await tauriApi.deleteRecurringEvent(
              event.id,
              occUtc,
              scope,
            );
            const afterSnapshots = await resolveEventsByMutationResult(res);
            const afterIds = new Set(afterSnapshots.map((s) => s.id));
            const deleteEventIdsOnRedo = res.previousSnapshots
              .map((s) => s.id)
              .filter((id) => !afterIds.has(id));
            return {
              beforeSnapshots: res.previousSnapshots,
              afterSnapshots,
              createdEventIds: res.createdEventIds,
              deleteEventIdsOnRedo,
            };
          }

          const snapshot = await tauriApi
            .getEvent(event.id)
            .catch(() => event);
          await tauriApi.deleteEvent(event.id);
          return {
            beforeSnapshots: [snapshot],
            afterSnapshots: [],
            createdEventIds: [],
            deleteEventIdsOnRedo: [snapshot.id],
          };
        },
      });

      setSelectedEvent((curr) =>
        curr && curr.id === event.id ? null : curr,
      );

      pushToast(
        "info",
        scope
          ? "Evento periódico eliminado."
          : "Evento eliminado.",
        {
          actionLabel: "Deshacer",
          durationMs: 5200,
          onAction: () => {
            const restored = undoManager.cancelPendingDeleteByToken(token);
            if (restored) {
              pushToast("info", "Eliminación deshecha.");
            } else {
              void handlePerformUndo();
            }
          },
        },
      );

      return true;
    },
    [
      handlePerformUndo,
      pushToast,
      requestRecurrenceScope,
      resolveEventsByMutationResult,
      undoManager,
    ],
  );

  // Direct Grid Move & Resize
  const executeGridTimeMutation = useCallback(
    async (
      event: CalendarEvent,
      newStartLocal: Date,
      newEndLocal: Date,
      label: string,
    ) => {
      const input = buildEventInputFromEvent(event, {
        startUtc: newStartLocal.toISOString(),
        endUtc: newEndLocal.toISOString(),
      });

      try {
        if (event.rrule) {
          await applyUpdateEventWithUndo(
            event,
            input,
            label,
            `${label}.`,
            "singleOccurrence",
          );
        } else {
          await applyUpdateEventWithUndo(
            event,
            input,
            label,
            `${label}.`,
          );
        }
      } catch (err) {
        pushToast("error", formatErrorMessage(err));
      }
    },
    [applyUpdateEventWithUndo, pushToast],
  );

  const handleGridMoveOrResize = useCallback(
    (
      event: CalendarEvent,
      newStartLocal: Date,
      newEndLocal: Date,
      label: string,
    ) => {
      const perm = getEventGridEditPermission(event, calendarMap, accounts);
      if (!perm.canDrag) return;

      if (perm.requiresConfirm) {
        const oldStartLocal = parseUtcToLocal(event.startUtc);
        const oldEndLocal = parseUtcToLocal(event.endUtc);
        setRescheduleConfirm({
          event,
          newStartLocal,
          newEndLocal,
          oldRangeLabel: formatLocalRangeLabel(
            oldStartLocal,
            oldEndLocal,
            settings.dateFormat,
            settings.use24hTime,
          ),
          newRangeLabel: formatLocalRangeLabel(
            newStartLocal,
            newEndLocal,
            settings.dateFormat,
            settings.use24hTime,
          ),
          externalAttendeeCount: countExternalAttendees(event, accounts),
        });
        return;
      }

      void executeGridTimeMutation(event, newStartLocal, newEndLocal, label);
    },
    [
      accounts,
      calendarMap,
      executeGridTimeMutation,
      settings.dateFormat,
      settings.use24hTime,
    ],
  );

  const handleMoveEvent = useCallback(
    (event: CalendarEvent, newStartLocal: Date, newEndLocal: Date) => {
      handleGridMoveOrResize(event, newStartLocal, newEndLocal, "Evento movido");
    },
    [handleGridMoveOrResize],
  );

  const handleResizeEvent = useCallback(
    (event: CalendarEvent, startLocal: Date, newEndLocal: Date) => {
      handleGridMoveOrResize(
        event,
        startLocal,
        newEndLocal,
        "Duración actualizada",
      );
    },
    [handleGridMoveOrResize],
  );

  // Copy / Paste / Duplicate / Change Calendar
  const handleCopyEvent = useCallback(
    (event: CalendarEvent) => {
      setCopiedEvent(event);
      setSelectedEvent(event);
      pushToast("info", `«${event.title || "Evento"}» copiado.`);
    },
    [pushToast],
  );

  const buildPasteInput = useCallback(
    (source: CalendarEvent, targetStartLocal: Date): EventInput => {
      const sourceCal = calendarMap.get(source.calendarId);
      const targetCalendarId =
        sourceCal && !sourceCal.isReadOnly
          ? sourceCal.id
          : defaultTargetCalendarId;

      if (source.isAllDay) {
        const origStart = parseAllDayStart(source.startUtc);
        const origIncEnd = parseAllDayInclusiveEnd(
          source.startUtc,
          source.endUtc,
        );
        const spanDays = Math.max(
          0,
          Math.round(
            (origIncEnd.getTime() - origStart.getTime()) / (24 * 60 * 60_000),
          ),
        );
        const targetEnd = addDays(targetStartLocal, spanDays);
        const { startUtc, endUtc } = localInputsToUtcRange(
          toDateInputValue(targetStartLocal),
          "00:00",
          toDateInputValue(targetEnd),
          "23:59",
          true,
        );
        return buildEventInputFromEvent(source, {
          calendarId: targetCalendarId,
          targetCalendarIds: [targetCalendarId],
          startUtc,
          endUtc,
          rrule: null,
          attendees: [],
        });
      }

      const origStart = parseUtcToLocal(source.startUtc);
      const origEnd = parseUtcToLocal(source.endUtc);
      const durationMs = Math.max(
        15 * 60_000,
        origEnd.getTime() - origStart.getTime(),
      );
      const newEndLocal = new Date(targetStartLocal.getTime() + durationMs);

      return buildEventInputFromEvent(source, {
        calendarId: targetCalendarId,
        targetCalendarIds: [targetCalendarId],
        startUtc: targetStartLocal.toISOString(),
        endUtc: newEndLocal.toISOString(),
        rrule: null,
        attendees: [],
      });
    },
    [calendarMap, defaultTargetCalendarId],
  );

  const handleDuplicateEvent = useCallback(
    async (event: CalendarEvent) => {
      const sourceCal = calendarMap.get(event.calendarId);
      const targetCalendarId =
        sourceCal && !sourceCal.isReadOnly
          ? sourceCal.id
          : defaultTargetCalendarId;
      const input = buildEventInputFromEvent(event, {
        calendarId: targetCalendarId,
        targetCalendarIds: [targetCalendarId],
        rrule: null,
        attendees: [],
      });
      try {
        await applyCreateEventWithUndo(
          input,
          "Duplicar evento",
          "Evento duplicado.",
        );
      } catch (err) {
        pushToast("error", formatErrorMessage(err));
      }
    },
    [
      applyCreateEventWithUndo,
      calendarMap,
      defaultTargetCalendarId,
      pushToast,
    ],
  );

  const handlePasteAtSlot = useCallback(
    async (targetStartLocal: Date) => {
      if (!copiedEvent) return;
      const input = buildPasteInput(copiedEvent, targetStartLocal);
      try {
        await applyCreateEventWithUndo(input, "Pegar evento", "Evento pegado.");
      } catch (err) {
        pushToast("error", formatErrorMessage(err));
      }
    },
    [applyCreateEventWithUndo, buildPasteInput, copiedEvent, pushToast],
  );

  const handleChangeEventCalendar = useCallback(
    async (event: CalendarEvent, targetCalendarId: string) => {
      const input = buildEventInputFromEvent(event, {
        calendarId: targetCalendarId,
        targetCalendarIds: [targetCalendarId],
      });
      try {
        let scope: RecurrenceScope | undefined;
        if (event.rrule) {
          const chosen = await requestRecurrenceScope("update", event.title);
          if (!chosen) return;
          scope = chosen;
        }
        await applyUpdateEventWithUndo(
          event,
          input,
          "Cambiar calendario",
          "Calendario actualizado.",
          scope,
        );
      } catch (err) {
        pushToast("error", formatErrorMessage(err));
      }
    },
    [applyUpdateEventWithUndo, pushToast, requestRecurrenceScope],
  );

  const handleOpenMeetingUrl = useCallback(async (url: string) => {
    const trimmed = url.trim();
    if (!trimmed || !/^https?:\/\//i.test(trimmed)) return;
    if (isTauriRuntime()) {
      await tauriApi.openExternalUrl(trimmed);
    } else {
      window.open(trimmed, "_blank", "noopener,noreferrer");
    }
  }, []);

  const hasOpenModalOrPopover = Boolean(
    eventPopover ||
      quickEventOpen ||
      settingsOpen ||
      recurrenceDialog ||
      rescheduleConfirm,
  );

  const isInteractionBlocked = Boolean(
    hasOpenModalOrPopover || contextMenu || searchOpen,
  );

  // Keyboard shortcuts
  const shortcutHandlers = useMemo(
    () => ({
      onQuickEvent: () => {
        setQuickEventAnchor({
          x: Math.max(80, window.innerWidth / 2 - 180),
          y: 56,
        });
        setQuickEventOpen(true);
      },
      onGoToday: handleToday,
      onChangeView: handleChangeView,
      onFocusSearch: () => {
        searchInputRef.current?.focus();
        searchInputRef.current?.select();
        setSearchOpen(true);
      },
      onTriggerSync: () => {
        void handleTriggerSync();
      },
      onEscape: () => {
        setContextMenu(null);
        setQuickEventOpen(false);
        setEventPopover(null);
        setSearchOpen(false);
        setSettingsOpen(false);
      },
      onUndo: () => {
        if (hasOpenModalOrPopover) return;
        void handlePerformUndo();
      },
      onRedo: () => {
        if (hasOpenModalOrPopover) return;
        void handlePerformRedo();
      },
      onCopy: () => {
        if (hasOpenModalOrPopover || !selectedEvent) return;
        handleCopyEvent(selectedEvent);
      },
      onPaste: () => {
        if (hasOpenModalOrPopover || !copiedEvent) return;
        const baseStart = copiedEvent.isAllDay
          ? new Date(
              selectedDate.getFullYear(),
              selectedDate.getMonth(),
              selectedDate.getDate(),
              9,
              0,
              0,
              0,
            )
          : (() => {
              const orig = parseUtcToLocal(copiedEvent.startUtc);
              return new Date(
                selectedDate.getFullYear(),
                selectedDate.getMonth(),
                selectedDate.getDate(),
                orig.getHours(),
                orig.getMinutes(),
                0,
                0,
              );
            })();
        void handlePasteAtSlot(baseStart);
      },
      onPrevPeriod: handlePrev,
      onNextPeriod: handleNext,
      canNavigateArrows: !isInteractionBlocked,
    }),
    [
      handleToday,
      handleChangeView,
      handleTriggerSync,
      hasOpenModalOrPopover,
      isInteractionBlocked,
      handlePerformUndo,
      handlePerformRedo,
      selectedEvent,
      handleCopyEvent,
      copiedEvent,
      selectedDate,
      handlePasteAtSlot,
      handlePrev,
      handleNext,
    ],
  );

  useKeyboardShortcuts(shortcutHandlers);

  // Calendar CRUD handlers
  const handleToggleCalendarVisibility = async (cal: Calendar) => {
    const nextVisible = !cal.isVisible;
    setCalendars((prev) =>
      prev.map((c) =>
        c.id === cal.id ? { ...c, isVisible: nextVisible } : c,
      ),
    );
    if (!isTauriRuntime()) return;
    try {
      const updated = await tauriApi.updateCalendar(cal.id, {
        name: null,
        color: null,
        isVisible: nextVisible,
      });
      setCalendars((prev) =>
        prev.map((c) => (c.id === updated.id ? updated : c)),
      );
    } catch (err) {
      pushToast("error", formatErrorMessage(err));
      void loadMetadata();
    }
  };

  const handleChangeCalendarColor = async (cal: Calendar, color: string) => {
    setCalendars((prev) =>
      prev.map((c) => (c.id === cal.id ? { ...c, color } : c)),
    );
    if (!isTauriRuntime()) return;
    try {
      const updated = await tauriApi.updateCalendar(cal.id, {
        name: null,
        color,
        isVisible: null,
      });
      setCalendars((prev) =>
        prev.map((c) => (c.id === updated.id ? updated : c)),
      );
    } catch (err) {
      pushToast("error", formatErrorMessage(err));
      void loadMetadata();
    }
  };

  const handleCreateLocalCalendar = async (name: string, color: string) => {
    if (!isTauriRuntime()) {
      const localCal: Calendar = {
        ...PREVIEW_LOCAL_CALENDAR,
        id: `local-${Date.now()}`,
        name,
        color,
        isPrimary: false,
      };
      setCalendars((prev) => [...prev, localCal]);
      return;
    }
    try {
      const created = await tauriApi.createLocalCalendar({ name, color });
      setCalendars((prev) => [...prev, created]);
      pushToast("success", `Calendario "${created.name}" creado.`);
    } catch (err) {
      pushToast("error", formatErrorMessage(err));
    }
  };

  const handleDeleteLocalCalendar = async (calendarId: string) => {
    if (!isTauriRuntime()) {
      setCalendars((prev) => prev.filter((c) => c.id !== calendarId));
      return;
    }
    try {
      await tauriApi.deleteLocalCalendar(calendarId);
      setCalendars((prev) => prev.filter((c) => c.id !== calendarId));
      setEvents((prev) => prev.filter((e) => e.calendarId !== calendarId));
      setUpcomingTodayEvents((prev) =>
        prev.filter((e) => e.calendarId !== calendarId),
      );
      pushToast("success", "Calendario eliminado.");
    } catch (err) {
      pushToast("error", formatErrorMessage(err));
    }
  };

  const handleExportCalendarIcs = async (cal: Calendar) => {
    if (!isTauriRuntime()) {
      pushToast(
        "info",
        "La exportación .ics requiere la app de escritorio Chronos.",
      );
      return;
    }
    try {
      const ics = await tauriApi.exportCalendarIcs(cal.id);
      downloadIcsContent(`${cal.name}.ics`, ics);
      pushToast("success", `Exportado "${cal.name}.ics".`);
    } catch (err) {
      pushToast("error", formatErrorMessage(err));
    }
  };

  const handleImportIcsFile = async (filePath: string, calendarId: string) => {
    if (!isTauriRuntime()) {
      pushToast(
        "info",
        "La importación .ics requiere la app de escritorio Chronos.",
      );
      return;
    }
    try {
      const res = await tauriApi.importIcsFile(filePath, calendarId);
      pushToast(
        "success",
        `Importados ${res.importedCount} eventos (${res.skippedCount} omitidos).`,
      );
      await refreshAfterMutation();
    } catch (err) {
      pushToast("error", formatErrorMessage(err));
    }
  };

  const handleImportIcsContent = async (
    icsContent: string,
    calendarId: string,
  ) => {
    if (!isTauriRuntime()) {
      pushToast(
        "info",
        "La importación .ics requiere la app de escritorio Chronos.",
      );
      return;
    }
    try {
      const res = await tauriApi.importIcsContent(icsContent, calendarId);
      pushToast(
        "success",
        `Importados ${res.importedCount} eventos (${res.skippedCount} omitidos).`,
      );
      await refreshAfterMutation();
    } catch (err) {
      pushToast("error", formatErrorMessage(err));
    }
  };

  const handleExportEventIcs = useCallback(
    async (event: CalendarEvent) => {
      if (!isTauriRuntime()) {
        pushToast(
          "info",
          "La exportación .ics requiere la app de escritorio Chronos.",
        );
        return;
      }
      try {
        const ics = await tauriApi.exportEventIcs(event.id);
        downloadIcsContent(`${event.title || "evento"}.ics`, ics);
        pushToast("success", "Evento exportado en formato .ics.");
      } catch (err) {
        pushToast("error", formatErrorMessage(err));
      }
    },
    [pushToast],
  );

  // HTML5 Drag & Drop fallback for .ics files
  const handleShellDragOver = (e: DragEvent<HTMLDivElement>) => {
    if (e.dataTransfer.types.includes("Files")) {
      e.preventDefault();
      setIsDraggingIcs(true);
    }
  };

  const handleShellDragLeave = (e: DragEvent<HTMLDivElement>) => {
    if (e.currentTarget === e.target) {
      setIsDraggingIcs(false);
    }
  };

  const handleShellDrop = async (e: DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    setIsDraggingIcs(false);
    const files = Array.from(e.dataTransfer.files).filter((f) =>
      f.name.toLowerCase().endsWith(".ics"),
    );
    for (const file of files) {
      const text = await file.text();
      await handleImportIcsContent(text, defaultTargetCalendarId);
    }
  };

  const handleCreateRange = useCallback(
    (startLocal: Date, endLocal: Date, anchor: PopoverAnchor) => {
      const draft: EventDraft = {
        title: "",
        calendarId: defaultTargetCalendarId,
        startLocal,
        endLocal,
        isAllDay: false,
        location: "",
        meetingUrl: "",
        description: "",
        rrule: null,
        reminderMinutes: settings.defaultReminderMinutes,
      };
      setContextMenu(null);
      setQuickEventOpen(false);
      setEventPopover({
        sessionId: nextPopoverSessionId(),
        mode: "create",
        anchor,
        draft,
      });
    },
    [
      defaultTargetCalendarId,
      settings.defaultReminderMinutes,
      nextPopoverSessionId,
    ],
  );

  const handleCreateAtSlot = useCallback(
    (startLocal: Date, anchor: PopoverAnchor) => {
      const endLocal = new Date(startLocal.getTime() + 60 * 60 * 1000);
      handleCreateRange(startLocal, endLocal, anchor);
    },
    [handleCreateRange],
  );

  const handleDraftChange = useCallback((patch: LiveDraftPatch) => {
    setEventPopover((prev) => {
      if (!prev || prev.mode !== "create" || !prev.draft) return prev;
      const d = prev.draft;
      if (
        d.title === patch.title &&
        d.calendarId === patch.calendarId &&
        d.isAllDay === patch.isAllDay &&
        d.startLocal.getTime() === patch.startLocal.getTime() &&
        d.endLocal.getTime() === patch.endLocal.getTime()
      ) {
        return prev;
      }
      return {
        ...prev,
        draft: {
          ...d,
          ...patch,
        },
      };
    });
  }, []);

  const handleDraftAnchorUpdate = useCallback((anchor: PopoverAnchor) => {
    setEventPopover((prev) => {
      if (!prev || prev.mode !== "create") return prev;
      return {
        ...prev,
        anchor,
      };
    });
  }, []);

  const handleSelectEvent = useCallback(
    (event: CalendarEvent, anchor: PopoverAnchor) => {
      setContextMenu(null);
      setQuickEventOpen(false);
      setSelectedEvent(event);
      setEventPopover({
        sessionId: nextPopoverSessionId(),
        mode: "edit",
        anchor,
        event,
      });
    },
    [nextPopoverSessionId],
  );

  const handleFocusEvent = useCallback((event: CalendarEvent) => {
    setSelectedEvent(event);
  }, []);

  const handleEventContextMenu = useCallback(
    (event: CalendarEvent, clientX: number, clientY: number) => {
      setQuickEventOpen(false);
      setSelectedEvent(event);
      setContextMenu({
        kind: "event",
        x: clientX,
        y: clientY,
        event,
      });
    },
    [],
  );

  const handleSlotContextMenu = useCallback(
    (startLocal: Date, endLocal: Date, clientX: number, clientY: number) => {
      setQuickEventOpen(false);
      setContextMenu({
        kind: "slot",
        x: clientX,
        y: clientY,
        startLocal,
        endLocal,
      });
    },
    [],
  );

  const handleUpdateSettings = async (next: AppSettings) => {
    setSettings(next);
    if (!isTauriRuntime()) return;
    try {
      const saved = await tauriApi.updateAppSettings(next);
      setSettings(saved);
    } catch (err) {
      pushToast("error", formatErrorMessage(err));
    }
  };

  const handleDisconnectAccount = async (accountId: string) => {
    if (!isTauriRuntime()) {
      pushToast(
        "info",
        "Gestión de cuentas disponible en la app de escritorio Chronos.",
      );
      return;
    }
    try {
      await tauriApi.disconnectAccount(accountId);
      pushToast("success", "Cuenta desconectada.");
      await loadMetadata();
      await refreshAfterMutation();
    } catch (err) {
      pushToast("error", formatErrorMessage(err));
    }
  };

  const selectedEventKey = selectedEvent ? getEventKey(selectedEvent) : null;

  const periodLabel = formatPeriodTitle(
    view,
    selectedDate,
    settings.weekStartsOn,
  );

  const viewTransitionKey = `${view}-${periodLabel}`;
  const viewTransitionClass =
    navDirection === "forward"
      ? "animate-view-forward"
      : navDirection === "backward"
        ? "animate-view-backward"
        : "animate-view-fade";

  return (
    <div
      onDragOver={handleShellDragOver}
      onDragLeave={handleShellDragLeave}
      onDrop={(e) => void handleShellDrop(e)}
      className="relative flex h-screen w-screen flex-col overflow-hidden rounded-xl border border-black/[0.10] bg-white/90 text-neutral-900 shadow-2xl dark:border-white/[0.10] dark:bg-neutral-950/90 dark:text-neutral-100"
    >
      <TopBar
        sidebarOpen={sidebarOpen}
        onToggleSidebar={() => setSidebarOpen((v) => !v)}
        view={view}
        onChangeView={handleChangeView}
        periodLabel={periodLabel}
        onPrev={handlePrev}
        onToday={handleToday}
        onNext={handleNext}
        onOpenQuickEvent={(rect) => {
          setContextMenu(null);
          setEventPopover(null);
          setQuickEventAnchor({ x: rect.left, y: rect.bottom });
          setQuickEventOpen((v) => !v);
        }}
        syncStatus={syncStatus}
        onTriggerSync={() => void handleTriggerSync()}
        searchInputRef={searchInputRef}
        searchQuery={searchQuery}
        onSearchQueryChange={setSearchQuery}
        searchOpen={searchOpen}
        onSearchOpenChange={setSearchOpen}
        calendars={calendars}
        dateFormat={settings.dateFormat}
        use24hTime={settings.use24hTime}
        fallbackEvents={events}
        onSelectSearchEvent={(ev) => {
          const eventDate = ev.isAllDay
            ? parseAllDayStart(ev.startUtc)
            : parseUtcToLocal(ev.startUtc);
          if (!Number.isNaN(eventDate.getTime())) {
            setSelectedDate(eventDate);
          }
          setSelectedEvent(ev);
          setEventPopover({
            sessionId: nextPopoverSessionId(),
            mode: "edit",
            anchor: {
              x: Math.max(120, window.innerWidth / 2 - 196),
              y: 120,
            },
            event: ev,
          });
        }}
        nextMeeting={nextMeeting}
        onSelectNextMeeting={(ev, anchor) => {
          const eventDate = ev.isAllDay
            ? parseAllDayStart(ev.startUtc)
            : parseUtcToLocal(ev.startUtc);
          if (!Number.isNaN(eventDate.getTime())) {
            setSelectedDate(eventDate);
          }
          handleSelectEvent(ev, anchor);
        }}
        onJoinMeeting={(url) => void handleOpenMeetingUrl(url)}
        onOpenSettings={() => {
          setSettingsTab("general");
          setSettingsOpen(true);
        }}
      />

      <div className="flex min-h-0 flex-1 overflow-hidden">
        <Sidebar
          isOpen={sidebarOpen}
          selectedDate={selectedDate}
          weekStartsOn={settings.weekStartsOn}
          eventDayKeys={eventDayKeys}
          onSelectDate={(d) => {
            setNavDirection("fade");
            setSelectedDate(d);
          }}
          accounts={accounts}
          calendars={calendars}
          onToggleCalendarVisibility={(c) =>
            void handleToggleCalendarVisibility(c)
          }
          onChangeCalendarColor={(c, color) =>
            void handleChangeCalendarColor(c, color)
          }
          onCreateLocalCalendar={handleCreateLocalCalendar}
          onDeleteLocalCalendar={handleDeleteLocalCalendar}
          onExportCalendarIcs={handleExportCalendarIcs}
          onImportIcsFile={handleImportIcsFile}
          onImportIcsContent={handleImportIcsContent}
          onOpenSettingsAccounts={() => {
            setSettingsTab("accounts");
            setSettingsOpen(true);
          }}
        />

        <main className="min-w-0 flex-1 overflow-hidden">
          <div
            key={viewTransitionKey}
            className={`h-full w-full ${viewTransitionClass}`}
          >
            {view === "day" && (
              <DayView
                date={selectedDate}
                events={visibleEvents}
                calendars={calendars}
                accounts={accounts}
                defaultCalendarId={defaultTargetCalendarId}
                draftEvent={
                  eventPopover?.mode === "create"
                    ? (eventPopover.draft ?? null)
                    : null
                }
                selectedEventKey={selectedEventKey}
                isPopoverOpen={eventPopover !== null}
                dateFormat={settings.dateFormat}
                use24hTime={settings.use24hTime}
                isDark={isDark}
                isInteractionBlocked={isInteractionBlocked}
                onPrevPeriod={handlePrev}
                onNextPeriod={handleNext}
                onSelectEvent={handleSelectEvent}
                onFocusEvent={handleFocusEvent}
                onCreateRange={handleCreateRange}
                onMoveEvent={handleMoveEvent}
                onResizeEvent={handleResizeEvent}
                onEventContextMenu={handleEventContextMenu}
                onSlotContextMenu={handleSlotContextMenu}
                onDraftAnchorUpdate={handleDraftAnchorUpdate}
              />
            )}

            {view === "week" && (
              <WeekView
                date={selectedDate}
                events={visibleEvents}
                calendars={calendars}
                accounts={accounts}
                defaultCalendarId={defaultTargetCalendarId}
                draftEvent={
                  eventPopover?.mode === "create"
                    ? (eventPopover.draft ?? null)
                    : null
                }
                selectedEventKey={selectedEventKey}
                isPopoverOpen={eventPopover !== null}
                weekStartsOn={settings.weekStartsOn}
                use24hTime={settings.use24hTime}
                isDark={isDark}
                isInteractionBlocked={isInteractionBlocked}
                onPrevPeriod={handlePrev}
                onNextPeriod={handleNext}
                onSelectEvent={handleSelectEvent}
                onFocusEvent={handleFocusEvent}
                onCreateRange={handleCreateRange}
                onMoveEvent={handleMoveEvent}
                onResizeEvent={handleResizeEvent}
                onEventContextMenu={handleEventContextMenu}
                onSlotContextMenu={handleSlotContextMenu}
                onDraftAnchorUpdate={handleDraftAnchorUpdate}
              />
            )}

            {view === "month" && (
              <MonthView
                date={selectedDate}
                events={visibleEvents}
                calendars={calendars}
                selectedEventKey={selectedEventKey}
                weekStartsOn={settings.weekStartsOn}
                use24hTime={settings.use24hTime}
                isDark={isDark}
                isInteractionBlocked={isInteractionBlocked}
                onPrevPeriod={handlePrev}
                onNextPeriod={handleNext}
                onSelectEvent={handleSelectEvent}
                onFocusEvent={handleFocusEvent}
                onEventContextMenu={handleEventContextMenu}
                onCreateAtSlot={handleCreateAtSlot}
              />
            )}

            {view === "year" && (
              <YearView
                date={selectedDate}
                events={visibleEvents}
                weekStartsOn={settings.weekStartsOn}
                isInteractionBlocked={isInteractionBlocked}
                onPrevPeriod={handlePrev}
                onNextPeriod={handleNext}
                onSelectMonth={(monthDate) => {
                  setNavDirection("fade");
                  setSelectedDate(monthDate);
                  setView("month");
                }}
                onSelectDay={(dayDate) => {
                  setNavDirection("fade");
                  setSelectedDate(dayDate);
                  setView("day");
                }}
              />
            )}
          </div>
        </main>
      </div>

      {/* Quick Event Popover */}
      <QuickEventPopover
        isOpen={quickEventOpen}
        anchor={quickEventAnchor}
        calendars={calendars}
        defaultCalendarId={settings.defaultCalendarId}
        defaultReminderMinutes={settings.defaultReminderMinutes}
        dateFormat={settings.dateFormat}
        referenceDate={selectedDate}
        onCreateImmediate={async (input) => {
          await handleSaveEvent(input);
        }}
        onExpandToDetails={(draft, anchor) => {
          setQuickEventOpen(false);
          setEventPopover({
            sessionId: nextPopoverSessionId(),
            mode: "create",
            anchor,
            draft,
          });
        }}
        onClose={() => setQuickEventOpen(false)}
      />

      {/* Full Floating Event Popover */}
      <EventPopover
        state={eventPopover}
        accounts={accounts}
        calendars={calendars}
        defaultReminderMinutes={settings.defaultReminderMinutes}
        dateFormat={settings.dateFormat}
        use24hTime={settings.use24hTime}
        weekStartsOn={settings.weekStartsOn}
        onDraftChange={handleDraftChange}
        onSave={handleSaveEvent}
        onDelete={handleDeleteEvent}
        onExportIcs={handleExportEventIcs}
        onClose={() => setEventPopover(null)}
      />

      {/* Grid Right-Click Context Menu */}
      <GridContextMenu
        state={contextMenu}
        calendars={calendars}
        accounts={accounts}
        hasCopiedEvent={copiedEvent !== null}
        onClose={() => setContextMenu(null)}
        onEditEvent={(ev) => {
          setEventPopover({
            sessionId: nextPopoverSessionId(),
            mode: "edit",
            anchor: {
              x: contextMenu?.x ?? Math.max(120, window.innerWidth / 2 - 196),
              y: contextMenu?.y ?? 140,
            },
            event: ev,
          });
        }}
        onJoinMeeting={(url) => void handleOpenMeetingUrl(url)}
        onDuplicateEvent={(ev) => void handleDuplicateEvent(ev)}
        onCopyEvent={handleCopyEvent}
        onChangeEventCalendar={(ev, calendarId) =>
          void handleChangeEventCalendar(ev, calendarId)
        }
        onExportEventIcs={(ev) => void handleExportEventIcs(ev)}
        onDeleteEvent={(ev) => void handleDeleteEvent(ev)}
        onCreateAtSlot={(startLocal, endLocal) => {
          handleCreateRange(startLocal, endLocal, {
            x: contextMenu?.x ?? 240,
            y: contextMenu?.y ?? 160,
          });
        }}
        onPasteAtSlot={(startLocal) => void handlePasteAtSlot(startLocal)}
      />

      {/* Recurring Scope Prompt */}
      <RecurrenceScopeDialog
        isOpen={recurrenceDialog !== null}
        mode={recurrenceDialog?.mode ?? "update"}
        eventTitle={recurrenceDialog?.eventTitle ?? ""}
        onSelect={(scope) => {
          const pending = recurrenceDialog;
          setRecurrenceDialog(null);
          pending?.resolve(scope);
        }}
        onCancel={() => {
          const pending = recurrenceDialog;
          setRecurrenceDialog(null);
          pending?.resolve(null);
        }}
      />

      {/* External Attendees Reschedule Confirmation */}
      <ConfirmRescheduleDialog
        isOpen={rescheduleConfirm !== null}
        eventTitle={rescheduleConfirm?.event.title ?? ""}
        oldRangeLabel={rescheduleConfirm?.oldRangeLabel ?? ""}
        newRangeLabel={rescheduleConfirm?.newRangeLabel ?? ""}
        externalAttendeeCount={rescheduleConfirm?.externalAttendeeCount ?? 0}
        onConfirm={() => {
          const pending = rescheduleConfirm;
          setRescheduleConfirm(null);
          if (pending) {
            void executeGridTimeMutation(
              pending.event,
              pending.newStartLocal,
              pending.newEndLocal,
              "Evento reprogramado",
            );
          }
        }}
        onCancel={() => setRescheduleConfirm(null)}
      />

      {/* Settings & Accounts Sheet */}
      <SettingsModal
        isOpen={settingsOpen}
        initialTab={settingsTab}
        settings={settings}
        accounts={accounts}
        calendars={calendars}
        syncStatus={syncStatus}
        themeMode={themeMode}
        onChangeThemeMode={setThemeMode}
        onUpdateSettings={handleUpdateSettings}
        onDisconnectAccount={handleDisconnectAccount}
        onTriggerSync={handleTriggerSync}
        onNotify={pushToast}
        onClose={() => setSettingsOpen(false)}
      />

      {/* Global .ics Drag-and-Drop Overlay */}
      {isDraggingIcs && (
        <div className="pointer-events-none fixed inset-0 z-50 flex items-center justify-center bg-blue-500/15 backdrop-blur-sm">
          <div className="flex flex-col items-center gap-2 rounded-2xl border-2 border-dashed border-blue-500 bg-white/90 px-8 py-6 shadow-2xl dark:bg-neutral-900/90">
            <Upload className="h-8 w-8 text-blue-500" />
            <p className="text-sm font-semibold text-neutral-900 dark:text-neutral-100">
              Suelta el archivo .ics para importar eventos
            </p>
          </div>
        </div>
      )}

      {/* Subtle macOS Toast Stack */}
      {toasts.length > 0 && (
        <div className="pointer-events-none fixed bottom-4 right-4 z-50 flex flex-col gap-2">
          {toasts.map((t) => (
            <div
              key={t.id}
              className={`animate-popover-in pointer-events-auto flex items-center gap-3 rounded-xl border px-3.5 py-2 text-xs font-medium shadow-lg backdrop-blur-xl ${
                t.kind === "error"
                  ? "border-red-500/30 bg-red-50/95 text-red-700 dark:bg-red-950/90 dark:text-red-200"
                  : t.kind === "success"
                    ? "border-emerald-500/30 bg-emerald-50/95 text-emerald-700 dark:bg-emerald-950/90 dark:text-emerald-200"
                    : "border-black/[0.08] bg-white/95 text-neutral-800 dark:border-white/[0.12] dark:bg-neutral-900/95 dark:text-neutral-100"
              }`}
            >
              <span>{t.text}</span>
              {t.actionLabel && t.onAction && (
                <button
                  type="button"
                  onClick={() => {
                    const action = t.onAction;
                    dismissToast(t.id);
                    action?.();
                  }}
                  className="rounded-md bg-blue-500/15 px-2 py-0.5 text-[11px] font-semibold text-blue-600 transition-colors hover:bg-blue-500/25 dark:bg-blue-400/20 dark:text-blue-300 dark:hover:bg-blue-400/30"
                >
                  {t.actionLabel}
                </button>
              )}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
