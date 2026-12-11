import { addDays, format, setHours, setMinutes, startOfDay } from "date-fns";
import { es } from "date-fns/locale/es";

export interface ParsedNaturalEvent {
  title: string;
  startLocal: Date;
  endLocal: Date;
  isAllDay: boolean;
  hasExplicitDate: boolean;
  hasExplicitTime: boolean;
  dateLabel: string;
  timeLabel: string;
}

const WEEKDAY_MAP: Record<string, number> = {
  domingo: 0,
  lunes: 1,
  martes: 2,
  miercoles: 3,
  jueves: 4,
  viernes: 5,
  sabado: 6,
};

const MONTH_MAP: Record<string, number> = {
  enero: 0,
  ene: 0,
  febrero: 1,
  feb: 1,
  marzo: 2,
  mar: 2,
  abril: 3,
  abr: 3,
  mayo: 4,
  may: 4,
  junio: 5,
  jun: 5,
  julio: 6,
  jul: 6,
  agosto: 7,
  ago: 7,
  septiembre: 8,
  sep: 8,
  octubre: 9,
  oct: 9,
  noviembre: 10,
  nov: 10,
  diciembre: 11,
  dic: 11,
};

function stripAccents(input: string): string {
  return input.normalize("NFD").replace(/[\u0300-\u036f]/g, "");
}

function parseClockToken(
  hourStr: string,
  minuteStr: string | undefined,
  meridiem: string | undefined,
): { hour: number; minute: number } | null {
  let hour = Number.parseInt(hourStr, 10);
  const minute = minuteStr ? Number.parseInt(minuteStr, 10) : 0;
  if (Number.isNaN(hour) || Number.isNaN(minute) || minute < 0 || minute > 59) {
    return null;
  }

  const mer = meridiem?.toLowerCase();
  if (mer === "pm" && hour < 12) hour += 12;
  if (mer === "am" && hour === 12) hour = 0;
  if (hour < 0 || hour > 23) return null;

  return { hour, minute };
}

function getNextWeekday(ref: Date, targetWeekday: number, forceNextWeek: boolean): Date {
  const base = startOfDay(ref);
  const current = base.getDay();
  let diff = (targetWeekday - current + 7) % 7;
  if (diff === 0 && forceNextWeek) {
    diff = 7;
  } else if (diff === 0) {
    // If today is the same weekday and user said "lunes", pick upcoming if forceNextWeek, else today
    diff = 7;
  }
  return addDays(base, diff);
}

/**
 * Pure TypeScript natural language parser for Spanish/mixed quick-add event strings.
 */
