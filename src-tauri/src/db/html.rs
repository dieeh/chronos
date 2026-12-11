//! HTML-to-plain-text sanitizer for calendar event descriptions and notes.
//!
//! Used both during remote provider sync (Google Calendar, Microsoft Graph)
//! and during startup cleanup of historical SQLite event records.

const KNOWN_HTML_TAGS: &[&str] = &[
    "html",
    "head",
    "body",
    "style",
    "script",
    "meta",
    "link",
    "title",
    "div",
    "span",
    "p",
    "br",
    "hr",
    "a",
    "b",
    "strong",
    "i",
    "em",
    "u",
    "s",
    "font",
    "table",
    "tbody",
    "thead",
    "tfoot",
    "tr",
    "td",
    "th",
    "ul",
    "ol",
    "li",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "blockquote",
    "pre",
    "code",
    "img",
    "section",
    "article",
    "header",
    "footer",
    "nav",
    "main",
    "small",
    "sub",
    "sup",
    "center",
    "xml",
    "o:p",
];

/// Returns `true` when `raw` appears to contain HTML markup (tags, doctype, comments,
/// `<head>`/`<style>`/`<script>` blocks, or HTML entities paired with markup) that
/// should be sanitized into plain text.
pub fn contains_html_markup(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();

    if lower.contains("<html")
        || lower.contains("<!doctype")
        || lower.contains("<!--")
        || lower.contains("<head")
        || lower.contains("<style")
        || lower.contains("<script")
        || lower.contains("<body")
        || lower.contains("&nbsp;")
    {
        return true;
    }

    let bytes = lower.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        if bytes[i] == b'<' {
            if let Some(close_rel) = lower[i + 1..].find('>') {
                let tag_inner = lower[i + 1..i + 1 + close_rel].trim();
                if is_likely_html_tag(tag_inner) {
                    return true;
                }
                i = i + 1 + close_rel + 1;
                continue;
            }
        }
        i += 1;
    }

    false
}

fn is_likely_html_tag(tag_inner_lower: &str) -> bool {
    if tag_inner_lower.is_empty() {
        return false;
    }

    if tag_inner_lower.starts_with('!') || tag_inner_lower.starts_with('?') {
        return true;
    }

    let is_closing = tag_inner_lower.starts_with('/');
    let without_slash = tag_inner_lower.trim_start_matches('/').trim_start();
    let Some(first_byte) = without_slash.as_bytes().first() else {
        return false;
    };
    if !first_byte.is_ascii_alphabetic() {
        return false;
    }

    let name_end = without_slash
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == ':' || c == '-' || c == '_'))
        .unwrap_or(without_slash.len());
    let tag_name = &without_slash[..name_end];
    let rest = without_slash[name_end..].trim();

    if KNOWN_HTML_TAGS.contains(&tag_name) {
        return true;
    }

    // Office / VML / Word namespaced tags such as <o:p>, <w:WordDocument>, <v:shape>
    if tag_name.contains(':') {
        return true;
    }

    // Explicit closing tag </foo>, self-closing <foo/>, or tag with HTML attributes <foo attr="val">
    if is_closing || rest.ends_with('/') || rest.contains('=') {
        return true;
    }

    false
}

