//! The repository's own commit conventions, learned from its recent history: the header form
//! (Conventional Commits, `area: summary` or plain), scopes, tense, capitals, how issues are
//! referenced, and whether commits have bodies. The prompt describes them to the model and
//! [`CommitMessage::render`](crate::message::CommitMessage::render) applies them.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::LazyLock;

use regex::Regex;

use crate::cli::Style;
use crate::message::CommitType;

/// How many recent commits the conventions are learned from.
pub const HISTORY: usize = 20;
/// With fewer commits than this there is nothing to learn from.
const MIN_COMMITS: usize = 3;
/// Newer commits count more, so a repository that changed its style recently is matched as
/// it is now. Each commit weighs this much of the one after it.
const DECAY: f64 = 0.85;
/// Most scopes listed in the prompt.
const MAX_SCOPES: usize = 12;

/// A commit from the history.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PastCommit {
    pub subject: String,
    pub body: String,
    /// Committed by GitHub itself (a squash merge, for example), which appends the pull
    /// request number to the subject.
    pub by_github: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Header {
    /// `type(scope): subject`
    Conventional,
    /// `area: subject`
    Area,
    /// Only the subject.
    Plain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tense {
    /// "add"
    Imperative,
    /// "added"
    Past,
    /// "adds"
    Present,
    /// "adding"
    Gerund,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeUse {
    /// Not enough commits to tell.
    Unknown,
    Never,
    Sometimes,
    Usually,
}

/// Where an issue reference goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    /// Before everything else: `[ABC-1] feat: x`.
    Start,
    /// As the scope: `feat(ABC-1): x`.
    Scope,
    /// After the type: `feat: ABC-1 x`.
    AfterHeader,
    /// At the end of the subject: `x (#1)`.
    End,
    /// On its own line after the body: `Fixes #1`.
    Footer,
}

/// How the repository writes an issue reference.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct IssueStyle {
    pub place: Place,
    /// The text around the reference, with `{}` where it goes, such as `[{}] `.
    pub template: String,
    /// `#12` rather than a key such as `ABC-12`.
    pub number: bool,
}

impl IssueStyle {
    pub fn format(&self, issue: &str) -> String {
        self.template.replace("{}", issue)
    }

    /// An example with a made-up number, for the prompt and the status line.
    fn example(&self) -> String {
        self.format(if self.number { "#123" } else { "ABC-123" })
            .trim()
            .to_string()
    }

    /// Bring `issue` into this style's form (`12` becomes `#12`, `abc-1` becomes `ABC-1`), or
    /// `None` when it isn't an issue or none of `sources` mentions it. The model must not make
    /// up numbers or copy them from old commits.
    pub fn accept(&self, issue: &str, sources: &[&str]) -> Option<String> {
        static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^#?(\d+)$").unwrap());
        static KEY: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^[A-Z][A-Z0-9_]*-\d+$").unwrap());
        let issue = issue.trim();
        let (needle, formatted) = if self.number {
            let digits = NUMBER.captures(issue)?.get(1)?.as_str().to_string();
            let formatted = format!("#{digits}");
            (digits, formatted)
        } else {
            let key = issue.to_ascii_uppercase();
            if !KEY.is_match(&key) {
                return None;
            }
            (key.clone(), key)
        };
        sources
            .iter()
            .any(|s| contains_word(&s.to_ascii_uppercase(), &needle))
            .then_some(formatted)
    }
}

