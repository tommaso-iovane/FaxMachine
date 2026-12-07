//! Evidenziazione della sintassi dei blocchi di codice (chat, bacheca, anteprime file).
//!
//! Un tokenizzatore piccolo e generico invece di una libreria completa (syntect & co.
//! aggiungerebbero megabyte al wasm): riconosce commenti, stringhe, numeri, parole chiave
//! e chiamate di funzione, con le regole di ogni linguaggio. Non è un parser: basta che
//! il risultato sia leggibile. Tutto il testo passa da `escape`, quindi l'output è sicuro
//! da inserire come HTML.
use crate::markdown::escape;

struct Lang {
    keywords: &'static [&'static str],
    /// Costanti (true, null…), con un colore a parte.
    literals: &'static [&'static str],
    line_comment: &'static [&'static str],
    block_comment: Option<(&'static str, &'static str)>,
    /// Delimitatori di stringa (le triple virgolette si gestiscono a parte).
    quotes: &'static [char],
    /// Parole chiave senza distinzione tra maiuscole e minuscole (SQL).
    case_insensitive: bool,
    /// `'a` è un lifetime, non l'inizio di una stringa (Rust).
    lifetimes: bool,
    /// Identificatori con `$` (shell, PHP, JS).
    dollar_ident: bool,
}

const C_LIKE_QUOTES: &[char] = &['"', '\''];

const RUST: Lang = Lang {
    keywords: &[
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
        "extern", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut",
        "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "type",
        "unsafe", "use", "where", "while",
    ],
    literals: &["true", "false", "None", "Some", "Ok", "Err"],
    line_comment: &["//"],
    block_comment: Some(("/*", "*/")),
    quotes: &['"', '\''],
    case_insensitive: false,
    lifetimes: true,
    dollar_ident: false,
};

const JS: Lang = Lang {
    keywords: &[
        "async",
        "await",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "default",
        "delete",
        "do",
        "else",
        "export",
        "extends",
        "finally",
        "for",
        "from",
        "function",
        "if",
        "import",
        "in",
        "instanceof",
        "interface",
        "let",
        "new",
        "of",
        "return",
        "static",
        "super",
        "switch",
        "this",
        "throw",
        "try",
        "type",
        "typeof",
        "var",
        "void",
        "while",
        "yield",
        "enum",
        "implements",
        "private",
        "public",
        "protected",
        "readonly",
        "as",
    ],
    literals: &["true", "false", "null", "undefined", "NaN", "Infinity"],
    line_comment: &["//"],
    block_comment: Some(("/*", "*/")),
    quotes: &['"', '\'', '`'],
    case_insensitive: false,
    lifetimes: false,
    dollar_ident: true,
};

const PYTHON: Lang = Lang {
    keywords: &[
        "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del",
        "elif", "else", "except", "finally", "for", "from", "global", "if", "import", "in", "is",
        "lambda", "match", "case", "nonlocal", "not", "or", "pass", "raise", "return", "try",
        "while", "with", "yield", "self",
    ],
    literals: &["True", "False", "None"],
    line_comment: &["#"],
    block_comment: None,
    quotes: C_LIKE_QUOTES,
    case_insensitive: false,
    lifetimes: false,
    dollar_ident: false,
};

const GO: Lang = Lang {
    keywords: &[
        "break",
        "case",
        "chan",
        "const",
        "continue",
        "default",
        "defer",
        "else",
        "fallthrough",
        "for",
        "func",
        "go",
        "goto",
        "if",
        "import",
        "interface",
        "map",
        "package",
        "range",
        "return",
        "select",
        "struct",
        "switch",
        "type",
        "var",
    ],
    literals: &["true", "false", "nil", "iota"],
    line_comment: &["//"],
    block_comment: Some(("/*", "*/")),
    quotes: &['"', '\'', '`'],
    case_insensitive: false,
    lifetimes: false,
    dollar_ident: false,
};

