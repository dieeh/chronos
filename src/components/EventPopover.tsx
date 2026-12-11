import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  Calendar as CalendarIcon,
  Download,
  ExternalLink,
  Lock,
  MapPin,
  Pencil,
  Plus,
  Repeat,
  Trash2,
  Users,
  Video,
  X,
} from "lucide-react";
import { AppleDatePicker } from "@/components/ui/AppleDatePicker";
import { AppleMultiCalendarSelect } from "@/components/ui/AppleMultiCalendarSelect";
import { AppleRemindersEditor } from "@/components/ui/AppleRemindersEditor";
import { AppleRruleBuilder } from "@/components/ui/AppleRruleBuilder";
import { AppleSelect, type AppleSelectOption } from "@/components/ui/AppleSelect";
import { AppleTimePicker } from "@/components/ui/AppleTimePicker";
import { tauriApi } from "@/services/tauriApi";
import type {
  Account,
  Attendee,
  AttendeeStatus,
  Calendar,
  CalendarEvent,
  DateFormat,
  EventInput,
  MeetingProvider,
  Reminder,
} from "@/types/contracts";
import {
  RRULE_PRESETS,
  type EventDraft,
  type EventPopoverState,
} from "@/types/ui";
import {
  getLocalTimezone,
  localInputsToUtcRange,
  parseAllDayInclusiveEnd,
  parseAllDayStart,
  parseUtcToLocal,
  toDateInputValue,
  toTimeInputValue,
} from "@/utils/dateUtils";
import { parseIsoDateToLocal } from "@/utils/dateFormat";
import { stripHtmlToPlainText } from "@/utils/htmlSanitizer";
import { isTauriRuntime } from "@/utils/tauriEnv";
import {
  createDefaultRruleModel,
  describeRrule,
  serializeModelToRrule,
} from "@/utils/rruleBuilder";

export type LiveDraftPatch = Pick<
  EventDraft,
  "title" | "calendarId" | "startLocal" | "endLocal" | "isAllDay"
>;

interface EventPopoverProps {
  state: EventPopoverState | null;
  accounts: Account[];
  calendars: Calendar[];
  defaultReminderMinutes: number;
  dateFormat: DateFormat;
  use24hTime: boolean;
  weekStartsOn: number;
  onDraftChange?: (patch: LiveDraftPatch) => void;
  onSave: (input: EventInput, existingEvent?: CalendarEvent) => Promise<boolean>;
  onDelete: (event: CalendarEvent) => Promise<boolean>;
  onExportIcs: (event: CalendarEvent) => Promise<void>;
  onClose: () => void;
}

const URL_REGEX = /(https?:\/\/[^\s<>()]+)/gi;

interface TextSegment {
  type: "text" | "link";
  value: string;
}

function splitDescriptionLinks(text: string): TextSegment[] {
  const segments: TextSegment[] = [];
  let lastIndex = 0;
  URL_REGEX.lastIndex = 0;

  let match = URL_REGEX.exec(text);
  while (match !== null) {
    const rawUrl = match[0];
    const startIdx = match.index;
    if (startIdx > lastIndex) {
      segments.push({ type: "text", value: text.slice(lastIndex, startIdx) });
    }
    const cleanUrl = rawUrl.replace(/[.,;!?)]+$/, "");
    const trailing = rawUrl.slice(cleanUrl.length);
    if (cleanUrl.length > 0) {
      segments.push({ type: "link", value: cleanUrl });
    }
    if (trailing.length > 0) {
      segments.push({ type: "text", value: trailing });
    }
    lastIndex = startIdx + rawUrl.length;
    match = URL_REGEX.exec(text);
  }

  if (lastIndex < text.length) {
    segments.push({ type: "text", value: text.slice(lastIndex) });
  }
  return segments;
}

function extractDescriptionUrls(text: string): string[] {
  const seen = new Set<string>();
  for (const seg of splitDescriptionLinks(text)) {
    if (seg.type === "link") {
      seen.add(seg.value);
    }
  }
  return Array.from(seen);
}

function getMeetingJoinLabel(
  url: string,
  provider: MeetingProvider | null | undefined,
): string {
  const lower = url.toLowerCase();
  if (
    provider === "microsoftTeams" ||
    lower.includes("teams.microsoft.com") ||
    lower.includes("teams.live.com")
  ) {
    return "Unirse a Teams";
  }
  if (provider === "googleMeet" || lower.includes("meet.google.com")) {
    return "Unirse a Google Meet";
  }
  if (provider === "zoom" || lower.includes("zoom.us")) {
    return "Unirse a Zoom";
  }
  return "Unirse a reunión";
}

function attendeeBadgeStyle(status: AttendeeStatus): {
  label: string;
  classes: string;
} {
  switch (status) {
    case "accepted":
      return {
        label: "Aceptó",
        classes:
          "bg-emerald-500/15 text-emerald-700 dark:bg-emerald-500/20 dark:text-emerald-300",
      };
    case "declined":
      return {
        label: "Rechazó",
        classes:
          "bg-red-500/15 text-red-700 dark:bg-red-500/20 dark:text-red-300",
      };
    case "tentative":
      return {
        label: "Quizás",
        classes:
          "bg-amber-500/15 text-amber-700 dark:bg-amber-500/20 dark:text-amber-300",
      };
    case "needsAction":
      return {
        label: "Pendiente",
        classes:
          "bg-neutral-500/15 text-neutral-600 dark:bg-neutral-500/20 dark:text-neutral-300",
      };
  }
}