/// True when `text` contains `word` and no letter or digit touches it.
pub fn contains_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(i, _)| {
        !text[..i].ends_with(char::is_alphanumeric)
            && !text[i + word.len()..].starts_with(char::is_alphanumeric)
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Convention {
    /// How many commits this was learned from; 0 when there were too few.
    pub commits: usize,
    pub header: Header,
    /// `Feat:` rather than `feat:`.
    pub capital_type: bool,
    /// The subject starts with a capital letter.
    pub capital: bool,
    /// `None` when the history doesn't show one; the rule is then the imperative.
    pub tense: Option<Tense>,
    pub scope_use: ScopeUse,
    /// Scopes (or areas) in use, most common first.
    pub scopes: Vec<String>,
    pub issue: Option<IssueStyle>,
    /// Hardly any commit has a body.
    pub no_bodies: bool,
}

/// A subject line taken apart.
#[derive(Debug, Default)]
struct Parsed {
    header: Option<Header>,
    capital_type: bool,
    scope: Option<String>,
    subject: String,
    issue: Option<IssueStyle>,
}

impl Convention {
    /// The fixed conventions for a style, without any history.
    pub fn preset(style: Style) -> Convention {
        let header = match style {
            Style::Auto | Style::Conventional => Header::Conventional,
            Style::Plain => Header::Plain,
        };
        Convention {
            commits: 0,
            header,
            capital_type: false,
            capital: header == Header::Plain,
            tense: None,
            scope_use: ScopeUse::Unknown,
            scopes: Vec::new(),
            issue: None,
            no_bodies: false,
        }
    }

    /// Learn from `history`, newest first. `style` fixes the header form unless it is `Auto`;
    /// everything else follows the history either way.
    pub fn learn(history: &[PastCommit], style: Style) -> Convention {
        let mut c = Convention::preset(style);
        if history.len() < MIN_COMMITS {
            return c;
        }
        c.commits = history.len();
        let parsed: Vec<Parsed> = history.iter().map(parse).collect();
        let weighted = || {
            parsed
                .iter()
                .enumerate()
                .map(|(i, p)| (DECAY.powi(i as i32), p))
        };

        if style == Style::Auto {
            let share = |h: Header| -> f64 {
                weighted()
                    .filter(|(_, p)| p.header == Some(h))
                    .map(|(w, _)| w)
                    .sum()
            };
            let (conventional, area, plain) = (
                share(Header::Conventional),
                share(Header::Area),
                share(Header::Plain),
            );
            c.header = if conventional >= area && conventional >= plain {
                Header::Conventional
            } else if area > plain {
                Header::Area
            } else {
                Header::Plain
            };
        }

        // Capitals and scopes only make sense among commits with the header we will write.
        let same: Vec<(f64, &Parsed)> = weighted()
            .filter(|(_, p)| p.header == Some(c.header))
            .collect();
        c.capital = c.header == Header::Plain;
        if same.len() >= MIN_COMMITS {
            if let Some(capital) = majority(same.iter().filter_map(|(w, p)| {
                let first = p.subject.chars().next()?;
                first.is_alphabetic().then(|| (*w, first.is_uppercase()))
            })) {
                c.capital = capital;
            }
            c.capital_type = majority(same.iter().map(|(w, p)| (*w, p.capital_type))) == Some(true);
            let with_scope = same.iter().filter(|(_, p)| p.scope.is_some()).count();
            c.scope_use = if with_scope == 0 {
                ScopeUse::Never
            } else if with_scope * 3 >= same.len() * 2 {
                ScopeUse::Usually
            } else {
                ScopeUse::Sometimes
            };
        }
        if c.header != Header::Plain {
            c.scopes = by_count(same.iter().filter_map(|(_, p)| p.scope.clone()))
                .into_iter()
                .map(|(s, _)| s)
                .take(MAX_SCOPES)
                .collect();
        }

        let tenses: Vec<(f64, Tense)> = weighted()
            .filter_map(|(w, p)| Some((w, tense(&p.subject)?)))
            .collect();
        if tenses.len() >= MIN_COMMITS {
            c.tense = majority(tenses.into_iter());
        }

        // References are rarely on every commit, so a quarter of them is a convention.
        c.issue = by_count(parsed.iter().filter_map(|p| p.issue.clone()))
            .into_iter()
            .next()
            .filter(|(_, n)| *n >= 2 && n * 4 >= parsed.len())
            .map(|(style, _)| style);

        let bodies = history.iter().filter(|h| has_body(&h.body)).count();
        c.no_bodies = history.len() >= 5 && bodies * 10 <= history.len();
        c
    }

    /// One line for the user about what was learned.
    pub fn describe(&self) -> String {
        let mut s = match self.header {
            Header::Conventional if self.scope_use == ScopeUse::Usually => {
                "Conventional Commits with scopes".to_string()
            }
            Header::Conventional => "Conventional Commits".to_string(),
            Header::Area => "`area: summary`".to_string(),
            Header::Plain => "plain sentences".to_string(),
        };
        s.push_str(match self.tense {
            None => "",
            Some(Tense::Imperative) => ", imperative (\"add\")",
            Some(Tense::Past) => ", past tense (\"added\")",
            Some(Tense::Present) => ", present tense (\"adds\")",
            Some(Tense::Gerund) => ", -ing form (\"adding\")",
        });
        if let Some(issue) = &self.issue {
            let _ = write!(s, ", issues as `{}`", issue.example());
        }
        let _ = write!(s, " (from the last {} commits)", self.commits);
        s
    }

    /// The tense rule, shared by commit subjects and pull request titles.
    pub fn tense_rule(&self) -> &'static str {
        match self.tense {
            None | Some(Tense::Imperative) => {
                "imperative mood (\"add\", not \"added\" or \"adds\")"
            }
            Some(Tense::Past) => "past tense (\"added\", not \"add\" or \"adds\")",
            Some(Tense::Present) => {
                "third person present tense (\"adds\", not \"add\" or \"added\")"
            }
            Some(Tense::Gerund) => "the -ing form (\"adding\", not \"add\" or \"added\")",
        }
    }

    /// The prompt's rules for `scope`.
    pub fn scope_rule(&self) -> String {
        let known = self.scopes.join(", ");
        match (self.header, self.scope_use) {
            (Header::Area, _) => format!(
                "the area prefix this repository puts before the colon (`area: summary`). In use: {known}. Reuse one of them when it fits, else name the area that changed the same way; null when no single area fits."
            ),
            (Header::Conventional, ScopeUse::Never) => {
                "null; this repository doesn't use scopes.".into()
            }
            (Header::Conventional, ScopeUse::Usually) if !known.is_empty() => format!(
                "the area of the code that changed. This repository usually gives one. In use: {known}. Reuse one of them when it fits, else pick a new one of the same kind; null when the change is broad."
            ),
            (Header::Conventional, ScopeUse::Sometimes) if !known.is_empty() => format!(
                "the area of the code that changed, or null. This repository gives one only sometimes. In use: {known}. Reuse one of them when it fits."
            ),
            _ => "a short lowercase noun for the area of the code that changed (for example a module or directory name), or null when the change is broad or the repository doesn't use scopes.".into(),
        }
    }

    /// The prompt's rule for `issue`, when the repository references issues.
    pub fn issue_rule(&self) -> Option<String> {
        self.issue.as_ref().map(|i| {
            format!(
                "the issue this change belongs to, such as `{}`, but only if the branch name, the author's note or the author's feedback gives its number; otherwise null. Never take one from earlier commits. It is added to the message as `{}`, so don't write it in `subject` or `body`.",
                if i.number { "#123" } else { "ABC-123" },
                i.example()
            )
        })
    }
}

