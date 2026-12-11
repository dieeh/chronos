import { useEffect, useRef, type RefObject } from "react";

export type TouchpadNavMode = "both" | "horizontal";

interface UseTouchpadNavigationOptions {
  containerRef: RefObject<HTMLElement | null>;
  enabled?: boolean;
  mode: TouchpadNavMode;
  checkVerticalBoundary?: boolean;
  onPrev: () => void;
  onNext: () => void;
}

const ACCUM_WINDOW_MS = 140;
const COOLDOWN_MS = 450;
const BOTH_THRESHOLD = 55;
const HORIZONTAL_THRESHOLD = 65;
const HORIZONTAL_DOMINANCE_RATIO = 1.4;

function shouldIgnoreWheelTarget(e: WheelEvent): boolean {
  const target = e.target;
  if (
    target instanceof Element &&
    (target.closest('[data-popover-portal="true"]') !== null ||
      target.closest('[data-touchpad-ignore="true"]') !== null)
  ) {
    return true;
  }
  return e.composedPath().some(
    (node) =>
      node instanceof Element &&
      (node.getAttribute("data-popover-portal") === "true" ||
        node.getAttribute("data-touchpad-ignore") === "true"),
  );
}

/**
 * Provides smooth, inertia-locked touchpad wheel navigation across calendar periods
 * so each intentional swipe advances or rewinds exactly one period.
 */
export function useTouchpadNavigation({
  containerRef,
  enabled = true,
  mode,
  checkVerticalBoundary = false,
  onPrev,
  onNext,
}: UseTouchpadNavigationOptions): void {
  const onPrevRef = useRef(onPrev);
  const onNextRef = useRef(onNext);
  onPrevRef.current = onPrev;
  onNextRef.current = onNext;

  const accXRef = useRef(0);
  const accYRef = useRef(0);
  const lastEventTsRef = useRef(0);
  const cooldownUntilRef = useRef(0);

  useEffect(() => {
    const el = containerRef.current;
    if (!el || !enabled) {
      accXRef.current = 0;
      accYRef.current = 0;
      lastEventTsRef.current = 0;
      return;
    }

    const resetAccumulators = () => {
      accXRef.current = 0;
      accYRef.current = 0;
      lastEventTsRef.current = 0;
    };

    const triggerNavigation = (delta: number, now: number) => {
      resetAccumulators();
      cooldownUntilRef.current = now + COOLDOWN_MS;
      if (delta > 0) {
        onNextRef.current();
      } else {
        onPrevRef.current();
      }
    };

    const handleWheel = (e: WheelEvent) => {
      if (e.ctrlKey || shouldIgnoreWheelTarget(e)) {
        return;
      }

      const now = performance.now();

      if (now < cooldownUntilRef.current) {
        resetAccumulators();
        if (mode === "both" && !checkVerticalBoundary) {
          e.preventDefault();
        }
        return;
      }

      if (
        lastEventTsRef.current === 0 ||
        now - lastEventTsRef.current > ACCUM_WINDOW_MS
      ) {
        accXRef.current = 0;
        accYRef.current = 0;
      }

      lastEventTsRef.current = now;
      accXRef.current += e.deltaX;
      accYRef.current += e.deltaY;

      const absX = Math.abs(accXRef.current);
      const absY = Math.abs(accYRef.current);

      if (mode === "horizontal") {
        if (
          absX >= HORIZONTAL_THRESHOLD &&
          absX > absY * HORIZONTAL_DOMINANCE_RATIO
        ) {
          e.preventDefault();
          triggerNavigation(accXRef.current, now);
        }
        return;
      }

      if (!checkVerticalBoundary) {
        e.preventDefault();
      }

      if (absX < BOTH_THRESHOLD && absY < BOTH_THRESHOLD) {
        return;
      }

      if (absX >= absY) {
        e.preventDefault();
        triggerNavigation(accXRef.current, now);
        return;
      }

      const deltaY = accYRef.current;
      if (checkVerticalBoundary) {
        const atTopBoundary = el.scrollTop <= 1;
        const atBottomBoundary =
          el.scrollTop + el.clientHeight >= el.scrollHeight - 1;
        const canTriggerVertical =
          (deltaY < 0 && atTopBoundary) || (deltaY > 0 && atBottomBoundary);
        if (!canTriggerVertical) {
          accYRef.current = 0;
          return;
        }
      }

      e.preventDefault();
      triggerNavigation(deltaY, now);
    };

    el.addEventListener("wheel", handleWheel, { passive: false });
    return () => {
      el.removeEventListener("wheel", handleWheel);
    };
  }, [containerRef, enabled, mode, checkVerticalBoundary]);
}