const POPOVER_WIDTH = 392;
const POPOVER_MAX_HEIGHT = 600;
const ANCHOR_GAP = 12;
const VIEWPORT_MARGIN = 12;
const TOP_SAFE_MARGIN = 52;

function parseTimeToMinutes(timeStr: string): number | null {
  const parts = timeStr.split(":").map(Number);
  if (parts.length !== 2 || parts.some((n) => Number.isNaN(n))) return null;
  return parts[0] * 60 + parts[1];
}

function formatMinutesToTime(totalMinutes: number): string {
  const clamped = Math.max(0, Math.min(23 * 60 + 59, totalMinutes));
  const h = Math.floor(clamped / 60);
  const m = clamped % 60;
  return `${String(h).padStart(2, "0")}:${String(m).padStart(2, "0")}`;
}

function parseLocalDateTime(
  dateStr: string,
  timeStr: string,
): Date | null {
  const dateParts = dateStr.split("-").map(Number);
  if (dateParts.length !== 3 || dateParts.some((n) => Number.isNaN(n))) {
    return null;
  }
  const timeParts = timeStr.split(":").map(Number);
  if (timeParts.length !== 2 || timeParts.some((n) => Number.isNaN(n))) {
    return null;
  }
  const d = new Date(
    dateParts[0],
    dateParts[1] - 1,
    dateParts[2],
    timeParts[0],
    timeParts[1],
    0,
    0,
  );
  return Number.isNaN(d.getTime()) ? null : d;
}

