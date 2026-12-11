/**
 * Detects whether the app is running inside the Tauri WebView runtime
 * vs. a standalone Vite browser preview.
 */
export function isTauriRuntime(): boolean {
  return (
    typeof window !== "undefined" &&
    ("__TAURI_INTERNALS__" in window || "__TAURI__" in window)
  );
}

/**
 * Formats an unknown thrown error from Tauri IPC or JS into a readable string.
 */
export function formatErrorMessage(err: unknown): string {
  if (typeof err === "string") return err;
  if (err && typeof err === "object") {
    const maybePayload = err as { message?: unknown; code?: unknown };
    if (typeof maybePayload.message === "string") {
      return maybePayload.message;
    }
  }
  if (err instanceof Error) return err.message;
  return "Ha ocurrido un error inesperado";
}
