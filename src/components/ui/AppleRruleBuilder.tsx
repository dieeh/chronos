import { useMemo } from "react";
import { Minus, Plus } from "lucide-react";
import { AppleDatePicker } from "@/components/ui/AppleDatePicker";
import { AppleSelect, type AppleSelectOption } from "@/components/ui/AppleSelect";
import type { DateFormat } from "@/types/contracts";
import { normalizeWeekStartsOn } from "@/utils/dateUtils";
import {
  describeRrule,
  formatOrdinalEs,
  getOrdinalInMonth,
  getWeekdayFromDate,
  getWeekdayFullNameEs,
  parseRruleToModel,
  serializeModelToRrule,
  type EndMode,
  type MonthlyMode,
  type RruleFreq,
  type RruleModel,
  type RruleWeekday,
} from "@/utils/rruleBuilder";

interface AppleRruleBuilderProps {
  value: string;
  anchorDate: Date;
  dateFormat: DateFormat;
  weekStartsOn: number;
  disabled?: boolean;
  onChange: (nextRrule: string) => void;
}

const FREQ_OPTIONS: ReadonlyArray<AppleSelectOption<RruleFreq>> = [
  { value: "DAILY", label: "Día" },
  { value: "WEEKLY", label: "Semana" },
  { value: "MONTHLY", label: "Mes" },
  { value: "YEARLY", label: "Año" },
];

const END_MODE_OPTIONS: ReadonlyArray<AppleSelectOption<EndMode>> = [
  { value: "never", label: "Nunca" },
  { value: "until", label: "En fecha" },
  { value: "count", label: "Después de" },
];

const WEEKDAYS_MON_FIRST: ReadonlyArray<{ code: RruleWeekday; short: string; title: string }> = [
  { code: "MO", short: "L", title: "Lunes" },
  { code: "TU", short: "M", title: "Martes" },
  { code: "WE", short: "X", title: "Miércoles" },
  { code: "TH", short: "J", title: "Jueves" },
  { code: "FR", short: "V", title: "Viernes" },
  { code: "SA", short: "S", title: "Sábado" },
  { code: "SU", short: "D", title: "Domingo" },
];

const WEEKDAYS_SUN_FIRST: ReadonlyArray<{ code: RruleWeekday; short: string; title: string }> = [
  { code: "SU", short: "D", title: "Domingo" },
  { code: "MO", short: "L", title: "Lunes" },
  { code: "TU", short: "M", title: "Martes" },
  { code: "WE", short: "X", title: "Miércoles" },
  { code: "TH", short: "J", title: "Jueves" },
  { code: "FR", short: "V", title: "Viernes" },
  { code: "SA", short: "S", title: "Sábado" },
];

function getUnitLabel(freq: RruleFreq, interval: number): string {
  const plural = interval !== 1;
  switch (freq) {
    case "DAILY":
      return plural ? "días" : "día";
    case "WEEKLY":
      return plural ? "semanas" : "semana";
    case "MONTHLY":
      return plural ? "meses" : "mes";
    case "YEARLY":
      return plural ? "años" : "año";
  }
}

