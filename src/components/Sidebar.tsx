import {
  useEffect,
  useRef,
  useState,
  type ChangeEvent,
  type RefObject,
} from "react";
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import {
  AlertCircle,
  Check,
  Download,
  Lock,
  Plus,
  Trash2,
  Upload,
} from "lucide-react";
import { MiniCalendar } from "@/components/MiniCalendar";
import type { Account, Calendar, ProviderType } from "@/types/contracts";
import { APPLE_CALENDAR_PALETTE } from "@/types/ui";
import { isTauriRuntime } from "@/utils/tauriEnv";

interface SidebarProps {
  isOpen: boolean;
  selectedDate: Date;
  weekStartsOn: number;
  eventDayKeys: Set<string>;
  onSelectDate: (date: Date) => void;
  accounts: Account[];
  calendars: Calendar[];
  onToggleCalendarVisibility: (calendar: Calendar) => void;
  onChangeCalendarColor: (calendar: Calendar, color: string) => void;
  onCreateLocalCalendar: (name: string, color: string) => Promise<void>;
  onDeleteLocalCalendar: (calendarId: string) => Promise<void>;
  onExportCalendarIcs: (calendar: Calendar) => Promise<void>;
  onImportIcsFile: (filePath: string, calendarId: string) => Promise<void>;
  onImportIcsContent: (icsContent: string, calendarId: string) => Promise<void>;
  onOpenSettingsAccounts: () => void;
}

const PROVIDER_ORDER: ProviderType[] = ["google", "microsoft", "local"];

const PROVIDER_LABELS: Record<ProviderType, string> = {
  google: "Google",
  microsoft: "Microsoft 365",
  local: "En mi PC",
};

