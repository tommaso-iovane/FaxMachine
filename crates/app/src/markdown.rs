//! Rendering sicuro del markdown dei messaggi e riconoscimento delle menzioni.
//!
//! Il markdown arriva da altri utenti: l'HTML grezzo viene mostrato come testo,
//! i link accettano solo `http`, `https` e `mailto`, le immagini diventano link
//! (niente caricamenti esterni automatici). L'output si può quindi inserire con
//! `dangerous_inner_html`.
use pulldown_cmark::{CodeBlockKind, CowStr, Event, Options, Parser, Tag, TagEnd, html};

/// Una menzione da evidenziare: localpart dell'utente e se è l'utente corrente.
pub struct Highlight {
    pub localpart: String,
    pub is_me: bool,
}

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn safe_url(url: &str) -> Option<&str> {
    let l = url.trim().to_ascii_lowercase();
    (l.starts_with("http://") || l.starts_with("https://") || l.starts_with("mailto:"))
        .then_some(url.trim())
}

fn open_link(url: &str) -> String {
    match safe_url(url) {
        Some(u) => format!(
            r#"<a href="{}" target="_blank" rel="noopener noreferrer">"#,
            escape(u)
        ),
        None => r#"<a class="bad-link">"#.to_string(),
    }
}

/// Carattere ammesso in un localpart Matrix (usato per i confini delle menzioni).
fn is_localpart_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '=' | '/' | '+')
}

/// Trova le occorrenze `@localpart` in `text`. Restituisce `(inizio, fine, indice)`
/// con l'indice in `localparts`; a parità di posizione vince il localpart più lungo.
pub fn find_mentions(text: &str, localparts: &[&str]) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(off) = text[i..].find('@') {
        let at = i + off;
        let boundary_before = text[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !(is_localpart_char(c) || c == '.'));
        let rest = &text[at + 1..];
        let best = boundary_before
            .then(|| {
                localparts
                    .iter()
                    .enumerate()
                    .filter(|(_, lp)| {
                        !lp.is_empty()
                            && rest.len() >= lp.len()
                            && rest.is_char_boundary(lp.len())
                            && rest[..lp.len()].eq_ignore_ascii_case(lp)
                            && rest[lp.len()..].chars().next().is_none_or(|c| {
                                // un punto finale chiude la menzione, `@mario.rossi` no
                                let dot_continues = c == '.'
                                    && rest[lp.len() + 1..]
                                        .chars()
                                        .next()
                                        .is_some_and(is_localpart_char);
                                !is_localpart_char(c) && !dot_continues
                            })
                    })
                    .max_by_key(|(_, lp)| lp.len())
            })
            .flatten();
        match best {
            Some((idx, lp)) => {
                let end = at + 1 + lp.len();
                out.push((at, end, idx));
                i = end;
            }
            None => i = at + 1,
        }
    }
    out
}

/// Spezza un testo in eventi: menzioni evidenziate e URL nudi resi cliccabili.
fn decorate<'a>(text: &str, hl: &[Highlight], in_link: bool, out: &mut Vec<Event<'a>>) {
    let lps: Vec<&str> = hl.iter().map(|h| h.localpart.as_str()).collect();
    let mentions = find_mentions(text, &lps);
    let mut pos = 0;
    let push_plain = |s: &str, out: &mut Vec<Event<'a>>| {
        if in_link {
            out.push(Event::Text(CowStr::from(s.to_string())));
        } else {
            linkify(s, out);
        }
    };
    for (start, end, idx) in mentions {
        push_plain(&text[pos..start], out);
        let class = if hl[idx].is_me {
            "mention me"
        } else {
            "mention"
        };
        out.push(Event::InlineHtml(CowStr::from(format!(
            r#"<span class="{class}">{}</span>"#,
            escape(&text[start..end])
        ))));
        pos = end;
    }
    push_plain(&text[pos..], out);
}

fn linkify<'a>(text: &str, out: &mut Vec<Event<'a>>) {
    let mut rest = text;
    loop {
        let found = ["https://", "http://"]
            .iter()
            .filter_map(|p| rest.find(p))
            .min();
        let Some(start) = found else { break };
        let tail = &rest[start..];
        let mut end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"'))
            .unwrap_or(tail.len());
        // la punteggiatura finale di solito non fa parte dell'URL
        while end > 0 && tail[..end].ends_with(['.', ',', ';', ':', '!', '?', ')', '\'']) {
            end -= 1;
        }
        let url = &tail[..end];
        if !url.contains("://") || url.ends_with("://") {
            // solo il prefisso, senza host: lascialo come testo
            let skip = start + tail.find("://").map_or(1, |p| p + 3);
            out.push(Event::Text(CowStr::from(rest[..skip].to_string())));
            rest = &rest[skip..];
            continue;
        }
        if start > 0 {
            out.push(Event::Text(CowStr::from(rest[..start].to_string())));
        }
        out.push(Event::InlineHtml(CowStr::from(format!(
            "{}{}</a>",
            open_link(url),
            escape(url)
        ))));
        rest = &tail[end..];
    }
    if !rest.is_empty() {
        out.push(Event::Text(CowStr::from(rest.to_string())));
    }
}

