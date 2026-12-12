//! The note preview: Markdown to HTML. Raw HTML never passes through; every text is escaped and only the tags made
//! here come out. Besides plain Markdown it renders wikilinks (`[[name#heading|alias]]`), embeds (`![[image.png|300]]`
//! and `![[note#heading]]`, shortened and guarded against loops), callouts, task boxes, tables and `#tags`. External
//! links and images are shown but never loaded (the program works offline). Front matter is left out.

use std::sync::LazyLock;

use regex::{Captures, Regex};
use ydbrain_i18n::escape_html as escape_tip;

use crate::text_rules::{self, DOT, WHITESPACE as WS};

/// Most lines of an embedded note.
const EMBED_LINES: usize = 28;
/// Most UTF-16 units of an embedded note.
const EMBED_UNITS: usize = 2400;
/// Deepest nesting of embedded notes.
const EMBED_DEPTH: usize = 3;
/// Marks a held piece of finished HTML inside a line while the rest is processed.
const HOLD: char = '\u{0}';

/// A note to embed.
#[derive(Debug, Clone)]
pub struct Embedded {
    /// Its vault-relative path (for loop detection).
    pub rel: String,
    /// Its full text.
    pub text: String,
}

/// What the renderer asks about the vault around the note.
pub trait Context {
    /// Whether a wikilink target exists.
    fn link_exists(&self, name: &str) -> bool;
    /// Address of a vault file found by name, for `![[image.png]]`.
    fn image_file(&self, name: &str) -> Option<String>;
    /// Address of an image given by a relative path, for `![alt](path)`.
    fn image_url(&self, src: &str) -> String;
    /// The note a `![[name]]` embed shows.
    fn embedded_note(&self, name: &str) -> Option<Embedded>;
    /// The translated text of a tooltip key.
    fn tip(&self, key: &str) -> String;
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap_or_else(|e| unreachable!("invalid built-in pattern {pattern}: {e}"))
}

/// The whitespace class without its brackets, to combine with other characters.
fn ws_chars() -> &'static str {
    &WS[1..WS.len() - 1]
}

static FRONT_MATTER: LazyLock<Regex> =
    LazyLock::new(|| re(r"^\x{FEFF}?---\r?\n((?s:.)*?)\r?\n---[ \t]*(?:\r?\n|$)"));
static HEADING: LazyLock<Regex> =
    LazyLock::new(|| re(&format!(r"^(#{{1,6}}){WS}+({DOT}*?){WS}*#*{WS}*$")));
static HEADING_START: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"^(#{{1,6}}){WS}")));
static EMBED_PARTS: LazyLock<Regex> =
    LazyLock::new(|| re(&format!(r"^([^|#]+?)(?:#([^|]*))?(?:\|({DOT}*))?$")));
static IMAGE_NAME: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)\.(png|jpe?g|gif|webp|svg|bmp|avif)$"));
static SIZE: LazyLock<Regex> = LazyLock::new(|| re(r"^([0-9]+)(?:x([0-9]+))?$"));
static CODE: LazyLock<Regex> = LazyLock::new(|| re(r"`([^`\n]+)`"));
static EMBED: LazyLock<Regex> = LazyLock::new(|| re(r"!\[\[([^\]\n]+)\]\]"));
static WIKILINK: LazyLock<Regex> =
    LazyLock::new(|| re(r"\[\[([^\]\n|#]+)(?:#([^\]\n|]*))?(?:\|([^\]\n]+))?\]\]"));
static IMAGE: LazyLock<Regex> =
    LazyLock::new(|| re(&format!(r"!\[([^\]\n]*)\]\(([^){}]+)\)", ws_chars())));
static LINK: LazyLock<Regex> =
    LazyLock::new(|| re(&format!(r"\[([^\]\n]+)\]\(([^){}]+)\)", ws_chars())));