export function Sidebar({
  isOpen,
  selectedDate,
  weekStartsOn,
  eventDayKeys,
  onSelectDate,
  accounts,
  calendars,
  onToggleCalendarVisibility,
  onChangeCalendarColor,
  onCreateLocalCalendar,
  onDeleteLocalCalendar,
  onExportCalendarIcs,
  onImportIcsFile,
  onImportIcsContent,
  onOpenSettingsAccounts,
}: SidebarProps) {
  const [paletteOpenForId, setPaletteOpenForId] = useState<string | null>(null);
  const [creatingLocal, setCreatingLocal] = useState(false);
  const [newCalName, setNewCalName] = useState("");
  const [newCalColor, setNewCalColor] = useState<string>(APPLE_CALENDAR_PALETTE[0]);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);

  const fileInputRef = useRef<HTMLInputElement>(null);
  const paletteRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const handleOutside = (e: MouseEvent) => {
      if (
        paletteOpenForId &&
        paletteRef.current &&
        !paletteRef.current.contains(e.target as Node)
      ) {
        setPaletteOpenForId(null);
      }
    };
    document.addEventListener("mousedown", handleOutside);
    return () => document.removeEventListener("mousedown", handleOutside);
  }, [paletteOpenForId]);

  const accountById = new Map(accounts.map((a) => [a.id, a]));

  const defaultTargetCalendarId =
    calendars.find((c) => c.provider === "local" && !c.isReadOnly)?.id ??
    calendars.find((c) => !c.isReadOnly)?.id ??
    calendars[0]?.id ??
    "local";

  const handleCreateSubmit = async () => {
    const trimmed = newCalName.trim();
    if (!trimmed) return;
    await onCreateLocalCalendar(trimmed, newCalColor);
    setNewCalName("");
    setCreatingLocal(false);
  };

  const handleImportClick = async () => {
    if (isTauriRuntime()) {
      try {
        const selected = await openFileDialog({
          title: "Importar calendario (.ics)",
          multiple: false,
          filters: [{ name: "iCalendar", extensions: ["ics"] }],
        });
        if (typeof selected === "string" && selected.length > 0) {
          await onImportIcsFile(selected, defaultTargetCalendarId);
        }
        return;
      } catch {
        // Fallback to hidden file input if dialog plugin is unavailable
      }
    }
    fileInputRef.current?.click();
  };

  const handleFileInputChange = async (e: ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    const text = await file.text();
    await onImportIcsContent(text, defaultTargetCalendarId);
  };

  return (
    <aside
      aria-hidden={!isOpen}
      className={`flex h-full shrink-0 flex-col overflow-hidden bg-neutral-100/65 backdrop-blur-2xl transition-[width,opacity,transform] duration-[220ms] ease-apple dark:bg-neutral-900/65 ${
        isOpen
          ? "w-[248px] translate-x-0 border-r border-black/[0.08] opacity-100 dark:border-white/[0.08]"
          : "pointer-events-none w-0 -translate-x-2 border-r-0 opacity-0"
      }`}
    >
      <div className="flex h-full w-[248px] flex-col">
      <MiniCalendar
        selectedDate={selectedDate}
        weekStartsOn={weekStartsOn}
        eventDayKeys={eventDayKeys}
        onSelectDate={onSelectDate}
      />

      <div className="mx-3 border-t border-black/[0.06] dark:border-white/[0.06]" />

      {/* Calendars List */}
      <div className="flex-1 overflow-y-auto px-2.5 py-3">
        {PROVIDER_ORDER.map((provider) => {
          const providerCalendars = calendars.filter(
            (c) => c.provider === provider,
          );
          const providerAccounts = accounts.filter(
            (a) => a.provider === provider,
          );

          if (
            provider !== "local" &&
            providerCalendars.length === 0 &&
            providerAccounts.length === 0
          ) {
            return null;
          }

          return (
            <div key={provider} className="mb-4 last:mb-1">
              <div className="mb-1 flex items-center justify-between px-1.5">
                <span className="text-[11px] font-semibold uppercase tracking-wider text-neutral-500 dark:text-neutral-400">
                  {PROVIDER_LABELS[provider]}
                </span>
                {provider === "local" && (
                  <button
                    type="button"
                    onClick={() => setCreatingLocal((v) => !v)}
                    title="Nuevo calendario local"
                    className="flex h-5 w-5 items-center justify-center rounded text-neutral-500 transition-colors hover:bg-black/[0.06] hover:text-neutral-800 dark:text-neutral-400 dark:hover:bg-white/[0.08] dark:hover:text-neutral-100"
                  >
                    <Plus className="h-3.5 w-3.5" />
                  </button>
                )}
              </div>

              {/* Account email/status subheaders for remote providers */}
              {provider !== "local" &&
                providerAccounts.map((acc) => {
                  const accCals = providerCalendars.filter(
                    (c) => c.accountId === acc.id,
                  );
                  return (
                    <div key={acc.id} className="mb-2">
                      <div className="mb-1 flex items-center justify-between px-1.5">
                        <span
                          className="truncate text-[11px] font-medium text-neutral-600 dark:text-neutral-300"
                          title={acc.email}
                        >
                          {acc.email}
                        </span>
                        {(acc.status === "authRequired" ||
                          acc.status === "error") && (
                          <button
                            type="button"
                            onClick={onOpenSettingsAccounts}
                            title={acc.lastError ?? "Requiere reconexión"}
                            className="shrink-0 text-amber-500 hover:text-amber-600"
                          >
                            <AlertCircle className="h-3.5 w-3.5" />
                          </button>
                        )}
                      </div>
                      {accCals.map((cal) => (
                        <CalendarRow
                          key={cal.id}
                          calendar={cal}
                          paletteOpen={paletteOpenForId === cal.id}
                          paletteRef={
                            paletteOpenForId === cal.id ? paletteRef : undefined
                          }
                          confirmDelete={confirmDeleteId === cal.id}
                          onToggleVisibility={() =>
                            onToggleCalendarVisibility(cal)
                          }
                          onTogglePalette={() =>
                            setPaletteOpenForId((cur) =>
                              cur === cal.id ? null : cal.id,
                            )
                          }
                          onPickColor={(color) => {
                            onChangeCalendarColor(cal, color);
                            setPaletteOpenForId(null);
                          }}
                          onExport={() => void onExportCalendarIcs(cal)}
                          onRequestDelete={() => setConfirmDeleteId(cal.id)}
                          onCancelDelete={() => setConfirmDeleteId(null)}
                          onConfirmDelete={() => {
                            setConfirmDeleteId(null);
                            void onDeleteLocalCalendar(cal.id);
                          }}
                        />
                      ))}
                    </div>
                  );
                })}

              {/* Local calendars or orphan provider calendars */}
              {(provider === "local"
                ? providerCalendars
                : providerCalendars.filter(
                    (c) => !accountById.has(c.accountId),
                  )
              ).map((cal) => (
                <CalendarRow
                  key={cal.id}
                  calendar={cal}
                  paletteOpen={paletteOpenForId === cal.id}
                  paletteRef={
                    paletteOpenForId === cal.id ? paletteRef : undefined
                  }
                  confirmDelete={confirmDeleteId === cal.id}
                  onToggleVisibility={() => onToggleCalendarVisibility(cal)}
                  onTogglePalette={() =>
                    setPaletteOpenForId((cur) =>
                      cur === cal.id ? null : cal.id,
                    )
                  }
                  onPickColor={(color) => {
                    onChangeCalendarColor(cal, color);
                    setPaletteOpenForId(null);
                  }}
                  onExport={() => void onExportCalendarIcs(cal)}
                  onRequestDelete={() => setConfirmDeleteId(cal.id)}
                  onCancelDelete={() => setConfirmDeleteId(null)}
                  onConfirmDelete={() => {
                    setConfirmDeleteId(null);
                    void onDeleteLocalCalendar(cal.id);
                  }}
                />
              ))}

              {/* Inline local calendar creator */}
              {provider === "local" && creatingLocal && (
                <div className="mt-1.5 rounded-lg border border-black/[0.08] bg-white/80 p-2 shadow-sm dark:border-white/[0.10] dark:bg-neutral-800/80">
                  <input
                    type="text"
                    value={newCalName}
                    onChange={(e) => setNewCalName(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") void handleCreateSubmit();
                      if (e.key === "Escape") setCreatingLocal(false);
                    }}
                    autoFocus
                    placeholder="Nombre del calendario"
                    className="mb-2 w-full rounded-md border border-black/[0.08] bg-white px-2 py-1 text-xs text-neutral-900 outline-none focus:border-blue-500 dark:border-white/[0.10] dark:bg-neutral-900 dark:text-neutral-100"
                  />
                  <div className="mb-2 flex items-center justify-between gap-1">
                    {APPLE_CALENDAR_PALETTE.map((hex) => (
                      <button
                        key={hex}
                        type="button"
                        onClick={() => setNewCalColor(hex)}
                        aria-label={`Color ${hex}`}
                        className={`h-4 w-4 rounded-full transition-transform ${
                          newCalColor === hex
                            ? "scale-110 ring-2 ring-neutral-900/40 ring-offset-1 dark:ring-white/60"
                            : "hover:scale-105"
                        }`}
                        style={{ backgroundColor: hex }}
                      />
                    ))}
                  </div>
                  <div className="flex justify-end gap-1.5">
                    <button
                      type="button"
                      onClick={() => setCreatingLocal(false)}
                      className="rounded-md px-2 py-1 text-[11px] font-medium text-neutral-500 hover:bg-black/[0.05] dark:text-neutral-400 dark:hover:bg-white/[0.06]"
                    >
                      Cancelar
                    </button>
                    <button
                      type="button"
                      onClick={() => void handleCreateSubmit()}
                      className="rounded-md bg-blue-500 px-2.5 py-1 text-[11px] font-medium text-white hover:bg-blue-600"
                    >
                      Crear
                    </button>
                  </div>
                </div>
              )}
            </div>
          );
        })}

        {accounts.filter((a) => a.provider !== "local").length === 0 && (
          <div className="mt-2 rounded-xl border border-dashed border-black/[0.10] bg-white/40 p-3 text-center dark:border-white/[0.10] dark:bg-white/[0.03]">
            <p className="text-[11px] text-neutral-500 dark:text-neutral-400">
              Conecta Google o Microsoft 365 para sincronizar tus calendarios.
            </p>
            <button
              type="button"
              onClick={onOpenSettingsAccounts}
              className="mt-1.5 text-[11px] font-medium text-blue-600 hover:underline dark:text-blue-400"
            >
              Añadir cuenta...
            </button>
          </div>
        )}
      </div>

      {/* Footer Actions: Import .ics */}
      <div className="border-t border-black/[0.08] p-2.5 dark:border-white/[0.08]">
        <input
          ref={fileInputRef}
          type="file"
          accept=".ics,text/calendar"
          onChange={(e) => void handleFileInputChange(e)}
          className="hidden"
        />
        <button
          type="button"
          onClick={() => void handleImportClick()}
          className="flex w-full items-center justify-center gap-1.5 rounded-lg border border-black/[0.08] bg-white/75 px-3 py-1.5 text-xs font-medium text-neutral-700 shadow-sm transition-colors hover:bg-white dark:border-white/[0.08] dark:bg-white/[0.06] dark:text-neutral-200 dark:hover:bg-white/[0.10]"
        >
          <Upload className="h-3.5 w-3.5" />
          <span>Importar .ics</span>
        </button>
      </div>
      </div>
    </aside>
  );
}