/// Converte il markdown di un messaggio in HTML sicuro.
pub fn render(md: &str, hl: &[Highlight]) -> String {
    let opts = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let mut events: Vec<Event> = Vec::new();
    let mut in_code = false;
    // Blocco di codice in corso: linguaggio e testo, evidenziati alla chiusura.
    let mut code_lang = String::new();
    let mut code_buf = String::new();
    let mut link_depth = 0usize;
    for ev in Parser::new_ext(md, opts) {
        match ev {
            // HTML grezzo: mostrato come testo.
            Event::Html(s) | Event::InlineHtml(s) => events.push(Event::Text(s)),
            Event::Start(Tag::HtmlBlock) | Event::End(TagEnd::HtmlBlock) => {}
            // In chat un a capo è un a capo.
            Event::SoftBreak if !in_code => events.push(Event::HardBreak),
            Event::Start(Tag::CodeBlock(kind)) => {
                in_code = true;
                let lang = match &kind {
                    CodeBlockKind::Fenced(l) => l.split_whitespace().next().unwrap_or(""),
                    CodeBlockKind::Indented => "",
                };
                let label = if lang.is_empty() {
                    String::new()
                } else {
                    format!(r#"<span class="code-lang">{}</span>"#, escape(lang))
                };
                events.push(Event::Html(CowStr::from(format!(
                    r#"<div class="code-block">{label}<pre><code>"#
                ))));
                code_lang = lang.to_string();
                code_buf.clear();
            }
            Event::End(TagEnd::CodeBlock) => {
                in_code = false;
                let body = crate::highlight::highlight(&code_buf, &code_lang);
                events.push(Event::Html(CowStr::from(format!(
                    "{body}</code></pre></div>"
                ))));
            }
            Event::Start(Tag::Link { dest_url, .. })
            | Event::Start(Tag::Image { dest_url, .. }) => {
                link_depth += 1;
                events.push(Event::InlineHtml(CowStr::from(open_link(&dest_url))));
            }
            Event::End(TagEnd::Link) | Event::End(TagEnd::Image) => {
                link_depth = link_depth.saturating_sub(1);
                events.push(Event::InlineHtml(CowStr::from("</a>")));
            }
            Event::Text(t) if in_code => code_buf.push_str(&t),
            Event::Text(t) => decorate(&t, hl, link_depth > 0, &mut events),
            other => events.push(other),
        }
    }
    let mut out = String::new();
    html::push_html(&mut out, events.into_iter());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_raw_html() {
        let h = render("<script>alert(1)</script> <b>x</b>", &[]);
        assert!(!h.contains("<script>"));
        assert!(!h.contains("<b>"));
    }

    #[test]
    fn blocks_js_links() {
        let h = render("[x](javascript:alert(1)) ![i](javascript:x)", &[]);
        assert!(!h.contains("javascript:"));
    }

    #[test]
    fn renders_code_block() {
        let h = render("```rust\nlet a = 1 < 2;\n```", &[]);
        assert!(h.contains("code-lang"));
        assert!(h.contains(r#"<span class="hl-kw">let</span> a = <span class="hl-num">1</span> &lt; <span class="hl-num">2</span>;"#));
        // senza linguaggio: solo escape
        let h = render("```\n<b>x</b>\n```", &[]);
        assert!(h.contains("&lt;b&gt;x&lt;/b&gt;"));
        assert!(!h.contains("hl-"));
    }

    #[test]
    fn highlights_mentions() {
        let hl = [Highlight {
            localpart: "mario".into(),
            is_me: true,
        }];
        let h = render("ciao @mario, e @mariolino", &hl);
        assert!(h.contains(r#"<span class="mention me">@mario</span>,"#));
        assert!(h.contains("@mariolino"));
        assert!(!h.contains(r#">@mariolino<"#));
        // nel codice niente evidenziazione
        assert!(!render("`@mario`", &hl).contains("mention"));
    }

    #[test]
    fn longest_localpart_wins() {
        let m = find_mentions("@mario.rossi ciao @mario.", &["mario", "mario.rossi"]);
        assert_eq!(m, vec![(0, 12, 1), (18, 24, 0)]);
        assert!(find_mentions("mail@mario", &["mario"]).is_empty());
    }

    #[test]
    fn linkifies_urls() {
        let h = render("vedi https://example.org/a.", &[]);
        assert!(h.contains(r#"<a href="https://example.org/a" target="_blank""#));
    }
}
