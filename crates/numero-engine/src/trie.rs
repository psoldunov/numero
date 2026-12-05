//! A character trie over every phrase the parser knows ("nautical miles",
//! "as a % of", "$", "km²", "New York"), matched longest-first at a
//! position in a line. Matching folds case, and one space in a phrase
//! matches any run of whitespace in the input. Short symbols such as `M`
//! (million) versus `m` (metre) are stored case-sensitive and checked
//! against the original text first, then against its lower-cased form.

use std::ops::Range;

use crate::vocab::Meaning;

#[derive(Debug, Default, Clone)]
struct Node {
    children: Vec<(char, u32)>,
    entries: Vec<u32>,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub phrase: String,
    case_sensitive: bool,
    symbol: Option<Range<usize>>,
    pub meaning: Meaning,
}

impl Entry {
    /// Check the spelling's case rules after the trie has matched its folded text.
    fn matches_case(&self, text: &str) -> bool {
        if let Some(symbol) = &self.symbol {
            let text = text.split_whitespace().flat_map(str::chars);
            return self
                .phrase
                .char_indices()
                .filter(|&(_, c)| !c.is_whitespace())
                .zip(text)
                .all(|((i, expected), actual)| !symbol.contains(&i) || expected == actual);
        }
        !self.case_sensitive || same_words(&self.phrase, text)
    }
}

#[derive(Debug, Clone)]
pub struct Trie {
    nodes: Vec<Node>,
    entries: Vec<Entry>,
}

/// A successful match: where it ends and every meaning the phrase has.
#[derive(Debug)]
pub struct Match {
    pub end: usize,
    pub meanings: Vec<Meaning>,
}

impl Default for Trie {
    /// Create an empty trie with its root node.
    fn default() -> Self {
        Self {
            nodes: vec![Node::default()],
            entries: Vec::new(),
        }
    }
}

/// Lowercase and strip common Latin accents, so `Sao Paulo` finds
/// `São Paulo` and `bolivar` finds `bolívar`.
fn fold(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    let mut lower = c.to_lowercase();
    let lower = match (lower.next(), lower.next()) {
        (Some(single), None) => single,
        _ => return c,
    };
    match lower {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' | 'ě' => 'e',
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ı' => 'i',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => 'o',
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'ś' | 'š' | 'ș' | 'ş' => 's',
        'ț' | 'ţ' | 'ť' => 't',
        'ź' | 'ż' | 'ž' => 'z',
        'ř' => 'r',
        'ď' => 'd',
        other => other,
    }
}

