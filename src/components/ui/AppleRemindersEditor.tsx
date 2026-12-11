import { useEffect, useState } from "react";
import { Bell, Check, Plus, X } from "lucide-react";
import { AppleSelect, type AppleSelectOption } from "@/components/ui/AppleSelect";
import type { Reminder } from "@/types/contracts";
import { REMINDER_OPTIONS } from "@/types/ui";

interface AppleRemindersEditorProps {
  reminders: Reminder[];
  disabled?: boolean;
  onChange: (next: Reminder[]) => void;
}

type CustomUnit = "minutes" | "hours" | "days";

const MAX_REMINDERS = 5;
const CUSTOM_OPTION_VALUE = "__CUSTOM__";
const PRESET_VALUES = REMINDER_OPTIONS.filter((opt) => opt.value >= 0);
const ADD_CANDIDATE_MINUTES = [15, 30, 60, 10, 5, 0, 120, 1440, 2880, 10080];

const UNIT_OPTIONS: ReadonlyArray<AppleSelectOption<CustomUnit>> = [
  { value: "minutes", label: "min" },
  { value: "hours", label: "horas" },
  { value: "days", label: "días" },
];

export function formatReminderLabel(minutesBefore: number): string {
  if (minutesBefore <= 0) {
    return "En el momento del evento";
  }
  if (minutesBefore % 10080 === 0) {
    const weeks = minutesBefore / 10080;
    return weeks === 1 ? "1 semana antes" : `${weeks} semanas antes`;
  }
  if (minutesBefore % 1440 === 0) {
    const days = minutesBefore / 1440;
    return days === 1 ? "1 día antes" : `${days} días antes`;
  }
  if (minutesBefore % 60 === 0) {
    const hours = minutesBefore / 60;
    return hours === 1 ? "1 hora antes" : `${hours} horas antes`;
  }
  return `${minutesBefore} min antes`;
}

function normalizeReminders(list: Reminder[]): Reminder[] {
  const seen = new Set<number>();
  const deduped: Reminder[] = [];
  for (const item of list) {
    if (item.minutesBefore < 0 || Number.isNaN(item.minutesBefore)) continue;
    if (seen.has(item.minutesBefore)) continue;
    seen.add(item.minutesBefore);
    deduped.push({
      minutesBefore: Math.floor(item.minutesBefore),
      method: item.method ?? "popup",
    });
  }
  deduped.sort((a, b) => a.minutesBefore - b.minutesBefore);
  return deduped.slice(0, MAX_REMINDERS);
}

function inferInitialCustomParts(minutesBefore: number): {
  amount: string;
  unit: CustomUnit;
} {
  if (minutesBefore >= 1440 && minutesBefore % 1440 === 0) {
    return {
      amount: String(Math.min(999, minutesBefore / 1440)),
      unit: "days",
    };
  }
  if (minutesBefore >= 60 && minutesBefore % 60 === 0) {
    return {
      amount: String(Math.min(999, minutesBefore / 60)),
      unit: "hours",
    };
  }
  return {
    amount: String(Math.max(1, Math.min(999, minutesBefore || 45))),
    unit: "minutes",
  };
}

