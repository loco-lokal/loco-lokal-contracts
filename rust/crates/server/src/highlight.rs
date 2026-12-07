//! `HighlightCode.call(code, lexer, theme: 'base16.dark')`: Rouge 4.7's `JSON` and `Shell`
//! lexers and its `HTMLInline` formatter with the `base16.dark` theme, then
//! `gsub('background-color: #181818', '')` as `lib/highlight_code.rb` does.
//!
//! The lexers follow Rouge's `RegexLexer`: each rule is tried in order at the scanner's
//! position (a `StringScanner`, so the text before it is invisible to `\b`), states are
//! pushed and popped, a position where no rule matches yields one `Error` character, and
//! adjacent tokens of the same type are merged.

use std::{collections::HashMap, sync::LazyLock};

use fancy_regex::Regex;

/// The token types these lexers yield.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tok {
    Text,
    Whitespace,
    Error,
    Comment,
    Keyword,
    KeywordConstant,
    NameBuiltin,
    NameVariable,
    NameTag,
    NameLabel,
    NameConstant,
    Operator,
    Punctuation,
    Number,
    NumberFloat,
    NumberInteger,
    StrSingle,
    StrDouble,
    StrEscape,
    StrHeredoc,
    StrInterpol,
    StrBacktick,
}

impl Tok {
    /// `Rouge::Themes::Base16.dark!` rendered rules, joined by `;`. `None` for `Text`,
    /// which `HTMLInline` writes without a span.
    fn style(self) -> Option<&'static str> {
        const TEXT: &str = "color: #d8d8d8;background-color: #181818";
        Some(match self {
            Self::Text => return None,
            Self::Whitespace | Self::NameBuiltin | Self::NameVariable | Self::NameLabel => TEXT,
            Self::Error => "color: #181818;background-color: #ab4642",
            Self::Comment => "color: #585858",
            Self::Keyword => "color: #ba8baf",
            Self::KeywordConstant => "color: #dc9656",
            Self::NameTag | Self::NameConstant => "color: #f7ca88",
            Self::Operator | Self::Punctuation => "color: #d8d8d8",
            Self::Number
            | Self::NumberFloat
            | Self::NumberInteger
            | Self::StrSingle
            | Self::StrDouble
            | Self::StrHeredoc
            | Self::StrBacktick => "color: #a1b56c",
            Self::StrEscape | Self::StrInterpol => "color: #a16946",
        })
    }
}