/// Strips `<head>`, `<style>`, `<script>`, `<title>`, `<xml>` blocks, HTML comments,
/// and all HTML tags (`<[^>]+>`), decodes HTML entities (`&nbsp;`, `&amp;`, `&lt;`,
/// `&gt;`, `&quot;`, `&#39;`, etc.), and collapses excessive line breaks into clean
/// plain text while preserving line breaks and HTTP/HTTPS URLs.
pub fn sanitize_html_description(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut text = strip_html_blocks(trimmed, "head");
    text = strip_html_blocks(&text, "style");
    text = strip_html_blocks(&text, "script");
    text = strip_html_blocks(&text, "title");
    text = strip_html_blocks(&text, "xml");
    text = strip_html_blocks(&text, "iframe");
    text = strip_html_blocks(&text, "object");
    text = strip_html_blocks(&text, "embed");
    text = strip_html_blocks(&text, "svg");
    text = strip_html_blocks(&text, "math");
    text = strip_html_blocks(&text, "noscript");
    text = strip_html_blocks(&text, "template");
    text = strip_html_comments(&text);

    // Preserve anchor hrefs and structural line breaks while stripping all <...> tags.
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut i = 0usize;

    while i < len {
        if chars[i] == '<' {
            if let Some(close_rel) = chars[i + 1..].iter().position(|&c| c == '>') {
                let tag_raw: String = chars[i + 1..i + 1 + close_rel].iter().collect();
                let tag_trim = tag_raw.trim();
                let tag_lower = tag_trim.to_ascii_lowercase();
                let tag_name = tag_lower
                    .trim_start_matches('/')
                    .split(|c: char| c.is_whitespace() || c == '/')
                    .next()
                    .unwrap_or("");

                let is_closing = tag_lower.starts_with('/');
                if !is_closing {
                    if tag_name == "br" || tag_name == "hr" {
                        out.push('\n');
                    } else if tag_name == "li" {
                        if !out.ends_with('\n') && !out.is_empty() {
                            out.push('\n');
                        }
                        out.push_str("• ");
                    } else if matches!(
                        tag_name,
                        "p" | "div" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote"
                    ) {
                        if !out.is_empty() && !out.ends_with('\n') {
                            out.push('\n');
                        }
                    } else if tag_name == "a" {
                        if let Some(href) = extract_href_attr(tag_trim) {
                            let lower_href = href.to_ascii_lowercase();
                            if lower_href.starts_with("http://")
                                || lower_href.starts_with("https://")
                            {
                                let after_open = i + 1 + close_rel + 1;
                                if let Some((inner_text, close_end)) =
                                    consume_anchor_inner(&chars, after_open)
                                {
                                    let clean_inner = sanitize_inline_fragment(&inner_text);
                                    if clean_inner.is_empty() {
                                        out.push_str(&href);
                                    } else if clean_inner.contains(&href) {
                                        out.push_str(&clean_inner);
                                    } else {
                                        out.push_str(&clean_inner);
                                        out.push_str(" (");
                                        out.push_str(&href);
                                        out.push(')');
                                    }
                                    i = close_end;
                                    continue;
                                }
                            }
                        }
                    }
                } else if matches!(
                    tag_name,
                    "p" | "div"
                        | "li"
                        | "tr"
                        | "h1"
                        | "h2"
                        | "h3"
                        | "h4"
                        | "h5"
                        | "h6"
                        | "blockquote"
                        | "table"
                        | "ul"
                        | "ol"
                ) {
                    out.push('\n');
                }

                i = i + 1 + close_rel + 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }

    let decoded = decode_html_entities(&out);
    let normalized = normalize_plain_text(&decoded);
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

fn strip_html_blocks(input: &str, tag: &str) -> String {
    let open_pat = format!("<{tag}");
    let close_prefix = format!("</{tag}");
    let mut result = String::with_capacity(input.len());
    let mut cursor = 0usize;

    while cursor < input.len() {
        let rest = &input[cursor..];
        let rest_lower = rest.to_ascii_lowercase();
        let Some(start_rel) = rest_lower.find(&open_pat) else {
            result.push_str(rest);
            break;
        };

        // Ensure tag boundary (space, '>', or '/')
        let after_tag = start_rel + open_pat.len();
        let is_boundary = rest
            .as_bytes()
            .get(after_tag)
            .map(|b| matches!(b, b'>' | b'/' | b' ' | b'\t' | b'\r' | b'\n'))
            .unwrap_or(false);
        if !is_boundary {
            result.push_str(&rest[..after_tag]);
            cursor += after_tag;
            continue;
        }

        result.push_str(&rest[..start_rel]);

        // Check whether the opening tag is self-closing (e.g., <style />)
        let Some(open_end_rel) = rest[after_tag..].find('>') else {
            break;
        };
        let open_end = after_tag + open_end_rel;
        if rest[after_tag..open_end].trim_end().ends_with('/') {
            cursor += open_end + 1;
            continue;
        }

        // Locate matching closing tag `</tag ...>`
        let mut search_from = open_end + 1;
        let mut closed = false;
        while search_from < rest_lower.len() {
            let Some(close_rel) = rest_lower[search_from..].find(&close_prefix) else {
                break;
            };
            let close_start = search_from + close_rel;
            let after_close_name = close_start + close_prefix.len();
            if let Some(close_gt_rel) = rest_lower[after_close_name..].find('>') {
                let between = &rest_lower[after_close_name..after_close_name + close_gt_rel];
                if between.chars().all(|c| c.is_whitespace()) {
                    cursor += after_close_name + close_gt_rel + 1;
                    closed = true;
                    break;
                }
            }
            search_from = after_close_name;
        }

        if !closed {
            break;
        }
    }

    result
}

fn strip_html_comments(input: &str) -> String {
    let mut result = String::with_capacity(input.len());
    let mut cursor = 0usize;
    while cursor < input.len() {
        let rest = &input[cursor..];
        let Some(start_rel) = rest.find("<!--") else {
            result.push_str(rest);
            break;
        };
        result.push_str(&rest[..start_rel]);
        if let Some(end_rel) = rest[start_rel + 4..].find("-->") {
            cursor += start_rel + 4 + end_rel + 3;
        } else {
            break;
        }
    }
    result
}

fn extract_href_attr(tag_inner: &str) -> Option<String> {
    let lower = tag_inner.to_ascii_lowercase();
    let idx = lower.find("href=")?;
    let rest = tag_inner[idx + 5..].trim_start();
    if let Some(stripped) = rest.strip_prefix('"') {
        let end = stripped.find('"')?;
        Some(decode_html_entities(stripped[..end].trim()))
    } else if let Some(stripped) = rest.strip_prefix('\'') {
        let end = stripped.find('\'')?;
        Some(decode_html_entities(stripped[..end].trim()))
    } else {
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '>')
            .unwrap_or(rest.len());
        Some(decode_html_entities(rest[..end].trim()))
    }
}

fn consume_anchor_inner(chars: &[char], start: usize) -> Option<(String, usize)> {
    let tail: String = chars[start..].iter().collect();
    let tail_lower = tail.to_ascii_lowercase();
    let close_byte_idx = tail_lower.find("</a>")?;
    let inner = tail[..close_byte_idx].to_string();
    let consumed_chars = tail[..close_byte_idx].chars().count() + 4;
    Some((inner, start + consumed_chars))
}

fn sanitize_inline_fragment(fragment: &str) -> String {
    let mut out = String::with_capacity(fragment.len());
    let mut in_tag = false;
    for ch in fragment.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    decode_html_entities(&out).trim().to_string()
}

fn decode_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    let bytes = input.as_bytes();

    while cursor < input.len() {
        if bytes[cursor] == b'&' {
            if let Some(semi_rel) = input[cursor + 1..].find(';') {
                if semi_rel > 0 && semi_rel <= 12 {
                    let entity = &input[cursor + 1..cursor + 1 + semi_rel];
                    if let Some(decoded) = decode_single_entity(entity) {
                        out.push_str(&decoded);
                        cursor += semi_rel + 2;
                        continue;
                    }
                }
            }
        }
        if let Some(ch) = input[cursor..].chars().next() {
            out.push(ch);
            cursor += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn decode_single_entity(entity: &str) -> Option<String> {
    let lower = entity.to_ascii_lowercase();
    match lower.as_str() {
        "nbsp" => Some(" ".to_string()),
        "amp" => Some("&".to_string()),
        "lt" => Some("<".to_string()),
        "gt" => Some(">".to_string()),
        "quot" => Some("\"".to_string()),
        "apos" => Some("'".to_string()),
        "mdash" => Some("—".to_string()),
        "ndash" => Some("–".to_string()),
        "hellip" => Some("…".to_string()),
        "bull" => Some("•".to_string()),
        "lsquo" | "rsquo" => Some("'".to_string()),
        "ldquo" | "rdquo" => Some("\"".to_string()),
        _ if lower.starts_with("#x") => {
            let code = u32::from_str_radix(&lower[2..], 16).ok()?;
            char::from_u32(code).map(|c| c.to_string())
        }
        _ if lower.starts_with('#') => {
            let code = lower[1..].parse::<u32>().ok()?;
            char::from_u32(code).map(|c| c.to_string())
        }
        _ => None,
    }
}

fn normalize_plain_text(input: &str) -> String {
    let unix = input
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\u{00A0}', " ")
        .replace(['\u{FEFF}', '\u{200B}'], "");

    let mut lines: Vec<String> = Vec::new();
    let mut consecutive_blank = 0usize;

    for raw_line in unix.split('\n') {
        let cleaned = raw_line.trim_end();
        if cleaned.trim().is_empty() {
            consecutive_blank += 1;
            if consecutive_blank <= 1 && !lines.is_empty() {
                lines.push(String::new());
            }
        } else {
            consecutive_blank = 0;
            lines.push(cleaned.to_string());
        }
    }

    while lines.last().map(|l| l.is_empty()).unwrap_or(false) {
        lines.pop();
    }

    lines.join("\n").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::{contains_html_markup, sanitize_html_description};

    #[test]
    fn sanitize_html_removes_head_style_script_tags_and_decodes_entities() {
        let html = r#"
            <!DOCTYPE html>
            <html>
              <head>
                <meta http-equiv="Content-Type" content="text/html; charset=utf-8">
                <style type="text/css">body { font-family: Calibri; color: #333; }</style >
                <script>alert('xss')</script>
              </head>
              <body>
                <div>Hola&nbsp;equipo &amp; socios,</div>
                <p>Revisar &lt;propuesta&gt; &quot;Q4&quot; &#39;final&#39;.<br/>Enlace: <a href="https://teams.microsoft.com/l/meetup-join/123">Unirse a Teams</a></p>
                <p>&nbsp;</p>
                <p>&nbsp;</p>
                <div>Nos vemos!</div>
              </body>
            </html>
        "#;

        assert!(contains_html_markup(html));
        let clean = sanitize_html_description(html).expect("sanitized description");
        assert!(!clean.contains("font-family"));
        assert!(!clean.contains("alert("));
        assert!(!clean.contains("<div"));
        assert!(!clean.contains("<p>"));
        assert!(!clean.contains("<br"));
        assert!(!clean.contains("\n\n\n"));
        assert!(clean.contains("Hola equipo & socios,"));
        assert!(clean.contains("Revisar <propuesta> \"Q4\" 'final'."));
        assert!(clean.contains("Unirse a Teams (https://teams.microsoft.com/l/meetup-join/123)"));
        assert!(clean.contains("Nos vemos!"));
    }

    #[test]
    fn sanitize_html_preserves_plain_text_and_urls() {
        let plain = "Agenda:\n1. Demo\n2. https://meet.google.com/abc-defg-hij";
        assert!(!contains_html_markup(plain));
        let clean = sanitize_html_description(plain).expect("plain text");
        assert_eq!(clean, plain);
        assert_eq!(sanitize_html_description("   <div><br/></div>  "), None);
    }

    #[test]
    fn contains_html_markup_does_not_flag_sanitized_plain_text_angle_brackets() {
        let already_clean = "Revisar <propuesta> \"Q4\" 'final'.\nhttps://example.com";
        assert!(!contains_html_markup(already_clean));
    }

    #[test]
    fn sanitize_html_neutralizes_xss_vectors_and_dangerous_schemes() {
        let payload = concat!(
            "<iframe src=\"https://evil.example\">payload</iframe>",
            "<svg onload=\"alert(1)\"><script>alert(2)</script></svg>",
            "<object data=\"evil.swf\">obj</object>",
            "<noscript>hidden</noscript>",
            "<img src=\"x\" onerror=\"alert(3)\">",
            "<a href=\"javascript:alert(4)\">Click me</a>",
            " Reunión segura: <a href=\"https://meet.google.com/abc-defg-hij\">Meet</a>"
        );
        let clean = sanitize_html_description(payload).expect("cleaned text");
        assert!(!clean.contains("alert("));
        assert!(!clean.contains("evil.example"));
        assert!(!clean.contains("javascript:"));
        assert!(!clean.contains("<iframe"));
        assert!(!clean.contains("<svg"));
        assert!(!clean.contains("<img"));
        assert!(clean.contains("Click me"));
        assert!(clean.contains("https://meet.google.com/abc-defg-hij"));
    }
}