/// C, C++, Java, C#, Kotlin, Swift, Dart: parole chiave comuni a sufficienza.
const C_FAMILY: Lang = Lang {
    keywords: &[
        "abstract",
        "auto",
        "bool",
        "break",
        "case",
        "catch",
        "char",
        "class",
        "const",
        "continue",
        "default",
        "delete",
        "do",
        "double",
        "else",
        "enum",
        "extends",
        "extern",
        "final",
        "finally",
        "float",
        "for",
        "fun",
        "func",
        "goto",
        "if",
        "implements",
        "import",
        "include",
        "define",
        "inline",
        "int",
        "interface",
        "let",
        "long",
        "namespace",
        "new",
        "override",
        "package",
        "private",
        "protected",
        "public",
        "return",
        "short",
        "signed",
        "sizeof",
        "static",
        "struct",
        "super",
        "switch",
        "template",
        "this",
        "throw",
        "throws",
        "try",
        "typedef",
        "typename",
        "union",
        "unsigned",
        "using",
        "val",
        "var",
        "virtual",
        "void",
        "volatile",
        "while",
        "string",
        "async",
        "await",
        "object",
        "when",
        "is",
        "as",
        "in",
        "out",
        "guard",
        "self",
    ],
    literals: &["true", "false", "null", "nullptr", "NULL", "nil"],
    line_comment: &["//"],
    block_comment: Some(("/*", "*/")),
    quotes: C_LIKE_QUOTES,
    case_insensitive: false,
    lifetimes: false,
    dollar_ident: false,
};

const SHELL: Lang = Lang {
    keywords: &[
        "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac",
        "in", "function", "return", "local", "export", "readonly", "set", "unset", "source",
        "echo", "exit", "cd", "sudo",
    ],
    literals: &["true", "false"],
    line_comment: &["#"],
    block_comment: None,
    quotes: C_LIKE_QUOTES,
    case_insensitive: false,
    lifetimes: false,
    dollar_ident: true,
};

const SQL: Lang = Lang {
    keywords: &[
        "select",
        "from",
        "where",
        "and",
        "or",
        "not",
        "insert",
        "into",
        "values",
        "update",
        "set",
        "delete",
        "create",
        "table",
        "drop",
        "alter",
        "add",
        "index",
        "on",
        "join",
        "left",
        "right",
        "inner",
        "outer",
        "group",
        "by",
        "order",
        "having",
        "limit",
        "offset",
        "as",
        "distinct",
        "union",
        "all",
        "primary",
        "key",
        "foreign",
        "references",
        "default",
        "in",
        "is",
        "like",
        "between",
        "case",
        "when",
        "then",
        "else",
        "end",
        "begin",
        "commit",
        "rollback",
        "with",
        "returning",
        "exists",
    ],
    literals: &["null", "true", "false"],
    line_comment: &["--"],
    block_comment: Some(("/*", "*/")),
    quotes: C_LIKE_QUOTES,
    case_insensitive: true,
    lifetimes: false,
    dollar_ident: false,
};

/// JSON, YAML, TOML, INI: stringhe, numeri, costanti e commenti.
const DATA: Lang = Lang {
    keywords: &[],
    literals: &["true", "false", "null", "yes", "no", "on", "off"],
    line_comment: &["#"],
    block_comment: None,
    quotes: C_LIKE_QUOTES,
    case_insensitive: false,
    lifetimes: false,
    dollar_ident: false,
};

const CSS: Lang = Lang {
    keywords: &[
        "important",
        "media",
        "import",
        "supports",
        "keyframes",
        "from",
        "to",
    ],
    literals: &[],
    line_comment: &[],
    block_comment: Some(("/*", "*/")),
    quotes: C_LIKE_QUOTES,
    case_insensitive: false,
    lifetimes: false,
    dollar_ident: false,
};

const MARKUP: Lang = Lang {
    keywords: &[],
    literals: &[],
    line_comment: &[],
    block_comment: Some(("<!--", "-->")),
    quotes: &['"'],
    case_insensitive: false,
    lifetimes: false,
    dollar_ident: false,
};

const PHP_RUBY: Lang = Lang {
    keywords: &[
        "class",
        "def",
        "end",
        "function",
        "if",
        "else",
        "elsif",
        "elseif",
        "unless",
        "while",
        "for",
        "foreach",
        "do",
        "return",
        "module",
        "require",
        "include",
        "use",
        "namespace",
        "new",
        "public",
        "private",
        "protected",
        "static",
        "echo",
        "yield",
        "begin",
        "rescue",
        "ensure",
        "case",
        "when",
        "then",
        "self",
        "this",
        "and",
        "or",
        "not",
    ],
    literals: &["true", "false", "nil", "null", "TRUE", "FALSE", "NULL"],
    line_comment: &["#", "//"],
    block_comment: Some(("/*", "*/")),
    quotes: C_LIKE_QUOTES,
    case_insensitive: false,
    lifetimes: false,
    dollar_ident: true,
};