/// What a rule does with its match.
#[derive(Clone, Copy)]
enum Action {
    Token(Tok),
    /// The token, then push the state.
    Push(Tok, &'static str),
    /// The token, then push the current state again (`:push`).
    PushSelf(Tok),
    /// The token, then pop one state.
    Pop(Tok),
    /// One token per capture group.
    Groups(&'static [Tok]),
    /// Shell's heredoc start: groups, remember the delimiter, push `heredoc`.
    Heredoc,
    /// Shell's `heredoc_nl` delimiter line.
    HeredocLine,
    /// `rule(//) { pop! }`.
    PopOnly,
}

enum Rule {
    Match(Regex, Action),
    Mixin(&'static str),
}

struct Lexer {
    states: HashMap<&'static str, Vec<Rule>>,
}

/// Ruby's (ASCII) `\s`, `\w` and `\d`, for patterns written as in Rouge.
fn ruby(pattern: &str) -> String {
    let mut out = String::new();
    let mut chars = pattern.chars().peekable();
    let mut in_class = false;
    while let Some(c) = chars.next() {
        if c == '\\' {
            let Some(next) = chars.next() else {
                out.push('\\');
                break;
            };
            let class = match next {
                's' => Some(" \\t\\n\\x0B\\x0C\\r"),
                'w' => Some("A-Za-z0-9_"),
                'd' => Some("0-9"),
                _ => None,
            };
            match class {
                Some(class) if in_class => out.push_str(class),
                Some(class) => {
                    out.push('[');
                    out.push_str(class);
                    out.push(']');
                }
                None if next == 'b' && !in_class => out.push_str(
                    "(?:(?<![A-Za-z0-9_])(?=[A-Za-z0-9_])|(?<=[A-Za-z0-9_])(?![A-Za-z0-9_]))",
                ),
                None => {
                    out.push('\\');
                    out.push(next);
                }
            }
            continue;
        }
        if c == '[' && !in_class {
            in_class = true;
            out.push(c);
            // A leading `]` or `^]` is literal.
            if chars.peek() == Some(&'^') {
                out.push(chars.next().unwrap_or('^'));
            }
            continue;
        }
        if c == ']' && in_class {
            in_class = false;
        }
        out.push(c);
    }
    // `$` is the end of a line in Ruby.
    format!("\\A(?m:{out})")
}

fn rule(pattern: &str, action: Action) -> Rule {
    Rule::Match(
        Regex::new(&ruby(pattern)).unwrap_or_else(|e| panic!("{pattern}: {e}")),
        action,
    )
}

impl Lexer {
    fn rules(&self, state: &str) -> &[Rule] {
        self.states.get(state).map_or(&[], Vec::as_slice)
    }

    /// `RegexLexer#step`: the first rule (mixins inline) that matches at the start of
    /// `rest`, the text from the scanner's position.
    fn step<'t>(
        &self,
        state: &'static str,
        rest: &'t str,
    ) -> Option<(Action, fancy_regex::Captures<'t, str>)> {
        for rule in self.rules(state) {
            match rule {
                Rule::Mixin(name) => {
                    if let Some(found) = self.step(name, rest) {
                        return Some(found);
                    }
                }
                Rule::Match(re, action) => {
                    if let Ok(Some(captures)) = re.captures(rest) {
                        return Some((*action, captures));
                    }
                }
            }
        }
        None
    }

    /// `Lexer#lex`: the tokens, adjacent ones of the same type merged.
    fn lex(&self, text: &str) -> Vec<(Tok, String)> {
        const MAX_NULL_SCANS: u32 = 5;
        let mut out: Vec<(Tok, String)> = Vec::new();
        let mut push = |tok: Tok, value: &str| {
            if value.is_empty() {
                return;
            }
            match out.last_mut() {
                Some((last, text)) if *last == tok => text.push_str(value),
                _ => out.push((tok, value.to_owned())),
            }
        };
        let mut stack: Vec<&'static str> = vec!["root"];
        let mut heredoc = String::new();
        let mut pos = 0;
        let mut null_steps = 0;
        while pos < text.len() {
            let state = *stack.last().unwrap_or(&"root");
            let step = if null_steps > MAX_NULL_SCANS {
                None
            } else {
                self.step(state, &text[pos..])
            };
            let Some((action, captures)) = step else {
                let c = text[pos..].chars().next().unwrap_or_default();
                push(Tok::Error, &text[pos..pos + c.len_utf8()]);
                pos += c.len_utf8();
                null_steps = 0;
                continue;
            };
            let whole = captures.get(0).map_or("", |m| m.as_str());
            let group = |i: usize| captures.get(i).map_or("", |m| m.as_str());
            match action {
                Action::Token(tok) => push(tok, whole),
                Action::Push(tok, next) => {
                    push(tok, whole);
                    stack.push(next);
                }
                Action::PushSelf(tok) => {
                    push(tok, whole);
                    stack.push(state);
                }
                Action::Pop(tok) => {
                    push(tok, whole);
                    if stack.len() > 1 {
                        stack.pop();
                    }
                }
                Action::Groups(toks) => {
                    for (i, tok) in toks.iter().enumerate() {
                        push(*tok, group(i + 1));
                    }
                }
                Action::Heredoc => {
                    for (i, tok) in [
                        Tok::Operator,
                        Tok::Text,
                        Tok::StrHeredoc,
                        Tok::StrHeredoc,
                        Tok::NameConstant,
                        Tok::StrHeredoc,
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        push(tok, group(i + 1));
                    }
                    group(5).clone_into(&mut heredoc);
                    stack.push("heredoc");
                }
                Action::HeredocLine => {
                    if group(1) == heredoc {
                        push(Tok::NameConstant, whole);
                        for _ in 0..2 {
                            if stack.len() > 1 {
                                stack.pop();
                            }
                        }
                    } else {
                        push(Tok::StrHeredoc, whole);
                    }
                }
                Action::PopOnly => {
                    if stack.len() > 1 {
                        stack.pop();
                    }
                }
            }
            if whole.is_empty() {
                null_steps += 1;
            } else {
                null_steps = 0;
            }
            pos += whole.len();
        }
        out
    }
}

static JSON: LazyLock<Lexer> = LazyLock::new(|| {
    use Action::{Groups, Pop, Push, Token};
    use Rule::Mixin;
    let mut states = HashMap::new();
    states.insert("whitespace", vec![rule(r"\s+", Token(Tok::Whitespace))]);
    states.insert(
        "root",
        vec![
            Mixin("whitespace"),
            rule(r"\{", Push(Tok::Punctuation, "object")),
            rule(r"\[", Push(Tok::Punctuation, "array")),
            Mixin("name"),
            Mixin("value"),
            rule(r"[\]}]", Token(Tok::Punctuation)),
        ],
    );
    states.insert(
        "object",
        vec![
            Mixin("whitespace"),
            Mixin("name"),
            Mixin("value"),
            rule(r"\}", Pop(Tok::Punctuation)),
            rule(",", Token(Tok::Punctuation)),
        ],
    );
    states.insert(
        "name",
        vec![rule(
            r#"("(?:\\.|[^"\\\n])*?")(\s*)(:)"#,
            Groups(&[Tok::NameLabel, Tok::Whitespace, Tok::Punctuation]),
        )],
    );
    states.insert(
        "value",
        vec![
            Mixin("whitespace"),
            Mixin("constants"),
            rule("\"", Push(Tok::StrDouble, "string")),
            rule(r"\[", Push(Tok::Punctuation, "array")),
            rule(r"\{", Push(Tok::Punctuation, "object")),
        ],
    );
    states.insert(
        "string",
        vec![
            rule(r#"[^\\"]+"#, Token(Tok::StrDouble)),
            rule(r"\\.", Token(Tok::StrEscape)),
            rule("\"", Pop(Tok::StrDouble)),
        ],
    );
    states.insert(
        "array",
        vec![
            Mixin("value"),
            rule(r"\]", Pop(Tok::Punctuation)),
            rule(",", Token(Tok::Punctuation)),
        ],
    );
    states.insert(
        "constants",
        vec![
            rule("(?:true|false|null)", Token(Tok::KeywordConstant)),
            rule(
                r"(?i:-?(?:0|[1-9]\d*)\.\d+(?:e[+-]?\d+)?)",
                Token(Tok::NumberFloat),
            ),
            rule(
                r"(?i:-?(?:0|[1-9]\d*)(?:e[+-]?\d+)?)",
                Token(Tok::NumberInteger),
            ),
        ],
    );
    Lexer { states }
});

/// `Rouge::Lexers::Shell::KEYWORDS`.
const KEYWORDS: &str =
    "if|fi|else|while|do|done|for|then|return|function|select|continue|until|esac|elif|in";

/// `Rouge::Lexers::Shell::BUILTINS`.
const BUILTINS: &str = "alias|bg|bind|break|builtin|caller|cd|command|compgen|complete|declare|\
dirs|disown|enable|eval|exec|exit|export|false|fc|fg|getopts|hash|help|history|jobs|let|local|\
logout|mapfile|popd|pushd|pwd|read|readonly|set|shift|shopt|source|suspend|test|time|times|trap|\
true|type|typeset|ulimit|umask|unalias|unset|wait|cat|tac|nl|od|base32|base64|fmt|pr|fold|head|\
tail|split|csplit|wc|sum|cksum|b2sum|md5sum|sha1sum|sha224sum|sha256sum|sha384sum|sha512sum|\
sort|shuf|uniq|comm|ptx|tsort|cut|paste|join|tr|expand|unexpand|ls|dir|vdir|dircolors|cp|dd|\
install|mv|rm|shred|link|ln|mkdir|mkfifo|mknod|readlink|rmdir|unlink|chown|chgrp|chmod|touch|df|\
du|stat|sync|truncate|echo|printf|yes|expr|tee|basename|dirname|pathchk|mktemp|realpath|pwd|\
stty|printenv|tty|id|logname|whoami|groups|users|who|date|arch|nproc|uname|hostname|hostid|\
uptime|chcon|runcon|chroot|env|nice|nohup|stdbuf|timeout|kill|sleep|factor|numfmt|seq|tar|grep|\
sudo|awk|sed|gzip|gunzip";

static SHELL: LazyLock<Lexer> = LazyLock::new(|| {
    use Action::{Groups, Heredoc, HeredocLine, Pop, PopOnly, Push, PushSelf, Token};
    use Rule::Mixin;
    let mut states = HashMap::new();
    states.insert(
        "basic",
        vec![
            rule("#.*$", Token(Tok::Comment)),
            rule(&format!(r"\b({KEYWORDS})\s*\b"), Token(Tok::Keyword)),
            rule(r"\bcase\b", Push(Tok::Keyword, "case")),
            rule(
                &format!(r"\b({BUILTINS})\s*\b(?!(\.|-))"),
                Token(Tok::NameBuiltin),
            ),
            rule(r"[.](?=\s)", Token(Tok::NameBuiltin)),
            rule(r"(\b\w+)(=)", Groups(&[Tok::NameVariable, Tok::Operator])),
            rule(r"[\[\]{}()!=>]", Token(Tok::Operator)),
            rule(r"&&|\|\|", Token(Tok::Operator)),
            rule("<<<", Token(Tok::Operator)),
            rule(r#"(<<-?)(\s*)(['"]?)(\\?)(\w+)(\3)"#, Heredoc),
        ],
    );
    states.insert(
        "heredoc",
        vec![
            rule(r"\n", Push(Tok::StrHeredoc, "heredoc_nl")),
            rule(r"[^$\n\\]+", Token(Tok::StrHeredoc)),
            Mixin("interp"),
            rule("[$]", Token(Tok::StrHeredoc)),
        ],
    );
    states.insert(
        "heredoc_nl",
        vec![rule(r"\s*(\w+)\s*\n", HeredocLine), rule("", PopOnly)],
    );
    states.insert(
        "double_quotes",
        vec![
            rule(r#"(?:\$#?)?""#, Pop(Tok::StrDouble)),
            Mixin("interp"),
            rule(r#"[^"`\\$]+"#, Token(Tok::StrDouble)),
        ],
    );
    states.insert(
        "ansi_string",
        vec![
            rule(r"\\.", Token(Tok::StrEscape)),
            rule(r"[^\\']+", Token(Tok::StrSingle)),
            Mixin("single_quotes"),
        ],
    );
    states.insert(
        "single_quotes",
        vec![
            rule("'", Pop(Tok::StrSingle)),
            rule("[^']+", Token(Tok::StrSingle)),
        ],
    );
    states.insert(
        "data",
        vec![
            rule(r"\s+", Token(Tok::Text)),
            rule(r"\\.", Token(Tok::StrEscape)),
            rule(r#"\$?""#, Push(Tok::StrDouble, "double_quotes")),
            rule(r"\$'", Push(Tok::StrSingle, "ansi_string")),
            rule("'", Push(Tok::StrSingle, "single_quotes")),
            rule(r"\*", Token(Tok::Keyword)),
            rule(";", Token(Tok::Punctuation)),
            rule(r"--?[\w-]+", Token(Tok::NameTag)),
            rule(r#"[^=\*\s{}()$"'`;\\<]+"#, Token(Tok::Text)),
            rule(r"\d+(?= |\n?\z)", Token(Tok::Number)),
            rule("<", Token(Tok::Text)),
            Mixin("interp"),
        ],
    );
    states.insert(
        "curly",
        vec![
            rule(r"\}", Pop(Tok::Keyword)),
            rule(":-", Token(Tok::Keyword)),
            rule("[a-zA-Z0-9_]+", Token(Tok::NameVariable)),
            rule(r#"[^}:"`'$]+"#, Token(Tok::Punctuation)),
            Mixin("root"),
        ],
    );
    states.insert(
        "paren_interp",
        vec![
            rule(r"\)", Pop(Tok::StrInterpol)),
            rule(r"\(", Push(Tok::Operator, "paren_inner")),
            Mixin("root"),
        ],
    );
    states.insert(
        "paren_inner",
        vec![
            rule(r"\(", PushSelf(Tok::Operator)),
            rule(r"\)", Pop(Tok::Operator)),
            Mixin("root"),
        ],
    );
    states.insert(
        "math",
        vec![
            rule(r"\)\)", Pop(Tok::Keyword)),
            rule(r"[-+*/%^|&!]|\*\*|\|\|", Token(Tok::Operator)),
            rule(r"\d+(#\w+)?", Token(Tok::Number)),
            Mixin("root"),
        ],
    );
    states.insert(
        "case",
        vec![
            rule(r"\besac\b", Pop(Tok::Keyword)),
            rule(r"\|", Token(Tok::Punctuation)),
            rule(r"\)", Push(Tok::Punctuation, "case_stanza")),
            Mixin("root"),
        ],
    );
    states.insert(
        "case_stanza",
        vec![rule(";;", Pop(Tok::Punctuation)), Mixin("root")],
    );
    states.insert(
        "backticks",
        vec![rule("`", Pop(Tok::StrBacktick)), Mixin("root")],
    );
    states.insert(
        "interp",
        vec![
            rule(r"\\$", Token(Tok::StrEscape)),
            rule(r"\\.", Token(Tok::StrEscape)),
            rule(r"\$\(\(", Push(Tok::Keyword, "math")),
            rule(r"\$\(", Push(Tok::StrInterpol, "paren_interp")),
            rule(r"\$\{#?", Push(Tok::Keyword, "curly")),
            rule("`", Push(Tok::StrBacktick, "backticks")),
            rule(r"\$#?(\w+|.)", Token(Tok::NameVariable)),
            rule(r"\$[*@]", Token(Tok::NameVariable)),
        ],
    );
    states.insert("root", vec![Mixin("basic"), Mixin("data")]);
    Lexer { states }
});

/// Rouge's `escape_special_html_chars`.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
    out
}

fn format(tokens: Vec<(Tok, String)>) -> String {
    let mut out = String::new();
    for (tok, value) in tokens {
        let value = escape(&value);
        match tok.style() {
            None => out.push_str(&value),
            Some(style) => {
                out.push_str("<span style=\"");
                out.push_str(style);
                out.push_str("\">");
                out.push_str(&value);
                out.push_str("</span>");
            }
        }
    }
    out.replace("background-color: #181818", "")
}

/// `HighlightCode.call(code, 'JSON', theme: 'base16.dark')`.
#[must_use]
pub fn json(code: &str) -> String {
    format(JSON.lex(code))
}

/// `HighlightCode.call(code, 'Shell', theme: 'base16.dark')`.
#[must_use]
pub fn shell(code: &str) -> String {
    format(SHELL.lex(code))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Outputs of Rouge 4.7 in the Rails image.
    #[test]
    fn highlights_json_like_rouge() {
        let code = "{\n  \"a\": [\n    1,\n    2.5,\n    null,\n    true,\n    \"x\\\\n\\\"y<\"\n  ],\n  \"b\": {}\n}";
        assert_eq!(
            json(code),
            "<span style=\"color: #d8d8d8\">{</span><span style=\"color: #d8d8d8;\">\n  </span><span style=\"color: #d8d8d8;\">\"a\"</span><span style=\"color: #d8d8d8\">:</span><span style=\"color: #d8d8d8;\"> </span><span style=\"color: #d8d8d8\">[</span><span style=\"color: #d8d8d8;\">\n    </span><span style=\"color: #a1b56c\">1</span><span style=\"color: #d8d8d8\">,</span><span style=\"color: #d8d8d8;\">\n    </span><span style=\"color: #a1b56c\">2.5</span><span style=\"color: #d8d8d8\">,</span><span style=\"color: #d8d8d8;\">\n    </span><span style=\"color: #dc9656\">null</span><span style=\"color: #d8d8d8\">,</span><span style=\"color: #d8d8d8;\">\n    </span><span style=\"color: #dc9656\">true</span><span style=\"color: #d8d8d8\">,</span><span style=\"color: #d8d8d8;\">\n    </span><span style=\"color: #a1b56c\">\"x</span><span style=\"color: #a16946\">\\\\</span><span style=\"color: #a1b56c\">n</span><span style=\"color: #a16946\">\\\"</span><span style=\"color: #a1b56c\">y&lt;\"</span><span style=\"color: #d8d8d8;\">\n  </span><span style=\"color: #d8d8d8\">],</span><span style=\"color: #d8d8d8;\">\n  </span><span style=\"color: #d8d8d8;\">\"b\"</span><span style=\"color: #d8d8d8\">:</span><span style=\"color: #d8d8d8;\"> </span><span style=\"color: #d8d8d8\">{}</span><span style=\"color: #d8d8d8;\">\n</span><span style=\"color: #d8d8d8\">}</span>"
        );
    }

    #[test]
    fn highlights_curl_like_rouge() {
        let code = "curl --location 'http://localhost:3000/api/submissions' \\\n       --header 'X-Auth-Token: API_TOKEN' \\\n       --data-raw '{\n \"a\": 1\n }'";
        assert_eq!(
            shell(code),
            "curl <span style=\"color: #f7ca88\">--location</span> <span style=\"color: #a1b56c\">'http://localhost:3000/api/submissions'</span> <span style=\"color: #a16946\">\\</span>\n       <span style=\"color: #f7ca88\">--header</span> <span style=\"color: #a1b56c\">'X-Auth-Token: API_TOKEN'</span> <span style=\"color: #a16946\">\\</span>\n       <span style=\"color: #f7ca88\">--data-raw</span> <span style=\"color: #a1b56c\">'{\n \"a\": 1\n }'</span>"
        );
    }
}