/// The value with the most weight, if it has more than half of it.
fn majority<T: Ord + Copy>(items: impl Iterator<Item = (f64, T)>) -> Option<T> {
    let mut weights: BTreeMap<T, f64> = BTreeMap::new();
    let mut total = 0.0;
    for (w, item) in items {
        *weights.entry(item).or_default() += w;
        total += w;
    }
    weights
        .into_iter()
        .find(|(_, w)| *w * 2.0 > total)
        .map(|(item, _)| item)
}

/// Distinct values and how often each occurs: most common first, and the first seen first
/// among equals.
fn by_count<T: PartialEq>(items: impl Iterator<Item = T>) -> Vec<(T, usize)> {
    let mut counts: Vec<(T, usize)> = Vec::new();
    for item in items {
        match counts.iter_mut().find(|(v, _)| *v == item) {
            Some((_, n)) => *n += 1,
            None => counts.push((item, 1)),
        }
    }
    counts.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    counts
}

/// An issue reference: `#12`, or a tracker key such as `ABC-12`.
const REF: &str = r"(?:#\d+|[A-Z][A-Z0-9_]+-\d+)";

fn parse(commit: &PastCommit) -> Parsed {
    static PR_NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*\(#\d+\)$").unwrap());
    static START: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"^(?:\[({REF})\]|\(({REF})\)|({REF}))(?::| -)?\s+"
        ))
        .unwrap()
    });
    static END: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!(r"\s+(?:\[({REF})\]|\(({REF})\)|({REF}))$")).unwrap());
    static CONVENTIONAL: LazyLock<Regex> = LazyLock::new(|| {
        let types: Vec<&str> = CommitType::ALL.iter().map(|t| t.as_str()).collect();
        Regex::new(&format!(
            r"^((?i:{}))(?:\(([^()]+)\))?!?:\s+",
            types.join("|")
        ))
        .unwrap()
    });
    static AREA: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^([\p{L}\d_.][\p{L}\d_./*,+-]{0,39}):\s+").unwrap());
    static ONLY_REF: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("^{REF}$")).unwrap());

    let mut p = Parsed::default();
    let mut rest = commit.subject.trim();
    if commit.by_github
        && let Some(m) = PR_NUMBER.find(rest)
    {
        rest = &rest[..m.start()];
    }

    if let Some((style, len)) = reference(&START, rest, Place::Start) {
        p.issue = Some(style);
        rest = &rest[len..];
    }
    if let Some(c) = CONVENTIONAL.captures(rest) {
        p.header = Some(Header::Conventional);
        p.capital_type = c[1].starts_with(char::is_uppercase);
        if let Some(scope) = c.get(2) {
            let scope = scope.as_str().trim();
            if ONLY_REF.is_match(scope) {
                p.issue.get_or_insert(IssueStyle {
                    place: Place::Scope,
                    template: "{}".into(),
                    number: scope.starts_with('#'),
                });
            } else {
                p.scope = Some(scope.to_string());
            }
        }
        rest = &rest[c[0].len()..];
    } else if let Some(c) = AREA.captures(rest) {
        p.header = Some(Header::Area);
        p.scope = Some(c[1].to_string());
        rest = &rest[c[0].len()..];
    } else {
        p.header = Some(Header::Plain);
    }
    if p.header != Some(Header::Plain)
        && let Some((style, len)) = reference(&START, rest, Place::AfterHeader)
    {
        p.issue.get_or_insert(style);
        rest = &rest[len..];
    }
    if let Some((style, len)) = reference(&END, rest, Place::End) {
        p.issue.get_or_insert(style);
        rest = &rest[..rest.len() - len];
    }
    p.subject = rest.trim().to_string();
    if p.issue.is_none() {
        p.issue = commit.body.lines().rev().find_map(footer);
    }
    p
}

/// Match `re`, whose groups are alternatives for the reference, and turn the match into a
/// style. Also returns the length of the match.
fn reference(re: &Regex, text: &str, place: Place) -> Option<(IssueStyle, usize)> {
    let c = re.captures(text)?;
    let whole = c.get(0)?;
    let issue = c.iter().skip(1).flatten().next()?;
    // "UTF-8 in file names" isn't about an issue.
    if ["UTF-", "SHA-", "ISO-", "RFC-", "HTTP-", "CVE-", "MP-", "X-"]
        .iter()
        .any(|p| issue.as_str().starts_with(p))
    {
        return None;
    }
    let style = IssueStyle {
        place,
        template: format!(
            "{}{{}}{}",
            &text[whole.start()..issue.start()],
            &text[issue.end()..whole.end()]
        ),
        number: issue.as_str().starts_with('#'),
    };
    Some((style, whole.len()))
}

/// `Fixes #12`, `Refs: ABC-12` and the like.
fn footer(line: &str) -> Option<IssueStyle> {
    static FOOTER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"^((?i:fix(?:e[sd])?|close[sd]?|resolve[sd]?|refs?|references?|see|part of|related to|relates to|issues?|tickets?|jira):?\s+)({REF})\b"
        ))
        .unwrap()
    });
    let c = FOOTER.captures(line.trim())?;
    Some(IssueStyle {
        place: Place::Footer,
        template: format!("{}{{}}", &c[1]),
        number: c[2].starts_with('#'),
    })
}

/// True when there is more in the body than trailers such as `Co-authored-by:`.
fn has_body(body: &str) -> bool {
    static TRAILER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[A-Za-z][A-Za-z0-9]*(?:-[A-Za-z0-9]+)+: ").unwrap());
    body.lines()
        .map(str::trim)
        .any(|l| !l.is_empty() && !TRAILER.is_match(l) && footer(l).is_none())
}

/// Verbs that commit subjects tend to start with. Others are not counted.
const VERBS: &[&str] = &[
    "add",
    "adjust",
    "allow",
    "apply",
    "avoid",
    "build",
    "bump",
    "change",
    "check",
    "clarify",
    "clean",
    "configure",
    "convert",
    "correct",
    "create",
    "delete",
    "deprecate",
    "describe",
    "detect",
    "disable",
    "document",
    "drop",
    "enable",
    "ensure",
    "expose",
    "extend",
    "extract",
    "fix",
    "format",
    "handle",
    "hide",
    "ignore",
    "implement",
    "improve",
    "include",
    "increase",
    "initialize",
    "install",
    "introduce",
    "keep",
    "limit",
    "load",
    "log",
    "make",
    "merge",
    "migrate",
    "move",
    "optimize",
    "parse",
    "pass",
    "pin",
    "prepare",
    "prevent",
    "publish",
    "reduce",
    "refactor",
    "release",
    "remove",
    "rename",
    "replace",
    "report",
    "require",
    "reset",
    "resolve",
    "restore",
    "return",
    "revert",
    "rewrite",
    "run",
    "save",
    "send",
    "set",
    "show",
    "simplify",
    "skip",
    "split",
    "stop",
    "store",
    "support",
    "switch",
    "test",
    "tweak",
    "update",
    "upgrade",
    "use",
    "validate",
    "wrap",
    "write",
];

/// Past forms that don't end in "ed". Verbs whose past looks like the base are left out.
const IRREGULAR_PAST: &[&str] = &[
    "built", "hid", "kept", "made", "ran", "rewrote", "sent", "wrote",
];

fn tense(subject: &str) -> Option<Tense> {
    let word = subject
        .split(|c: char| !c.is_alphabetic())
        .next()?
        .to_lowercase();
    let word = word.as_str();
    if VERBS.contains(&word) {
        return Some(Tense::Imperative);
    }
    if IRREGULAR_PAST.contains(&word) {
        return Some(Tense::Past);
    }
    // Undo the spelling changes: "moved" is move + d, "applied" is apply, "dropped" is drop.
    let is_verb = |stem: &str| {
        let doubled = || {
            let mut chars = stem.chars();
            let last = chars.next_back()?;
            chars
                .as_str()
                .ends_with(last)
                .then(|| VERBS.contains(&chars.as_str()))
        };
        VERBS.contains(&stem)
            || VERBS.contains(&format!("{stem}e").as_str())
            || stem
                .strip_suffix('i')
                .is_some_and(|s| VERBS.contains(&format!("{s}y").as_str()))
            || doubled() == Some(true)
    };
    if word.strip_suffix("ed").is_some_and(is_verb) {
        Some(Tense::Past)
    } else if word.strip_suffix("ing").is_some_and(is_verb) {
        Some(Tense::Gerund)
    } else if word.strip_suffix("es").is_some_and(is_verb)
        || word.strip_suffix('s').is_some_and(is_verb)
    {
        Some(Tense::Present)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log(subjects: &[&str]) -> Vec<PastCommit> {
        subjects
            .iter()
            .map(|s| {
                let (subject, body) = s.split_once("\n\n").unwrap_or((s, ""));
                PastCommit {
                    subject: subject.into(),
                    body: body.into(),
                    by_github: false,
                }
            })
            .collect()
    }

    fn auto(subjects: &[&str]) -> Convention {
        Convention::learn(&log(subjects), Style::Auto)
    }

    #[test]
    fn too_little_history_gives_the_defaults() {
        assert_eq!(auto(&[]), Convention::preset(Style::Conventional));
        assert_eq!(
            auto(&["Initial commit", "Added x"]),
            Convention::preset(Style::Conventional)
        );
    }

    #[test]
    fn conventional_with_scopes() {
        let c = auto(&[
            "feat(cart): add totals",
            "fix(api)!: handle timeouts",
            "feat(cart): remove the banner",
            "docs: update the readme",
        ]);
        assert_eq!(c.header, Header::Conventional);
        assert_eq!(c.scope_use, ScopeUse::Usually);
        assert_eq!(c.scopes, ["cart", "api"]);
        assert_eq!(c.tense, Some(Tense::Imperative));
        assert!(!c.capital && !c.capital_type && c.issue.is_none());
        assert!(c.scope_rule().contains("cart, api"));
        assert_eq!(
            c.describe(),
            "Conventional Commits with scopes, imperative (\"add\") (from the last 4 commits)"
        );
    }

    #[test]
    fn conventional_without_scopes_and_with_capitals() {
        let c = auto(&["Feat: Add totals", "Fix: Handle x", "Chore: Bump y"]);
        assert_eq!(c.header, Header::Conventional);
        assert_eq!(c.scope_use, ScopeUse::Never);
        assert!(c.capital && c.capital_type);
        assert!(c.scope_rule().starts_with("null"));
    }

    #[test]
    fn plain_past_tense() {
        let c = auto(&[
            "Added totals",
            "Fixed the login",
            "Dropped Node 16",
            "README",
        ]);
        assert_eq!(c.header, Header::Plain);
        assert_eq!(c.tense, Some(Tense::Past));
        assert!(c.capital);
        let c = auto(&["add totals", "fix login", "wip"]);
        assert_eq!(c.header, Header::Plain);
        assert_eq!(c.tense, None);
        assert_eq!(c.describe(), "plain sentences (from the last 3 commits)");
        assert!(!c.capital);
    }

    #[test]
    fn area_prefixes() {
        let c = auto(&[
            "net/http: handle empty hosts",
            "cmd/go: add a flag",
            "net/http: remove the cache",
        ]);
        assert_eq!(c.header, Header::Area);
        assert_eq!(c.scopes, ["net/http", "cmd/go"]);
        assert!(c.describe().starts_with("`area: summary`"));
    }

    #[test]
    fn recent_commits_count_more() {
        let mut subjects = vec![
            "feat: add a",
            "fix: handle b",
            "docs: describe c",
            "feat: d",
        ];
        subjects.extend(["Add something"; 8]);
        assert_eq!(auto(&subjects).header, Header::Conventional);
        subjects.reverse();
        assert_eq!(auto(&subjects).header, Header::Plain);
    }

    #[test]
    fn an_explicit_style_fixes_only_the_header() {
        let history = log(&["Added a", "Fixed b", "Removed c"]);
        let c = Convention::learn(&history, Style::Conventional);
        assert_eq!(c.header, Header::Conventional);
        assert_eq!(c.tense, Some(Tense::Past));
        // The capitals belong to the plain commits, not to conventional ones.
        assert!(!c.capital);
        assert_eq!(c.scope_use, ScopeUse::Unknown);
    }

    #[test]
    fn issue_references() {
        let cases = [
            ("[ABC-1] Add x", Place::Start, "[{}] ", false),
            ("ABC-1: Add x", Place::Start, "{}: ", false),
            ("#12 Add x", Place::Start, "{} ", true),
            ("ABC-1 feat: add x", Place::Start, "{} ", false),
            ("feat(ABC-1): add x", Place::Scope, "{}", false),
            ("feat: ABC-1 add x", Place::AfterHeader, "{} ", false),
            ("Add x (#12)", Place::End, " ({})", true),
            ("feat: add x #12", Place::End, " {}", true),
            (
                "Add x\n\nWhy.\n\nFixes #12",
                Place::Footer,
                "Fixes {}",
                true,
            ),
            ("Add x\n\nRefs: ABC-1", Place::Footer, "Refs: {}", false),
        ];
        for (commit, place, template, number) in cases {
            let c = auto(&[commit, commit, commit]);
            assert_eq!(
                c.issue,
                Some(IssueStyle {
                    place,
                    template: template.into(),
                    number
                }),
                "{commit}"
            );
            assert_eq!(c.tense, Some(Tense::Imperative), "{commit}");
        }
        assert_eq!(auto(&["Add UTF-8", "UTF-8 names", "UTF-8 x"]).issue, None);
        // One reference isn't a convention.
        assert_eq!(auto(&["Add x (#1)", "Add y", "Add z"]).issue, None);
    }

    #[test]
    fn github_pull_request_numbers_are_not_issues() {
        let mut history = log(&["Add x (#1)", "Fix y (#2)", "Drop z (#3)"]);
        for c in &mut history {
            c.by_github = true;
        }
        assert_eq!(Convention::learn(&history, Style::Auto).issue, None);
    }

    #[test]
    fn accepts_only_issues_that_a_source_mentions() {
        let number = IssueStyle {
            place: Place::Footer,
            template: "Fixes {}".into(),
            number: true,
        };
        let sources = ["fix/123-login", "also abc-7"];
        assert_eq!(number.accept("123", &sources).as_deref(), Some("#123"));
        assert_eq!(number.accept("#123", &sources).as_deref(), Some("#123"));
        assert_eq!(number.accept("#12", &sources), None);
        assert_eq!(number.accept("none", &sources), None);
        let key = IssueStyle {
            number: false,
            ..number
        };
        assert_eq!(key.accept("ABC-7", &sources).as_deref(), Some("ABC-7"));
        assert_eq!(key.accept("ABC-8", &sources), None);
        assert_eq!(key.accept("#123", &sources), None);
    }

    #[test]
    fn bodies() {
        let c = auto(&["Add a", "Add b", "Add c", "Add d", "Add e"]);
        assert!(c.no_bodies);
        let signed = "Add a\n\nCo-Authored-By: X <x@example.com>";
        assert!(auto(&[signed; 5]).no_bodies);
        assert!(!auto(&["Add a\n\nBecause."; 5]).no_bodies);
    }

    #[test]
    fn verb_forms() {
        use Tense::*;
        for (word, expected) in [
            ("add", Some(Imperative)),
            ("Moved", Some(Past)),
            ("applied", Some(Past)),
            ("dropped", Some(Past)),
            ("passed", Some(Past)),
            ("made", Some(Past)),
            ("fixes", Some(Present)),
            ("applies", Some(Present)),
            ("uses", Some(Present)),
            ("removing", Some(Gerund)),
            ("running", Some(Gerund)),
            ("string", None),
            ("embed", None),
            ("", None),
        ] {
            assert_eq!(tense(&format!("{word} it")), expected, "{word}");
        }
    }
}