/// Linguaggio dall'etichetta del blocco (```rust) o dall'estensione di un file.
fn lang(tag: &str) -> Option<&'static Lang> {
    Some(match tag.trim().to_ascii_lowercase().as_str() {
        "rust" | "rs" => &RUST,
        "js" | "javascript" | "mjs" | "cjs" | "jsx" | "ts" | "typescript" | "tsx" => &JS,
        "py" | "python" | "python3" => &PYTHON,
        "go" | "golang" => &GO,
        "c" | "h" | "cpp" | "c++" | "cc" | "hpp" | "cxx" | "java" | "kt" | "kotlin" | "cs"
        | "csharp" | "c#" | "swift" | "dart" | "scala" => &C_FAMILY,
        "sh" | "bash" | "shell" | "zsh" | "console" | "dockerfile" | "makefile" | "make" => &SHELL,
        "sql" | "psql" | "postgres" | "mysql" | "sqlite" => &SQL,
        "json" | "jsonc" | "yaml" | "yml" | "toml" | "ini" | "conf" | "env" => &DATA,
        "css" | "scss" | "less" => &CSS,
        "html" | "htm" | "xml" | "svg" | "vue" | "svelte" => &MARKUP,
        "php" | "rb" | "ruby" => &PHP_RUBY,
        _ => return None,
    })
}

/// Il linguaggio dell'etichetta è supportato?
pub fn supported(tag: &str) -> bool {
    lang(tag).is_some()
}