static SAFE_URL: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(https?:|mailto:)"));
static WEB_URL: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^https?:"));
static NOTE_LINK: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"(?i)\.md(#{DOT}*)?$")));
static MD_SUFFIX: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\.md$"));
static BOLD: LazyLock<Regex> = LazyLock::new(|| re(r"\*\*([^*\n]+)\*\*|__([^_\n]+)__"));
static ITALIC_STAR: LazyLock<Regex> = LazyLock::new(|| re(r"(^|[^*0-9A-Za-z_])\*([^*\n]+)\*"));
static ITALIC_UNDERSCORE: LazyLock<Regex> = LazyLock::new(|| re(r"(^|[^_0-9A-Za-z_])_([^_\n]+)_"));
static STRIKE: LazyLock<Regex> = LazyLock::new(|| re(r"~~([^~\n]+)~~"));
static MARK: LazyLock<Regex> = LazyLock::new(|| re(r"==([^=\n]+)=="));
static TAG: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"(^|{WS})#([\p{{L}}\p{{N}}_/-]+)")));
static HELD: LazyLock<Regex> = LazyLock::new(|| re(r"\x00([0-9]+)\x00"));
static EMBED_LINE: LazyLock<Regex> =
    LazyLock::new(|| re(&format!(r"^{WS}*!\[\[([^\]\n]+)\]\]{WS}*$")));
static FENCE: LazyLock<Regex> =
    LazyLock::new(|| re(&format!(r"^{WS}*(```|~~~){WS}*([0-9A-Za-z_+-]*)")));
static FENCE_CLOSE: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"^{WS}*(```|~~~){WS}*$")));
static QUOTE: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"^{WS}*>")));
static QUOTE_MARK: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"^{WS}*>{WS}?")));
static CALLOUT: LazyLock<Regex> =
    LazyLock::new(|| re(&format!(r"^\[!([0-9A-Za-z_]+)\][+-]?{WS}*({DOT}*)$")));
static TABLE_RULE: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"^{WS}*\|?{WS}*:?-{{2,}}:?{WS}*(\|{WS}*:?-{{2,}}:?{WS}*)*\|?{WS}*$"
    ))
});
static LIST_START: LazyLock<Regex> =
    LazyLock::new(|| re(&format!(r"^{WS}*([-*+]|[0-9]+[.)]){WS}+")));
static LIST_NEXT: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"^{WS}*([-*+]|[0-9]+[.)]){WS}")));
static LIST_ITEM: LazyLock<Regex> =
    LazyLock::new(|| re(&format!(r"^({WS}*)([-*+]|[0-9]+[.)]){WS}+({DOT}*)$")));
static ORDERED: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"^{WS}*[0-9]")));
static TASK: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"^\[([ xX/?-])\]{WS}+({DOT}*)$")));
static PARAGRAPH_END: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"^{WS}*(```|~~~|#{{1,6}}{WS}|>|([-*+]|[0-9]+[.)]){WS})"
    ))
});
static NOT_WORD: LazyLock<Regex> = LazyLock::new(|| re(r"[^\p{L}\p{N}]+"));

/// Escapes text for HTML text and double-quoted attributes.
fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// The body of a note without its front matter.
#[must_use]
pub fn body(text: &str) -> &str {
    FRONT_MATTER.find(text).map_or(text, |m| &text[m.end()..])
}

fn group<'t>(c: &Captures<'t>, i: usize) -> &'t str {
    c.get(i).map_or("", |m| m.as_str())
}

/// Leading whitespace length of a line.
fn indent(line: &str) -> usize {
    line.chars()
        .take_while(|c| text_rules::is_whitespace(*c))
        .count()
}

/// The first `units` UTF-16 units of a text (never splitting a character).
fn utf16_prefix(text: &str, units: usize) -> &str {
    let mut used = 0;
    for (at, c) in text.char_indices() {
        used += c.len_utf16();
        if used > units {
            return &text[..at];
        }
    }
    text
}

/// A number written as the format writes numbers (`007` is `7`).
fn number(digits: &str) -> String {
    text_rules::number(digits.parse::<f64>().unwrap_or_default())
}

/// The lines of the section under a heading (the heading included), or `None` when there is no such heading.
fn section(text: &str, heading: &str) -> Option<String> {
    let lines: Vec<&str> = text.split('\n').collect();
    let wanted = text_rules::trim(&heading.to_lowercase()).to_string();
    let (start, level) = lines.iter().enumerate().find_map(|(i, l)| {
        let c = HEADING.captures(l)?;
        (text_rules::trim(&group(&c, 2).to_lowercase()) == wanted).then(|| (i, group(&c, 1).len()))
    })?;
    let mut out = vec![lines[start]];
    for line in &lines[start + 1..] {
        if HEADING_START
            .captures(line)
            .is_some_and(|h| group(&h, 1).len() <= level)
        {
            break;
        }
        out.push(line);
    }
    Some(out.join("\n"))
}

