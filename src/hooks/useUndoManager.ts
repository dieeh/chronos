import { useCallback, useEffect, useRef, useState } from "react";
import type { CalendarEvent } from "@/types/contracts";

const MAX_HISTORY_ENTRIES = 25;
const DELETE_GRACE_MS = 5000;

export interface SnapshotRestorePayload {
  beforeSnapshots: CalendarEvent[];
  afterSnapshots: CalendarEvent[];
  createdEventIds: string[];
  deleteEventIdsOnRedo: string[];
}

export interface DeleteCommitResult extends SnapshotRestorePayload {}

export interface PendingDeleteInput {
  label: string;
  predicate: (event: CalendarEvent) => boolean;
  commit: () => Promise<DeleteCommitResult>;
}

export interface SnapshotActionInput extends SnapshotRestorePayload {
  label: string;
}

interface PendingDeletePredicateEntry {
  token: string;
  predicate: (event: CalendarEvent) => boolean;
}

type UndoEntry =
  | {
      kind: "snapshot";
      id: string;
      label: string;
      beforeSnapshots: CalendarEvent[];
      afterSnapshots: CalendarEvent[];
      createdEventIds: string[];
      deleteEventIdsOnRedo: string[];
      retriggerDelete?: PendingDeleteInput;
    }
  | {
      kind: "pendingDelete";
      id: string;
      token: string;
      label: string;
      timerId: number;
      input: PendingDeleteInput;
      committed: boolean;
    };

interface UseUndoManagerOptions {
  onRestoreSnapshots: (
    snapshots: CalendarEvent[],
    deleteEventIds: string[],
  ) => Promise<void>;
  onAfterDeleteCommit?: () => Promise<void>;
  onError?: (err: unknown) => void;
}

