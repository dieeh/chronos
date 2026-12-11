import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { Check, ChevronDown } from "lucide-react";

export interface AppleSelectOption<T extends string | number> {
  value: T;
  label: string;
  description?: string;
  dotColor?: string;
}

interface AppleSelectProps<T extends string | number> {
  value: T;
  options: ReadonlyArray<AppleSelectOption<T>>;
  onChange: (value: T) => void;
  disabled?: boolean;
  ariaLabel?: string;
  align?: "left" | "right";
  className?: string;
  menuClassName?: string;
}

export function AppleSelect<T extends string | number>({
  value,
  options,
  onChange,
  disabled = false,
  ariaLabel,
  align = "right",
  className = "",
  menuClassName = "",
}: AppleSelectProps<T>) {
  const [open, setOpen] = useState(false);
  const [highlightedIdx, setHighlightedIdx] = useState(-1);
  const containerRef = useRef<HTMLDivElement>(null);

  const selectedIndex = options.findIndex((o) => o.value === value);
  const selected = selectedIndex >= 0 ? options[selectedIndex] : options[0];

  useEffect(() => {
    if (!open) return;
    setHighlightedIdx(selectedIndex >= 0 ? selectedIndex : 0);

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
      document.removeEventListener("mousedown", handleOutside);
      window.removeEventListener("keydown", handleEsc, true);
    };
  }, [open, selectedIndex]);

  const handleKeyDown = (e: KeyboardEvent<HTMLButtonElement>) => {
    if (disabled) return;
    if (!open) {
      if (
        e.key === "ArrowDown" ||
        e.key === "ArrowUp" ||
        e.key === "Enter" ||
        e.key === " "
      ) {
        e.preventDefault();
        setOpen(true);
      }
      return;
    }

    if (e.key === "ArrowDown") {
      e.preventDefault();
      setHighlightedIdx((prev) =>
        options.length === 0 ? -1 : (prev + 1) % options.length,
      );
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setHighlightedIdx((prev) =>
        options.length === 0
          ? -1
          : (prev - 1 + options.length) % options.length,
      );
    } else if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      const item = options[highlightedIdx];
      if (item) {
        onChange(item.value);
      }
      setOpen(false);
    } else if (e.key === "Escape") {
      e.preventDefault();
      setOpen(false);
    }
  };

  return (
    <div ref={containerRef} className={`relative inline-block ${className}`}>
      <button
        type="button"
        disabled={disabled}
        aria-label={ariaLabel}
        aria-haspopup="listbox"
        aria-expanded={open}
        onClick={() => {
          if (!disabled) setOpen((v) => !v);
        }}
        onKeyDown={handleKeyDown}
        className="flex w-full items-center justify-between gap-2 rounded-lg border border-black/[0.08] bg-white/90 px-2.5 py-1.5 text-left text-xs font-medium text-neutral-800 shadow-[0_1px_1px_rgba(0,0,0,0.03)] transition-colors duration-150 hover:bg-neutral-50 focus:border-blue-500/60 focus:outline-none focus:ring-2 focus:ring-blue-500/20 disabled:cursor-not-allowed disabled:opacity-60 dark:border-white/[0.10] dark:bg-neutral-800/90 dark:text-neutral-100 dark:hover:bg-neutral-700/80"
      >
        <span className="flex min-w-0 items-center gap-1.5 truncate">
          {selected?.dotColor && (
            <span
              className="h-2.5 w-2.5 shrink-0 rounded-full"
              style={{ backgroundColor: selected.dotColor }}
            />
          )}
          <span className="truncate">{selected?.label ?? "Seleccionar"}</span>
        </span>
        <ChevronDown
          className={`h-3.5 w-3.5 shrink-0 text-neutral-400 transition-transform duration-150 ease-apple ${
            open ? "rotate-180" : ""
          }`}
        />
      </button>

      {open && (
        <div
          role="listbox"
          aria-label={ariaLabel}
          data-popover-portal="true"
          onMouseDown={(e) => e.stopPropagation()}
          onPointerDown={(e) => e.stopPropagation()}
          className={`animate-popover-in absolute top-[calc(100%+4px)] z-[60] max-h-56 min-w-full overflow-y-auto rounded-lg border border-black/[0.10] bg-white/95 p-1 shadow-xl backdrop-blur-2xl dark:border-white/[0.12] dark:bg-neutral-900/95 ${
            align === "right" ? "right-0" : "left-0"
          } ${menuClassName}`}
        >
          {options.map((opt, idx) => {
            const isSelected = opt.value === value;
            const isHighlighted = idx === highlightedIdx;
            return (
              <button
                key={String(opt.value)}
                type="button"
                role="option"
                aria-selected={isSelected}
                onMouseEnter={() => setHighlightedIdx(idx)}
                onMouseDown={(e) => e.stopPropagation()}
                onClick={(e) => {
                  e.stopPropagation();
                  onChange(opt.value);
                  setOpen(false);
                }}
                className={`flex w-full items-center justify-between gap-2.5 whitespace-nowrap rounded-md px-2 py-1.5 text-left text-xs transition-colors duration-100 ${
                  isHighlighted
                    ? "bg-blue-500 text-white"
                    : "text-neutral-800 hover:bg-black/[0.05] dark:text-neutral-100 dark:hover:bg-white/[0.08]"
                }`}
              >
                <span className="flex min-w-0 items-center gap-2">
                  <span className="flex h-3.5 w-3.5 shrink-0 items-center justify-center">
                    {isSelected && <Check className="h-3.5 w-3.5" />}
                  </span>
                  {opt.dotColor && (
                    <span
                      className="h-2.5 w-2.5 shrink-0 rounded-full ring-1 ring-black/10"
                      style={{ backgroundColor: opt.dotColor }}
                    />
                  )}
                  <span className="truncate font-medium">{opt.label}</span>
                </span>
                {opt.description && (
                  <span
                    className={`text-[10px] tabular-nums ${
                      isHighlighted
                        ? "text-white/80"
                        : "text-neutral-400 dark:text-neutral-500"
                    }`}
                  >
                    {opt.description}
                  </span>
                )}
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}