/// Whether the character belongs to a word for boundary matching.
pub fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Trie {
    /// Add a phrase. A phrase already present with the same meaning kind
    /// keeps its first meaning, so earlier tables win ties.
    pub fn insert(&mut self, phrase: &str, case_sensitive: bool, meaning: Meaning) {
        let phrase = phrase.split_whitespace().collect::<Vec<_>>().join(" ");
        self.insert_normalized(phrase, case_sensitive, None, meaning);
    }

    /// Add a normalized spelling whose template words fold but whose symbol retains its case.
    pub fn insert_with_symbol(&mut self, phrase: String, symbol: Range<usize>, meaning: Meaning) {
        self.insert_normalized(phrase, true, Some(symbol), meaning);
    }

    /// Store the normalized spelling, its case rules, and its meaning, keeping the first duplicate.
    fn insert_normalized(
        &mut self,
        phrase: String,
        case_sensitive: bool,
        symbol: Option<Range<usize>>,
        meaning: Meaning,
    ) {
        if phrase.is_empty() {
            return;
        }
        let node = self.walk_insert(&phrase);
        let duplicate = self.nodes[node].entries.iter().any(|&e| {
            let entry = &self.entries[e as usize];
            entry.meaning.kind() == meaning.kind()
                && (entry.phrase == phrase || (!entry.case_sensitive && !case_sensitive))
        });
        if duplicate {
            return;
        }
        let index = u32::try_from(self.entries.len()).unwrap_or(u32::MAX);
        self.entries.push(Entry {
            phrase,
            case_sensitive,
            symbol,
            meaning,
        });
        self.nodes[node].entries.push(index);
    }

    /// Whether a phrase (any meaning) is known, in exactly this case.
    pub fn contains(&self, phrase: &str) -> bool {
        self.find(phrase, 0, false, false)
            .is_some_and(|m| m.end == phrase.len())
    }

    /// Return whether a whitespace-normalized phrase overlaps a registered spelling
    /// with a meaning accepted by the predicate. Case-sensitive spellings can
    /// coexist when their cases differ.
    pub fn conflicts(
        &self,
        phrase: &str,
        case_sensitive: bool,
        accepts: impl Fn(Meaning) -> bool,
    ) -> bool {
        let node = phrase.chars().map(fold).try_fold(0, |node, key| {
            self.nodes[node]
                .children
                .iter()
                .find(|&&(c, _)| c == key)
                .map(|&(_, child)| child as usize)
        });
        node.is_some_and(|node| {
            self.nodes[node].entries.iter().any(|&index| {
                let entry = &self.entries[index as usize];
                accepts(entry.meaning) && (!case_sensitive || entry.matches_case(phrase))
            })
        })
    }

    /// Insert the missing nodes for a phrase and return its terminal node index.
    fn walk_insert(&mut self, phrase: &str) -> usize {
        let mut node = 0usize;
        for c in phrase.chars().map(fold) {
            let existing = self.nodes[node]
                .children
                .iter()
                .find(|(k, _)| *k == c)
                .map(|&(_, n)| n);
            node = match existing {
                Some(next) => next as usize,
                None => {
                    let next = self.nodes.len();
                    self.nodes.push(Node::default());
                    let id = u32::try_from(next).unwrap_or(u32::MAX);
                    self.nodes[node].children.push((c, id));
                    next
                }
            };
        }
        node
    }

    /// The longest phrase starting at byte `start` of `line` that ends on a
    /// word boundary. The caller checks the boundary before `start`.
    pub fn longest_match(&self, line: &str, start: usize) -> Option<Match> {
        self.find(line, start, true, false)
    }

    /// The longest phrase at byte `start` of `line` for the lexer,
    /// allowing a unit or currency to stop immediately before a digit.
    pub fn longest_lexical_match(&self, line: &str, start: usize) -> Option<Match> {
        self.find(line, start, true, true)
    }

    /// Return the longest phrase at byte `start` of `line`. The two flags
    /// control the lowercase fallback and whether unit and currency
    /// matches may end before a glued numeric literal.
    ///
    /// The lowercase retry reads `KB` as `kb` (kilobit) when exact-case
    /// matching finds no meaning (§1.1 [oracle]).
    fn find(
        &self,
        line: &str,
        start: usize,
        lower_case_retry: bool,
        glued_number: bool,
    ) -> Option<Match> {
        let mut node = 0usize;
        let mut best = None;
        let mut chars = line[start..].char_indices().peekable();
        while let Some((offset, c)) = chars.next() {
            let key = if c.is_whitespace() { ' ' } else { fold(c) };
            let Some(&(_, next)) = self.nodes[node].children.iter().find(|(k, _)| *k == key) else {
                break;
            };
            node = next as usize;
            if c.is_whitespace() {
                while chars.peek().is_some_and(|(_, w)| w.is_whitespace()) {
                    chars.next();
                }
                continue;
            }
            let end = start + offset + c.len_utf8();
            let boundary = ends_on_boundary(line, end, c);
            let before_digit = glued_number
                && !c.is_ascii_digit()
                && line.as_bytes().get(end).is_some_and(u8::is_ascii_digit);
            if self.nodes[node].entries.is_empty() || !(boundary || before_digit) {
                continue;
            }
            let text = &line[start..end];
            let entries = || {
                self.nodes[node]
                    .entries
                    .iter()
                    .map(|&e| &self.entries[e as usize])
                    .filter(|e| {
                        boundary || matches!(e.meaning, Meaning::Unit(_) | Meaning::Currency(_))
                    })
            };
            let mut meanings: Vec<Meaning> = entries()
                .filter(|e| e.matches_case(text))
                .map(|e| e.meaning)
                .collect();
            if meanings.is_empty() && lower_case_retry {
                let lower = text.to_lowercase();
                meanings = entries()
                    .filter(|e| e.matches_case(&lower))
                    .map(|e| e.meaning)
                    .collect();
            }
            if !meanings.is_empty() {
                best = Some(Match { end, meanings });
            }
        }
        best
    }
}

/// Whether the phrase ending at byte `end` of `line` has a right word boundary, given its last character.
fn ends_on_boundary(line: &str, end: usize, last: char) -> bool {
    if !is_word_char(last) {
        return true;
    }
    line[end..]
        .chars()
        .next()
        .is_none_or(|next| !is_word_char(next))
}

/// Whether phrase and text have identical words after ignoring whitespace differences.
fn same_words(phrase: &str, text: &str) -> bool {
    phrase.split_whitespace().eq(text.split_whitespace())
}