export function EventPopover({
  state,
  accounts,
  calendars,
  defaultReminderMinutes,
  dateFormat,
  use24hTime,
  weekStartsOn,
  onDraftChange,
  onSave,
  onDelete,
  onExportIcs,
  onClose,
}: EventPopoverProps) {
  const popoverRef = useRef<HTMLDivElement>(null);
  const initializedSessionRef = useRef<number | null>(null);

  const [title, setTitle] = useState("");
  const [selectedCalendarIds, setSelectedCalendarIds] = useState<string[]>([]);
  const [isAllDay, setIsAllDay] = useState(false);
  const [startDate, setStartDate] = useState("");
  const [startTime, setStartTime] = useState("09:00");
  const [endDate, setEndDate] = useState("");
  const [endTime, setEndTime] = useState("10:00");
  const [location, setLocation] = useState("");
  const [meetingUrl, setMeetingUrl] = useState("");
  const [rrulePreset, setRrulePreset] = useState("");
  const [customRrule, setCustomRrule] = useState("");
  const [reminders, setReminders] = useState<Reminder[]>(() =>
    defaultReminderMinutes >= 0
      ? [{ minutesBefore: defaultReminderMinutes, method: "popup" }]
      : [],
  );
  const [attendees, setAttendees] = useState<Attendee[]>([]);
  const [newAttendeeEmail, setNewAttendeeEmail] = useState("");
  const [attendeeError, setAttendeeError] = useState<string | null>(null);
  const [description, setDescription] = useState("");
  const [editingDescription, setEditingDescription] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [saving, setSaving] = useState(false);
  const [popoverHeight, setPopoverHeight] = useState<number>(520);
  const [viewport, setViewport] = useState<{ w: number; h: number }>(() => ({
    w: typeof window !== "undefined" ? window.innerWidth : 1280,
    h: typeof window !== "undefined" ? window.innerHeight : 800,
  }));

  useEffect(() => {
    const handleResize = () => {
      setViewport({ w: window.innerWidth, h: window.innerHeight });
    };
    window.addEventListener("resize", handleResize);
    return () => window.removeEventListener("resize", handleResize);
  }, []);

  useEffect(() => {
    if (!state) {
      initializedSessionRef.current = null;
      return;
    }
    if (initializedSessionRef.current === state.sessionId) {
      return;
    }
    initializedSessionRef.current = state.sessionId;
    setConfirmDelete(false);
    setSaving(false);
    setNewAttendeeEmail("");
    setAttendeeError(null);

    if (state.mode === "edit" && state.event) {
      const ev = state.event;
      setTitle(ev.title);
      const isExternalWithAttendees =
        ev.attendees.length > 0 &&
        (ev.remoteId !== null ||
          calendars.find((c) => c.id === ev.calendarId)?.provider !== "local");
      const initialCalIds = isExternalWithAttendees
        ? [ev.calendarId]
        : ev.linkedCalendarIds.length > 0
          ? ev.linkedCalendarIds
          : [ev.calendarId];
      setSelectedCalendarIds(initialCalIds);
      setIsAllDay(ev.isAllDay);

      if (ev.isAllDay) {
        const s = parseAllDayStart(ev.startUtc);
        const e = parseAllDayInclusiveEnd(ev.startUtc, ev.endUtc);
        setStartDate(toDateInputValue(s));
        setEndDate(toDateInputValue(e));
        setStartTime("09:00");
        setEndTime("10:00");
      } else {
        const s = parseUtcToLocal(ev.startUtc);
        const e = parseUtcToLocal(ev.endUtc);
        setStartDate(toDateInputValue(s));
        setStartTime(toTimeInputValue(s));
        setEndDate(toDateInputValue(e));
        setEndTime(toTimeInputValue(e));
      }

      setLocation(ev.location ?? "");
      setMeetingUrl(ev.meetingUrl ?? "");
      const desc = stripHtmlToPlainText(ev.description);
      setDescription(desc);
      setEditingDescription(desc.trim().length === 0);
      setAttendees(ev.attendees ?? []);

      const rawRule = ev.rrule ?? "";
      const matchedPreset = RRULE_PRESETS.find((p) => p.value === rawRule);
      if (matchedPreset && matchedPreset.value !== "__CUSTOM__") {
        setRrulePreset(matchedPreset.value);
        setCustomRrule("");
      } else if (rawRule) {
        setRrulePreset("__CUSTOM__");
        setCustomRrule(rawRule);
      } else {
        setRrulePreset("");
        setCustomRrule("");
      }

      setReminders(ev.reminders);
      return;
    }

    if (state.draft) {
      const d = state.draft;
      setTitle(d.title);
      setSelectedCalendarIds([d.calendarId]);
      setIsAllDay(d.isAllDay);
      setStartDate(toDateInputValue(d.startLocal));
      setStartTime(toTimeInputValue(d.startLocal));
      setEndDate(toDateInputValue(d.endLocal));
      setEndTime(toTimeInputValue(d.endLocal));
      setLocation(d.location);
      setMeetingUrl(d.meetingUrl);
      setDescription(stripHtmlToPlainText(d.description));
      setEditingDescription(true);
      setAttendees([]);
      setRrulePreset(d.rrule ?? "");
      setCustomRrule("");
      const initialMin = d.reminderMinutes ?? defaultReminderMinutes;
      setReminders(
        initialMin >= 0
          ? [{ minutesBefore: initialMin, method: "popup" }]
          : [],
      );
    }
  }, [state, defaultReminderMinutes]);

  // Propagate live draft edits back to the grid block while creating
  useEffect(() => {
    if (
      !state ||
      state.mode !== "create" ||
      !onDraftChange ||
      initializedSessionRef.current !== state.sessionId
    ) {
      return;
    }
    if (!startDate || !endDate) return;

    const parsedStart = parseLocalDateTime(
      startDate,
      isAllDay ? "00:00" : startTime,
    );
    const parsedEnd = parseLocalDateTime(
      endDate,
      isAllDay ? "23:59" : endTime,
    );
    if (!parsedStart || !parsedEnd) return;

    const effectiveEnd =
      !isAllDay && parsedEnd.getTime() <= parsedStart.getTime()
        ? new Date(parsedStart.getTime() + 15 * 60 * 1000)
        : parsedEnd;

    onDraftChange({
      title,
      calendarId: selectedCalendarIds[0] ?? calendars[0]?.id ?? "local",
      startLocal: parsedStart,
      endLocal: effectiveEnd,
      isAllDay,
    });
  }, [
    state,
    title,
    selectedCalendarIds,
    calendars,
    isAllDay,
    startDate,
    startTime,
    endDate,
    endTime,
    onDraftChange,
  ]);

  // Measure actual rendered height to keep the popover clamped cleanly inside viewport
  useLayoutEffect(() => {
    if (!state || !popoverRef.current) return;
    const el = popoverRef.current;
    const measure = () => {
      const h = el.getBoundingClientRect().height;
      if (h > 0) setPopoverHeight(h);
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, [state]);

  const popoverSessionId = state?.sessionId ?? null;

  useEffect(() => {
    if (popoverSessionId === null) return;
    const popoverEl = popoverRef.current;
    let lastInsideEvent: MouseEvent | null = null;

    const handlePopoverMouseDown = (e: MouseEvent) => {
      lastInsideEvent = e;
    };

    const handleDocumentMouseDown = (e: MouseEvent) => {
      if (lastInsideEvent === e) return;
      const target = e.target as Node | null;
      const path = e.composedPath();

      if (popoverEl && target) {
        if (popoverEl.contains(target) || path.includes(popoverEl)) {
          return;
        }
      }

      if (
        (target instanceof Element &&
          (target.closest('[data-popover-portal="true"]') ||
            target.closest('[data-chronos-draft-block="true"]'))) ||
        path.some(
          (node) =>
            node instanceof Element &&
            (node.getAttribute("data-popover-portal") === "true" ||
              node.getAttribute("data-chronos-draft-block") === "true"),
        )
      ) {
        return;
      }

      onClose();
    };

    popoverEl?.addEventListener("mousedown", handlePopoverMouseDown);
    document.addEventListener("mousedown", handleDocumentMouseDown);
    return () => {
      popoverEl?.removeEventListener("mousedown", handlePopoverMouseDown);
      document.removeEventListener("mousedown", handleDocumentMouseDown);
    };
  }, [popoverSessionId, onClose]);

  const calendarMap = useMemo(
    () => new Map(calendars.map((c) => [c.id, c])),
    [calendars],
  );

  const anchorLocalDate = useMemo(
    () => (startDate ? parseIsoDateToLocal(startDate) : new Date()),
    [startDate],
  );

  if (!state) return null;

  const primaryCalendarId =
    selectedCalendarIds[0] ?? calendars[0]?.id ?? "local";
  const selectedCalendar = calendarMap.get(primaryCalendarId);
  const selectedCalendarsList = selectedCalendarIds
    .map((id) => calendarMap.get(id))
    .filter((c): c is Calendar => c !== undefined);
  const isReadOnly =
    selectedCalendarsList.length > 0
      ? selectedCalendarsList.every((c) => c.isReadOnly)
      : (selectedCalendar?.isReadOnly ?? false);
  const isExternalMeetingWithAttendees =
    state.mode === "edit" &&
    Boolean(state.event) &&
    (state.event?.attendees.length ?? 0) > 0 &&
    (state.event?.remoteId !== null || selectedCalendar?.provider !== "local");
  const calColor =
    state.event?.colorOverride ?? selectedCalendar?.color ?? "#0A84FF";

  const viewportW = viewport.w;
  const viewportH = viewport.h;
  const maxAllowedHeight = Math.min(
    POPOVER_MAX_HEIGHT,
    Math.max(280, viewportH - TOP_SAFE_MARGIN - VIEWPORT_MARGIN),
  );
  const effectiveHeight = Math.min(popoverHeight, maxAllowedHeight);

  let left: number;
  let idealTop: number;

  if (state.anchor.rect) {
    const rect = state.anchor.rect;
    const rightSpaceFits =
      rect.right + ANCHOR_GAP + POPOVER_WIDTH <= viewportW - VIEWPORT_MARGIN;
    const leftSpaceFits =
      rect.left - ANCHOR_GAP - POPOVER_WIDTH >= VIEWPORT_MARGIN;

    if (rightSpaceFits) {
      left = rect.right + ANCHOR_GAP;
    } else if (leftSpaceFits) {
      left = rect.left - ANCHOR_GAP - POPOVER_WIDTH;
    } else if (
      state.anchor.x + ANCHOR_GAP + POPOVER_WIDTH <=
      viewportW - VIEWPORT_MARGIN
    ) {
      left = state.anchor.x + ANCHOR_GAP;
    } else {
      left = Math.min(
        rect.right - POPOVER_WIDTH - ANCHOR_GAP,
        viewportW - POPOVER_WIDTH - VIEWPORT_MARGIN,
      );
    }
    idealTop = rect.top - 12;
  } else {
    left = state.anchor.x + ANCHOR_GAP;
    if (left + POPOVER_WIDTH > viewportW - VIEWPORT_MARGIN) {
      left = state.anchor.x - POPOVER_WIDTH - ANCHOR_GAP;
    }
    idealTop = state.anchor.y - 40;
  }

  left = Math.max(
    VIEWPORT_MARGIN,
    Math.min(viewportW - POPOVER_WIDTH - VIEWPORT_MARGIN, left),
  );
  const top = Math.max(
    TOP_SAFE_MARGIN,
    Math.min(viewportH - effectiveHeight - VIEWPORT_MARGIN, idealTop),
  );

  const effectiveRrule =
    rrulePreset === "__CUSTOM__"
      ? customRrule.trim() || null
      : rrulePreset || null;

  const parseAttendeeEntries = (
    raw: string,
    existingList: Attendee[],
  ): { added: Attendee[]; invalid: string[] } => {
    const emailRegex = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;
    const tokens = raw
      .split(/[\s,;]+/)
      .map((s) => s.trim())
      .filter((s) => s.length > 0);

    const seen = new Set(existingList.map((a) => a.email.toLowerCase()));
    const added: Attendee[] = [];
    const invalid: string[] = [];

    for (const token of tokens) {
      const lower = token.toLowerCase();
      if (!emailRegex.test(token)) {
        invalid.push(token);
        continue;
      }
      if (!seen.has(lower)) {
        seen.add(lower);
        added.push({
          email: token,
          name: null,
          responseStatus: "needsAction",
          isOrganizer: false,
        });
      }
    }
    return { added, invalid };
  };

  const handleAddAttendee = () => {
    const { added, invalid } = parseAttendeeEntries(newAttendeeEmail, attendees);
    if (added.length > 0) {
      setAttendees((prev) => [...prev, ...added]);
    }
    if (invalid.length > 0) {
      setAttendeeError(`Correo inválido: ${invalid.join(", ")}`);
      setNewAttendeeEmail(invalid.join(", "));
    } else {
      setAttendeeError(null);
      setNewAttendeeEmail("");
    }
  };

  const handleSubmit = async () => {
    if (saving || isReadOnly) return;

    let finalAttendees = attendees;
    if (newAttendeeEmail.trim().length > 0) {
      const { added, invalid } = parseAttendeeEntries(newAttendeeEmail, attendees);
      if (invalid.length > 0) {
        setAttendeeError(`Correo inválido: ${invalid.join(", ")}`);
        return;
      }
      if (added.length > 0) {
        finalAttendees = [...attendees, ...added];
        setAttendees(finalAttendees);
        setNewAttendeeEmail("");
        setAttendeeError(null);
      }
    }

    setSaving(true);
    try {
      const { startUtc, endUtc } = localInputsToUtcRange(
        startDate,
        startTime,
        endDate,
        endTime,
        isAllDay,
      );

      const effectiveTargetIds =
        isExternalMeetingWithAttendees && state.event
          ? [state.event.calendarId]
          : selectedCalendarIds.length > 0
            ? selectedCalendarIds
            : [primaryCalendarId];

      const input: EventInput = {
        calendarId: effectiveTargetIds[0] ?? primaryCalendarId,
        targetCalendarIds: effectiveTargetIds,
        title: title.trim() || "Nuevo evento",
        description: description.trim() ? description.trim() : null,
        location: location.trim() ? location.trim() : null,
        startUtc,
        endUtc,
        originalTimezone: getLocalTimezone(),
        isAllDay,
        rrule: effectiveRrule,
        meetingUrl: meetingUrl.trim() ? meetingUrl.trim() : null,
        attendees: finalAttendees,
        reminders,
        colorOverride: state.event?.colorOverride ?? null,
      };

      const saved = await onSave(
        input,
        state.mode === "edit" ? state.event : undefined,
      );
      if (saved) {
        onClose();
      }
    } finally {
      setSaving(false);
    }
  };

  const openExternalLink = async (rawUrl: string) => {
    const url = rawUrl.trim();
    if (!url || !/^https?:\/\//i.test(url)) return;
    if (isTauriRuntime()) {
      await tauriApi.openExternalUrl(url);
    } else {
      window.open(url, "_blank", "noopener,noreferrer");
    }
  };

  const handleOpenMeeting = async () => {
    await openExternalLink(meetingUrl);
  };

  const rruleOptions: AppleSelectOption<string>[] = RRULE_PRESETS.map((p) => ({
    value: p.value,
    label: p.label,
  }));

  const cleanDescription = stripHtmlToPlainText(description);
  const descriptionLinks = extractDescriptionUrls(cleanDescription);

  const handleStartTimeChange = (nextStartTime: string) => {
    const prevStartMin = parseTimeToMinutes(startTime);
    const prevEndMin = parseTimeToMinutes(endTime);
    const nextStartMin = parseTimeToMinutes(nextStartTime);

    setStartTime(nextStartTime);

    if (
      startDate === endDate &&
      nextStartMin !== null &&
      prevEndMin !== null &&
      nextStartMin >= prevEndMin
    ) {
      const duration =
        prevStartMin !== null && prevEndMin > prevStartMin
          ? prevEndMin - prevStartMin
          : 30;
      setEndTime(formatMinutesToTime(nextStartMin + Math.max(15, duration)));
    }
  };

  return (
    <div
      key={state.sessionId}
      ref={popoverRef}
      style={{
        left: `${left}px`,
        top: `${top}px`,
        maxHeight: `${maxAllowedHeight}px`,
      }}
      className="animate-popover-in fixed z-50 flex w-[392px] flex-col overflow-hidden rounded-2xl border border-black/[0.08] bg-white/95 shadow-2xl backdrop-blur-2xl dark:border-white/[0.12] dark:bg-neutral-900/95"
    >
      {/* Top Color Accent Bar (segmented when linked to multiple calendars) */}
      <div className="flex h-1.5 w-full shrink-0 overflow-hidden">
        {selectedCalendarsList.length > 1 && !state.event?.colorOverride ? (
          selectedCalendarsList.map((cal) => (
            <div
              key={cal.id}
              className="h-full flex-1 transition-colors duration-150"
              style={{ backgroundColor: cal.color }}
            />
          ))
        ) : (
          <div
            className="h-full w-full transition-colors duration-150"
            style={{ backgroundColor: calColor }}
          />
        )}
      </div>

      <div className="flex items-start justify-between gap-2 px-4 pt-3 pb-2">
        <input
          type="text"
          value={title}
          onChange={(e) => setTitle(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !isReadOnly) {
              e.preventDefault();
              void handleSubmit();
            }
          }}
          disabled={isReadOnly}
          autoFocus={state.mode === "create"}
          placeholder="Título del evento"
          className="w-full bg-transparent text-base font-semibold tracking-tight text-neutral-900 placeholder-neutral-400 outline-none disabled:opacity-80 dark:text-neutral-100 dark:placeholder-neutral-500"
        />
        <button
          type="button"
          onClick={onClose}
          aria-label="Cerrar"
          className="shrink-0 rounded-lg p-1 text-neutral-400 transition-colors hover:bg-black/[0.06] hover:text-neutral-700 dark:hover:bg-white/[0.08] dark:hover:text-neutral-200"
        >
          <X className="h-4 w-4" />
        </button>
      </div>

      {/* Scrollable Body */}
      <div className="flex-1 space-y-3 overflow-y-auto px-4 pb-3 text-xs">
        {/* Meeting Join CTA */}
        {meetingUrl.trim().length > 0 && (
          <button
            type="button"
            onClick={() => void handleOpenMeeting()}
            className="flex w-full items-center justify-center gap-2 rounded-xl bg-blue-500 px-3 py-2 text-xs font-semibold text-white shadow-sm transition-colors hover:bg-blue-600 active:scale-[0.99]"
          >
            <Video className="h-4 w-4" />
            <span>
              {getMeetingJoinLabel(
                meetingUrl,
                state.event?.meetingProvider,
              )}
            </span>
            <ExternalLink className="h-3.5 w-3.5 opacity-80" />
          </button>
        )}

        {/* Multi-Calendar Checkmark Selector */}
        <div className="flex items-start gap-2 rounded-xl border border-black/[0.06] bg-neutral-50/80 px-3 py-2 dark:border-white/[0.06] dark:bg-white/[0.04]">
          <CalendarIcon className="mt-1.5 h-3.5 w-3.5 shrink-0 text-neutral-400" />
          <AppleMultiCalendarSelect
            calendars={calendars}
            accounts={accounts}
            selectedCalendarIds={
              isExternalMeetingWithAttendees && state.event
                ? [state.event.calendarId]
                : selectedCalendarIds
            }
            disabled={state.mode === "edit" && isReadOnly}
            lockedReason={
              isExternalMeetingWithAttendees
                ? "Reunión externa con invitados: bloqueada a su calendario origen para evitar invitaciones duplicadas."
                : null
            }
            onChange={(nextIds) => setSelectedCalendarIds(nextIds)}
            ariaLabel="Calendarios destino"
          />
          {isReadOnly && (
            <span className="mt-1 inline-flex shrink-0 items-center gap-1 rounded bg-neutral-200 px-1.5 py-0.5 text-[10px] font-medium text-neutral-600 dark:bg-neutral-700 dark:text-neutral-300">
              <Lock className="h-2.5 w-2.5" /> Solo lectura
            </span>
          )}
        </div>

        {/* Date & Time Card */}
        <div className="space-y-2 rounded-xl border border-black/[0.06] bg-neutral-50/80 p-3 dark:border-white/[0.06] dark:bg-white/[0.04]">
          <div className="flex items-center justify-between">
            <span className="font-medium text-neutral-700 dark:text-neutral-200">
              Todo el día
            </span>
            <button
              type="button"
              role="switch"
              aria-checked={isAllDay}
              disabled={isReadOnly}
              onClick={() => setIsAllDay((v) => !v)}
              className={`relative h-5 w-9 rounded-full transition-colors duration-150 ${
                isAllDay
                  ? "bg-blue-500"
                  : "bg-neutral-300 dark:bg-neutral-700"
              }`}
            >
              <span
                className={`absolute top-0.5 left-0.5 h-4 w-4 rounded-full bg-white shadow transition-transform duration-150 ease-apple ${
                  isAllDay ? "translate-x-4" : "translate-x-0"
                }`}
              />
            </button>
          </div>

          <div className="grid grid-cols-[48px_1fr_auto] items-center gap-2 pt-1">
            <span className="text-neutral-500 dark:text-neutral-400">
              Inicio
            </span>
            <AppleDatePicker
              value={startDate}
              dateFormat={dateFormat}
              weekStartsOn={weekStartsOn}
              disabled={isReadOnly}
              ariaLabel="Fecha de inicio"
              onChange={(nextDate) => {
                setStartDate(nextDate);
                if (nextDate > endDate) {
                  setEndDate(nextDate);
                }
              }}
            />
            {!isAllDay && (
              <AppleTimePicker
                value={startTime}
                use24hTime={use24hTime}
                disabled={isReadOnly}
                ariaLabel="Hora de inicio"
                onChange={handleStartTimeChange}
              />
            )}
          </div>

          <div className="grid grid-cols-[48px_1fr_auto] items-center gap-2">
            <span className="text-neutral-500 dark:text-neutral-400">Fin</span>
            <AppleDatePicker
              value={endDate}
              dateFormat={dateFormat}
              weekStartsOn={weekStartsOn}
              disabled={isReadOnly}
              ariaLabel="Fecha de fin"
              onChange={setEndDate}
            />
            {!isAllDay && (
              <AppleTimePicker
                value={endTime}
                use24hTime={use24hTime}
                disabled={isReadOnly}
                ariaLabel="Hora de fin"
                onChange={setEndTime}
              />
            )}
          </div>
        </div>

        {/* Location & Meeting URL */}
        <div className="space-y-2 rounded-xl border border-black/[0.06] bg-neutral-50/80 p-3 dark:border-white/[0.06] dark:bg-white/[0.04]">
          <div className="flex items-center gap-2">
            <MapPin className="h-3.5 w-3.5 shrink-0 text-neutral-400" />
            <input
              type="text"
              value={location}
              disabled={isReadOnly}
              onChange={(e) => setLocation(e.target.value)}
              placeholder="Añadir ubicación"
              className="w-full bg-transparent text-neutral-800 placeholder-neutral-400 outline-none dark:text-neutral-100 dark:placeholder-neutral-500"
            />
          </div>
          <div className="border-t border-black/[0.05] pt-2 dark:border-white/[0.05]">
            <div className="flex items-center gap-2">
              <Video className="h-3.5 w-3.5 shrink-0 text-neutral-400" />
              <input
                type="url"
                value={meetingUrl}
                disabled={isReadOnly}
                onChange={(e) => setMeetingUrl(e.target.value)}
                placeholder="URL de reunión (Teams, Meet, Zoom)"
                className="w-full bg-transparent text-neutral-800 placeholder-neutral-400 outline-none dark:text-neutral-100 dark:placeholder-neutral-500"
              />
            </div>
          </div>
        </div>

        {/* Recurrence & Reminder */}
        <div className="space-y-2 rounded-xl border border-black/[0.06] bg-neutral-50/80 p-3 dark:border-white/[0.06] dark:bg-white/[0.04]">
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-2 text-neutral-600 dark:text-neutral-300">
              <Repeat className="h-3.5 w-3.5 text-neutral-400" />
              <span>Repetir</span>
            </div>
            <AppleSelect
              value={rrulePreset}
              options={rruleOptions}
              disabled={isReadOnly}
              onChange={(nextPreset) => {
                if (nextPreset === "__CUSTOM__") {
                  const seed =
                    rrulePreset && rrulePreset !== "__CUSTOM__"
                      ? rrulePreset
                      : customRrule.trim() ||
                        serializeModelToRrule(
                          createDefaultRruleModel(anchorLocalDate),
                        );
                  setCustomRrule(seed);
                }
                setRrulePreset(nextPreset);
              }}
              ariaLabel="Recurrencia"
              align="right"
              className="w-44"
            />
          </div>

          {rrulePreset === "__CUSTOM__" ? (
            <AppleRruleBuilder
              value={
                customRrule ||
                serializeModelToRrule(createDefaultRruleModel(anchorLocalDate))
              }
              anchorDate={anchorLocalDate}
              dateFormat={dateFormat}
              weekStartsOn={weekStartsOn}
              disabled={isReadOnly}
              onChange={setCustomRrule}
            />
          ) : (
            effectiveRrule && (
              <div className="rounded-lg bg-black/[0.035] px-2.5 py-1 text-[11px] text-neutral-600 dark:bg-white/[0.05] dark:text-neutral-300">
                {describeRrule(effectiveRrule, anchorLocalDate, dateFormat)}
              </div>
            )
          )}

          <div className="border-t border-black/[0.05] pt-2 dark:border-white/[0.05]">
            <AppleRemindersEditor
              reminders={reminders}
              disabled={isReadOnly}
              onChange={setReminders}
            />
          </div>
        </div>

        {/* Attendees */}
        <div className="space-y-2 rounded-xl border border-black/[0.06] bg-neutral-50/80 p-3 dark:border-white/[0.06] dark:bg-white/[0.04]">
          <div className="flex items-center gap-2 text-neutral-600 dark:text-neutral-300">
            <Users className="h-3.5 w-3.5 text-neutral-400" />
            <span className="font-medium">
              Invitados ({attendees.length})
            </span>
          </div>

          {attendees.length > 0 && (
            <div className="max-h-24 space-y-1 overflow-y-auto">
              {attendees.map((att) => {
                const badge = attendeeBadgeStyle(att.responseStatus);
                return (
                  <div
                    key={att.email}
                    className="flex items-center justify-between gap-1.5 rounded-md bg-white/70 px-2 py-1 dark:bg-neutral-800/70"
                  >
                    <span className="truncate text-[11px] text-neutral-800 dark:text-neutral-200">
                      {att.name ? `${att.name} (${att.email})` : att.email}
                    </span>
                    <div className="flex shrink-0 items-center gap-1">
                      <span
                        className={`rounded px-1.5 py-0.5 text-[10px] font-medium ${badge.classes}`}
                      >
                        {badge.label}
                      </span>
                      {!isReadOnly && (
                        <button
                          type="button"
                          onClick={() =>
                            setAttendees((prev) =>
                              prev.filter((a) => a.email !== att.email),
                            )
                          }
                          className="text-neutral-400 hover:text-red-500"
                        >
                          <X className="h-3 w-3" />
                        </button>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}

          {!isReadOnly && (
            <div className="space-y-1">
              <div className="flex items-center gap-1.5">
                <input
                  type="email"
                  value={newAttendeeEmail}
                  onChange={(e) => {
                    setNewAttendeeEmail(e.target.value);
                    if (attendeeError) setAttendeeError(null);
                  }}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      e.preventDefault();
                      handleAddAttendee();
                    }
                  }}
                  placeholder="Añadir correo(s) separados por coma..."
                  className="flex-1 rounded-md border border-black/[0.08] bg-white px-2 py-1 text-[11px] text-neutral-800 outline-none dark:border-white/[0.08] dark:bg-neutral-800 dark:text-neutral-100"
                />
                <button
                  type="button"
                  onClick={handleAddAttendee}
                  title="Añadir invitado"
                  className="flex h-6 w-6 items-center justify-center rounded-md bg-black/[0.06] text-neutral-700 hover:bg-black/[0.12] dark:bg-white/[0.10] dark:text-neutral-200"
                >
                  <Plus className="h-3.5 w-3.5" />
                </button>
              </div>
              {attendeeError && (
                <p className="text-[10px] text-red-500">{attendeeError}</p>
              )}
              {attendees.length > 0 &&
                selectedCalendarsList.length > 0 &&
                selectedCalendarsList.every((c) => c.provider === "local") && (
                  <p className="text-[10px] text-neutral-500 dark:text-neutral-400">
                    Los calendarios locales no envían invitaciones por correo.
                  </p>
                )}
            </div>
          )}
        </div>

        {/* Notes / Description with Clickable HTTP/HTTPS Links */}
        <div className="rounded-xl border border-black/[0.06] bg-neutral-50/80 p-2.5 dark:border-white/[0.06] dark:bg-white/[0.04]">
          <div className="mb-1.5 flex items-center justify-between">
            <span className="text-[11px] font-medium text-neutral-500 dark:text-neutral-400">
              Notas
            </span>
            {!isReadOnly && description.trim().length > 0 && (
              <button
                type="button"
                onClick={() => setEditingDescription((v) => !v)}
                className="inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[10px] font-medium text-blue-600 transition-colors hover:bg-blue-500/10 dark:text-blue-400"
              >
                <Pencil className="h-2.5 w-2.5" />
                <span>{editingDescription ? "Ver enlaces" : "Editar"}</span>
              </button>
            )}
          </div>

          {!editingDescription && cleanDescription.length > 0 ? (
            <div className="max-h-36 overflow-y-auto whitespace-pre-wrap break-words text-xs leading-relaxed text-neutral-800 select-text dark:text-neutral-200">
              {splitDescriptionLinks(cleanDescription).map((seg, idx) =>
                seg.type === "link" ? (
                  <button
                    key={`${seg.value}-${idx}`}
                    type="button"
                    onClick={() => void openExternalLink(seg.value)}
                    title={seg.value}
                    className="inline-flex items-center gap-0.5 break-all text-left font-medium text-blue-600 underline decoration-blue-500/40 underline-offset-2 transition-colors hover:text-blue-500 dark:text-blue-400 dark:hover:text-blue-300"
                  >
                    <span>{seg.value}</span>
                    <ExternalLink className="inline h-3 w-3 shrink-0 opacity-75" />
                  </button>
                ) : (
                  <span key={`txt-${idx}`}>{seg.value}</span>
                ),
              )}
            </div>
          ) : (
            <>
              <textarea
                value={description}
                disabled={isReadOnly}
                onChange={(e) => setDescription(e.target.value)}
                rows={3}
                placeholder="Notas o descripción..."
                className="w-full resize-none rounded-lg border border-black/[0.06] bg-white/80 p-2 text-xs text-neutral-800 placeholder-neutral-400 outline-none focus:border-blue-500/60 dark:border-white/[0.08] dark:bg-neutral-800/70 dark:text-neutral-100 dark:placeholder-neutral-500"
              />
              {descriptionLinks.length > 0 && (
                <div className="mt-2 flex flex-wrap gap-1.5 border-t border-black/[0.05] pt-2 dark:border-white/[0.05]">
                  {descriptionLinks.map((url) => (
                    <button
                      key={url}
                      type="button"
                      onClick={() => void openExternalLink(url)}
                      title={url}
                      className="inline-flex max-w-full items-center gap-1 truncate rounded-md bg-blue-500/10 px-2 py-0.5 text-[11px] font-medium text-blue-600 transition-colors hover:bg-blue-500/20 dark:text-blue-400"
                    >
                      <ExternalLink className="h-3 w-3 shrink-0" />
                      <span className="truncate">{url}</span>
                    </button>
                  ))}
                </div>
              )}
            </>
          )}
        </div>
      </div>

      {/* Footer Action Bar */}
      <div className="flex shrink-0 items-center justify-between border-t border-black/[0.08] bg-neutral-50/90 px-4 py-2.5 dark:border-white/[0.08] dark:bg-neutral-900/90">
        <div className="flex items-center gap-1">
          {state.mode === "edit" && state.event && (
            <>
              {!isReadOnly && (
                confirmDelete ? (
                  <div className="flex items-center gap-1">
                    <button
                      type="button"
                      onClick={async () => {
                        if (!state.event) return;
                        const deleted = await onDelete(state.event);
                        if (deleted) {
                          onClose();
                        }
                      }}
                      className="rounded-lg bg-red-500 px-2.5 py-1 text-xs font-semibold text-white hover:bg-red-600"
                    >
                      Confirmar
                    </button>
                    <button
                      type="button"
                      onClick={() => setConfirmDelete(false)}
                      className="rounded-lg px-2 py-1 text-xs text-neutral-500 hover:bg-black/[0.06] dark:text-neutral-400"
                    >
                      No
                    </button>
                  </div>
                ) : (
                  <button
                    type="button"
                    onClick={() => setConfirmDelete(true)}
                    title="Eliminar evento"
                    className="flex h-7 w-7 items-center justify-center rounded-lg text-red-500 transition-colors hover:bg-red-500/10"
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                  </button>
                )
              )}

              <button
                type="button"
                onClick={() => {
                  if (state.event) void onExportIcs(state.event);
                }}
                title="Exportar evento (.ics)"
                className="flex h-7 items-center gap-1 rounded-lg px-2 text-xs font-medium text-neutral-600 transition-colors hover:bg-black/[0.06] dark:text-neutral-300 dark:hover:bg-white/[0.08]"
              >
                <Download className="h-3.5 w-3.5" />
                <span>.ics</span>
              </button>
            </>
          )}
        </div>

        <div className="flex items-center gap-1.5">
          <button
            type="button"
            onClick={onClose}
            className="rounded-lg px-3 py-1.5 text-xs font-medium text-neutral-600 transition-colors hover:bg-black/[0.06] dark:text-neutral-300 dark:hover:bg-white/[0.08]"
          >
            {isReadOnly ? "Cerrar" : "Cancelar"}
          </button>
          {!isReadOnly && (
            <button
              type="button"
              disabled={saving}
              onClick={() => void handleSubmit()}
              className="rounded-lg bg-blue-500 px-3.5 py-1.5 text-xs font-semibold text-white shadow-sm transition-colors hover:bg-blue-600 disabled:opacity-50"
            >
              {saving
                ? "Guardando..."
                : state.mode === "edit"
                  ? "Guardar"
                  : "Crear evento"}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
