import { useEffect, useState } from "react";
import {
  AlertCircle,
  CheckCircle2,
  Cloud,
  ExternalLink,
  Loader2,
  RefreshCw,
  Settings,
  Trash2,
  Users,
  X,
} from "lucide-react";
import { AppleSelect, type AppleSelectOption } from "@/components/ui/AppleSelect";
import { tauriApi } from "@/services/tauriApi";
import type {
  Account,
  AppSettings,
  Calendar,
  ConflictResolutionStrategy,
  DateFormat,
  OAuthStartResult,
  ProviderType,
  SyncOutboxItem,
  SyncStatus,
} from "@/types/contracts";
import { REMINDER_OPTIONS, type ThemeMode } from "@/types/ui";
import {
  DATE_FORMAT_OPTIONS,
  formatDateTimeByPreference,
} from "@/utils/dateFormat";
import { parseUtcToLocal } from "@/utils/dateUtils";
import { formatErrorMessage, isTauriRuntime } from "@/utils/tauriEnv";

export type SettingsTab = "general" | "accounts" | "sync";

interface SettingsModalProps {
  isOpen: boolean;
  initialTab: SettingsTab;
  settings: AppSettings;
  accounts: Account[];
  calendars: Calendar[];
  syncStatus: SyncStatus | null;
  themeMode: ThemeMode;
  onChangeThemeMode: (mode: ThemeMode) => void;
  onUpdateSettings: (next: AppSettings) => Promise<void>;
  onDisconnectAccount: (accountId: string) => Promise<void>;
  onTriggerSync: () => Promise<void>;
  onNotify: (kind: "info" | "success" | "error", text: string) => void;
  onClose: () => void;
}

const CONFLICT_OPTIONS: Array<{
  value: ConflictResolutionStrategy;
  label: string;
  desc: string;
}> = [
  {
    value: "lastWriteWins",
    label: "Última modificación gana",
    desc: "Conserva automáticamente el cambio más reciente entre local y remoto.",
  },
  {
    value: "preferLocal",
    label: "Preferir local",
    desc: "Prioriza los cambios realizados desde Chronos en este equipo.",
  },
  {
    value: "preferRemote",
    label: "Preferir remoto",
    desc: "Prioriza la versión del servidor en Google o Microsoft 365.",
  },
];

