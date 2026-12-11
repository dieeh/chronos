import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { Check, Clock } from "lucide-react";

interface AppleTimePickerProps {
  /** Internal time value in 24h `HH:mm` format. */
  value: string;
  use24hTime: boolean;
  disabled?: boolean;
  ariaLabel?: string;
  onChange: (nextTime: string) => void;
}

const TIME_SLOTS: string[] = Array.from({ length: 24 * 4 }, (_, idx) => {
  const h = Math.floor(idx / 4);
  const m = (idx % 4) * 15;
  return `${String(h).padStart(2, "0")}:${String(m).padStart(2, "0")}`;
});

function formatSlotLabel(hhmm: string, use24hTime: boolean): string {
  const [hRaw, mRaw] = hhmm.split(":").map(Number);
  const h = Number.isNaN(hRaw) ? 0 : hRaw;
  const m = Number.isNaN(mRaw) ? 0 : mRaw;
  if (use24hTime) {
    return `${String(h).padStart(2, "0")}:${String(m).padStart(2, "0")}`;
  }
  const suffix = h >= 12 ? "PM" : "AM";
  const h12 = h % 12 === 0 ? 12 : h % 12;
  return `${h12}:${String(m).padStart(2, "0")} ${suffix}`;
}

function normalizeTimeInput(raw: string): string | null {
  const cleaned = raw.trim().toLowerCase();
  if (!cleaned) return null;

  const ampmMatch = cleaned.match(/^(\d{1,2})(?::(\d{1,2}))?\s*(am|pm)$/);
  if (ampmMatch) {
    let h = Number(ampmMatch[1]);
    const m = ampmMatch[2] ? Number(ampmMatch[2]) : 0;
    if (h < 1 || h > 12 || m < 0 || m > 59) return null;
    if (ampmMatch[3] === "pm" && h < 12) h += 12;
    if (ampmMatch[3] === "am" && h === 12) h = 0;
    return `${String(h).padStart(2, "0")}:${String(m).padStart(2, "0")}`;
  }

  const colonMatch = cleaned.match(/^(\d{1,2}):(\d{1,2})$/);
  if (colonMatch) {
    const h = Number(colonMatch[1]);
    const m = Number(colonMatch[2]);
    if (h < 0 || h > 23 || m < 0 || m > 59) return null;
    return `${String(h).padStart(2, "0")}:${String(m).padStart(2, "0")}`;
  }

  const compactMatch = cleaned.match(/^(\d{3,4})$/);
  if (compactMatch) {
    const digits = compactMatch[1];
    const h = Number(digits.slice(0, digits.length - 2));
    const m = Number(digits.slice(-2));
    if (h < 0 || h > 23 || m < 0 || m > 59) return null;
    return `${String(h).padStart(2, "0")}:${String(m).padStart(2, "0")}`;
  }

  return null;
}

function stepTimeMinutes(hhmm: string, deltaMinutes: number): string {
  const [hRaw, mRaw] = hhmm.split(":").map(Number);
  const total =
    ((Number.isNaN(hRaw) ? 9 : hRaw) * 60 +
      (Number.isNaN(mRaw) ? 0 : mRaw) +
      deltaMinutes +
      24 * 60) %
    (24 * 60);
  const h = Math.floor(total / 60);
  const m = total % 60;
  return `${String(h).padStart(2, "0")}:${String(m).padStart(2, "0")}`;
}