fn is_table(line: Option<&&str>, next: Option<&&str>) -> bool {
    matches!((line, next), (Some(l), Some(n)) if !l.is_empty() && !n.is_empty() && l.contains('|') && TABLE_RULE.is_match(n))
}

fn cells(line: &str) -> Vec<String> {
    let t = text_rules::trim(line);
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.strip_suffix('|').unwrap_or(t);
    t.split('|')
        .map(|c| text_rules::trim(c).to_string())
        .collect()
}

/// Replaces every match of `pattern` whose following character passes `allowed` (a lookahead the regex engine lacks).
fn replace_unless_followed(s: &str, pattern: &Regex, refused: impl Fn(char) -> bool) -> String {
    let mut out = String::with_capacity(s.len());
    let (mut copied, mut from) = (0, 0);
    while let Some(c) = pattern.captures_at(s, from) {
        let m = c.get(0).map_or(0..0, |m| m.range());
        if s[m.end..].chars().next().is_some_and(&refused) {
            from = m.start + s[m.start..].chars().next().map_or(1, char::len_utf8);
            continue;
        }
        out.push_str(&s[copied..m.start]);
        out.push_str(group(&c, 1));
        out.push_str("<i>");
        out.push_str(group(&c, 2));
        out.push_str("</i>");
        copied = m.end;
        from = m.end;
    }
    out.push_str(&s[copied..]);
    out
}

/// Where an embed stands: alone on its line (a note is shown) or inside text (a note is only linked).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Placement {
    Line,
    Inline,
}

/// Keeps a piece of finished HTML aside and returns the marker that stands for it.
fn hold(html: String, held: &mut Vec<String>) -> String {
    held.push(html);
    format!("{HOLD}{}{HOLD}", held.len() - 1)
}

/// Renders one note; keeps the notes being embedded and the depth for loop and depth guards.
struct Renderer<'c> {
    ctx: &'c dyn Context,
    showing: Vec<String>,
    depth: usize,
}

