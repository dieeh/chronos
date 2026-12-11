import { addMonths } from "date-fns";
import type { DateFormat } from "@/types/contracts";
import {
  formatDateByPreference,
  localDateToIsoDate,
  parseIsoDateToLocal,
} from "@/utils/dateFormat";

export type RruleFreq = "DAILY" | "WEEKLY" | "MONTHLY" | "YEARLY";

export type RruleWeekday = "MO" | "TU" | "WE" | "TH" | "FR" | "SA" | "SU";

export type MonthlyMode = "dayOfMonth" | "ordinalWeekday";

export type EndMode = "never" | "until" | "count";

export interface RruleModel {
  freq: RruleFreq;
  interval: number;
  byWeekdays: RruleWeekday[];
  monthlyMode: MonthlyMode;
  monthlyDay: number;
  monthlyOrdinal: number;
  monthlyWeekday: RruleWeekday;
  endMode: EndMode;
  untilIsoDate: string;
  count: number;
}

const VALID_WEEKDAYS: readonly RruleWeekday[] = [
  "MO",
  "TU",
  "WE",
  "TH",
  "FR",
  "SA",
  "SU",
];

const WEEKDAY_ORDER = new Map<RruleWeekday, number>(
  VALID_WEEKDAYS.map((code, index) => [code, index]),
);

const JS_DAY_TO_RRULE: readonly RruleWeekday[] = [
  "SU",
  "MO",
  "TU",
  "WE",
  "TH",
  "FR",
  "SA",
];

const SHORT_WEEKDAY_ES: Record<RruleWeekday, string> = {
  MO: "lun",
  TU: "mar",
  WE: "mié",
  TH: "jue",
  FR: "vie",
  SA: "sáb",
  SU: "dom",
};

const FULL_WEEKDAY_ES: Record<RruleWeekday, string> = {
  MO: "lunes",
  TU: "martes",
  WE: "miércoles",
  TH: "jueves",
  FR: "viernes",
  SA: "sábado",
  SU: "domingo",
};

export function isRruleWeekday(value: string): value is RruleWeekday {
  return (VALID_WEEKDAYS as readonly string[]).includes(value);
}

export function getWeekdayFromDate(date: Date): RruleWeekday {
  return JS_DAY_TO_RRULE[date.getDay()] ?? "MO";
}

export function getOrdinalInMonth(date: Date): number {
  const nth = Math.ceil(date.getDate() / 7);
  if (nth >= 5) return -1;
  return Math.max(1, Math.min(4, nth));
}

export function formatOrdinalEs(ordinal: number): string {
  if (ordinal === -1) return "último";
  if (ordinal === 1) return "1.er";
  if (ordinal === 2) return "2.º";
  if (ordinal === 3) return "3.er";
  if (ordinal === 4) return "4.º";
  return `${ordinal}.º`;
}

export function getWeekdayFullNameEs(weekday: RruleWeekday): string {
  return FULL_WEEKDAY_ES[weekday];
}

export function getDefaultUntilIsoDate(anchorLocal: Date): string {
  return localDateToIsoDate(addMonths(anchorLocal, 3));
}

function parseRruleParts(rawRrule: string): Map<string, string> {
  const cleaned = rawRrule.replace(/^RRULE:/i, "").trim();
  const map = new Map<string, string>();
  if (!cleaned) return map;

  for (const segment of cleaned.split(";")) {
    const eqIndex = segment.indexOf("=");
    if (eqIndex <= 0) continue;
    const key = segment.slice(0, eqIndex).trim().toUpperCase();
    const val = segment.slice(eqIndex + 1).trim().toUpperCase();
    if (key && val) {
      map.set(key, val);
    }
  }
  return map;
}

function parseUntilToIsoDate(rawUntil: string, fallback: string): string {
  const match = rawUntil.match(/^(\d{4})(\d{2})(\d{2})/);
  if (!match) return fallback;
  return `${match[1]}-${match[2]}-${match[3]}`;
}

