import { useEffect } from "react";
import type { CalendarViewType } from "@/types/ui";

interface KeyboardShortcutHandlers {
  onQuickEvent: () => void;
  onGoToday: () => void;
  onChangeView: (view: CalendarViewType) => void;
  onFocusSearch: () => void;
  onTriggerSync: () => void;
  onEscape: () => void;
  onUndo: () => void;
  onRedo: () => void;
  onCopy: () => void;
  onPaste: () => void;
  onPrevPeriod?: () => void;
  onNextPeriod?: () => void;
  canNavigateArrows?: boolean;
}

function isEditableElement(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") {
    return true;
  }
  return target.isContentEditable || target.closest('[contenteditable="true"]') !== null;
}

export function useKeyboardShortcuts(handlers: KeyboardShortcutHandlers): void {
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        handlers.onEscape();
        return;
      }

      const mod = e.ctrlKey || e.metaKey;
      const key = e.key.toLowerCase();

      if (mod && !e.altKey && key === "z") {
        if (!isEditableElement(e.target)) {
          e.preventDefault();
          if (e.shiftKey) {
            handlers.onRedo();
          } else {
            handlers.onUndo();
          }
        }
        return;
      }

      if (mod && !e.shiftKey && !e.altKey && key === "y") {
        if (!isEditableElement(e.target)) {
          e.preventDefault();
          handlers.onRedo();
        }
        return;
      }

      if (mod && !e.shiftKey && !e.altKey && key === "c") {
        if (!isEditableElement(e.target)) {
          const selectedText = window.getSelection()?.toString() ?? "";
          if (selectedText.length > 0) {
            return;
          }
          e.preventDefault();
          handlers.onCopy();
        }
        return;
      }

      if (mod && !e.shiftKey && !e.altKey && key === "v") {
        if (!isEditableElement(e.target)) {
          e.preventDefault();
          handlers.onPaste();
        }
        return;
      }

      if (mod && key === "n") {
        e.preventDefault();
        handlers.onQuickEvent();
        return;
      }

      if (mod && key === "f") {
        e.preventDefault();
        handlers.onFocusSearch();
        return;
      }

      if (mod && key === "s") {
        e.preventDefault();
        handlers.onTriggerSync();
        return;
      }

      if (mod && e.key === "1") {
        e.preventDefault();
        handlers.onChangeView("day");
        return;
      }
      if (mod && e.key === "2") {
        e.preventDefault();
        handlers.onChangeView("week");
        return;
      }
      if (mod && e.key === "3") {
        e.preventDefault();
        handlers.onChangeView("month");
        return;
      }
      if (mod && e.key === "4") {
        e.preventDefault();
        handlers.onChangeView("year");
        return;
      }

      if (
        !mod &&
        !e.altKey &&
        !e.shiftKey &&
        key === "t" &&
        !isEditableElement(e.target)
      ) {
        e.preventDefault();
        handlers.onGoToday();
        return;
      }

      if (
        !mod &&
        !e.altKey &&
        !e.shiftKey &&
        !isEditableElement(e.target) &&
        handlers.canNavigateArrows !== false
      ) {
        if (e.key === "ArrowLeft") {
          e.preventDefault();
          handlers.onPrevPeriod?.();
          return;
        }
        if (e.key === "ArrowRight") {
          e.preventDefault();
          handlers.onNextPeriod?.();
        }
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [handlers]);
}