export function AppleRemindersEditor({
  reminders,
  disabled = false,
  onChange,
}: AppleRemindersEditorProps) {
  const [customEditIdx, setCustomEditIdx] = useState<number | null>(null);
  const [customAmount, setCustomAmount] = useState("45");
  const [customUnit, setCustomUnit] = useState<CustomUnit>("minutes");

  useEffect(() => {
    if (disabled || (customEditIdx !== null && customEditIdx >= reminders.length)) {
      setCustomEditIdx(null);
    }
  }, [disabled, customEditIdx, reminders.length]);

  const handleSelectChange = (idx: number, rawValue: string) => {
    if (disabled) return;
    if (rawValue === CUSTOM_OPTION_VALUE) {
      const currentMin = reminders[idx]?.minutesBefore ?? 45;
      const initial = inferInitialCustomParts(currentMin);
      setCustomAmount(initial.amount);
      setCustomUnit(initial.unit);
      setCustomEditIdx(idx);
      return;
    }

    const parsed = Number.parseInt(rawValue, 10);
    if (Number.isNaN(parsed) || parsed < 0) return;

    setCustomEditIdx(null);
    const updated = reminders.map((rem, i) =>
      i === idx ? { ...rem, minutesBefore: parsed } : rem,
    );
    onChange(normalizeReminders(updated));
  };

  const handleRemove = (idx: number) => {
    if (disabled) return;
    setCustomEditIdx(null);
    const updated = reminders.filter((_, i) => i !== idx);
    onChange(normalizeReminders(updated));
  };

  const handleAdd = () => {
    if (disabled || reminders.length >= MAX_REMINDERS) return;
    setCustomEditIdx(null);
    const used = new Set(reminders.map((r) => r.minutesBefore));
    const candidate =
      ADD_CANDIDATE_MINUTES.find((m) => !used.has(m)) ?? 15;
    onChange(
      normalizeReminders([
        ...reminders,
        { minutesBefore: candidate, method: "popup" },
      ]),
    );
  };

  const handleConfirmCustom = (idx: number) => {
    if (disabled) return;
    const raw = Number.parseInt(customAmount, 10);
    const amount = Number.isNaN(raw) ? 1 : Math.max(1, Math.min(999, raw));
    const multiplier =
      customUnit === "days" ? 1440 : customUnit === "hours" ? 60 : 1;
    const minutesBefore = amount * multiplier;

    const updated = reminders.map((rem, i) =>
      i === idx ? { ...rem, minutesBefore } : rem,
    );
    onChange(normalizeReminders(updated));
    setCustomEditIdx(null);
  };

  return (
    <div className="space-y-2">
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-2 text-neutral-600 dark:text-neutral-300">
          <Bell className="h-3.5 w-3.5 text-neutral-400" />
          <span>Alertas</span>
        </div>

        {reminders.length === 0 && disabled && (
          <span className="text-[11px] text-neutral-400 dark:text-neutral-500">
            Sin alertas
          </span>
        )}
      </div>

      {reminders.length > 0 && (
        <div className="space-y-1.5">
          {reminders.map((rem, idx) => {
            const isPreset = PRESET_VALUES.some(
              (opt) => opt.value === rem.minutesBefore,
            );
            const rowOptions: AppleSelectOption<string>[] = PRESET_VALUES.map(
              (opt) => ({
                value: String(opt.value),
                label: opt.label,
              }),
            );
            if (!isPreset) {
              rowOptions.push({
                value: String(rem.minutesBefore),
                label: formatReminderLabel(rem.minutesBefore),
              });
              rowOptions.sort(
                (a, b) => Number(a.value) - Number(b.value),
              );
            }
            rowOptions.push({
              value: CUSTOM_OPTION_VALUE,
              label: "Personalizado...",
            });

            const isEditingCustom = customEditIdx === idx;

            return (
              <div key={`${rem.minutesBefore}-${idx}`} className="space-y-1.5">
                <div className="flex items-center justify-between gap-1.5">
                  <AppleSelect
                    value={String(rem.minutesBefore)}
                    options={rowOptions}
                    disabled={disabled}
                    onChange={(nextVal) => handleSelectChange(idx, nextVal)}
                    ariaLabel={`Alerta ${idx + 1}`}
                    align="left"
                    className="flex-1"
                  />
                  {!disabled && (
                    <button
                      type="button"
                      onClick={() => handleRemove(idx)}
                      title="Quitar alerta"
                      aria-label={`Quitar alerta ${idx + 1}`}
                      className="flex h-6 w-6 shrink-0 items-center justify-center rounded-md text-neutral-400 transition-colors hover:bg-black/[0.06] hover:text-red-500 dark:hover:bg-white/[0.08]"
                    >
                      <X className="h-3.5 w-3.5" />
                    </button>
                  )}
                </div>

                {isEditingCustom && !disabled && (
                  <div
                    data-popover-portal="true"
                    onMouseDown={(e) => e.stopPropagation()}
                    onClick={(e) => e.stopPropagation()}
                    className="flex items-center gap-1.5 rounded-lg border border-black/[0.08] bg-white/90 p-1.5 shadow-sm dark:border-white/[0.10] dark:bg-neutral-800/90"
                  >
                    <input
                      type="number"
                      min={1}
                      max={999}
                      value={customAmount}
                      autoFocus
                      onChange={(e) => setCustomAmount(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          e.preventDefault();
                          e.stopPropagation();
                          handleConfirmCustom(idx);
                        } else if (e.key === "Escape") {
                          e.preventDefault();
                          e.stopPropagation();
                          setCustomEditIdx(null);
                        }
                      }}
                      aria-label="Cantidad personalizada"
                      className="w-16 rounded-md border border-black/[0.08] bg-white px-2 py-1 text-xs font-medium text-neutral-800 tabular-nums outline-none focus:border-blue-500/60 focus:ring-2 focus:ring-blue-500/20 dark:border-white/[0.10] dark:bg-neutral-900 dark:text-neutral-100"
                    />

                    <AppleSelect
                      value={customUnit}
                      options={UNIT_OPTIONS}
                      onChange={setCustomUnit}
                      ariaLabel="Unidad de alerta personalizada"
                      align="left"
                      className="w-24"
                    />

                    <span className="text-[11px] text-neutral-500 dark:text-neutral-400">
                      antes
                    </span>

                    <div className="ml-auto flex items-center gap-1">
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          handleConfirmCustom(idx);
                        }}
                        title="Aplicar alerta personalizada"
                        aria-label="Aplicar alerta personalizada"
                        className="flex h-6 w-6 items-center justify-center rounded-md bg-blue-500 text-white transition-colors hover:bg-blue-600"
                      >
                        <Check className="h-3.5 w-3.5" />
                      </button>
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          setCustomEditIdx(null);
                        }}
                        title="Cancelar"
                        aria-label="Cancelar alerta personalizada"
                        className="flex h-6 w-6 items-center justify-center rounded-md text-neutral-400 transition-colors hover:bg-black/[0.06] hover:text-neutral-700 dark:hover:bg-white/[0.08] dark:hover:text-neutral-200"
                      >
                        <X className="h-3.5 w-3.5" />
                      </button>
                    </div>
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}

      {!disabled && reminders.length < MAX_REMINDERS && (
        <button
          type="button"
          onClick={handleAdd}
          className="inline-flex items-center gap-1 rounded-md px-1.5 py-1 text-[11px] font-medium text-blue-600 transition-colors hover:bg-blue-500/10 dark:text-blue-400"
        >
          <Plus className="h-3 w-3" />
          <span>Agregar alerta</span>
        </button>
      )}
    </div>
  );
}