export function SettingsModal({
  isOpen,
  initialTab,
  settings,
  accounts,
  calendars,
  syncStatus,
  themeMode,
  onChangeThemeMode,
  onUpdateSettings,
  onDisconnectAccount,
  onTriggerSync,
  onNotify,
  onClose,
}: SettingsModalProps) {
  const [activeTab, setActiveTab] = useState<SettingsTab>(initialTab);
  const [outbox, setOutbox] = useState<SyncOutboxItem[]>([]);
  const [loadingOutbox, setLoadingOutbox] = useState(false);
  const [connectingProvider, setConnectingProvider] =
    useState<ProviderType | null>(null);
  const [pendingOAuth, setPendingOAuth] = useState<OAuthStartResult | null>(
    null,
  );
  const [authError, setAuthError] = useState<string | null>(null);

  useEffect(() => {
    if (isOpen) {
      setActiveTab(initialTab);
      setPendingOAuth(null);
      setAuthError(null);
      setConnectingProvider(null);
    }
  }, [isOpen, initialTab]);

  useEffect(() => {
    if (!isOpen || !isTauriRuntime()) return;
    let unlisten: (() => void) | undefined;
    let cancelled = false;

    const bind = async () => {
      try {
        const fn = await tauriApi.onAuthCompleted((payload) => {
          setPendingOAuth(null);
          if (payload.success) {
            setAuthError(null);
          } else {
            setAuthError(
              payload.error ?? "No se pudo completar la autenticación.",
            );
          }
        });
        if (cancelled) {
          fn();
        } else {
          unlisten = fn;
        }
      } catch {
        // Ignore outside Tauri
      }
    };

    void bind();
    return () => {
      cancelled = true;
      if (unlisten) unlisten();
    };
  }, [isOpen]);

  useEffect(() => {
    if (!isOpen || activeTab !== "sync") return;
    let cancelled = false;

    const loadOutbox = async () => {
      if (!isTauriRuntime()) {
        setOutbox([]);
        return;
      }
      setLoadingOutbox(true);
      try {
        const items = await tauriApi.listSyncOutbox();
        if (!cancelled) setOutbox(items);
      } catch {
        if (!cancelled) setOutbox([]);
      } finally {
        if (!cancelled) setLoadingOutbox(false);
      }
    };

    void loadOutbox();
    return () => {
      cancelled = true;
    };
  }, [isOpen, activeTab, syncStatus]);

  if (!isOpen) return null;

  const inTauri = isTauriRuntime();

  const handleStartOAuth = async (provider: "google" | "microsoft") => {
    if (!inTauri) {
      onNotify(
        "error",
        "La vinculación de cuentas solo funciona dentro de la ventana de escritorio Chronos (ejecuta `npm run tauri dev`), no en una pestaña del navegador.",
      );
      return;
    }
    setAuthError(null);
    setConnectingProvider(provider);
    try {
      const res = await tauriApi.startOAuthFlow(provider);
      setPendingOAuth(res);
      onNotify(
        "info",
        `Autorización iniciada para ${provider === "google" ? "Google" : "Microsoft 365"}. Completa el acceso en el navegador.`,
      );
    } catch (err) {
      const msg = formatErrorMessage(err);
      setAuthError(msg);
      onNotify("error", msg);
    } finally {
      setConnectingProvider(null);
    }
  };

  const remoteAccounts = accounts.filter((a) => a.provider !== "local");

  const savePartialSettings = (patch: Partial<AppSettings>) => {
    void onUpdateSettings({ ...settings, ...patch });
  };

  const themeOptions: AppleSelectOption<ThemeMode>[] = [
    { value: "system", label: "Automático (Sistema)" },
    { value: "light", label: "Claro" },
    { value: "dark", label: "Oscuro" },
  ];

  const dateFormatOptions: AppleSelectOption<DateFormat>[] =
    DATE_FORMAT_OPTIONS.map((opt) => ({
      value: opt.value,
      label: opt.label,
      description: opt.example,
    }));

  const weekStartOptions: AppleSelectOption<number>[] = [
    { value: 1, label: "Lunes" },
    { value: 0, label: "Domingo" },
  ];

  const defaultCalendarOptions: AppleSelectOption<string>[] = [
    { value: "", label: "Automático" },
    ...calendars
      .filter((c) => !c.isReadOnly)
      .map((c) => ({ value: c.id, label: c.name, dotColor: c.color })),
  ];

  const reminderOptions: AppleSelectOption<number>[] = REMINDER_OPTIONS.filter(
    (o) => o.value >= 0,
  ).map((o) => ({ value: o.value, label: o.label }));

  const syncIntervalOptions: AppleSelectOption<number>[] = [
    { value: 60, label: "Cada 1 minuto" },
    { value: 300, label: "Cada 5 minutos" },
    { value: 900, label: "Cada 15 minutos" },
    { value: 1800, label: "Cada 30 minutos" },
  ];

  return (
    <div
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/25 p-4 backdrop-blur-sm dark:bg-black/45"
    >
      <div className="animate-popover-in flex h-[540px] w-full max-w-[680px] overflow-hidden rounded-2xl border border-black/[0.08] bg-white/95 shadow-2xl backdrop-blur-2xl dark:border-white/[0.12] dark:bg-neutral-900/95">
        {/* Left Navigation Sidebar */}
        <div className="flex w-44 shrink-0 flex-col border-r border-black/[0.08] bg-neutral-100/70 p-3 dark:border-white/[0.08] dark:bg-neutral-950/60">
          <div className="mb-3 px-2 text-xs font-semibold uppercase tracking-wider text-neutral-400 dark:text-neutral-500">
            Ajustes
          </div>

          <button
            type="button"
            onClick={() => setActiveTab("general")}
            className={`flex items-center gap-2 rounded-lg px-2.5 py-2 text-xs font-medium transition-colors ${
              activeTab === "general"
                ? "bg-blue-500 text-white shadow-sm"
                : "text-neutral-700 hover:bg-black/[0.05] dark:text-neutral-300 dark:hover:bg-white/[0.06]"
            }`}
          >
            <Settings className="h-3.5 w-3.5" />
            <span>General</span>
          </button>

          <button
            type="button"
            onClick={() => setActiveTab("accounts")}
            className={`mt-1 flex items-center gap-2 rounded-lg px-2.5 py-2 text-xs font-medium transition-colors ${
              activeTab === "accounts"
                ? "bg-blue-500 text-white shadow-sm"
                : "text-neutral-700 hover:bg-black/[0.05] dark:text-neutral-300 dark:hover:bg-white/[0.06]"
            }`}
          >
            <Users className="h-3.5 w-3.5" />
            <span>Cuentas</span>
          </button>

          <button
            type="button"
            onClick={() => setActiveTab("sync")}
            className={`mt-1 flex items-center gap-2 rounded-lg px-2.5 py-2 text-xs font-medium transition-colors ${
              activeTab === "sync"
                ? "bg-blue-500 text-white shadow-sm"
                : "text-neutral-700 hover:bg-black/[0.05] dark:text-neutral-300 dark:hover:bg-white/[0.06]"
            }`}
          >
            <Cloud className="h-3.5 w-3.5" />
            <span>Sincronización</span>
          </button>
        </div>

        {/* Content Pane */}
        <div className="flex min-w-0 flex-1 flex-col">
          <div className="flex items-center justify-between border-b border-black/[0.08] px-5 py-3.5 dark:border-white/[0.08]">
            <h2 className="text-sm font-semibold text-neutral-900 dark:text-neutral-100">
              {activeTab === "general"
                ? "Preferencias generales"
                : activeTab === "accounts"
                  ? "Cuentas conectadas"
                  : "Sincronización y conflictos"}
            </h2>
            <button
              type="button"
              onClick={onClose}
              aria-label="Cerrar ajustes"
              className="rounded-lg p-1 text-neutral-400 transition-colors hover:bg-black/[0.06] hover:text-neutral-700 dark:hover:bg-white/[0.08] dark:hover:text-neutral-200"
            >
              <X className="h-4 w-4" />
            </button>
          </div>

          <div className="flex-1 overflow-y-auto p-5 text-xs">
            {/* GENERAL TAB */}
            {activeTab === "general" && (
              <div className="space-y-4">
                <div className="space-y-3 rounded-xl border border-black/[0.06] bg-neutral-50/75 p-3.5 dark:border-white/[0.06] dark:bg-white/[0.03]">
                  <div className="flex items-center justify-between gap-3">
                    <div>
                      <div className="font-medium text-neutral-800 dark:text-neutral-100">
                        Apariencia
                      </div>
                      <div className="text-[11px] text-neutral-500 dark:text-neutral-400">
                        Se adapta al tema de Windows automáticamente
                      </div>
                    </div>
                    <AppleSelect
                      value={themeMode}
                      options={themeOptions}
                      onChange={onChangeThemeMode}
                      ariaLabel="Apariencia"
                      align="right"
                      className="w-44"
                    />
                  </div>

                  <div className="flex items-center justify-between gap-3 border-t border-black/[0.05] pt-3 dark:border-white/[0.05]">
                    <div>
                      <div className="font-medium text-neutral-800 dark:text-neutral-100">
                        Formato de fecha
                      </div>
                      <div className="text-[11px] text-neutral-500 dark:text-neutral-400">
                        Se aplica en selectores, popovers y búsqueda
                      </div>
                    </div>
                    <AppleSelect
                      value={settings.dateFormat}
                      options={dateFormatOptions}
                      onChange={(nextFmt) =>
                        savePartialSettings({ dateFormat: nextFmt })
                      }
                      ariaLabel="Formato de fecha"
                      align="right"
                      className="w-48"
                    />
                  </div>

                  <div className="flex items-center justify-between border-t border-black/[0.05] pt-3 dark:border-white/[0.05]">
                    <span className="font-medium text-neutral-800 dark:text-neutral-100">
                      La semana comienza en
                    </span>
                    <AppleSelect
                      value={settings.weekStartsOn}
                      options={weekStartOptions}
                      onChange={(nextStart) =>
                        savePartialSettings({ weekStartsOn: nextStart })
                      }
                      ariaLabel="Inicio de semana"
                      align="right"
                      className="w-36"
                    />
                  </div>

                  <div className="flex items-center justify-between border-t border-black/[0.05] pt-3 dark:border-white/[0.05]">
                    <span className="font-medium text-neutral-800 dark:text-neutral-100">
                      Formato de 24 horas
                    </span>
                    <button
                      type="button"
                      role="switch"
                      aria-checked={settings.use24hTime}
                      onClick={() =>
                        savePartialSettings({
                          use24hTime: !settings.use24hTime,
                        })
                      }
                      className={`relative h-5 w-9 rounded-full transition-colors ${
                        settings.use24hTime
                          ? "bg-blue-500"
                          : "bg-neutral-300 dark:bg-neutral-700"
                      }`}
                    >
                      <span
                        className={`absolute top-0.5 left-0.5 h-4 w-4 rounded-full bg-white shadow transition-transform ${
                          settings.use24hTime ? "translate-x-4" : "translate-x-0"
                        }`}
                      />
                    </button>
                  </div>
                </div>

                <div className="space-y-3 rounded-xl border border-black/[0.06] bg-neutral-50/75 p-3.5 dark:border-white/[0.06] dark:bg-white/[0.03]">
                  <div className="flex items-center justify-between gap-3">
                    <span className="font-medium text-neutral-800 dark:text-neutral-100">
                      Calendario predeterminado
                    </span>
                    <AppleSelect
                      value={settings.defaultCalendarId ?? ""}
                      options={defaultCalendarOptions}
                      onChange={(nextCal) =>
                        savePartialSettings({
                          defaultCalendarId: nextCal || null,
                        })
                      }
                      ariaLabel="Calendario predeterminado"
                      align="right"
                      className="w-48"
                    />
                  </div>

                  <div className="flex items-center justify-between border-t border-black/[0.05] pt-3 dark:border-white/[0.05]">
                    <span className="font-medium text-neutral-800 dark:text-neutral-100">
                      Recordatorio predeterminado
                    </span>
                    <AppleSelect
                      value={settings.defaultReminderMinutes}
                      options={reminderOptions}
                      onChange={(nextMin) =>
                        savePartialSettings({
                          defaultReminderMinutes: nextMin,
                        })
                      }
                      ariaLabel="Recordatorio predeterminado"
                      align="right"
                      className="w-48"
                    />
                  </div>

                  <div className="flex items-center justify-between border-t border-black/[0.05] pt-3 dark:border-white/[0.05]">
                    <div>
                      <div className="font-medium text-neutral-800 dark:text-neutral-100">
                        Iniciar con Windows
                      </div>
                      <div className="text-[11px] text-neutral-500 dark:text-neutral-400">
                        Abre Chronos en segundo plano al iniciar sesión
                      </div>
                    </div>
                    <button
                      type="button"
                      role="switch"
                      aria-checked={settings.autostartEnabled}
                      onClick={() =>
                        savePartialSettings({
                          autostartEnabled: !settings.autostartEnabled,
                        })
                      }
                      className={`relative h-5 w-9 rounded-full transition-colors ${
                        settings.autostartEnabled
                          ? "bg-blue-500"
                          : "bg-neutral-300 dark:bg-neutral-700"
                      }`}
                    >
                      <span
                        className={`absolute top-0.5 left-0.5 h-4 w-4 rounded-full bg-white shadow transition-transform ${
                          settings.autostartEnabled
                            ? "translate-x-4"
                            : "translate-x-0"
                        }`}
                      />
                    </button>
                  </div>
                </div>
              </div>
            )}

            {/* ACCOUNTS TAB */}
            {activeTab === "accounts" && (
              <div className="space-y-4">
                {!inTauri && (
                  <div className="flex items-start gap-2 rounded-xl border border-amber-500/30 bg-amber-500/10 px-3 py-2.5 text-amber-800 dark:text-amber-300">
                    <AlertCircle className="mt-0.5 h-4 w-4 shrink-0" />
                    <div>
                      <div className="font-semibold">
                        Vista previa en navegador detectada
                      </div>
                      <p className="mt-0.5 text-[11px] leading-relaxed">
                        Estás viendo Vite en el navegador (`localhost:1420`) sin
                        el motor nativo Tauri. Para conectar cuentas Google o
                        Microsoft 365, usa la ventana de escritorio de{" "}
                        <strong>Chronos</strong> abierta por{" "}
                        <code>npm run tauri dev</code>.
                      </p>
                    </div>
                  </div>
                )}

                <div className="grid grid-cols-2 gap-2.5">
                  <button
                    type="button"
                    disabled={connectingProvider !== null}
                    onClick={() => void handleStartOAuth("google")}
                    className="flex items-center justify-center gap-2 rounded-xl border border-black/[0.08] bg-white px-3 py-2.5 text-xs font-semibold text-neutral-800 shadow-sm transition-colors hover:bg-neutral-50 disabled:opacity-50 dark:border-white/[0.10] dark:bg-neutral-800 dark:text-neutral-100 dark:hover:bg-neutral-700"
                  >
                    {connectingProvider === "google" ? (
                      <Loader2 className="h-4 w-4 animate-spin" />
                    ) : (
                      <span className="h-2.5 w-2.5 rounded-full bg-[#4285F4]" />
                    )}
                    <span>Conectar Google</span>
                  </button>

                  <button
                    type="button"
                    disabled={connectingProvider !== null}
                    onClick={() => void handleStartOAuth("microsoft")}
                    className="flex items-center justify-center gap-2 rounded-xl border border-black/[0.08] bg-white px-3 py-2.5 text-xs font-semibold text-neutral-800 shadow-sm transition-colors hover:bg-neutral-50 disabled:opacity-50 dark:border-white/[0.10] dark:bg-neutral-800 dark:text-neutral-100 dark:hover:bg-neutral-700"
                  >
                    {connectingProvider === "microsoft" ? (
                      <Loader2 className="h-4 w-4 animate-spin" />
                    ) : (
                      <span className="h-2.5 w-2.5 rounded-full bg-[#00A4EF]" />
                    )}
                    <span>Conectar Microsoft 365</span>
                  </button>
                </div>

                {authError && (
                  <div className="flex items-start justify-between gap-2 rounded-xl border border-red-500/30 bg-red-500/10 px-3 py-2.5 text-red-700 dark:text-red-300">
                    <div className="flex items-start gap-2">
                      <AlertCircle className="mt-0.5 h-4 w-4 shrink-0" />
                      <span className="break-words">{authError}</span>
                    </div>
                    <button
                      type="button"
                      onClick={() => setAuthError(null)}
                      aria-label="Cerrar error"
                      className="rounded p-0.5 hover:bg-black/[0.06] dark:hover:bg-white/[0.08]"
                    >
                      <X className="h-3.5 w-3.5" />
                    </button>
                  </div>
                )}

                {pendingOAuth && pendingOAuth.authUrl && (
                  <div className="flex items-center justify-between gap-2 rounded-xl border border-blue-500/30 bg-blue-500/10 px-3 py-2.5 text-blue-700 dark:text-blue-300">
                    <span>
                      Esperando autenticación en el navegador para{" "}
                      <strong>
                        {pendingOAuth.provider === "google"
                          ? "Google"
                          : "Microsoft 365"}
                      </strong>
                      ...
                    </span>
                    <button
                      type="button"
                      onClick={() =>
                        void tauriApi.openExternalUrl(pendingOAuth.authUrl)
                      }
                      className="inline-flex shrink-0 items-center gap-1 rounded-md bg-blue-500 px-2 py-1 text-[11px] font-semibold text-white hover:bg-blue-600"
                    >
                      <span>Abrir enlace</span>
                      <ExternalLink className="h-3 w-3" />
                    </button>
                  </div>
                )}

                <div className="space-y-2">
                  {remoteAccounts.length === 0 ? (
                    <div className="rounded-xl border border-dashed border-black/[0.10] p-6 text-center text-neutral-500 dark:border-white/[0.10] dark:text-neutral-400">
                      No hay cuentas remotas conectadas todavía.
                    </div>
                  ) : (
                    remoteAccounts.map((acc) => (
                      <div
                        key={acc.id}
                        className="flex items-center justify-between gap-3 rounded-xl border border-black/[0.06] bg-neutral-50/75 p-3 dark:border-white/[0.06] dark:bg-white/[0.03]"
                      >
                        <div className="min-w-0 flex-1">
                          <div className="flex items-center gap-2">
                            <span className="font-semibold text-neutral-900 dark:text-neutral-100">
                              {acc.displayName || acc.email}
                            </span>
                            <span className="rounded-full bg-black/[0.06] px-2 py-0.5 text-[10px] font-medium uppercase text-neutral-600 dark:bg-white/[0.10] dark:text-neutral-300">
                              {acc.provider === "google"
                                ? "Google"
                                : "Microsoft 365"}
                            </span>
                          </div>
                          <div className="mt-0.5 truncate text-[11px] text-neutral-500 dark:text-neutral-400">
                            {acc.email}
                          </div>
                          <div className="mt-1 flex items-center gap-2 text-[11px]">
                            {acc.status === "connected" ? (
                              <span className="inline-flex items-center gap-1 text-emerald-600 dark:text-emerald-400">
                                <CheckCircle2 className="h-3 w-3" /> Conectada
                              </span>
                            ) : (
                              <span className="inline-flex items-center gap-1 text-amber-600 dark:text-amber-400">
                                <AlertCircle className="h-3 w-3" /> {acc.status}
                              </span>
                            )}
                            {acc.lastSyncAt && (
                              <span className="text-neutral-400 tabular-nums dark:text-neutral-500">
                                · Última sync:{" "}
                                {formatDateTimeByPreference(
                                  parseUtcToLocal(acc.lastSyncAt),
                                  settings.dateFormat,
                                  settings.use24hTime,
                                )}
                              </span>
                            )}
                          </div>
                          {acc.lastError && (
                            <p className="mt-1 text-[11px] text-red-500">
                              {acc.lastError}
                            </p>
                          )}
                        </div>

                        <button
                          type="button"
                          onClick={() => void onDisconnectAccount(acc.id)}
                          title="Desconectar cuenta"
                          className="flex items-center gap-1 rounded-lg border border-red-500/20 px-2.5 py-1.5 text-[11px] font-medium text-red-600 transition-colors hover:bg-red-500/10 dark:text-red-400"
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                          <span>Desconectar</span>
                        </button>
                      </div>
                    ))
                  )}
                </div>
              </div>
            )}

            {/* SYNC TAB */}
            {activeTab === "sync" && (
              <div className="space-y-4">
                <div className="flex items-center justify-between rounded-xl border border-black/[0.06] bg-neutral-50/75 p-3.5 dark:border-white/[0.06] dark:bg-white/[0.03]">
                  <div>
                    <div className="font-semibold text-neutral-900 dark:text-neutral-100">
                      Estado:{" "}
                      <span className="capitalize">
                        {syncStatus?.state ?? "idle"}
                      </span>
                    </div>
                    <div className="mt-0.5 text-[11px] text-neutral-500 tabular-nums dark:text-neutral-400">
                      {syncStatus?.lastSyncAt
                        ? `Última sincronización: ${formatDateTimeByPreference(parseUtcToLocal(syncStatus.lastSyncAt), settings.dateFormat, settings.use24hTime)}`
                        : "Sin sincronizaciones registradas aún"}
                      {syncStatus?.message ? ` · ${syncStatus.message}` : ""}
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={() => void onTriggerSync()}
                    className="flex items-center gap-1.5 rounded-lg bg-blue-500 px-3 py-1.5 text-xs font-semibold text-white hover:bg-blue-600"
                  >
                    <RefreshCw
                      className={`h-3.5 w-3.5 ${
                        syncStatus?.state === "syncing" ? "animate-spin" : ""
                      }`}
                    />
                    <span>Sincronizar</span>
                  </button>
                </div>

                <div className="space-y-2.5 rounded-xl border border-black/[0.06] bg-neutral-50/75 p-3.5 dark:border-white/[0.06] dark:bg-white/[0.03]">
                  <div className="font-semibold text-neutral-800 dark:text-neutral-100">
                    Resolución de conflictos
                  </div>
                  {CONFLICT_OPTIONS.map((opt) => (
                    <label
                      key={opt.value}
                      className="flex cursor-pointer items-start gap-2.5 rounded-lg p-1.5 hover:bg-black/[0.03] dark:hover:bg-white/[0.04]"
                    >
                      <input
                        type="radio"
                        name="conflictStrategy"
                        checked={settings.conflictStrategy === opt.value}
                        onChange={() =>
                          savePartialSettings({ conflictStrategy: opt.value })
                        }
                        className="mt-0.5 accent-blue-500"
                      />
                      <div>
                        <div className="font-medium text-neutral-800 dark:text-neutral-100">
                          {opt.label}
                        </div>
                        <div className="text-[11px] text-neutral-500 dark:text-neutral-400">
                          {opt.desc}
                        </div>
                      </div>
                    </label>
                  ))}

                  <div className="flex items-center justify-between border-t border-black/[0.05] pt-3 dark:border-white/[0.05]">
                    <span className="font-medium text-neutral-800 dark:text-neutral-100">
                      Intervalo de sincronización
                    </span>
                    <AppleSelect
                      value={settings.syncIntervalSecs}
                      options={syncIntervalOptions}
                      onChange={(nextInterval) =>
                        savePartialSettings({ syncIntervalSecs: nextInterval })
                      }
                      ariaLabel="Intervalo de sincronización"
                      align="right"
                      className="w-44"
                    />
                  </div>
                </div>

                {/* Outbox Queue Viewer */}
                <div className="rounded-xl border border-black/[0.06] bg-neutral-50/75 p-3.5 dark:border-white/[0.06] dark:bg-white/[0.03]">
                  <div className="mb-2 flex items-center justify-between">
                    <span className="font-semibold text-neutral-800 dark:text-neutral-100">
                      Cola de salida (Outbox)
                    </span>
                    <span className="rounded-full bg-black/[0.06] px-2 py-0.5 text-[10px] font-semibold text-neutral-600 tabular-nums dark:bg-white/[0.10] dark:text-neutral-300">
                      {outbox.length}
                    </span>
                  </div>

                  {loadingOutbox ? (
                    <div className="flex items-center gap-2 py-4 text-neutral-500">
                      <Loader2 className="h-3.5 w-3.5 animate-spin" />
                      <span>Cargando cola...</span>
                    </div>
                  ) : outbox.length === 0 ? (
                    <p className="py-2 text-[11px] text-neutral-500 dark:text-neutral-400">
                      No hay operaciones pendientes por sincronizar.
                    </p>
                  ) : (
                    <div className="max-h-36 space-y-1.5 overflow-y-auto">
                      {outbox.map((item) => (
                        <div
                          key={item.id}
                          className="rounded-lg border border-black/[0.06] bg-white/80 px-2.5 py-2 dark:border-white/[0.06] dark:bg-neutral-800/80"
                        >
                          <div className="flex items-center justify-between">
                            <span className="font-medium uppercase text-neutral-800 dark:text-neutral-100">
                              {item.operation} · {item.eventId.slice(0, 8)}
                            </span>
                            <span className="text-[10px] text-neutral-400 tabular-nums">
                              Intentos: {item.attempts}/{item.maxAttempts}
                            </span>
                          </div>
                          {item.lastError && (
                            <p className="mt-0.5 truncate text-[11px] text-red-500">
                              {item.lastError}
                            </p>
                          )}
                        </div>
                      ))}
                    </div>
                  )}
                </div>
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
