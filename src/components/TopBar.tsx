import { useEffect, useRef, useState, type CSSProperties, type RefObject } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  ChevronLeft,
  ChevronRight,
  Copy,
  Minus,
  PanelLeft,
  Plus,
  RefreshCw,
  Search,
  Settings,
  Square,
  X,
} from "lucide-react";
import { SearchPopover } from "@/components/SearchPopover";
import type {
  Calendar,
  CalendarEvent,
  DateFormat,
  SyncStatus,
} from "@/types/contracts";
import type {
  CalendarViewType,
  NextMeetingInfo,
  PopoverAnchor,
} from "@/types/ui";
import { isTauriRuntime } from "@/utils/tauriEnv";

interface TopBarProps {
  sidebarOpen: boolean;
  onToggleSidebar: () => void;
  view: CalendarViewType;
  onChangeView: (view: CalendarViewType) => void;
  periodLabel: string;
  onPrev: () => void;
  onToday: () => void;
  onNext: () => void;
  onOpenQuickEvent: (anchorRect: DOMRect) => void;
  syncStatus: SyncStatus | null;
  onTriggerSync: () => void;
  searchInputRef: RefObject<HTMLInputElement | null>;
  searchQuery: string;
  onSearchQueryChange: (value: string) => void;
  searchOpen: boolean;
  onSearchOpenChange: (open: boolean) => void;
  calendars: Calendar[];
  dateFormat: DateFormat;
  use24hTime: boolean;
  fallbackEvents: CalendarEvent[];
  onSelectSearchEvent: (event: CalendarEvent) => void;
  nextMeeting: NextMeetingInfo | null;
  onSelectNextMeeting: (event: CalendarEvent, anchor: PopoverAnchor) => void;
  onJoinMeeting: (url: string) => void;
  onOpenSettings: () => void;
}

const VIEW_ITEMS: Array<{ key: CalendarViewType; label: string }> = [
  { key: "day", label: "Día" },
  { key: "week", label: "Semana" },
  { key: "month", label: "Mes" },
  { key: "year", label: "Año" },
];

