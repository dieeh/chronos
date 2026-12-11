import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  Calendar as CalendarIcon,
  Check,
  ChevronRight,
  ClipboardPaste,
  Copy,
  CopyPlus,
  Download,
  Pencil,
  Plus,
  Trash2,
  Video,
} from "lucide-react";
import type { Account, Calendar, CalendarEvent } from "@/types/contracts";
import type { GridContextMenuState } from "@/types/ui";
import { getEventGridEditPermission } from "@/utils/eventPermissions";

interface GridContextMenuProps {
  state: GridContextMenuState | null;
  calendars: Calendar[];
  accounts: Account[];
  hasCopiedEvent: boolean;
  onClose: () => void;
  onEditEvent: (event: CalendarEvent) => void;
  onJoinMeeting: (url: string) => void;
  onDuplicateEvent: (event: CalendarEvent) => void;
  onCopyEvent: (event: CalendarEvent) => void;
  onChangeEventCalendar: (event: CalendarEvent, calendarId: string) => void;
  onExportEventIcs: (event: CalendarEvent) => void;
  onDeleteEvent: (event: CalendarEvent) => void;
  onCreateAtSlot: (startLocal: Date, endLocal: Date) => void;
  onPasteAtSlot: (startLocal: Date) => void;
}

const MENU_ESTIMATED_WIDTH = 228;
const SUBMENU_WIDTH = 216;
const VIEWPORT_PADDING = 10;