export function createDefaultRruleModel(anchorLocal: Date): RruleModel {
  const anchorWeekday = getWeekdayFromDate(anchorLocal);
  return {
    freq: "WEEKLY",
    interval: 1,
    byWeekdays: [anchorWeekday],
    monthlyMode: "dayOfMonth",
    monthlyDay: anchorLocal.getDate(),
    monthlyOrdinal: getOrdinalInMonth(anchorLocal),
    monthlyWeekday: anchorWeekday,
    endMode: "never",
    untilIsoDate: getDefaultUntilIsoDate(anchorLocal),
    count: 10,
  };
}

export function parseRruleToModel(
  rawRrule: string | null,
  anchorLocal: Date,
): RruleModel {
  const base = createDefaultRruleModel(anchorLocal);
  if (!rawRrule || !rawRrule.trim()) {
    return base;
  }

  const parts = parseRruleParts(rawRrule);
  const rawFreq = parts.get("FREQ");
  const freq: RruleFreq =
    rawFreq === "DAILY" ||
    rawFreq === "WEEKLY" ||
    rawFreq === "MONTHLY" ||
    rawFreq === "YEARLY"
      ? rawFreq
      : "WEEKLY";

  const rawInterval = Number.parseInt(parts.get("INTERVAL") ?? "1", 10);
  const interval = Number.isFinite(rawInterval) && rawInterval >= 1 ? rawInterval : 1;

  let byWeekdays: RruleWeekday[] = [...base.byWeekdays];
  let monthlyMode: MonthlyMode = base.monthlyMode;
  let monthlyDay = base.monthlyDay;
  let monthlyOrdinal = base.monthlyOrdinal;
  let monthlyWeekday = base.monthlyWeekday;

  const rawByMonthDay = parts.get("BYMONTHDAY");
  if (rawByMonthDay) {
    const parsedDay = Number.parseInt(rawByMonthDay.split(",")[0] ?? "", 10);
    if (Number.isFinite(parsedDay) && parsedDay >= 1 && parsedDay <= 31) {
      monthlyMode = "dayOfMonth";
      monthlyDay = parsedDay;
    }
  }

  const rawByDay = parts.get("BYDAY");
  const rawBySetPos = parts.get("BYSETPOS");
  if (rawByDay) {
    const tokens = rawByDay
      .split(",")
      .map((t) => t.trim())
      .filter(Boolean);

    if (freq === "WEEKLY") {
      const parsedDays: RruleWeekday[] = [];
      for (const token of tokens) {
        const code = token.slice(-2);
        if (isRruleWeekday(code) && !parsedDays.includes(code)) {
          parsedDays.push(code);
        }
      }
      if (parsedDays.length > 0) {
        parsedDays.sort(
          (a, b) => (WEEKDAY_ORDER.get(a) ?? 0) - (WEEKDAY_ORDER.get(b) ?? 0),
        );
        byWeekdays = parsedDays;
      }
    } else if (freq === "MONTHLY" && tokens.length > 0) {
      const first = tokens[0];
      const match = first.match(/^([+-]?\d+)?(MO|TU|WE|TH|FR|SA|SU)$/);
      if (match) {
        const code = match[2];
        if (isRruleWeekday(code)) {
          monthlyMode = "ordinalWeekday";
          monthlyWeekday = code;
          const ordStr = match[1] ?? rawBySetPos;
          if (ordStr) {
            const ord = Number.parseInt(ordStr, 10);
            if (Number.isFinite(ord) && ord !== 0) {
              monthlyOrdinal = ord < 0 ? -1 : Math.min(4, ord);
            }
          }
        }
      }
    }
  }

  let endMode: EndMode = "never";
  let untilIsoDate = base.untilIsoDate;
  let count = base.count;

  const rawUntil = parts.get("UNTIL");
  const rawCount = parts.get("COUNT");
  if (rawUntil) {
    endMode = "until";
    untilIsoDate = parseUntilToIsoDate(rawUntil, base.untilIsoDate);
  } else if (rawCount) {
    const parsedCount = Number.parseInt(rawCount, 10);
    if (Number.isFinite(parsedCount) && parsedCount >= 1) {
      endMode = "count";
      count = parsedCount;
    }
  }

  return {
    freq,
    interval,
    byWeekdays,
    monthlyMode,
    monthlyDay,
    monthlyOrdinal,
    monthlyWeekday,
    endMode,
    untilIsoDate,
    count,
  };
}