export function AppleRruleBuilder({
  value,
  anchorDate,
  dateFormat,
  weekStartsOn,
  disabled = false,
  onChange,
}: AppleRruleBuilderProps) {
  const model = useMemo(
    () => parseRruleToModel(value, anchorDate),
    [value, anchorDate],
  );

  const ws = normalizeWeekStartsOn(weekStartsOn);
  const weekdayButtons = ws === 0 ? WEEKDAYS_SUN_FIRST : WEEKDAYS_MON_FIRST;

  const anchorDayNum = anchorDate.getDate();
  const anchorOrdinal = getOrdinalInMonth(anchorDate);
  const anchorWeekday = getWeekdayFromDate(anchorDate);

  const commitModel = (patch: Partial<RruleModel>) => {
    const next: RruleModel = {
      ...model,
      ...patch,
    };
    onChange(serializeModelToRrule(next));
  };

  const toggleWeekday = (code: RruleWeekday) => {
    if (disabled) return;
    const exists = model.byWeekdays.includes(code);
    if (exists) {
      if (model.byWeekdays.length <= 1) return;
      commitModel({
        byWeekdays: model.byWeekdays.filter((d) => d !== code),
      });
    } else {
      commitModel({
        byWeekdays: [...model.byWeekdays, code],
      });
    }
  };

  const handleMonthlyModeChange = (mode: MonthlyMode) => {
    if (disabled) return;
    if (mode === "dayOfMonth") {
      commitModel({
        monthlyMode: "dayOfMonth",
        monthlyDay: anchorDayNum,
      });
    } else {
      commitModel({
        monthlyMode: "ordinalWeekday",
        monthlyOrdinal: anchorOrdinal,
        monthlyWeekday: anchorWeekday,
      });
    }
  };

  const liveSummary = useMemo(
    () => describeRrule(serializeModelToRrule(model), anchorDate, dateFormat),
    [model, anchorDate, dateFormat],
  );

  return (
    <div
      data-popover-portal="true"
      className="space-y-2.5 rounded-xl border border-black/[0.08] bg-white/80 p-2.5 text-xs dark:border-white/[0.10] dark:bg-neutral-800/70"
    >
      {/* Frequency & Interval */}
      <div className="grid grid-cols-[1fr_auto] items-center gap-2">
        <div className="flex items-center gap-2">
          <span className="shrink-0 text-[11px] font-medium text-neutral-500 dark:text-neutral-400">
            Frecuencia
          </span>
          <AppleSelect
            value={model.freq}
            options={FREQ_OPTIONS}
            disabled={disabled}
            onChange={(nextFreq) => {
              if (nextFreq === "WEEKLY" && model.byWeekdays.length === 0) {
                commitModel({ freq: nextFreq, byWeekdays: [anchorWeekday] });
              } else if (nextFreq === "MONTHLY") {
                commitModel({
                  freq: nextFreq,
                  monthlyDay: anchorDayNum,
                  monthlyOrdinal: anchorOrdinal,
                  monthlyWeekday: anchorWeekday,
                });
              } else {
                commitModel({ freq: nextFreq });
              }
            }}
            ariaLabel="Frecuencia de repetición"
            align="left"
            className="w-28"
          />
        </div>

        <div className="flex items-center gap-1.5">
          <span className="text-[11px] text-neutral-500 dark:text-neutral-400">
            Cada
          </span>
          <div className="inline-flex items-center overflow-hidden rounded-lg border border-black/[0.08] bg-white dark:border-white/[0.10] dark:bg-neutral-900">
            <button
              type="button"
              disabled={disabled || model.interval <= 1}
              onClick={() =>
                commitModel({ interval: Math.max(1, model.interval - 1) })
              }
              aria-label="Reducir intervalo"
              className="flex h-6 w-6 items-center justify-center text-neutral-600 transition-colors hover:bg-black/[0.05] disabled:opacity-40 dark:text-neutral-300 dark:hover:bg-white/[0.08]"
            >
              <Minus className="h-3 w-3" />
            </button>
            <input
              type="text"
              inputMode="numeric"
              disabled={disabled}
              value={model.interval}
              onChange={(e) => {
                const parsed = Number.parseInt(e.target.value.replace(/\D/g, ""), 10);
                if (!Number.isNaN(parsed) && parsed >= 1) {
                  commitModel({ interval: Math.min(99, parsed) });
                }
              }}
              aria-label="Intervalo"
              className="w-7 bg-transparent text-center text-[11px] font-semibold text-neutral-800 tabular-nums outline-none dark:text-neutral-100"
            />
            <button
              type="button"
              disabled={disabled || model.interval >= 99}
              onClick={() =>
                commitModel({ interval: Math.min(99, model.interval + 1) })
              }
              aria-label="Aumentar intervalo"
              className="flex h-6 w-6 items-center justify-center text-neutral-600 transition-colors hover:bg-black/[0.05] disabled:opacity-40 dark:text-neutral-300 dark:hover:bg-white/[0.08]"
            >
              <Plus className="h-3 w-3" />
            </button>
          </div>
          <span className="min-w-[46px] text-[11px] text-neutral-500 dark:text-neutral-400">
            {getUnitLabel(model.freq, model.interval)}
          </span>
        </div>
      </div>

      {/* Weekly Day Pills */}
      {model.freq === "WEEKLY" && (
        <div className="flex items-center justify-between gap-1 border-t border-black/[0.05] pt-2 dark:border-white/[0.06]">
          <span className="text-[11px] font-medium text-neutral-500 dark:text-neutral-400">
            Días
          </span>
          <div className="flex items-center gap-1">
            {weekdayButtons.map((day) => {
              const active = model.byWeekdays.includes(day.code);
              return (
                <button
                  key={day.code}
                  type="button"
                  disabled={disabled}
                  title={day.title}
                  onClick={() => toggleWeekday(day.code)}
                  className={`flex h-7 w-7 items-center justify-center rounded-full text-[11px] font-semibold transition-all ${
                    active
                      ? "bg-blue-500 text-white shadow-sm"
                      : "bg-black/[0.05] text-neutral-600 hover:bg-black/[0.09] dark:bg-white/[0.08] dark:text-neutral-300 dark:hover:bg-white/[0.14]"
                  } disabled:opacity-60`}
                >
                  {day.short}
                </button>
              );
            })}
          </div>
        </div>
      )}

      {/* Monthly Mode Selector */}
      {model.freq === "MONTHLY" && (
        <div className="grid grid-cols-2 gap-1.5 border-t border-black/[0.05] pt-2 dark:border-white/[0.06]">
          <button
            type="button"
            disabled={disabled}
            onClick={() => handleMonthlyModeChange("dayOfMonth")}
            className={`rounded-lg border px-2 py-1.5 text-center text-[11px] font-medium transition-colors ${
              model.monthlyMode === "dayOfMonth"
                ? "border-blue-500/50 bg-blue-500/10 text-blue-600 dark:border-blue-400/50 dark:bg-blue-500/20 dark:text-blue-300"
                : "border-black/[0.06] bg-white/70 text-neutral-600 hover:bg-black/[0.04] dark:border-white/[0.08] dark:bg-white/[0.04] dark:text-neutral-300"
            }`}
          >
            El día {model.monthlyMode === "dayOfMonth" ? model.monthlyDay : anchorDayNum}
          </button>
          <button
            type="button"
            disabled={disabled}
            onClick={() => handleMonthlyModeChange("ordinalWeekday")}
            className={`truncate rounded-lg border px-2 py-1.5 text-center text-[11px] font-medium transition-colors ${
              model.monthlyMode === "ordinalWeekday"
                ? "border-blue-500/50 bg-blue-500/10 text-blue-600 dark:border-blue-400/50 dark:bg-blue-500/20 dark:text-blue-300"
                : "border-black/[0.06] bg-white/70 text-neutral-600 hover:bg-black/[0.04] dark:border-white/[0.08] dark:bg-white/[0.04] dark:text-neutral-300"
            }`}
          >
            El{" "}
            {formatOrdinalEs(
              model.monthlyMode === "ordinalWeekday"
                ? model.monthlyOrdinal
                : anchorOrdinal,
            )}{" "}
            {getWeekdayFullNameEs(
              model.monthlyMode === "ordinalWeekday"
                ? model.monthlyWeekday
                : anchorWeekday,
            )}
          </button>
        </div>
      )}

      {/* End Condition */}
      <div className="space-y-2 border-t border-black/[0.05] pt-2 dark:border-white/[0.06]">
        <div className="flex items-center justify-between gap-2">
          <span className="text-[11px] font-medium text-neutral-500 dark:text-neutral-400">
            Finalizar
          </span>
          <AppleSelect
            value={model.endMode}
            options={END_MODE_OPTIONS}
            disabled={disabled}
            onChange={(nextEndMode) => commitModel({ endMode: nextEndMode })}
            ariaLabel="Fin de repetición"
            align="right"
            className="w-36"
          />
        </div>

        {model.endMode === "until" && (
          <div className="flex items-center justify-between gap-2">
            <span className="text-[11px] text-neutral-500 dark:text-neutral-400">
              Fecha límite
            </span>
            <div className="w-40">
              <AppleDatePicker
                value={model.untilIsoDate}
                dateFormat={dateFormat}
                weekStartsOn={weekStartsOn}
                disabled={disabled}
                ariaLabel="Fecha de fin de repetición"
                onChange={(nextIsoDate) =>
                  commitModel({ untilIsoDate: nextIsoDate })
                }
              />
            </div>
          </div>
        )}

        {model.endMode === "count" && (
          <div className="flex items-center justify-between gap-2">
            <span className="text-[11px] text-neutral-500 dark:text-neutral-400">
              Repeticiones
            </span>
            <div className="flex items-center gap-1.5">
              <div className="inline-flex items-center overflow-hidden rounded-lg border border-black/[0.08] bg-white dark:border-white/[0.10] dark:bg-neutral-900">
                <button
                  type="button"
                  disabled={disabled || model.count <= 1}
                  onClick={() =>
                    commitModel({ count: Math.max(1, model.count - 1) })
                  }
                  aria-label="Reducir repeticiones"
                  className="flex h-6 w-6 items-center justify-center text-neutral-600 transition-colors hover:bg-black/[0.05] disabled:opacity-40 dark:text-neutral-300 dark:hover:bg-white/[0.08]"
                >
                  <Minus className="h-3 w-3" />
                </button>
                <input
                  type="text"
                  inputMode="numeric"
                  disabled={disabled}
                  value={model.count}
                  onChange={(e) => {
                    const parsed = Number.parseInt(
                      e.target.value.replace(/\D/g, ""),
                      10,
                    );
                    if (!Number.isNaN(parsed) && parsed >= 1) {
                      commitModel({ count: Math.min(999, parsed) });
                    }
                  }}
                  aria-label="Número de repeticiones"
                  className="w-9 bg-transparent text-center text-[11px] font-semibold text-neutral-800 tabular-nums outline-none dark:text-neutral-100"
                />
                <button
                  type="button"
                  disabled={disabled || model.count >= 999}
                  onClick={() =>
                    commitModel({ count: Math.min(999, model.count + 1) })
                  }
                  aria-label="Aumentar repeticiones"
                  className="flex h-6 w-6 items-center justify-center text-neutral-600 transition-colors hover:bg-black/[0.05] disabled:opacity-40 dark:text-neutral-300 dark:hover:bg-white/[0.08]"
                >
                  <Plus className="h-3 w-3" />
                </button>
              </div>
              <span className="text-[11px] text-neutral-500 dark:text-neutral-400">
                {model.count === 1 ? "vez" : "veces"}
              </span>
            </div>
          </div>
        )}
      </div>

      {/* Live Preview */}
      <div className="rounded-lg bg-black/[0.035] px-2.5 py-1.5 text-[11px] font-medium text-neutral-700 dark:bg-white/[0.05] dark:text-neutral-200">
        {liveSummary}
      </div>
    </div>
  );
}
