/**
 * Triggers a browser/WebView file download for generated .ics calendar text.
 */
export function downloadIcsContent(filename: string, icsText: string): void {
  const safeName = filename
    .trim()
    .replace(/[\\/:*?"<>|]+/g, "_")
    .replace(/\s+/g, "_");
  const finalName = safeName.toLowerCase().endsWith(".ics")
    ? safeName
    : `${safeName || "chronos"}.ics`;

  const blob = new Blob([icsText], { type: "text/calendar;charset=utf-8" });
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = finalName;
  document.body.appendChild(link);
  link.click();
  document.body.removeChild(link);
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}