fn span(out: &mut String, class: &str, text: &str) {
    out.push_str(r#"<span class="hl-"#);
    out.push_str(class);
    out.push_str(r#"">"#);
    out.push_str(&escape(text));
    out.push_str("</span>");
}

/// HTML evidenziato (già con escape) del codice `code`, o solo escape se il linguaggio
/// non è riconosciuto.
pub fn highlight(code: &str, tag: &str) -> String {
    let Some(l) = lang(tag) else {
        return escape(code);
    };
    let is_ident_start = |c: char| c.is_alphabetic() || c == '_' || (l.dollar_ident && c == '$');
    let is_ident = |c: char| c.is_alphanumeric() || c == '_' || (l.dollar_ident && c == '$');
    let mut out = String::with_capacity(code.len() * 2);
    let mut i = 0;
    let mut plain_start = 0;
    let flush = |out: &mut String, from: usize, to: usize| {
        if to > from {
            out.push_str(&escape(&code[from..to]));
        }
    };
    while i < code.len() {
        let rest = &code[i..];
        let c = rest.chars().next().unwrap_or(' ');
        let prev = code[..i].chars().next_back();

        // Commenti di blocco e di riga.
        if let Some((open, close)) = l.block_comment
            && rest.starts_with(open)
        {
            let end = rest[open.len()..]
                .find(close)
                .map_or(rest.len(), |p| open.len() + p + close.len());
            flush(&mut out, plain_start, i);
            span(&mut out, "com", &rest[..end]);
            i += end;
            plain_start = i;
            continue;
        }
        if l.line_comment.iter().any(|t| rest.starts_with(t))
            // `#` dentro una parola (es. C#, URL) non apre un commento.
            && !(c == '#' && prev.is_some_and(|p| !p.is_whitespace()))
        {
            let end = rest.find('\n').unwrap_or(rest.len());
            flush(&mut out, plain_start, i);
            span(&mut out, "com", &rest[..end]);
            i += end;
            plain_start = i;
            continue;
        }

        // Stringhe (con le triple virgolette di Python e le escape con `\`).
        if l.quotes.contains(&c) {
            let lifetime = l.lifetimes && c == '\'' && {
                let mut it = rest[1..].chars();
                matches!((it.next(), it.next()), (Some(a), Some(b)) if is_ident(a) && b != '\'')
            };
            if !lifetime {
                let triple: String = std::iter::repeat_n(c, 3).collect();
                let end = if rest.starts_with(&triple) {
                    rest[3..].find(&triple).map_or(rest.len(), |p| p + 6)
                } else {
                    let mut esc = false;
                    let mut end = rest.len();
                    for (j, ch) in rest.char_indices().skip(1) {
                        if esc {
                            esc = false;
                        } else if ch == '\\' {
                            esc = true;
                        } else if ch == c {
                            end = j + ch.len_utf8();
                            break;
                        } else if ch == '\n' && c != '`' {
                            end = j;
                            break;
                        }
                    }
                    end
                };
                flush(&mut out, plain_start, i);
                span(&mut out, "str", &rest[..end]);
                i += end;
                plain_start = i;
                continue;
            }
        }

        // Numeri (non attaccati a un identificatore).
        if c.is_ascii_digit() && !prev.is_some_and(is_ident) {
            let end = rest
                .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '.'))
                .unwrap_or(rest.len());
            flush(&mut out, plain_start, i);
            span(&mut out, "num", &rest[..end]);
            i += end;
            plain_start = i;
            continue;
        }

        // Identificatori: parole chiave, costanti, chiamate di funzione.
        if is_ident_start(c) && !prev.is_some_and(is_ident) {
            let end = rest.find(|ch: char| !is_ident(ch)).unwrap_or(rest.len());
            let word = &rest[..end];
            let eq = |k: &&str| {
                if l.case_insensitive {
                    k.eq_ignore_ascii_case(word)
                } else {
                    *k == word
                }
            };
            let class = if l.keywords.iter().any(eq) {
                Some("kw")
            } else if l.literals.iter().any(eq) {
                Some("lit")
            } else if rest[end..].starts_with('(') || (l.lifetimes && rest[end..].starts_with('!'))
            {
                Some("fn")
            } else if l.dollar_ident && word.starts_with('$') {
                Some("var")
            } else {
                None
            };
            if let Some(class) = class {
                flush(&mut out, plain_start, i);
                span(&mut out, class, word);
                i += end;
                plain_start = i;
            } else {
                i += end;
            }
            continue;
        }
        i += c.len_utf8();
    }
    flush(&mut out, plain_start, code.len());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust() {
        let h = highlight("fn main() { let s = \"<a>\"; // ok\n}", "rust");
        assert!(h.contains(r#"<span class="hl-kw">fn</span>"#));
        assert!(h.contains(r#"<span class="hl-fn">main</span>"#));
        assert!(h.contains(r#"<span class="hl-str">&quot;&lt;a&gt;&quot;</span>"#));
        assert!(h.contains(r#"<span class="hl-com">// ok</span>"#));
    }

    #[test]
    fn lifetime_non_e_stringa() {
        let h = highlight("fn f<'a>(x: &'a str) -> char { 'z' }", "rs");
        assert!(!h.contains(r#"hl-str">&#39;a"#));
        assert!(h.contains(r#"<span class="hl-str">&#39;z&#39;</span>"#));
    }

    #[test]
    fn sql_senza_maiuscole() {
        let h = highlight("SELECT * FROM t WHERE id = 1", "sql");
        assert!(h.contains(r#"<span class="hl-kw">SELECT</span>"#));
        assert!(h.contains(r#"<span class="hl-num">1</span>"#));
    }

    #[test]
    fn python_triple() {
        let h = highlight(
            "def f():\n    \"\"\"doc\n riga\"\"\"\n    return None",
            "py",
        );
        assert!(h.contains("hl-str\">&quot;&quot;&quot;doc\n riga&quot;&quot;&quot;</span>"));
        assert!(h.contains(r#"<span class="hl-lit">None</span>"#));
    }

    #[test]
    fn sconosciuto_solo_escape() {
        assert_eq!(highlight("<b>", "brainfuck"), "&lt;b&gt;");
    }

    #[test]
    fn identificatori_con_numeri() {
        let h = highlight("let x1 = 2;", "rust");
        assert!(!h.contains(r#"hl-num">1"#));
    }

    #[test]
    fn stringa_non_chiusa_non_esce_dal_codice() {
        let h = highlight("let s = \"aperta\nfn x", "rust");
        assert!(h.contains(r#"<span class="hl-kw">fn</span>"#));
    }
}