impl Renderer<'_> {
    fn tip(&self, key: &str) -> String {
        escape_tip(&self.ctx.tip(key))
    }

    fn missing(&self, key: &str, text: &str) -> String {
        format!(
            "<span class=\"wl-emb wl-missing\" title=\"{}\">{text}</span>",
            self.tip(key)
        )
    }

    /// An embed; its placement says whether a note is shown or only linked.
    fn embed(&mut self, inner: &str, placement: Placement) -> String {
        let Some(m) = EMBED_PARTS.captures(text_rules::trim(inner)) else {
            return format!("<span class=\"wl-emb\">{}</span>", esc(inner));
        };
        let name = text_rules::trim(group(&m, 1));
        let heading = text_rules::trim(group(&m, 2));
        let size = text_rules::trim(group(&m, 3));
        if IMAGE_NAME.is_match(name) {
            let Some(url) = self.ctx.image_file(name) else {
                return self.missing("md.image_missing", &format!("🖼 {}", esc(name)));
            };
            let dims = SIZE.captures(size);
            let style = dims.as_ref().map_or_else(String::new, |d| {
                let height = d
                    .get(2)
                    .map_or_else(String::new, |h| format!(";height:{}px", number(h.as_str())));
                format!(" style=\"width:{}px{height}\"", number(group(d, 1)))
            });
            let alt = if !size.is_empty() && dims.is_none() {
                size
            } else {
                name
            };
            return format!(
                "<img class=\"embed-image\" alt=\"{}\" src=\"{}\"{style}>",
                esc(alt),
                esc(&url)
            );
        }
        let Some(note) = self.ctx.embedded_note(name) else {
            return self.missing("md.note_missing", &esc(inner));
        };
        if placement == Placement::Inline {
            return format!(
                "<a class=\"wl wl-emb\" data-wl=\"{}\" title=\"{}\">↪ {}</a>",
                esc(name),
                self.tip("md.embedded_note"),
                esc(name)
            );
        }
        let title = if heading.is_empty() {
            name.to_string()
        } else {
            format!("{name} › {heading}")
        };
        let header = format!("<div class=\"embed-title\">{}</div>", esc(&title));
        let guard = |mark: &str, key: &str| {
            format!(
                "<div class=\"embed-note embed-loop\" data-wl=\"{}\">{header}<div class=\"mu\">{mark} {}</div></div>",
                esc(name),
                self.tip(key)
            )
        };
        if self.showing.contains(&note.rel) {
            return guard("↻", "md.embed_loop");
        }
        if self.depth >= EMBED_DEPTH {
            return guard("…", "md.embed_too_deep");
        }
        let mut text = body(&note.text).replace("\r\n", "\n");
        if !heading.is_empty() {
            match section(&text, heading) {
                Some(s) => text = s,
                None => return self.missing("md.heading_missing", &esc(inner)),
            }
        }
        let shortened =
            text.split('\n').count() > EMBED_LINES || text.encode_utf16().count() > EMBED_UNITS;
        if shortened {
            let lines: Vec<&str> = text.split('\n').take(EMBED_LINES).collect();
            text = utf16_prefix(&lines.join("\n"), EMBED_UNITS).to_string();
        }
        self.showing.push(note.rel);
        self.depth += 1;
        let inner_html = self.blocks(&text.split('\n').collect::<Vec<_>>());
        self.depth -= 1;
        self.showing.pop();
        let more = if shortened {
            format!("<div class=\"mu\">… {}</div>", self.tip("md.shortened"))
        } else {
            String::new()
        };
        format!(
            "<div class=\"embed-note\" data-wl=\"{}\" title=\"{}\">{header}{inner_html}{more}</div>",
            esc(name),
            self.tip("md.click_to_open")
        )
    }

    fn wikilink(&self, c: &Captures) -> String {
        let name = text_rules::trim(group(c, 1));
        let heading = group(c, 2);
        let target = if heading.is_empty() {
            name.to_string()
        } else {
            format!("{name} › {heading}")
        };
        let alias = c.get(3).map(|a| a.as_str()).filter(|a| !a.is_empty());
        let class = if self.ctx.link_exists(name) {
            "wl"
        } else {
            "wl wl-missing"
        };
        let label = text_rules::trim(alias.unwrap_or(&target)).to_string();
        format!(
            "<a class=\"{class}\" data-wl=\"{}\" title=\"{}\">{}</a>",
            esc(name),
            esc(&target),
            esc(&label)
        )
    }

    fn image(&self, c: &Captures) -> String {
        let (alt, src) = (group(c, 1), text_rules::trim(group(c, 2)));
        if WEB_URL.is_match(src) {
            let label = if alt.is_empty() { src } else { alt };
            return format!(
                "<span class=\"image-external\" title=\"{}\">🖼 {}</span>",
                self.tip("md.offline_image"),
                esc(label)
            );
        }
        format!(
            "<img alt=\"{}\" src=\"{}\">",
            esc(alt),
            esc(&self.ctx.image_url(src))
        )
    }

    fn link(&self, c: &Captures) -> String {
        let (text, url) = (group(c, 1), group(c, 2));
        if SAFE_URL.is_match(url) {
            return format!(
                "<a class=\"ext\" data-ext=\"{}\" title=\"{}\">{}</a>",
                esc(url),
                self.tip("md.offline_link"),
                esc(text)
            );
        }
        if NOTE_LINK.is_match(url) {
            let path = url.split('#').next().unwrap_or_default();
            let decoded =
                text_rules::decode_uri_component(path).unwrap_or_else(|| path.to_string());
            let name = MD_SUFFIX.replace(&decoded, "");
            return format!(
                "<a class=\"wl\" data-wl=\"{}\">{}</a>",
                esc(&name),
                esc(text)
            );
        }
        format!("<span>{}</span>", esc(text))
    }

    /// Inline markup: code first (its content is held aside), then embeds and links, then emphasis and tags.
    fn inline(&mut self, line: &str) -> String {
        let mut held: Vec<String> = Vec::new();
        let s = CODE
            .replace_all(line, |c: &Captures| {
                hold(format!("<code>{}</code>", esc(group(c, 1))), &mut held)
            })
            .into_owned();
        let mut embeds = Vec::new();
        for c in EMBED.captures_iter(&s) {
            embeds.push(self.embed(group(&c, 1), Placement::Inline));
        }
        let mut next = embeds.into_iter();
        let s = EMBED
            .replace_all(&s, |_: &Captures| {
                hold(next.next().unwrap_or_default(), &mut held)
            })
            .into_owned();
        let s = WIKILINK
            .replace_all(&s, |c: &Captures| hold(self.wikilink(c), &mut held))
            .into_owned();
        let s = IMAGE
            .replace_all(&s, |c: &Captures| hold(self.image(c), &mut held))
            .into_owned();
        let s = LINK
            .replace_all(&s, |c: &Captures| hold(self.link(c), &mut held))
            .into_owned();
        let s = esc(&s);
        let s = BOLD
            .replace_all(&s, |c: &Captures| {
                format!(
                    "<b>{}</b>",
                    c.get(1).or_else(|| c.get(2)).map_or("", |m| m.as_str())
                )
            })
            .into_owned();
        let s = replace_unless_followed(&s, &ITALIC_STAR, |c| c == '*');
        let s = replace_unless_followed(&s, &ITALIC_UNDERSCORE, |c| {
            c.is_ascii_alphanumeric() || c == '_'
        });
        let s = STRIKE.replace_all(&s, "<s>$1</s>").into_owned();
        let s = MARK.replace_all(&s, "<mark>$1</mark>").into_owned();
        let s = TAG
            .replace_all(&s, |c: &Captures| {
                let tag = group(c, 2);
                if tag.bytes().all(|b| b.is_ascii_digit()) {
                    group(c, 0).to_string()
                } else {
                    format!(
                        "{}<span class=\"tag\" data-tag=\"{tag}\">#{tag}</span>",
                        group(c, 1)
                    )
                }
            })
            .into_owned();
        HELD.replace_all(&s, |c: &Captures| {
            group(c, 1)
                .parse::<usize>()
                .ok()
                .and_then(|i| held.get(i).cloned())
                .unwrap_or_default()
        })
        .into_owned()
    }

    fn heading(&mut self, c: &Captures) -> String {
        let level = group(c, 1).len();
        let text = group(c, 2);
        let id = NOT_WORD.replace_all(&text.to_lowercase(), "-").into_owned();
        format!(
            "<h{level} id=\"b-{}\">{}</h{level}>",
            esc(&id),
            self.inline(text)
        )
    }

    fn blocks(&mut self, lines: &[&str]) -> String {
        let mut h = String::new();
        let mut i = 0;
        while i < lines.len() {
            let l = lines[i];
            if text_rules::trim(l).is_empty() {
                i += 1;
            } else if let Some(c) = EMBED_LINE.captures(l) {
                h += &self.embed(group(&c, 1), Placement::Line);
                i += 1;
            } else if let Some(c) = FENCE.captures(l) {
                let fence = group(&c, 1);
                let start = i + 1;
                i = start;
                while i < lines.len()
                    && !lines[i].starts_with(fence)
                    && !FENCE_CLOSE.is_match(lines[i])
                {
                    i += 1;
                }
                let code = lines[start..i].join("\n");
                i += 1;
                let lang = group(&c, 2);
                let attr = if lang.is_empty() {
                    String::new()
                } else {
                    format!(" data-lang=\"{}\"", esc(lang))
                };
                h += &format!("<pre><code{attr}>{}</code></pre>", esc(&code));
            } else if let Some(c) = HEADING.captures(l) {
                h += &self.heading(&c);
                i += 1;
            } else if is_rule(l) {
                h += "<hr>";
                i += 1;
            } else if QUOTE.is_match(l) {
                let mut quoted = Vec::new();
                while i < lines.len() && QUOTE.is_match(lines[i]) {
                    quoted.push(QUOTE_MARK.replace(lines[i], "").into_owned());
                    i += 1;
                }
                let refs: Vec<&str> = quoted.iter().map(String::as_str).collect();
                if let Some(co) = CALLOUT.captures(refs[0]) {
                    let kind = group(&co, 1);
                    let title = if group(&co, 2).is_empty() {
                        kind
                    } else {
                        group(&co, 2)
                    };
                    h += &format!(
                        "<div class=\"callout c-{}\"><b>{}</b>{}</div>",
                        esc(&kind.to_lowercase()),
                        esc(title),
                        self.blocks(&refs[1..])
                    );
                } else {
                    h += &format!("<blockquote>{}</blockquote>", self.blocks(&refs));
                }
            } else if is_table(lines.get(i), lines.get(i + 1)) {
                let head = cells(l);
                i += 2;
                let mut rows = Vec::new();
                while i < lines.len()
                    && lines[i].contains('|')
                    && !text_rules::trim(lines[i]).is_empty()
                {
                    rows.push(cells(lines[i]));
                    i += 1;
                }
                let head_html: String = head
                    .iter()
                    .map(|c| format!("<th>{}</th>", self.inline(c)))
                    .collect();
                let rows_html: String = rows
                    .iter()
                    .map(|r| {
                        format!(
                            "<tr>{}</tr>",
                            r.iter()
                                .map(|c| format!("<td>{}</td>", self.inline(c)))
                                .collect::<String>()
                        )
                    })
                    .collect();
                h += &format!(
                    "<table><thead><tr>{head_html}</tr></thead><tbody>{rows_html}</tbody></table>"
                );
            } else if LIST_START.is_match(l) {
                let (html, next) = self.list(lines, i);
                h += &html;
                i = next;
            } else {
                let start = i;
                i += 1;
                while i < lines.len()
                    && !text_rules::trim(lines[i]).is_empty()
                    && !PARAGRAPH_END.is_match(lines[i])
                    && !is_table(lines.get(i), lines.get(i + 1))
                {
                    i += 1;
                }
                let parts: Vec<String> = lines[start..i]
                    .iter()
                    .map(|x| self.inline(text_rules::trim_end(x)))
                    .collect();
                h += &format!("<p>{}</p>", parts.join("<br>"));
            }
        }
        h
    }

    fn list(&mut self, lines: &[&str], mut i: usize) -> (String, usize) {
        let base = indent(lines[i]);
        let tag = if ORDERED.is_match(lines[i]) {
            "ol"
        } else {
            "ul"
        };
        let mut h = format!("<{tag}>");
        while i < lines.len() {
            let Some(m) = LIST_ITEM.captures(lines[i]) else {
                let continues = text_rules::trim(lines[i]).is_empty()
                    && lines
                        .get(i + 1)
                        .is_some_and(|n| LIST_NEXT.is_match(n) && indent(n) >= base);
                if continues {
                    i += 1;
                    continue;
                }
                break;
            };
            let depth = group(&m, 1).chars().count();
            if depth < base {
                break;
            }
            if depth > base {
                let (sub, next) = self.list(lines, i);
                if let Some(open) = h.strip_suffix("</li>") {
                    h = open.to_string();
                }
                h += &sub;
                h += "</li>";
                i = next;
                continue;
            }
            let text = group(&m, 3);
            let item = match TASK.captures(text) {
                Some(cb) => {
                    let (state, mark) = match group(&cb, 1).to_lowercase().as_str() {
                        " " => ("todo", ""),
                        "x" => ("done", "✓"),
                        "/" => ("doing", "◐"),
                        "?" => ("wait", "?"),
                        _ => ("drop", "–"),
                    };
                    format!(
                        "<span class=\"cb cb-{state}\">{mark}</span>{}",
                        self.inline(group(&cb, 2))
                    )
                }
                None => self.inline(text),
            };
            h += &format!("<li>{item}</li>");
            i += 1;
        }
        (format!("{h}</{tag}>"), i)
    }
}

/// A thematic break: three or more of one of `-`, `*`, `_`, with only whitespace between.
fn is_rule(line: &str) -> bool {
    let marks: Vec<char> = line
        .chars()
        .filter(|c| !text_rules::is_whitespace(*c))
        .collect();
    marks.len() >= 3 && matches!(marks[0], '-' | '*' | '_') && marks.iter().all(|c| *c == marks[0])
}

/// Renders a note's text as preview HTML; `source` is the note's own vault-relative path (an embed of it is a loop).
#[must_use]
pub fn render(text: &str, source: Option<&str>, ctx: &dyn Context) -> String {
    let mut r = Renderer {
        ctx,
        showing: source.map(str::to_string).into_iter().collect(),
        depth: 0,
    };
    let text = body(text).replace("\r\n", "\n");
    r.blocks(&text.split('\n').collect::<Vec<_>>())
}