interface CalendarRowProps {
  calendar: Calendar;
  paletteOpen: boolean;
  paletteRef?: RefObject<HTMLDivElement | null>;
  confirmDelete: boolean;
  onToggleVisibility: () => void;
  onTogglePalette: () => void;
  onPickColor: (color: string) => void;
  onExport: () => void;
  onRequestDelete: () => void;
  onCancelDelete: () => void;
  onConfirmDelete: () => void;
}

function CalendarRow({
  calendar,
  paletteOpen,
  paletteRef,
  confirmDelete,
  onToggleVisibility,
  onTogglePalette,
  onPickColor,
  onExport,
  onRequestDelete,
  onCancelDelete,
  onConfirmDelete,
}: CalendarRowProps) {
  return (
    <div className="group relative flex items-center justify-between rounded-lg px-1.5 py-1 transition-colors hover:bg-black/[0.05] dark:hover:bg-white/[0.06]">
      <div className="flex min-w-0 flex-1 items-center gap-2">
        <button
          type="button"
          onClick={onToggleVisibility}
          aria-label={`Alternar visibilidad de ${calendar.name}`}
          className="flex h-4 w-4 shrink-0 items-center justify-center rounded-[4px] border transition-colors"
          style={{
            backgroundColor: calendar.isVisible ? calendar.color : "transparent",
            borderColor: calendar.color,
          }}
        >
          {calendar.isVisible && (
            <Check className="h-3 w-3 stroke-[3] text-white" />
          )}
        </button>

        <button
          type="button"
          onClick={onTogglePalette}
          title="Cambiar color"
          className="h-2.5 w-2.5 shrink-0 rounded-full ring-1 ring-black/10 transition-transform hover:scale-125 dark:ring-white/20"
          style={{ backgroundColor: calendar.color }}
        />

        <span
          onClick={onToggleVisibility}
          className={`cursor-pointer truncate text-[13px] ${
            calendar.isVisible
              ? "text-neutral-800 dark:text-neutral-100"
              : "text-neutral-400 dark:text-neutral-500"
          }`}
          title={calendar.name}
        >
          {calendar.name}
        </span>

        {calendar.isReadOnly && (
          <Lock
            className="h-3 w-3 shrink-0 text-neutral-400"
            aria-label="Solo lectura"
          />
        )}
      </div>

      {/* Hover actions */}
      {confirmDelete ? (
        <div className="flex items-center gap-1">
          <button
            type="button"
            onClick={onConfirmDelete}
            className="rounded bg-red-500 px-1.5 py-0.5 text-[10px] font-medium text-white hover:bg-red-600"
          >
            Borrar
          </button>
          <button
            type="button"
            onClick={onCancelDelete}
            className="rounded px-1 py-0.5 text-[10px] text-neutral-500 hover:bg-black/[0.06] dark:text-neutral-400"
          >
            No
          </button>
        </div>
      ) : (
        <div className="flex items-center gap-0.5 opacity-0 transition-opacity group-hover:opacity-100">
          <button
            type="button"
            onClick={onExport}
            title="Exportar .ics"
            className="flex h-5 w-5 items-center justify-center rounded text-neutral-400 hover:bg-black/[0.06] hover:text-neutral-700 dark:hover:bg-white/[0.08] dark:hover:text-neutral-200"
          >
            <Download className="h-3 w-3" />
          </button>
          {calendar.provider === "local" && !calendar.isPrimary && (
            <button
              type="button"
              onClick={onRequestDelete}
              title="Eliminar calendario local"
              className="flex h-5 w-5 items-center justify-center rounded text-neutral-400 hover:bg-red-500/10 hover:text-red-500"
            >
              <Trash2 className="h-3 w-3" />
            </button>
          )}
        </div>
      )}

      {/* Color Palette Popover */}
      {paletteOpen && (
        <div
          ref={paletteRef}
          className="animate-popover-in absolute left-7 top-7 z-40 flex items-center gap-1.5 rounded-xl border border-black/[0.08] bg-white/95 p-2 shadow-xl backdrop-blur-xl dark:border-white/[0.10] dark:bg-neutral-800/95"
        >
          {APPLE_CALENDAR_PALETTE.map((hex) => (
            <button
              key={hex}
              type="button"
              onClick={() => onPickColor(hex)}
              aria-label={`Elegir color ${hex}`}
              className={`h-4 w-4 rounded-full transition-transform hover:scale-110 ${
                calendar.color.toLowerCase() === hex.toLowerCase()
                  ? "ring-2 ring-neutral-900/40 ring-offset-1 dark:ring-white/60"
                  : ""
              }`}
              style={{ backgroundColor: hex }}
            />
          ))}
        </div>
      )}
    </div>
  );
}