export function GridContextMenu({
  state,
  calendars,
  accounts,
  hasCopiedEvent,
  onClose,
  onEditEvent,
  onJoinMeeting,
  onDuplicateEvent,
  onCopyEvent,
  onChangeEventCalendar,
  onExportEventIcs,
  onDeleteEvent,
  onCreateAtSlot,
  onPasteAtSlot,
}: GridContextMenuProps) {
  const menuRef = useRef<HTMLDivElement>(null);
  const [submenuOpen, setSubmenuOpen] = useState(false);
  const [menuSize, setMenuSize] = useState<{ w: number; h: number }>({
    w: MENU_ESTIMATED_WIDTH,
    h: 260,
  });

  useEffect(() => {
    setSubmenuOpen(false);
  }, [state]);

  useLayoutEffect(() => {
    if (!state || !menuRef.current) return;
    const rect = menuRef.current.getBoundingClientRect();
    if (rect.width > 0 && rect.height > 0) {
      setMenuSize({ w: rect.width, h: rect.height });
    }
  }, [state]);

  useEffect(() => {
    if (!state) return;
    const handleOutside = (e: MouseEvent) => {
      const target = e.target as Node | null;
      const el = menuRef.current;
      if (el && target && (el.contains(target) || e.composedPath().includes(el))) {
        return;
      }
      onClose();
    };
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }
    };
    document.addEventListener("mousedown", handleOutside);
    window.addEventListener("keydown", handleKeyDown, true);
    return () => {
      document.removeEventListener("mousedown", handleOutside);
      window.removeEventListener("keydown", handleKeyDown, true);
    };
  }, [state, onClose]);

  const calendarMap = useMemo(
    () => new Map(calendars.map((c) => [c.id, c])),
    [calendars],
  );

  const editableCalendars = useMemo(
    () => calendars.filter((c) => !c.isReadOnly),
    [calendars],
  );

  if (!state) return null;

  const vw = typeof window !== "undefined" ? window.innerWidth : 1280;
  const vh = typeof window !== "undefined" ? window.innerHeight : 800;

  const left = Math.max(
    VIEWPORT_PADDING,
    Math.min(vw - menuSize.w - VIEWPORT_PADDING, state.x),
  );
  const top = Math.max(
    VIEWPORT_PADDING,
    Math.min(vh - menuSize.h - VIEWPORT_PADDING, state.y),
  );

  const openSubmenuLeft =
    left + menuSize.w + SUBMENU_WIDTH + VIEWPORT_PADDING > vw;

  const itemBase =
    "flex w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-xs font-medium transition-colors";

  if (state.kind === "slot") {
    return (
      <div
        ref={menuRef}
        data-popover-portal="true"
        onContextMenu={(e) => e.preventDefault()}
        style={{ left: `${left}px`, top: `${top}px` }}
        className="animate-apple-popover fixed z-[65] w-[228px] rounded-xl border border-black/[0.10] bg-white/95 p-1.5 shadow-2xl backdrop-blur-2xl dark:border-white/[0.12] dark:bg-neutral-900/95"
      >
        <button
          type="button"
          onClick={() => {
            onClose();
            onCreateAtSlot(state.startLocal, state.endLocal);
          }}
          className={`${itemBase} text-neutral-800 hover:bg-blue-500 hover:text-white dark:text-neutral-100`}
        >
          <Plus className="h-3.5 w-3.5 shrink-0" />
          <span className="flex-1">Nuevo evento aquí</span>
        </button>

        <button
          type="button"
          disabled={!hasCopiedEvent}
          onClick={() => {
            if (!hasCopiedEvent) return;
            onClose();
            onPasteAtSlot(state.startLocal);
          }}
          className={`${itemBase} ${
            hasCopiedEvent
              ? "text-neutral-800 hover:bg-blue-500 hover:text-white dark:text-neutral-100"
              : "cursor-not-allowed text-neutral-400 dark:text-neutral-600"
          }`}
        >
          <ClipboardPaste className="h-3.5 w-3.5 shrink-0" />
          <span className="flex-1">Pegar evento</span>
          <span className="text-[10px] opacity-60">Ctrl+V</span>
        </button>
      </div>
    );
  }

  const ev = state.event;
  const permission = getEventGridEditPermission(ev, calendarMap, accounts);
  const isReadOnly = !permission.canEdit;
  const hasExternalAttendees =
    permission.reason === "externalAttendees" ||
    permission.reason === "thirdPartyOrganizer";
  const canChangeCalendar =
    !isReadOnly && !hasExternalAttendees && editableCalendars.length > 0;
  const canDuplicate = editableCalendars.length > 0;

  return (
    <div
      ref={menuRef}
      data-popover-portal="true"
      onContextMenu={(e) => e.preventDefault()}
      style={{ left: `${left}px`, top: `${top}px` }}
      className="animate-apple-popover fixed z-[65] w-[228px] rounded-xl border border-black/[0.10] bg-white/95 p-1.5 shadow-2xl backdrop-blur-2xl dark:border-white/[0.12] dark:bg-neutral-900/95"
    >
      <button
        type="button"
        onClick={() => {
          onClose();
          onEditEvent(ev);
        }}
        onMouseEnter={() => setSubmenuOpen(false)}
        className={`${itemBase} text-neutral-800 hover:bg-blue-500 hover:text-white dark:text-neutral-100`}
      >
        <Pencil className="h-3.5 w-3.5 shrink-0" />
        <span className="flex-1">{isReadOnly ? "Ver detalles" : "Editar"}</span>
      </button>

      {ev.meetingUrl && ev.meetingUrl.trim().length > 0 && (
        <button
          type="button"
          onClick={() => {
            const url = ev.meetingUrl ?? "";
            onClose();
            onJoinMeeting(url);
          }}
          onMouseEnter={() => setSubmenuOpen(false)}
          className={`${itemBase} text-blue-600 hover:bg-blue-500 hover:text-white dark:text-blue-400 dark:hover:text-white`}
        >
          <Video className="h-3.5 w-3.5 shrink-0" />
          <span className="flex-1">Unirse a reunión</span>
        </button>
      )}

      <div className="my-1 h-px bg-black/[0.06] dark:bg-white/[0.08]" />

      <button
        type="button"
        disabled={!canDuplicate}
        onClick={() => {
          if (!canDuplicate) return;
          onClose();
          onDuplicateEvent(ev);
        }}
        onMouseEnter={() => setSubmenuOpen(false)}
        className={`${itemBase} ${
          canDuplicate
            ? "text-neutral-800 hover:bg-blue-500 hover:text-white dark:text-neutral-100"
            : "cursor-not-allowed text-neutral-400 dark:text-neutral-600"
        }`}
      >
        <CopyPlus className="h-3.5 w-3.5 shrink-0" />
        <span className="flex-1">Duplicar</span>
      </button>

      <button
        type="button"
        onClick={() => {
          onClose();
          onCopyEvent(ev);
        }}
        onMouseEnter={() => setSubmenuOpen(false)}
        className={`${itemBase} text-neutral-800 hover:bg-blue-500 hover:text-white dark:text-neutral-100`}
      >
        <Copy className="h-3.5 w-3.5 shrink-0" />
        <span className="flex-1">Copiar</span>
        <span className="text-[10px] opacity-60">Ctrl+C</span>
      </button>

      {/* Change Calendar Submenu */}
      <div
        className="relative"
        onMouseEnter={() => {
          if (canChangeCalendar) setSubmenuOpen(true);
        }}
        onMouseLeave={() => setSubmenuOpen(false)}
      >
        <button
          type="button"
          disabled={!canChangeCalendar}
          onClick={() => {
            if (canChangeCalendar) setSubmenuOpen((v) => !v);
          }}
          className={`${itemBase} ${
            canChangeCalendar
              ? "text-neutral-800 hover:bg-blue-500 hover:text-white dark:text-neutral-100"
              : "cursor-not-allowed text-neutral-400 dark:text-neutral-600"
          }`}
        >
          <CalendarIcon className="h-3.5 w-3.5 shrink-0" />
          <span className="flex-1">Cambiar calendario</span>
          <ChevronRight className="h-3.5 w-3.5 shrink-0 opacity-70" />
        </button>

        {submenuOpen && canChangeCalendar && (
          <div
            data-popover-portal="true"
            style={{
              width: `${SUBMENU_WIDTH}px`,
              ...(openSubmenuLeft
                ? { right: "calc(100% + 4px)" }
                : { left: "calc(100% + 4px)" }),
            }}
            className="animate-apple-popover absolute top-0 z-[66] max-h-64 overflow-y-auto rounded-xl border border-black/[0.10] bg-white/95 p-1.5 shadow-2xl backdrop-blur-2xl dark:border-white/[0.12] dark:bg-neutral-900/95"
          >
            {editableCalendars.map((cal) => {
              const isCurrent = cal.id === ev.calendarId;
              return (
                <button
                  key={cal.id}
                  type="button"
                  onClick={() => {
                    onClose();
                    if (!isCurrent) {
                      onChangeEventCalendar(ev, cal.id);
                    }
                  }}
                  className="flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-left text-xs font-medium text-neutral-800 transition-colors hover:bg-blue-500 hover:text-white dark:text-neutral-100"
                >
                  <span
                    className="h-2.5 w-2.5 shrink-0 rounded-full ring-1 ring-black/10 dark:ring-white/20"
                    style={{ backgroundColor: cal.color }}
                  />
                  <span className="flex-1 truncate">{cal.name}</span>
                  {isCurrent && <Check className="h-3.5 w-3.5 shrink-0" />}
                </button>
              );
            })}
          </div>
        )}
      </div>

      <button
        type="button"
        onClick={() => {
          onClose();
          onExportEventIcs(ev);
        }}
        onMouseEnter={() => setSubmenuOpen(false)}
        className={`${itemBase} text-neutral-800 hover:bg-blue-500 hover:text-white dark:text-neutral-100`}
      >
        <Download className="h-3.5 w-3.5 shrink-0" />
        <span className="flex-1">Exportar .ics</span>
      </button>

      <div className="my-1 h-px bg-black/[0.06] dark:bg-white/[0.08]" />

      <button
        type="button"
        disabled={isReadOnly}
        onClick={() => {
          if (isReadOnly) return;
          onClose();
          onDeleteEvent(ev);
        }}
        onMouseEnter={() => setSubmenuOpen(false)}
        className={`${itemBase} ${
          isReadOnly
            ? "cursor-not-allowed text-neutral-400 dark:text-neutral-600"
            : "text-red-600 hover:bg-red-500 hover:text-white dark:text-red-400 dark:hover:text-white"
        }`}
      >
        <Trash2 className="h-3.5 w-3.5 shrink-0" />
        <span className="flex-1">Eliminar</span>
      </button>
    </div>
  );
}