export function TopBar({
  sidebarOpen,
  onToggleSidebar,
  view,
  onChangeView,
  periodLabel,
  onPrev,
  onToday,
  onNext,
  onOpenQuickEvent,
  syncStatus,
  onTriggerSync,
  searchInputRef,
  searchQuery,
  onSearchQueryChange,
  searchOpen,
  onSearchOpenChange,
  calendars,
  dateFormat,
  use24hTime,
  fallbackEvents,
  onSelectSearchEvent,
  nextMeeting,
  onSelectNextMeeting,
  onJoinMeeting,
  onOpenSettings,
}: TopBarProps) {
  const [isMaximized, setIsMaximized] = useState(false);
  const searchContainerRef = useRef<HTMLDivElement>(null);
  const quickAddBtnRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let unlisten: (() => void) | undefined;

    const setup = async () => {
      try {
        const win = getCurrentWindow();
        setIsMaximized(await win.isMaximized());
        unlisten = await win.onResized(async () => {
          try {
            setIsMaximized(await win.isMaximized());
          } catch {
            // Ignore outside Tauri
          }
        });
      } catch {
        // Ignore in browser preview
      }
    };

    void setup();
    return () => {
      if (unlisten) unlisten();
    };
  }, []);

  useEffect(() => {
    const handlePointerDown = (e: MouseEvent) => {
      if (
        searchOpen &&
        searchContainerRef.current &&
        !searchContainerRef.current.contains(e.target as Node)
      ) {
        onSearchOpenChange(false);
      }
    };
    document.addEventListener("mousedown", handlePointerDown);
    return () => document.removeEventListener("mousedown", handlePointerDown);
  }, [searchOpen, onSearchOpenChange]);

  const handleMinimize = async () => {
    try {
      await getCurrentWindow().minimize();
    } catch {
      // Safe browser fallback
    }
  };

  const handleToggleMaximize = async () => {
    try {
      const win = getCurrentWindow();
      await win.toggleMaximize();
      setIsMaximized(await win.isMaximized());
    } catch {
      // Safe browser fallback
    }
  };

  const handleClose = async () => {
    try {
      await getCurrentWindow().close();
    } catch {
      // Safe browser fallback
    }
  };

  const isSyncing = syncStatus?.state === "syncing";
  const hasSyncError = syncStatus?.state === "error";
  const isOffline = syncStatus?.state === "offline";
  const pendingCount = syncStatus?.pendingOutboxCount ?? 0;

  return (
    <header
      data-tauri-drag-region
      className="relative z-30 flex h-11 shrink-0 items-center justify-between border-b border-black/[0.08] bg-neutral-100/80 pl-2.5 pr-0 backdrop-blur-2xl dark:border-white/[0.08] dark:bg-neutral-900/80"
    >
      {/* Left Section: Sidebar, Quick Add, Date Navigation, Period Title */}
      <div className="flex min-w-0 items-center gap-1.5">
        <button
          type="button"
          onClick={onToggleSidebar}
          title={sidebarOpen ? "Ocultar barra lateral" : "Mostrar barra lateral"}
          className="flex h-7 w-7 items-center justify-center rounded-md text-neutral-600 transition-colors hover:bg-black/[0.06] active:scale-95 dark:text-neutral-300 dark:hover:bg-white/[0.08]"
        >
          <PanelLeft className="h-4 w-4" />
        </button>

        <button
          ref={quickAddBtnRef}
          type="button"
          onClick={() => {
            if (quickAddBtnRef.current) {
              onOpenQuickEvent(quickAddBtnRef.current.getBoundingClientRect());
            }
          }}
          title="Evento rápido (Ctrl+N)"
          className="flex h-7 w-7 items-center justify-center rounded-md text-neutral-700 transition-colors hover:bg-black/[0.06] active:scale-95 dark:text-neutral-200 dark:hover:bg-white/[0.08]"
        >
          <Plus className="h-4 w-4" />
        </button>

        <div className="mx-1 flex items-center rounded-lg border border-black/[0.08] bg-white/70 p-0.5 shadow-sm dark:border-white/[0.08] dark:bg-white/[0.06]">
          <button
            type="button"
            onClick={onPrev}
            title="Anterior"
            className="flex h-6 w-6 items-center justify-center rounded-md text-neutral-600 transition-colors hover:bg-black/[0.05] dark:text-neutral-300 dark:hover:bg-white/[0.08]"
          >
            <ChevronLeft className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            onClick={onToday}
            title="Ir a hoy (T)"
            className="h-6 rounded-md px-2 text-xs font-medium text-neutral-800 transition-colors hover:bg-black/[0.05] dark:text-neutral-100 dark:hover:bg-white/[0.08]"
          >
            Hoy
          </button>
          <button
            type="button"
            onClick={onNext}
            title="Siguiente"
            className="flex h-6 w-6 items-center justify-center rounded-md text-neutral-600 transition-colors hover:bg-black/[0.05] dark:text-neutral-300 dark:hover:bg-white/[0.08]"
          >
            <ChevronRight className="h-3.5 w-3.5" />
          </button>
        </div>

        <h1
          data-tauri-drag-region
          className="ml-1 truncate text-[15px] font-semibold tracking-tight text-neutral-900 dark:text-neutral-100"
        >
          {periodLabel}
        </h1>
      </div>

      {/* Drag spacer */}
      <div data-tauri-drag-region className="h-full min-w-[16px] flex-1" />

      {/* Center Section: Apple Segmented View Switcher */}
      <div className="flex items-center rounded-lg border border-black/[0.08] bg-black/[0.04] p-0.5 dark:border-white/[0.08] dark:bg-white/[0.06]">
        {VIEW_ITEMS.map((item) => {
          const active = view === item.key;
          return (
            <button
              key={item.key}
              type="button"
              onClick={() => onChangeView(item.key)}
              className={`h-6 rounded-[6px] px-3 text-xs font-medium transition-all ${
                active
                  ? "bg-white text-neutral-900 shadow-sm dark:bg-neutral-700 dark:text-white"
                  : "text-neutral-600 hover:text-neutral-900 dark:text-neutral-400 dark:hover:text-neutral-200"
              }`}
            >
              {item.label}
            </button>
          );
        })}
      </div>

      {/* Drag spacer */}
      <div data-tauri-drag-region className="h-full min-w-[12px] flex-1" />

      {/* Upcoming / In-Progress Meeting Pill */}
      {nextMeeting && (
        <div
          style={{ WebkitAppRegion: "no-drag" } as CSSProperties}
          className="mr-1.5 flex h-7 min-w-0 shrink-0 items-center gap-1 rounded-full border border-black/[0.08] bg-white/80 pl-2 pr-1 shadow-sm backdrop-blur-md transition-colors hover:bg-white dark:border-white/[0.10] dark:bg-white/[0.08] dark:hover:bg-white/[0.12]"
        >
          <button
            type="button"
            onClick={(e) => {
              const rect = e.currentTarget.getBoundingClientRect();
              onSelectNextMeeting(nextMeeting.event, {
                x: rect.left,
                y: rect.bottom,
                rect: {
                  left: rect.left,
                  top: rect.top,
                  right: rect.right,
                  bottom: rect.bottom,
                  width: rect.width,
                  height: rect.height,
                },
              });
            }}
            title={`${nextMeeting.statusLabel} · ${nextMeeting.event.title}`}
            className="flex min-w-0 items-center gap-1.5 py-0.5 pr-1 text-left text-[11px] text-neutral-800 dark:text-neutral-100"
          >
            <span className="relative flex h-2 w-2 shrink-0 items-center justify-center">
              {nextMeeting.isInProgress && (
                <span
                  className="absolute inline-flex h-full w-full animate-ping rounded-full opacity-75"
                  style={{ backgroundColor: nextMeeting.calendarColor }}
                />
              )}
              <span
                className="relative inline-flex h-2 w-2 rounded-full"
                style={{ backgroundColor: nextMeeting.calendarColor }}
              />
            </span>
            <span className="max-w-[160px] truncate lg:max-w-[200px]">
              <span
                className={`font-semibold ${
                  nextMeeting.isInProgress
                    ? "text-blue-600 dark:text-blue-400"
                    : "text-neutral-700 dark:text-neutral-200"
                }`}
              >
                {nextMeeting.statusLabel}
              </span>
              <span className="text-neutral-400 dark:text-neutral-500"> · </span>
              <span className="font-medium">
                {nextMeeting.event.title || "(Sin título)"}
              </span>
            </span>
          </button>

          {nextMeeting.event.meetingUrl && (
            <button
              type="button"
              onClick={() => {
                if (nextMeeting.event.meetingUrl) {
                  onJoinMeeting(nextMeeting.event.meetingUrl);
                }
              }}
              className="shrink-0 rounded-full bg-blue-500 px-2 py-0.5 text-[10px] font-semibold text-white shadow-sm transition-colors hover:bg-blue-600 active:scale-95"
            >
              Unirse
            </button>
          )}
        </div>
      )}

      {/* Right Section: Sync, Search, Settings, Windows Window Controls */}
      <div className="flex h-full items-center gap-1.5">
        <button
          type="button"
          onClick={onTriggerSync}
          title={
            syncStatus?.message ??
            (isSyncing
              ? "Sincronizando..."
              : `Sincronizar ahora (Ctrl+S)${pendingCount > 0 ? ` · ${pendingCount} pendientes` : ""}`)
          }
          className="relative flex h-7 items-center gap-1.5 rounded-md px-2 text-xs font-medium text-neutral-600 transition-colors hover:bg-black/[0.06] dark:text-neutral-300 dark:hover:bg-white/[0.08]"
        >
          <RefreshCw
            className={`h-3.5 w-3.5 ${
              isSyncing
                ? "animate-spin text-blue-500"
                : hasSyncError
                  ? "text-red-500"
                  : isOffline
                    ? "text-amber-500"
                    : ""
            }`}
          />
          {pendingCount > 0 && (
            <span className="inline-flex h-4 min-w-[16px] items-center justify-center rounded-full bg-blue-500 px-1 text-[10px] font-semibold text-white tabular-nums">
              {pendingCount}
            </span>
          )}
          {hasSyncError && pendingCount === 0 && (
            <span className="h-1.5 w-1.5 rounded-full bg-red-500" />
          )}
        </button>

        {/* Search Input + Popover */}
        <div ref={searchContainerRef} className="relative">
          <div className="flex h-7 w-44 items-center gap-1.5 rounded-lg border border-black/[0.08] bg-white/75 px-2 transition-all focus-within:w-56 focus-within:border-blue-500/60 focus-within:ring-2 focus-within:ring-blue-500/20 dark:border-white/[0.08] dark:bg-white/[0.07] dark:focus-within:border-blue-400/60">
            <Search className="h-3.5 w-3.5 shrink-0 text-neutral-400" />
            <input
              ref={searchInputRef}
              type="text"
              value={searchQuery}
              onFocus={() => onSearchOpenChange(true)}
              onChange={(e) => {
                onSearchQueryChange(e.target.value);
                onSearchOpenChange(true);
              }}
              placeholder="Buscar"
              aria-label="Buscar eventos"
              className="w-full bg-transparent text-xs text-neutral-900 placeholder-neutral-400 outline-none dark:text-neutral-100 dark:placeholder-neutral-500"
            />
            {searchQuery && (
              <button
                type="button"
                onClick={() => {
                  onSearchQueryChange("");
                  onSearchOpenChange(false);
                }}
                aria-label="Limpiar búsqueda"
                className="rounded p-0.5 text-neutral-400 hover:text-neutral-600 dark:hover:text-neutral-200"
              >
                <X className="h-3 w-3" />
              </button>
            )}
          </div>

          <SearchPopover
            query={searchQuery}
            isOpen={searchOpen}
            calendars={calendars}
            dateFormat={dateFormat}
            use24hTime={use24hTime}
            fallbackEvents={fallbackEvents}
            onSelectEvent={(ev) => {
              onSearchOpenChange(false);
              onSelectSearchEvent(ev);
            }}
            onClose={() => onSearchOpenChange(false)}
          />
        </div>

        <button
          type="button"
          onClick={onOpenSettings}
          title="Cuentas y ajustes"
          className="flex h-7 w-7 items-center justify-center rounded-md text-neutral-600 transition-colors hover:bg-black/[0.06] dark:text-neutral-300 dark:hover:bg-white/[0.08]"
        >
          <Settings className="h-4 w-4" />
        </button>

        {/* Custom Windows Caption Controls */}
        <div className="ml-1 flex h-full items-center border-l border-black/[0.06] dark:border-white/[0.06]">
          <button
            type="button"
            onClick={() => void handleMinimize()}
            title="Minimizar"
            aria-label="Minimizar ventana"
            className="flex h-full w-11 items-center justify-center text-neutral-600 transition-colors hover:bg-black/[0.06] dark:text-neutral-300 dark:hover:bg-white/[0.08]"
          >
            <Minus className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            onClick={() => void handleToggleMaximize()}
            title={isMaximized ? "Restaurar" : "Maximizar"}
            aria-label={isMaximized ? "Restaurar ventana" : "Maximizar ventana"}
            className="flex h-full w-11 items-center justify-center text-neutral-600 transition-colors hover:bg-black/[0.06] dark:text-neutral-300 dark:hover:bg-white/[0.08]"
          >
            {isMaximized ? (
              <Copy className="h-3 w-3" />
            ) : (
              <Square className="h-3 w-3" />
            )}
          </button>
          <button
            type="button"
            onClick={() => void handleClose()}
            title="Cerrar a la bandeja"
            aria-label="Cerrar ventana"
            className="flex h-full w-11 items-center justify-center text-neutral-600 transition-colors hover:bg-red-500 hover:text-white dark:text-neutral-300 dark:hover:bg-red-600 dark:hover:text-white"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>
    </header>
  );
}