export function useUndoManager({
  onRestoreSnapshots,
  onAfterDeleteCommit,
  onError,
}: UseUndoManagerOptions) {
  const undoStackRef = useRef<UndoEntry[]>([]);
  const redoStackRef = useRef<UndoEntry[]>([]);
  const isBusyRef = useRef(false);

  const [hiddenPredicates, setHiddenPredicates] = useState<
    PendingDeletePredicateEntry[]
  >([]);
  const [historyCounts, setHistoryCounts] = useState({ undo: 0, redo: 0 });

  const callbacksRef = useRef({
    onRestoreSnapshots,
    onAfterDeleteCommit,
    onError,
  });
  callbacksRef.current = {
    onRestoreSnapshots,
    onAfterDeleteCommit,
    onError,
  };

  const syncHistoryCounts = useCallback(() => {
    setHistoryCounts({
      undo: undoStackRef.current.length,
      redo: redoStackRef.current.length,
    });
  }, []);

  const pushUndoEntry = useCallback(
    (entry: UndoEntry) => {
      const next = [...undoStackRef.current, entry];
      if (next.length > MAX_HISTORY_ENTRIES) {
        next.shift();
      }
      undoStackRef.current = next;
      redoStackRef.current = [];
      syncHistoryCounts();
    },
    [syncHistoryCounts],
  );

  const removePredicate = useCallback((token: string) => {
    setHiddenPredicates((prev) => prev.filter((p) => p.token !== token));
  }, []);

  const executePendingDeleteCommit = useCallback(
    async (token: string) => {
      const idx = undoStackRef.current.findIndex(
        (e) => e.kind === "pendingDelete" && e.token === token,
      );
      if (idx === -1) {
        removePredicate(token);
        return;
      }

      const entry = undoStackRef.current[idx];
      if (entry.kind !== "pendingDelete" || entry.committed) {
        return;
      }
      entry.committed = true;
      window.clearTimeout(entry.timerId);

      try {
        const result = await entry.input.commit();
        const currentIdx = undoStackRef.current.findIndex(
          (e) => e.kind === "pendingDelete" && e.token === token,
        );
        if (currentIdx !== -1) {
          const converted: UndoEntry = {
            kind: "snapshot",
            id: entry.id,
            label: entry.label,
            beforeSnapshots: result.beforeSnapshots,
            afterSnapshots: result.afterSnapshots,
            createdEventIds: result.createdEventIds,
            deleteEventIdsOnRedo: result.deleteEventIdsOnRedo,
          };
          const copy = [...undoStackRef.current];
          copy[currentIdx] = converted;
          undoStackRef.current = copy;
          syncHistoryCounts();
        }
        await callbacksRef.current.onAfterDeleteCommit?.();
      } catch (err) {
        undoStackRef.current = undoStackRef.current.filter(
          (e) => !(e.kind === "pendingDelete" && e.token === token),
        );
        syncHistoryCounts();
        callbacksRef.current.onError?.(err);
      } finally {
        removePredicate(token);
      }
    },
    [removePredicate, syncHistoryCounts],
  );

  const scheduleDelete = useCallback(
    (input: PendingDeleteInput): string => {
      const token = `del-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
      const id = `entry-${token}`;

      setHiddenPredicates((prev) => [
        ...prev,
        { token, predicate: input.predicate },
      ]);

      const timerId = window.setTimeout(() => {
        void executePendingDeleteCommit(token);
      }, DELETE_GRACE_MS);

      pushUndoEntry({
        kind: "pendingDelete",
        id,
        token,
        label: input.label,
        timerId,
        input,
        committed: false,
      });

      return token;
    },
    [executePendingDeleteCommit, pushUndoEntry],
  );

  const cancelPendingDeleteByToken = useCallback(
    (token: string): boolean => {
      const idx = undoStackRef.current.findIndex(
        (e) => e.kind === "pendingDelete" && e.token === token,
      );
      if (idx === -1) return false;
      const entry = undoStackRef.current[idx];
      if (entry.kind !== "pendingDelete" || entry.committed) return false;

      window.clearTimeout(entry.timerId);
      removePredicate(token);

      const copy = [...undoStackRef.current];
      copy.splice(idx, 1);
      undoStackRef.current = copy;

      redoStackRef.current = [
        ...redoStackRef.current.slice(-(MAX_HISTORY_ENTRIES - 1)),
        {
          kind: "snapshot",
          id: entry.id,
          label: entry.label,
          beforeSnapshots: [],
          afterSnapshots: [],
          createdEventIds: [],
          deleteEventIdsOnRedo: [],
          retriggerDelete: entry.input,
        },
      ];
      syncHistoryCounts();
      return true;
    },
    [removePredicate, syncHistoryCounts],
  );

  const recordAction = useCallback(
    (input: SnapshotActionInput) => {
      const id = `snap-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
      pushUndoEntry({
        kind: "snapshot",
        id,
        label: input.label,
        beforeSnapshots: input.beforeSnapshots,
        afterSnapshots: input.afterSnapshots,
        createdEventIds: input.createdEventIds,
        deleteEventIdsOnRedo: input.deleteEventIdsOnRedo,
      });
    },
    [pushUndoEntry],
  );

  const undo = useCallback(async (): Promise<{
    performed: boolean;
    label?: string;
    wasGraceCancel?: boolean;
  }> => {
    if (isBusyRef.current || undoStackRef.current.length === 0) {
      return { performed: false };
    }

    const top = undoStackRef.current[undoStackRef.current.length - 1];
    if (top.kind === "pendingDelete" && !top.committed) {
      const cancelled = cancelPendingDeleteByToken(top.token);
      return {
        performed: cancelled,
        label: top.label,
        wasGraceCancel: true,
      };
    }

    if (top.kind !== "snapshot") {
      return { performed: false };
    }

    isBusyRef.current = true;
    try {
      await callbacksRef.current.onRestoreSnapshots(
        top.beforeSnapshots,
        top.createdEventIds,
      );
      undoStackRef.current = undoStackRef.current.slice(0, -1);
      redoStackRef.current = [
        ...redoStackRef.current.slice(-(MAX_HISTORY_ENTRIES - 1)),
        top,
      ];
      syncHistoryCounts();
      return {
        performed: true,
        label: top.label,
        wasGraceCancel: false,
      };
    } catch (err) {
      callbacksRef.current.onError?.(err);
      return { performed: false };
    } finally {
      isBusyRef.current = false;
    }
  }, [cancelPendingDeleteByToken, syncHistoryCounts]);

  const redo = useCallback(async (): Promise<{
    performed: boolean;
    label?: string;
  }> => {
    if (isBusyRef.current || redoStackRef.current.length === 0) {
      return { performed: false };
    }

    const top = redoStackRef.current[redoStackRef.current.length - 1];
    if (top.kind !== "snapshot") {
      return { performed: false };
    }

    if (top.retriggerDelete) {
      redoStackRef.current = redoStackRef.current.slice(0, -1);
      const token = `del-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
      const deleteInput = top.retriggerDelete;
      setHiddenPredicates((prev) => [
        ...prev,
        { token, predicate: deleteInput.predicate },
      ]);
      const timerId = window.setTimeout(() => {
        void executePendingDeleteCommit(token);
      }, DELETE_GRACE_MS);

      const nextUndo = [
        ...undoStackRef.current,
        {
          kind: "pendingDelete" as const,
          id: top.id,
          token,
          label: top.label,
          timerId,
          input: deleteInput,
          committed: false,
        },
      ];
      if (nextUndo.length > MAX_HISTORY_ENTRIES) {
        nextUndo.shift();
      }
      undoStackRef.current = nextUndo;
      syncHistoryCounts();
      return { performed: true, label: top.label };
    }

    isBusyRef.current = true;
    try {
      await callbacksRef.current.onRestoreSnapshots(
        top.afterSnapshots,
        top.deleteEventIdsOnRedo,
      );
      redoStackRef.current = redoStackRef.current.slice(0, -1);
      const nextUndo = [...undoStackRef.current, top];
      if (nextUndo.length > MAX_HISTORY_ENTRIES) {
        nextUndo.shift();
      }
      undoStackRef.current = nextUndo;
      syncHistoryCounts();
      return { performed: true, label: top.label };
    } catch (err) {
      callbacksRef.current.onError?.(err);
      return { performed: false };
    } finally {
      isBusyRef.current = false;
    }
  }, [executePendingDeleteCommit, syncHistoryCounts]);

  const flushAllPendingDeletes = useCallback(() => {
    const active = undoStackRef.current.filter(
      (e): e is Extract<UndoEntry, { kind: "pendingDelete" }> =>
        e.kind === "pendingDelete" && !e.committed,
    );
    for (const entry of active) {
      window.clearTimeout(entry.timerId);
      entry.committed = true;
      void entry.input.commit().catch((err) => {
        callbacksRef.current.onError?.(err);
      });
    }
  }, []);

  useEffect(() => {
    const handleBeforeUnload = () => {
      flushAllPendingDeletes();
    };
    window.addEventListener("beforeunload", handleBeforeUnload);
    return () => {
      window.removeEventListener("beforeunload", handleBeforeUnload);
    };
  }, [flushAllPendingDeletes]);

  const isEventHidden = useCallback(
    (event: CalendarEvent): boolean => {
      if (hiddenPredicates.length === 0) return false;
      return hiddenPredicates.some((entry) => entry.predicate(event));
    },
    [hiddenPredicates],
  );

  return {
    canUndo: historyCounts.undo > 0,
    canRedo: historyCounts.redo > 0,
    isEventHidden,
    scheduleDelete,
    cancelPendingDeleteByToken,
    recordAction,
    undo,
    redo,
    flushAllPendingDeletes,
  };
}
