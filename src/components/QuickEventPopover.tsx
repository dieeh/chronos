import { useEffect, useMemo, useRef, useState } from "react";
import { Calendar as CalendarIcon, Clock, Sparkles } from "lucide-react";
import { AppleSelect, type AppleSelectOption } from "@/components/ui/AppleSelect";
import type { Calendar, DateFormat, EventInput } from "@/types/contracts";
import type { EventDraft, PopoverAnchor } from "@/types/ui";
import { formatDateWithWeekday } from "@/utils/dateFormat";
import {
  getLocalTimezone,
  localInputsToUtcRange,
  toDateInputValue,
  toTimeInputValue,
} from "@/utils/dateUtils";
import { parseNaturalLanguageEvent } from "@/utils/naturalLanguage";

interface QuickEventPopoverProps {
  isOpen: boolean;
  anchor: PopoverAnchor;
  calendars: Calendar[];
  defaultCalendarId: string | null;
  defaultReminderMinutes: number;
  dateFormat: DateFormat;
  referenceDate: Date;
  onCreateImmediate: (input: EventInput) => Promise<void>;
  onExpandToDetails: (draft: EventDraft, anchor: PopoverAnchor) => void;
  onClose: () => void;
}

export function QuickEventPopover({
  isOpen,
  anchor,
  calendars,
  defaultCalendarId,
  defaultReminderMinutes,
  dateFormat,
  referenceDate,
  onCreateImmediate,
  onExpandToDetails,
  onClose,
}: QuickEventPopoverProps) {
  const [text, setText] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const popoverRef = useRef<HTMLDivElement>(null);

  const writableCalendars = useMemo(
    () => calendars.filter((c) => !c.isReadOnly),
    [calendars],
  );

  const initialCalId = useMemo(() => {
    if (
      defaultCalendarId &&
      writableCalendars.some((c) => c.id === defaultCalendarId)
    ) {
      return defaultCalendarId;
    }
    return writableCalendars[0]?.id ?? calendars[0]?.id ?? "local";
  }, [defaultCalendarId, writableCalendars, calendars]);

  const [selectedCalId, setSelectedCalId] = useState<string>(initialCalId);

  useEffect(() => {
    if (isOpen) {
      setText("");
      setSelectedCalId(initialCalId);
      setSubmitting(false);
    }
  }, [isOpen, initialCalId]);

  useEffect(() => {
    if (!isOpen) return;
    const popoverEl = popoverRef.current;
    let lastInsideEvent: MouseEvent | null = null;

    const handlePopoverMouseDown = (e: MouseEvent) => {
      lastInsideEvent = e;
    };

    const handleOutside = (e: MouseEvent) => {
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
          target.closest('[data-popover-portal="true"]')) ||
        path.some(
          (node) =>
            node instanceof Element &&
            node.getAttribute("data-popover-portal") === "true",
        )
      ) {
        return;
      }

      onClose();
    };

    popoverEl?.addEventListener("mousedown", handlePopoverMouseDown);
    document.addEventListener("mousedown", handleOutside);
    return () => {
      popoverEl?.removeEventListener("mousedown", handlePopoverMouseDown);
      document.removeEventListener("mousedown", handleOutside);
    };
  }, [isOpen, onClose]);

  const parsed = useMemo(
    () => parseNaturalLanguageEvent(text, referenceDate),
    [text, referenceDate],
  );

  if (!isOpen) return null;

  const selectedCalendar =
    calendars.find((c) => c.id === selectedCalId) ?? calendars[0];

  const clampedLeft = Math.min(
    window.innerWidth - 380,
    Math.max(12, anchor.x - 40),
  );
  const clampedTop = Math.min(
    window.innerHeight - 240,
    Math.max(52, anchor.y + 8),
  );

  const handleCreateNow = async () => {
    if (!text.trim() || submitting) return;
    setSubmitting(true);
    try {
      const startDateStr = toDateInputValue(parsed.startLocal);
      const endDateStr = toDateInputValue(parsed.endLocal);
      const startTimeStr = toTimeInputValue(parsed.startLocal);
      const endTimeStr = toTimeInputValue(parsed.endLocal);
      const { startUtc, endUtc } = localInputsToUtcRange(
        startDateStr,
        startTimeStr,
        endDateStr,
        endTimeStr,
        parsed.isAllDay,
      );

      const input: EventInput = {
        calendarId: selectedCalId,
        targetCalendarIds: [selectedCalId],
        title: parsed.title,
        description: null,
        location: null,
        startUtc,
        endUtc,
        originalTimezone: getLocalTimezone(),
        isAllDay: parsed.isAllDay,
        rrule: null,
        meetingUrl: null,
        attendees: [],
        reminders:
          defaultReminderMinutes >= 0
            ? [{ minutesBefore: defaultReminderMinutes, method: "popup" }]
            : [],
        colorOverride: null,
      };

      await onCreateImmediate(input);
      onClose();
    } finally {
      setSubmitting(false);
    }
  };

  const handleExpand = () => {
    const draft: EventDraft = {
      title: text.trim() ? parsed.title : "",
      calendarId: selectedCalId,
      startLocal: parsed.startLocal,
      endLocal: parsed.endLocal,
      isAllDay: parsed.isAllDay,
      location: "",
      meetingUrl: "",
      description: "",
      rrule: null,
      reminderMinutes:
        defaultReminderMinutes >= 0 ? defaultReminderMinutes : null,
    };
    onExpandToDetails(draft, { x: clampedLeft, y: clampedTop });
  };

  const selectableCals = writableCalendars.length > 0 ? writableCalendars : calendars;
  const calendarOptions: AppleSelectOption<string>[] = selectableCals.map((c) => ({
    value: c.id,
    label: c.name,
    dotColor: c.color,
  }));

  return (
    <div
      ref={popoverRef}
      style={{ left: `${clampedLeft}px`, top: `${clampedTop}px` }}
      className="animate-popover-in fixed z-50 w-[360px] rounded-2xl border border-black/[0.08] bg-white/95 p-3.5 shadow-2xl backdrop-blur-2xl dark:border-white/[0.12] dark:bg-neutral-900/95"
    >
      <div className="mb-2 flex items-center justify-between gap-2">
        <div className="flex items-center gap-1.5 text-xs font-semibold text-neutral-700 dark:text-neutral-200">
          <Sparkles className="h-3.5 w-3.5 text-blue-500" />
          <span>Evento rápido</span>
        </div>
        <AppleSelect
          value={selectedCalId}
          options={calendarOptions}
          onChange={setSelectedCalId}
          ariaLabel="Calendario destino"
          align="right"
          className="w-40"
        />
      </div>

      <input
        type="text"
        value={text}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            void handleCreateNow();
          } else if (e.key === "Escape") {
            onClose();
          }
        }}
        autoFocus
        placeholder='Ej: "Reunión mañana 15:00-16:00"'
        className="w-full rounded-xl border border-black/[0.10] bg-white px-3 py-2 text-[13px] text-neutral-900 placeholder-neutral-400 outline-none focus:border-blue-500 focus:ring-2 focus:ring-blue-500/20 dark:border-white/[0.10] dark:bg-neutral-800 dark:text-neutral-100 dark:placeholder-neutral-500"
      />

      {/* Parsed Preview */}
      {text.trim().length > 0 && (
        <div className="mt-2.5 rounded-xl border border-black/[0.06] bg-neutral-50/90 p-2.5 dark:border-white/[0.06] dark:bg-neutral-800/70">
          <div className="flex items-center gap-2">
            <span
              className="h-2.5 w-2.5 shrink-0 rounded-full"
              style={{
                backgroundColor: selectedCalendar?.color ?? "#0A84FF",
              }}
            />
            <span className="truncate text-xs font-semibold text-neutral-900 dark:text-neutral-100">
              {parsed.title}
            </span>
          </div>
          <div className="mt-1.5 flex items-center gap-3 text-[11px] text-neutral-500 dark:text-neutral-400">
            <span className="flex items-center gap-1 tabular-nums">
              <CalendarIcon className="h-3 w-3" />
              {formatDateWithWeekday(parsed.startLocal, dateFormat)}
            </span>
            <span className="flex items-center gap-1 tabular-nums">
              <Clock className="h-3 w-3" />
              {parsed.timeLabel}
            </span>
          </div>
        </div>
      )}

      <div className="mt-3 flex items-center justify-between">
        <button
          type="button"
          onClick={handleExpand}
          className="text-xs font-medium text-blue-600 hover:underline dark:text-blue-400"
        >
          Más detalles...
        </button>

        <div className="flex items-center gap-1.5">
          <button
            type="button"
            onClick={onClose}
            className="rounded-lg px-2.5 py-1 text-xs font-medium text-neutral-500 hover:bg-black/[0.05] dark:text-neutral-400 dark:hover:bg-white/[0.06]"
          >
            Cancelar
          </button>
          <button
            type="button"
            disabled={!text.trim() || submitting}
            onClick={() => void handleCreateNow()}
            className="rounded-lg bg-blue-500 px-3 py-1 text-xs font-semibold text-white transition-colors hover:bg-blue-600 disabled:opacity-45"
          >
            {submitting ? "Creando..." : "Crear"}
          </button>
        </div>
      </div>
    </div>
  );
}