export function AppleTimePicker({
  value,
  use24hTime,
  disabled = false,
  ariaLabel,
  onChange,
}: AppleTimePickerProps) {
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState(value);
  const containerRef = useRef<HTMLDivElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const activeOptionRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    setDraft(value);
  }, [value]);

  useEffect(() => {
    if (!open) return;

    const timer = window.setTimeout(() => {
      activeOptionRef.current?.scrollIntoView({ block: "center" });
    }, 10);

    const handleOutside = (e: MouseEvent) => {
      const containerEl = containerRef.current;
      const target = e.target as Node | null;
      if (
        containerEl &&
        target &&
        !containerEl.contains(target) &&
        !e.composedPath().includes(containerEl)
      ) {
        setOpen(false);
      }
    };
    const handleEsc = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        setOpen(false);
      }
    };
    document.addEventListener("mousedown", handleOutside);
    window.addEventListener("keydown", handleEsc, true);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener("mousedown", handleOutside);
      window.removeEventListener("keydown", handleEsc, true);
    };
  }, [open]);

  const nearestSlot = useMemo(() => {
    if (TIME_SLOTS.includes(value)) return value;
    const [hRaw, mRaw] = value.split(":").map(Number);
    const h = Number.isNaN(hRaw) ? 9 : Math.max(0, Math.min(23, hRaw));
    const m = Number.isNaN(mRaw) ? 0 : Math.floor(mRaw / 15) * 15;
    return `${String(h).padStart(2, "0")}:${String(m).padStart(2, "0")}`;
  }, [value]);

  const commitDraft = () => {
    const normalized = normalizeTimeInput(draft);
    if (normalized) {
      onChange(normalized);
      setDraft(normalized);
    } else {
      setDraft(value);
    }
  };

  const handleKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (disabled) return;
    if (e.key === "Enter") {
      e.preventDefault();
      commitDraft();
      setOpen(false);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      const next = stepTimeMinutes(value, -15);
      onChange(next);
      setDraft(next);
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      const next = stepTimeMinutes(value, 15);
      onChange(next);
      setDraft(next);
    } else if (e.key === "Escape") {
      e.preventDefault();
      setDraft(value);
      setOpen(false);
    }
  };

  return (
    <div ref={containerRef} className="relative">
      <div className="flex w-[98px] items-center rounded-lg border border-black/[0.08] bg-white/90 px-2 py-1 shadow-[0_1px_1px_rgba(0,0,0,0.03)] transition-colors duration-150 focus-within:border-blue-500/60 focus-within:ring-2 focus-within:ring-blue-500/20 hover:bg-neutral-50 dark:border-white/[0.10] dark:bg-neutral-800/90 dark:hover:bg-neutral-700/80">
        <input
          type="text"
          inputMode="numeric"
          value={draft}
          disabled={disabled}
          aria-label={ariaLabel}
          onFocus={() => {
            if (!disabled) setOpen(true);
          }}
          onChange={(e) => setDraft(e.target.value)}
          onBlur={commitDraft}
          onKeyDown={handleKeyDown}
          placeholder="HH:mm"
          className="w-full bg-transparent text-xs font-medium text-neutral-800 tabular-nums outline-none disabled:cursor-not-allowed disabled:opacity-60 dark:text-neutral-100"
        />
        <button
          type="button"
          tabIndex={-1}
          disabled={disabled}
          onClick={() => {
            if (!disabled) setOpen((v) => !v);
          }}
          aria-label="Abrir lista de horas"
          className="ml-1 shrink-0 text-neutral-400 transition-colors hover:text-neutral-600 dark:hover:text-neutral-200"
        >
          <Clock className="h-3.5 w-3.5" />
        </button>
      </div>

      {open && (
        <div
          ref={listRef}
          role="listbox"
          aria-label={ariaLabel ?? "Seleccionar hora"}
          data-popover-portal="true"
          onMouseDown={(e) => e.stopPropagation()}
          onPointerDown={(e) => e.stopPropagation()}
          className="animate-popover-in absolute right-0 top-[calc(100%+6px)] z-[70] max-h-52 w-32 overflow-y-auto rounded-lg border border-black/[0.10] bg-white/95 p-1 shadow-2xl backdrop-blur-2xl dark:border-white/[0.12] dark:bg-neutral-900/95"
        >
          {TIME_SLOTS.map((slot) => {
            const isExact = slot === value;
            const isScrollTarget = slot === nearestSlot;
            return (
              <button
                key={slot}
                ref={isScrollTarget ? activeOptionRef : undefined}
                type="button"
                role="option"
                aria-selected={isExact}
                onMouseDown={(e) => {
                  e.preventDefault();
                  e.stopPropagation();
                  onChange(slot);
                  setDraft(slot);
                  setOpen(false);
                }}
                onClick={(e) => {
                  e.stopPropagation();
                }}
                className={`flex w-full items-center justify-between rounded-md px-2 py-1 text-left text-xs tabular-nums transition-colors duration-100 ${
                  isExact
                    ? "bg-blue-500 font-semibold text-white"
                    : "text-neutral-800 hover:bg-black/[0.06] dark:text-neutral-100 dark:hover:bg-white/[0.10]"
                }`}
              >
                <span>{formatSlotLabel(slot, use24hTime)}</span>
                {isExact && <Check className="h-3 w-3 shrink-0" />}
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}
