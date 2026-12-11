/**
 * Defense-in-depth HTML-to-plain-text sanitizer for event descriptions and notes.
 * Strips `<head>`, `<style>`, `<script>`, `<title>`, `<xml>`, HTML comments, and HTML tags,
 * preserves `<a href="http(s)://...">` URLs, decodes common entities, and collapses extra newlines.
 */

const ENTITY_MAP: Record<string, string> = {
  nbsp: " ",
  amp: "&",
  lt: "<",
  gt: ">",
  quot: "\"",
  apos: "'",
  mdash: "—",
  ndash: "–",
  hellip: "…",
  bull: "•",
  lsquo: "'",
  rsquo: "'",
  ldquo: "\"",
  rdquo: "\"",
};

function decodeHtmlEntities(input: string): string {
  return input.replace(/&([a-zA-Z]+|#\d+|#x[0-9a-fA-F]+);/g, (full, entity: string) => {
    const lower = entity.toLowerCase();
    if (lower in ENTITY_MAP) {
      return ENTITY_MAP[lower];
    }
    if (lower.startsWith("#x")) {
      const code = Number.parseInt(lower.slice(2), 16);
      if (!Number.isNaN(code) && code > 0 && code <= 0x10ffff) {
        return String.fromCodePoint(code);
      }
    } else if (lower.startsWith("#")) {
      const code = Number.parseInt(lower.slice(1), 10);
      if (!Number.isNaN(code) && code > 0 && code <= 0x10ffff) {
        return String.fromCodePoint(code);
      }
    }
    return full;
  });
}

function looksLikeHtml(input: string): boolean {
  return (
    /<(?:!doctype|html|head|style|script|body|div|p|br|hr|span|table|tr|td|th|ul|ol|li|a|b|strong|i|em|u|font|meta|link|title|h[1-6]|blockquote|pre|code|img|xml|iframe|object|embed|svg|math|noscript|template|o:p)\b/i.test(
      input,
    ) ||
    /<!--[\s\S]*?-->/.test(input) ||
    /<\/[a-zA-Z][a-zA-Z0-9:_-]*\s*>/.test(input) ||
    /<[a-zA-Z][a-zA-Z0-9:_-]*\s+[^>]*>/.test(input) ||
    /&nbsp;/i.test(input)
  );
}

export function stripHtmlToPlainText(raw: string | null | undefined): string {
  if (!raw) return "";
  const trimmed = raw.trim();
  if (!trimmed) return "";

  let text = trimmed;

  if (looksLikeHtml(text)) {
    // 1. Strip complete non-content/active blocks and HTML comments
    text = text
      .replace(/<head\b[^>]*>[\s\S]*?<\/head\s*>/gi, "")
      .replace(/<style\b[^>]*>[\s\S]*?<\/style\s*>/gi, "")
      .replace(/<script\b[^>]*>[\s\S]*?<\/script\s*>/gi, "")
      .replace(/<title\b[^>]*>[\s\S]*?<\/title\s*>/gi, "")
      .replace(/<xml\b[^>]*>[\s\S]*?<\/xml\s*>/gi, "")
      .replace(/<iframe\b[^>]*>[\s\S]*?<\/iframe\s*>/gi, "")
      .replace(/<object\b[^>]*>[\s\S]*?<\/object\s*>/gi, "")
      .replace(/<embed\b[^>]*>[\s\S]*?<\/embed\s*>/gi, "")
      .replace(/<svg\b[^>]*>[\s\S]*?<\/svg\s*>/gi, "")
      .replace(/<math\b[^>]*>[\s\S]*?<\/math\s*>/gi, "")
      .replace(/<noscript\b[^>]*>[\s\S]*?<\/noscript\s*>/gi, "")
      .replace(/<template\b[^>]*>[\s\S]*?<\/template\s*>/gi, "")
      .replace(/<!--[\s\S]*?-->/g, "");

    // 2. Preserve clickable HTTP/HTTPS anchor URLs cleanly
    text = text.replace(
      /<a\b[^>]*href\s*=\s*(?:"([^"]+)"|'([^']+)'|([^\s>]+))[^>]*>([\s\S]*?)<\/a\s*>/gi,
      (_match, dQuote: string | undefined, sQuote: string | undefined, bare: string | undefined, innerHtml: string) => {
        const href = decodeHtmlEntities((dQuote ?? sQuote ?? bare ?? "").trim());
        const cleanInner = decodeHtmlEntities(innerHtml.replace(/<[^>]+>/g, "")).trim();
        if (!/^https?:\/\//i.test(href)) {
          return cleanInner;
        }
        if (!cleanInner) return href;
        if (cleanInner.includes(href)) return cleanInner;
        return `${cleanInner} (${href})`;
      },
    );

    // 3. Convert structural breaks to newlines and list items to bullets
    text = text
      .replace(/<br\s*\/?>/gi, "\n")
      .replace(/<hr\s*\/?>/gi, "\n")
      .replace(/<li\b[^>]*>/gi, "\n• ")
      .replace(/<\/(?:p|div|li|tr|h[1-6]|blockquote|table|ul|ol)\s*>/gi, "\n")
      .replace(/<(?:p|div|tr|h[1-6]|blockquote)\b[^>]*>/gi, "\n");

    // 4. Strip all remaining HTML tags
    text = text.replace(/<[^>]+>/g, "");

    // 5. Decode HTML entities after tag stripping
    text = decodeHtmlEntities(text);
  }

  // Normalize line endings, non-breaking spaces, zero-width chars, and excessive blank lines
  const lines = text
    .replace(/\r\n/g, "\n")
    .replace(/\r/g, "\n")
    .replace(/\u00A0/g, " ")
    .replace(/[\u200B\uFEFF]/g, "")
    .split("\n");

  const collapsed: string[] = [];
  let consecutiveBlank = 0;

  for (const rawLine of lines) {
    const cleaned = rawLine.trimEnd();
    if (cleaned.trim().length === 0) {
      consecutiveBlank += 1;
      if (consecutiveBlank <= 1 && collapsed.length > 0) {
        collapsed.push("");
      }
    } else {
      consecutiveBlank = 0;
      collapsed.push(cleaned);
    }
  }

  while (collapsed.length > 0 && collapsed[collapsed.length - 1] === "") {
    collapsed.pop();
  }

  return collapsed.join("\n").trim();
}