export function parseNaturalLanguageEvent(
  rawInput: string,
  referenceDate: Date = new Date(),
): ParsedNaturalEvent {
  let working = rawInput.trim();
  const baseDay = startOfDay(referenceDate);
  let targetDay = new Date(baseDay);
  let hasExplicitDate = false;
  let hasExplicitTime = false;
  let isAllDay = false;

  // 1. Check "todo el día"
  const allDayRegex = /\b(todo el d[ií]a|all day)\b/i;
  if (allDayRegex.test(working)) {
    isAllDay = true;
    working = working.replace(allDayRegex, " ");
  }

  // 2. Parse explicit time range first (e.g. "15:00-16:00", "15:00 a 16:30", "de 9 a 11", "9:30am-11am")
  let startHour = Math.min(22, Math.max(9, referenceDate.getHours() + 1));
  let startMinute = 0;
  let endHour = startHour + 1;
  let endMinute = 0;

  const rangeRegex =
    /(?:\bde\s+)?(\d{1,2})(?::(\d{2}))?\s*(am|pm)?\s*(?:-|–|a|hasta)\s*(\d{1,2})(?::(\d{2}))?\s*(am|pm)?\b/i;
  const rangeMatch = working.match(rangeRegex);

  if (rangeMatch && !isAllDay) {
    const firstMeridiem = rangeMatch[3] ?? (rangeMatch[6] && Number(rangeMatch[1]) <= Number(rangeMatch[4]) ? rangeMatch[6] : undefined);
    const t1 = parseClockToken(rangeMatch[1], rangeMatch[2], firstMeridiem);
    const t2 = parseClockToken(rangeMatch[4], rangeMatch[5], rangeMatch[6]);

    // Guard against matching DD-MM dates like "15-12" unless it has colons, "de", "am/pm", or hours look like times
    const looksLikeTimeRange =
      Boolean(rangeMatch[2]) ||
      Boolean(rangeMatch[5]) ||
      Boolean(rangeMatch[3]) ||
      Boolean(rangeMatch[6]) ||
      /\bde\s+\d/i.test(rangeMatch[0]) ||
      !/^\d{1,2}-\d{1,2}$/.test(rangeMatch[0].trim());

    if (t1 && t2 && looksLikeTimeRange) {
      hasExplicitTime = true;
      startHour = t1.hour;
      startMinute = t1.minute;
      endHour = t2.hour;
      endMinute = t2.minute;
      working = working.replace(rangeMatch[0], " ");
    }
  }

  // 3. If no range found, check single time (e.g. "a las 13:30", "13:30", "9pm", "a las 10")
  if (!hasExplicitTime && !isAllDay) {
    const singleTimeWithColonOrMeridiem =
      /(?:\ba\s+las?\s+)?(\d{1,2})(?::(\d{2}))\s*(am|pm)?\b|(?:\ba\s+las?\s+)(\d{1,2})(?::(\d{2}))?\s*(am|pm)?\b|\b(\d{1,2})\s*(am|pm)\b/i;
    const singleMatch = working.match(singleTimeWithColonOrMeridiem);
    if (singleMatch) {
      const h = singleMatch[1] ?? singleMatch[4] ?? singleMatch[7];
      const m = singleMatch[2] ?? singleMatch[5];
      const mer = singleMatch[3] ?? singleMatch[6] ?? singleMatch[8];
      const parsed = h ? parseClockToken(h, m, mer) : null;
      if (parsed) {
        hasExplicitTime = true;
        startHour = parsed.hour;
        startMinute = parsed.minute;
        endHour = (startHour + 1) % 24;
        endMinute = startMinute;
        working = working.replace(singleMatch[0], " ");
      }
    }
  }

  // 4. Parse explicit numeric date DD/MM(/YYYY) or DD-MM(-YYYY)
  const numericDateRegex = /\b(\d{1,2})[/-](\d{1,2})(?:[/-](\d{2,4}))?\b/;
  const numericDateMatch = working.match(numericDateRegex);
  if (numericDateMatch) {
    const day = Number.parseInt(numericDateMatch[1], 10);
    const month = Number.parseInt(numericDateMatch[2], 10);
    let year = numericDateMatch[3]
      ? Number.parseInt(numericDateMatch[3], 10)
      : referenceDate.getFullYear();
    if (year < 100) year += 2000;

    if (day >= 1 && day <= 31 && month >= 1 && month <= 12) {
      const candidate = new Date(year, month - 1, day);
      if (
        !numericDateMatch[3] &&
        candidate.getTime() < startOfDay(referenceDate).getTime()
      ) {
        candidate.setFullYear(year + 1);
      }
      targetDay = startOfDay(candidate);
      hasExplicitDate = true;
      working = working.replace(numericDateMatch[0], " ");
    }
  }

  // 5. Parse "DD de <mes>" if no numeric date matched
  if (!hasExplicitDate) {
    const normalizedWorking = stripAccents(working);
    const textDateRegex =
      /\b(?:el\s+)?(\d{1,2})\s+de\s+(enero|ene|febrero|feb|marzo|mar|abril|abr|mayo|may|junio|jun|julio|jul|agosto|ago|septiembre|sep|octubre|oct|noviembre|nov|diciembre|dic)\b/i;
    const textMatch = normalizedWorking.match(textDateRegex);
    if (textMatch) {
      const day = Number.parseInt(textMatch[1], 10);
      const monthIdx = MONTH_MAP[textMatch[2].toLowerCase()];
      if (day >= 1 && day <= 31 && monthIdx !== undefined) {
        const candidate = new Date(referenceDate.getFullYear(), monthIdx, day);
        if (candidate.getTime() < startOfDay(referenceDate).getTime()) {
          candidate.setFullYear(referenceDate.getFullYear() + 1);
        }
        targetDay = startOfDay(candidate);
        hasExplicitDate = true;
        // Remove matching span from original working string
        const origRegex =
          /\b(?:el\s+)?\d{1,2}\s+de\s+[a-záéíóúñ]+\b/i;
        working = working.replace(origRegex, " ");
      }
    }
  }

  // 6. Parse relative days ("pasado mañana", "mañana", "hoy")
  if (!hasExplicitDate) {
    const pasadoRegex = /\bpasado\s+ma[nñ]ana\b/i;
    const mananaRegex = /\bma[nñ]ana\b/i;
    const hoyRegex = /\bhoy\b/i;

    if (pasadoRegex.test(working)) {
      targetDay = addDays(baseDay, 2);
      hasExplicitDate = true;
      working = working.replace(pasadoRegex, " ");
    } else if (mananaRegex.test(working)) {
      targetDay = addDays(baseDay, 1);
      hasExplicitDate = true;
      working = working.replace(mananaRegex, " ");
    } else if (hoyRegex.test(working)) {
      targetDay = baseDay;
      hasExplicitDate = true;
      working = working.replace(hoyRegex, " ");
    }
  }

  // 7. Parse weekday names ("lunes", "próximo martes", "este viernes")
  if (!hasExplicitDate) {
    const norm = stripAccents(working);
    const wdRegex =
      /\b(?:(el|este|proximo)\s+)?(domingo|lunes|martes|miercoles|jueves|viernes|sabado)\b/i;
    const wdMatch = norm.match(wdRegex);
    if (wdMatch) {
      const qualifier = wdMatch[1]?.toLowerCase() ?? "";
      const wdName = wdMatch[2].toLowerCase();
      const targetWd = WEEKDAY_MAP[wdName];
      if (targetWd !== undefined) {
        targetDay = getNextWeekday(
          baseDay,
          targetWd,
          qualifier === "proximo",
        );
        hasExplicitDate = true;
        const removeWdRegex =
          /\b(?:(?:el|este|pr[oó]ximo)\s+)?(?:domingo|lunes|martes|mi[eé]rcoles|jueves|viernes|s[aá]bado)\b/i;
        working = working.replace(removeWdRegex, " ");
      }
    }
  }

  // Clean up leftover punctuation & extra whitespace
  const cleanTitle = working
    .replace(/\s{2,}/g, " ")
    .replace(/^[\s,\-–:]+|[\s,\-–:]+$/g, "")
    .trim();

  let startLocal: Date;
  let endLocal: Date;

  if (isAllDay) {
    startLocal = startOfDay(targetDay);
    endLocal = startOfDay(targetDay);
  } else {
    startLocal = setMinutes(setHours(targetDay, startHour), startMinute);
    endLocal = setMinutes(setHours(targetDay, endHour), endMinute);
    if (endLocal.getTime() <= startLocal.getTime()) {
      endLocal = new Date(startLocal.getTime() + 60 * 60 * 1000);
    }
  }

  const dateLabel = format(targetDay, "EEE d 'de' MMM", { locale: es });
  const timeLabel = isAllDay
    ? "Todo el día"
    : `${format(startLocal, "HH:mm")} – ${format(endLocal, "HH:mm")}`;

  return {
    title: cleanTitle || "Nuevo evento",
    startLocal,
    endLocal,
    isAllDay,
    hasExplicitDate,
    hasExplicitTime,
    dateLabel,
    timeLabel,
  };
}