export function serializeModelToRrule(model: RruleModel): string {
  const tokens: string[] = [`FREQ=${model.freq}`];
  const interval = Math.max(1, Math.floor(model.interval || 1));
  if (interval > 1) {
    tokens.push(`INTERVAL=${interval}`);
  }

  if (model.freq === "WEEKLY" && model.byWeekdays.length > 0) {
    const sorted = Array.from(new Set(model.byWeekdays)).sort(
      (a, b) => (WEEKDAY_ORDER.get(a) ?? 0) - (WEEKDAY_ORDER.get(b) ?? 0),
    );
    tokens.push(`BYDAY=${sorted.join(",")}`);
  }

  if (model.freq === "MONTHLY") {
    if (model.monthlyMode === "ordinalWeekday") {
      const ord = model.monthlyOrdinal < 0 ? -1 : Math.max(1, Math.min(4, model.monthlyOrdinal));
      tokens.push(`BYDAY=${ord}${model.monthlyWeekday}`);
    } else {
      const day = Math.max(1, Math.min(31, Math.floor(model.monthlyDay || 1)));
      tokens.push(`BYMONTHDAY=${day}`);
    }
  }

  if (model.endMode === "until" && model.untilIsoDate) {
    const compact = model.untilIsoDate.replace(/-/g, "");
    if (/^\d{8}$/.test(compact)) {
      tokens.push(`UNTIL=${compact}T235959Z`);
    }
  } else if (model.endMode === "count") {
    const count = Math.max(1, Math.floor(model.count || 1));
    tokens.push(`COUNT=${count}`);
  }

  return tokens.join(";");
}

function joinSpanishList(items: string[]): string {
  if (items.length === 0) return "";
  if (items.length === 1) return items[0];
  if (items.length === 2) return `${items[0]} y ${items[1]}`;
  return `${items.slice(0, -1).join(", ")} y ${items[items.length - 1]}`;
}

export function describeRrule(
  rawRrule: string | null,
  anchorLocal: Date,
  dateFormat: DateFormat,
): string {
  if (!rawRrule || !rawRrule.trim()) {
    return "No se repite";
  }

  const parts = parseRruleParts(rawRrule);
  const model = parseRruleToModel(rawRrule, anchorLocal);

  let baseLabel: string;
  switch (model.freq) {
    case "DAILY":
      baseLabel =
        model.interval === 1 ? "Cada día" : `Cada ${model.interval} días`;
      break;
    case "WEEKLY": {
      const freqText =
        model.interval === 1
          ? "Cada semana"
          : `Cada ${model.interval} semanas`;
      if (parts.has("BYDAY") && model.byWeekdays.length > 0) {
        if (model.byWeekdays.length === 1) {
          baseLabel = `${freqText} el ${FULL_WEEKDAY_ES[model.byWeekdays[0]]}`;
        } else {
          const shortNames = model.byWeekdays.map((d) => SHORT_WEEKDAY_ES[d]);
          baseLabel = `${freqText} los ${joinSpanishList(shortNames)}`;
        }
      } else {
        baseLabel = freqText;
      }
      break;
    }
    case "MONTHLY": {
      const freqText =
        model.interval === 1 ? "Cada mes" : `Cada ${model.interval} meses`;
      if (model.monthlyMode === "ordinalWeekday") {
        baseLabel = `${freqText} el ${formatOrdinalEs(model.monthlyOrdinal)} ${FULL_WEEKDAY_ES[model.monthlyWeekday]}`;
      } else if (parts.has("BYMONTHDAY")) {
        baseLabel = `${freqText} el día ${model.monthlyDay}`;
      } else {
        baseLabel = freqText;
      }
      break;
    }
    case "YEARLY":
      baseLabel =
        model.interval === 1 ? "Cada año" : `Cada ${model.interval} años`;
      break;
  }

  if (model.endMode === "until") {
    const untilDate = parseIsoDateToLocal(model.untilIsoDate);
    return `${baseLabel}, hasta el ${formatDateByPreference(untilDate, dateFormat)}`;
  }

  if (model.endMode === "count") {
    return `${baseLabel}, ${model.count} ${model.count === 1 ? "vez" : "veces"}`;
  }

  return baseLabel;
}
