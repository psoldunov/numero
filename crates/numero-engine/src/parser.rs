//! From tokens to an expression tree, in two passes.
//!
//! 1. [`resolve`] picks one meaning for every phrase from its neighbours and
//!    drops what does not take part in the calculation: free text, a unit
//!    word with no number next to it, `and` with nothing to join. That is
//!    how `$9 for coffee + $3 tip` reduces to `$9 + $3`. A few things make
//!    the whole line fail instead, as in Numi: a conversion word followed
//!    by an unknown word (`5 m in foo`), a function name with no argument
//!    after it (`sqrt of 16`), a numeral-system word before a value
//!    (`exp(2)`).
//! 2. [`parse`] runs a Pratt parser over what is left with Numi's
//!    priorities (§2.2): `+ −` and the percent phrases at 100; `× ÷ mod &
//!    | xor << >>` at 200; `^` and `in` at 300; all left-associative.
//!    Unary minus binds tightest, then postfix units, `%`, scales, `²`.
//!
//! Numi tolerates loose input, and so does the parser (§2.3 [oracle]): a
//! value followed directly by a parenthesised group multiplies (`2(3)`,
//! `x(2)`); a number with a unit after another one adds (`1 h 30 min`); any
//! other value that follows a value is dropped, so the first one wins
//! (`2 pi` = 2, `10 % 3 + 1` = 11 %); an operator with nothing on one side
//! is dropped (`* 2`, `5 +`). There is no `!`.

use chrono_tz::Tz;

use crate::TokenClass;
use crate::lexer::{Sym, Tok, Token};
use crate::num::Num;
use crate::units::UnitRef;
use crate::vocab::{Func, Meaning, NumFmt, PctOp};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    And,
    Or,
    Xor,
    Shl,
    Shr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateWord {
    Today,
    Tomorrow,
    Yesterday,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Target {
    Unit(UnitRef),
    Currency(u16),
    Format(NumFmt),
    Zone(Tz),
    Local,
    Percent,
    /// A month name after `in`: Numi accepts it and the line fails.
    Month,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Num(Num, NumFmt),
    Var(String),
    Pi,
    E,
    Prev,
    Sum,
    Avg,
    Date(DateWord),
    Now(Option<Tz>),
    Clock {
        hour: u32,
        minute: u32,
        second: u32,
        padded: bool,
    },
    Neg(Box<Expr>),
    Bin(BinOp, Box<Expr>, Box<Expr>),
    Add(Vec<(BinOp, Expr)>),
    Pct(PctOp, Box<Expr>, Box<Expr>),
    Percent(Box<Expr>),
    Unit(Box<Expr>, UnitRef),
    Currency(Box<Expr>, u16),
    Scale(Box<Expr>, Num),
    Meridiem(Box<Expr>, bool),
    InZone(Box<Expr>, Tz),
    /// `5 oct`: a day of the given month.
    Day(Box<Expr>, u8),
    Call(Func, Vec<Expr>),
    Convert(Box<Expr>, Target),
}

/// A token with exactly one meaning, ready for the Pratt parser.
#[derive(Debug, Clone, PartialEq)]
pub enum P {
    Num(Num, NumFmt),
    Clock {
        hour: u32,
        minute: u32,
        second: u32,
        padded: bool,
    },
    Meridiem(bool),
    Var(String),
    Op(BinOp),
    Square,
    Cube,
    LParen,
    RParen,
    Sep,
    Unit(UnitRef),
    /// A unit before its number: `km 5`, `at 5`.
    UnitPrefix(UnitRef),
    CurrencyPrefix(u16),
    CurrencySuffix(u16),
    Scale(Num),
    Percent,
    Pct(PctOp),
    Conv,
    Target(Target),
    Func(Func),
    Pi,
    E,
    Sum,
    Avg,
    Prev,
    Date(DateWord),
    Now,
    Zone(Tz),
    MonthPrefix(u8),
    MonthSuffix(u8),
    /// Something that makes the whole line fail. `resets` when Numi still
    /// gives the line an empty value, which starts the grand total over
    /// (`5 m in foo`), rather than skipping it (`sqrt of 16`) (§5 [oracle]).
    Fail {
        resets: bool,
    },
}

impl P {
    /// Whether this resolved token can end a value.
    fn ends_value(&self) -> bool {
        matches!(
            self,
            P::Num(..)
                | P::Clock { .. }
                | P::Meridiem(_)
                | P::Var(_)
                | P::RParen
                | P::Square
                | P::Cube
                | P::Unit(_)
                | P::CurrencySuffix(_)
                | P::Scale(_)
                | P::Percent
                | P::Target(_)
                | P::Pi
                | P::E
                | P::Sum
                | P::Avg
                | P::Prev
                | P::Date(_)
                | P::Now
                | P::Zone(_)
                | P::MonthSuffix(_)
        )
    }

    /// Whether this resolved token represents a date, clock, or meridiem.
    fn is_time_like(&self) -> bool {
        matches!(self, P::Clock { .. } | P::Meridiem(_) | P::Now | P::Date(_))
    }

    /// Whether this resolved token begins an operand of its own.
    fn starts_operand(&self) -> bool {
        matches!(
            self,
            P::Num(..)
                | P::Clock { .. }
                | P::Var(_)
                | P::Pi
                | P::E
                | P::Sum
                | P::Avg
                | P::Prev
                | P::Date(_)
                | P::Now
                | P::CurrencyPrefix(_)
                | P::UnitPrefix(_)
                | P::MonthPrefix(_)
                | P::Func(_)
        )
    }
}

/// Whether the token can start a value, including units before a quantity.
fn starts_value(tok: &Tok, following: Option<&Tok>) -> bool {
    match tok {
        Tok::Num(..) | Tok::Time { .. } | Tok::LParen | Tok::Var(_) => true,
        Tok::Sym(s) => matches!(s, Sym::Minus | Sym::Plus),
        Tok::Phrase(ms) => ms.iter().any(|m| {
            (matches!(m, Meaning::Unit(_)) && starts_unit_prefix(following))
                || matches!(
                    m,
                    Meaning::Currency(_)
                        | Meaning::Func(_)
                        | Meaning::Pi
                        | Meaning::E
                        | Meaning::Sum
                        | Meaning::Avg
                        | Meaning::Prev
                        | Meaning::Today
                        | Meaning::Tomorrow
                        | Meaning::Yesterday
                        | Meaning::Now
                        | Meaning::Zone(_)
                )
        }),
        _ => false,
    }
}

/// Whether the next significant token can take a prefixed unit.
fn starts_unit_prefix(next: Option<&Tok>) -> bool {
    matches!(next, Some(Tok::Num(..) | Tok::Time { .. }))
}

/// Return the conversion target represented by this phrase meaning, if any.
fn as_target(meaning: Meaning) -> Option<Target> {
    match meaning {
        Meaning::Unit(u) => Some(Target::Unit(u)),
        Meaning::Currency(c) => Some(Target::Currency(c)),
        Meaning::Format(f) => Some(Target::Format(f)),
        Meaning::Zone(z) => Some(Target::Zone(z)),
        Meaning::Local => Some(Target::Local),
        Meaning::Percent => Some(Target::Percent),
        Meaning::Month(_) => Some(Target::Month),
        Meaning::GmtOffset => "Etc/GMT".parse().ok().map(Target::Zone),
        _ => None,
    }
}

/// The neighbours a phrase is resolved against.
struct Context<'a> {
    prev: Option<&'a P>,
    /// The next token that is not free text or a comment.
    next: Option<&'a Tok>,
    /// The significant token after `next`.
    following: Option<&'a Tok>,
    /// The token directly after, free text included.
    adjacent: Option<&'a Tok>,
}

/// Return the calculation tokens and a highlight class for each input token.
pub fn resolve(tokens: &[Token]) -> (Vec<P>, Vec<TokenClass>) {
    let mut out: Vec<P> = Vec::with_capacity(tokens.len());
    let mut classes = Vec::with_capacity(tokens.len());
    let mut significant = tokens
        .iter()
        .enumerate()
        .filter(|(_, token)| !matches!(token.tok, Tok::Ident | Tok::Comment));
    let mut next = significant.next();
    let mut following = significant.next();
    for (i, token) in tokens.iter().enumerate() {
        while next.is_some_and(|(index, _)| index <= i) {
            next = following;
            following = significant.next();
        }
        let context = Context {
            prev: out.last(),
            next: next.map(|(_, token)| &token.tok),
            following: following.map(|(_, token)| &token.tok),
            adjacent: tokens.get(i + 1).map(|t| &t.tok),
        };
        let (p, class) = resolve_one(&token.tok, &context);
        classes.push(class);
        if let Some(p) = p {
            out.push(p);
        }
    }
    (out, classes)
}

/// Resolve a lexed token using its surrounding context and return its parser
/// token and highlight class. An invalid number prevents a result for the line.
fn resolve_one(tok: &Tok, context: &Context<'_>) -> (Option<P>, TokenClass) {
    use TokenClass as C;
    match tok {
        Tok::Num(n, fmt) => (Some(P::Num(*n, *fmt)), C::Number),
        Tok::InvalidNumber => (Some(P::Fail { resets: false }), C::Number),
        Tok::Time {
            hour,
            minute,
            second,
            padded,
        } => (
            Some(P::Clock {
                hour: *hour,
                minute: *minute,
                second: *second,
                padded: *padded,
            }),
            C::Number,
        ),
        Tok::Meridiem(pm) => (Some(P::Meridiem(*pm)), C::Keyword),
        Tok::Var(name) => (Some(P::Var(name.clone())), C::Variable),
        Tok::LParen => (Some(P::LParen), C::Operator),
        Tok::RParen => (Some(P::RParen), C::Operator),
        Tok::Sep => (Some(P::Sep), C::Operator),
        Tok::Sym(sym) => (resolve_sym(*sym), C::Operator),
        Tok::Ident => (None, C::Text),
        Tok::Comment => (None, C::Comment),
        Tok::Phrase(meanings) => resolve_phrase(meanings, context),
    }
}

/// Return the parser token for a symbol, discarding assignment operators.
fn resolve_sym(sym: Sym) -> Option<P> {
    Some(match sym {
        Sym::Plus => P::Op(BinOp::Add),
        Sym::Minus => P::Op(BinOp::Sub),
        Sym::Times => P::Op(BinOp::Mul),
        Sym::Divide => P::Op(BinOp::Div),
        Sym::Pow => P::Op(BinOp::Pow),
        Sym::Amp => P::Op(BinOp::And),
        Sym::Pipe => P::Op(BinOp::Or),
        Sym::Shl => P::Op(BinOp::Shl),
        Sym::Shr => P::Op(BinOp::Shr),
        Sym::Square => P::Square,
        Sym::Cube => P::Cube,
        Sym::Assign => return None,
    })
}

/// Use the surrounding tokens to choose a phrase meaning and highlight class.
/// Numeral formats are considered last, so `5 dec` is the fifth of December.
fn resolve_phrase(meanings: &[Meaning], context: &Context<'_>) -> (Option<P>, TokenClass) {
    if matches!(context.prev, Some(P::Conv))
        && let Some(target) = meanings.iter().find_map(|m| as_target(*m))
    {
        return (Some(P::Target(target)), target_class(target));
    }
    let next_is_now = matches!(context.next, Some(Tok::Phrase(ms)) if ms.contains(&Meaning::Now));
    let after_time = context.prev.is_some_and(P::is_time_like);
    if (next_is_now || after_time)
        && let Some(Meaning::Zone(tz)) = meanings.iter().find(|m| matches!(m, Meaning::Zone(_)))
    {
        return (Some(P::Zone(*tz)), TokenClass::Keyword);
    }
    let (formats, others): (Vec<Meaning>, Vec<Meaning>) = meanings
        .iter()
        .copied()
        .filter(|m| !matches!(m, Meaning::Zone(_)))
        .partition(|m| matches!(m, Meaning::Format(_)));
    for meaning in others.into_iter().chain(formats) {
        if let Some(resolved) = resolve_meaning(meaning, context) {
            return resolved;
        }
    }
    (None, TokenClass::Text)
}

/// Resolve a phrase meaning in context, with its highlight class, if applicable.
/// Units after a unit, conversion target or percent are ignored, and May is
/// recognized as a month only before its day (§1.2 and §8.1 [oracle]).
fn resolve_meaning(meaning: Meaning, context: &Context<'_>) -> Option<(Option<P>, TokenClass)> {
    use TokenClass as C;
    let keep = |p: P, class: C| Some((Some(p), class));
    let drop = |class: C| Some((None, class));
    let fail = |resets: bool, class: C| Some((Some(P::Fail { resets }), class));
    let prev = context.prev;
    let prev_value = prev.is_some_and(P::ends_value);
    let next_value = context
        .next
        .is_some_and(|tok| starts_value(tok, context.following));
    let next_number = starts_unit_prefix(context.next);
    match meaning {
        Meaning::Unit(_) if matches!(prev, Some(P::Unit(_) | P::Target(_) | P::Percent)) => {
            drop(C::Unit)
        }
        Meaning::Unit(u) if prev_value => keep(P::Unit(u), C::Unit),
        Meaning::Unit(u) if next_number => keep(P::UnitPrefix(u), C::Unit),
        Meaning::Currency(c) if prev_value => keep(P::CurrencySuffix(c), C::Currency),
        Meaning::Currency(c) if next_value => keep(P::CurrencyPrefix(c), C::Currency),
        Meaning::Month(m) if m != 5 && matches!(prev, Some(P::Num(..))) => {
            keep(P::MonthSuffix(m), C::Keyword)
        }
        Meaning::Month(m) if matches!(context.next, Some(Tok::Num(..))) => {
            keep(P::MonthPrefix(m), C::Keyword)
        }
        Meaning::Scale(n) if matches!(prev, Some(P::Num(..))) => keep(P::Scale(n), C::Number),
        Meaning::Percent if prev_value => keep(P::Percent, C::Operator),
        Meaning::Pct(op)
            if next_value
                && if op.needs_percent_left() {
                    matches!(prev, Some(P::Percent | P::Var(_) | P::RParen))
                } else {
                    prev_value
                } =>
        {
            keep(P::Pct(op), C::Keyword)
        }
        Meaning::Conversion if prev_value => {
            if next_is_target(context.next) {
                keep(P::Conv, C::Keyword)
            } else if matches!(context.adjacent, Some(Tok::Ident)) {
                fail(true, C::Keyword)
            } else {
                drop(C::Keyword)
            }
        }
        Meaning::GmtOffset if prev.is_some_and(P::is_time_like) => drop(C::Keyword),
        Meaning::GmtOffset => fail(false, C::Keyword),
        Meaning::Format(_) if prev_value => drop(C::Keyword),
        Meaning::Format(_) => fail(false, C::Keyword),
        Meaning::Plus if prev_value && next_value => keep(P::Op(BinOp::Add), C::Operator),
        Meaning::Minus if prev_value && next_value => keep(P::Op(BinOp::Sub), C::Operator),
        Meaning::Times if prev_value && next_value => keep(P::Op(BinOp::Mul), C::Operator),
        Meaning::Divide if prev_value && next_value => keep(P::Op(BinOp::Div), C::Operator),
        Meaning::Mod if prev_value && next_value => keep(P::Op(BinOp::Mod), C::Operator),
        Meaning::Xor if prev_value && next_value => keep(P::Op(BinOp::Xor), C::Operator),
        Meaning::Func(f) if next_value => keep(P::Func(f), C::Function),
        Meaning::Func(_) => fail(false, C::Function),
        Meaning::Pi => keep(P::Pi, C::Keyword),
        Meaning::E => keep(P::E, C::Keyword),
        Meaning::Sum => keep(P::Sum, C::Keyword),
        Meaning::Avg => keep(P::Avg, C::Keyword),
        Meaning::Prev => keep(P::Prev, C::Keyword),
        Meaning::Today => keep(P::Date(DateWord::Today), C::Keyword),
        Meaning::Tomorrow => keep(P::Date(DateWord::Tomorrow), C::Keyword),
        Meaning::Yesterday => keep(P::Date(DateWord::Yesterday), C::Keyword),
        Meaning::Now => keep(P::Now, C::Keyword),
        _ => None,
    }
}

/// Whether the next lexed token carries a valid conversion target.
fn next_is_target(next: Option<&Tok>) -> bool {
    matches!(next, Some(Tok::Phrase(ms)) if ms.iter().any(|m| as_target(*m).is_some()))
}

/// Return the highlight class for the given conversion target.
fn target_class(target: Target) -> TokenClass {
    match target {
        Target::Unit(_) => TokenClass::Unit,
        Target::Currency(_) => TokenClass::Currency,
        Target::Percent => TokenClass::Operator,
        _ => TokenClass::Keyword,
    }
}

/// Numi's priorities (§2.2-2.3) as binding powers: 100 → 10, 200 → 20,
/// 300 → 30. Ties go to the leftmost operator, so every operator is
/// left-associative, `^` included. Unary minus (priority 1000) binds
/// tightest: `-2^2` = 4.
const BP_ADD: (u8, u8) = (10, 11);
const BP_MUL: (u8, u8) = (20, 21);
const BP_POW: (u8, u8) = (30, 31);
const BP_CONVERT: u8 = 30;
const BP_UNARY: u8 = 40;
const BP_POSTFIX: u8 = 50;

/// Return the left and right binding powers of an infix token, if it is infix.
fn infix_bp(p: &P) -> Option<(u8, u8)> {
    Some(match p {
        P::Op(BinOp::Add | BinOp::Sub) | P::Pct(_) => BP_ADD,
        P::Op(
            BinOp::Mul
            | BinOp::Div
            | BinOp::Mod
            | BinOp::And
            | BinOp::Or
            | BinOp::Xor
            | BinOp::Shl
            | BinOp::Shr,
        ) => BP_MUL,
        P::Op(BinOp::Pow) => BP_POW,
        _ => return None,
    })
}

/// Whether the token is a postfix operator.
fn is_postfix(p: &P) -> bool {
    matches!(
        p,
        P::Square
            | P::Cube
            | P::Unit(_)
            | P::CurrencySuffix(_)
            | P::Scale(_)
            | P::Percent
            | P::Meridiem(_)
            | P::Zone(_)
            | P::MonthSuffix(_)
    )
}

/// Maximum recursive nesting of the Pratt parser.
const MAX_PARSER_NESTING: usize = 192;

/// Maximum tree depth during recursive evaluation and destruction.
const MAX_TREE_DEPTH: usize = 192;

/// Maximum operands in a flat, left-associative sum.
const MAX_ADDENDS: usize = 5_000;

#[derive(Debug)]
pub enum ParseError {
    Syntax,
    Limit,
}

/// Return the expression for a line's resolved tokens.
///
/// # Errors
/// Returns a syntax error for incomplete or unrecognized input and a limit
/// error for excessive nesting, tree depth, or sum length.
pub fn parse(tokens: Vec<P>) -> Result<Expr, ParseError> {
    let mut parser = Parser { tokens, pos: 0 };
    let parsed = parser.expr(0, 1)?;
    (parser.pos == parser.tokens.len())
        .then_some(parsed.expr)
        .ok_or(ParseError::Syntax)
}

struct Parsed {
    expr: Expr,
    depth: usize,
}

impl Parsed {
    /// Keep a parsed expression of the supplied depth if it fits the tree limit.
    ///
    /// # Errors
    /// Returns a limit error when the supplied tree is too deep.
    fn bounded(expr: Expr, depth: usize) -> Result<Self, ParseError> {
        (depth <= MAX_TREE_DEPTH)
            .then_some(Self { expr, depth })
            .ok_or(ParseError::Limit)
    }

    /// Combine the operands with the infix token within the tree and sum limits.
    /// Addition and subtraction keep their left-to-right order in a flat list.
    ///
    /// # Errors
    /// Returns an error for an unsupported token or when a limit is exceeded.
    fn infix(self, token: P, rhs: Self) -> Result<Self, ParseError> {
        let depth = self.depth.max(rhs.depth) + 1;
        match (token, self.expr) {
            (P::Op(op @ (BinOp::Add | BinOp::Sub)), Expr::Add(mut terms)) => {
                if terms.len() >= MAX_ADDENDS {
                    return Err(ParseError::Limit);
                }
                terms.push((op, rhs.expr));
                Self::bounded(Expr::Add(terms), self.depth.max(rhs.depth + 1))
            }
            (P::Op(op @ (BinOp::Add | BinOp::Sub)), lhs) => {
                Self::bounded(Expr::Add(vec![(BinOp::Add, lhs), (op, rhs.expr)]), depth)
            }
            (P::Op(op), lhs) => {
                Self::bounded(Expr::Bin(op, Box::new(lhs), Box::new(rhs.expr)), depth)
            }
            (P::Pct(op), lhs) => {
                Self::bounded(Expr::Pct(op, Box::new(lhs), Box::new(rhs.expr)), depth)
            }
            _ => Err(ParseError::Syntax),
        }
    }
}

struct Parser {
    tokens: Vec<P>,
    pos: usize,
}

impl Parser {
    /// Borrow the next parser token without advancing.
    fn peek(&self) -> Option<&P> {
        self.tokens.get(self.pos)
    }

    /// Borrow the parser token at the given offset from the current cursor.
    fn peek_at(&self, offset: usize) -> Option<&P> {
        self.tokens.get(self.pos + offset)
    }

    /// Advance the cursor and return the token at its old position, if any.
    fn next(&mut self) -> Option<P> {
        let p = self.tokens.get(self.pos).cloned();
        self.pos += 1;
        p
    }

    /// Parse an expression at the given nesting and minimum binding power.
    /// A trailing infix operator is dropped. Juxtaposed groups multiply,
    /// consecutive unit quantities add, and other extra operands are ignored.
    ///
    /// # Errors
    /// Returns a syntax or limit error if the expression cannot be parsed.
    fn expr(&mut self, min_bp: u8, nesting: usize) -> Result<Parsed, ParseError> {
        let mut lhs = self.prefix(nesting)?;
        while let Some(p) = self.peek().cloned() {
            if is_postfix(&p) {
                if BP_POSTFIX < min_bp {
                    break;
                }
                self.pos += 1;
                lhs = Parsed::bounded(postfix(lhs.expr, p), lhs.depth + 1)?;
            } else if p == P::Conv {
                if BP_CONVERT < min_bp {
                    break;
                }
                self.pos += 1;
                let Some(P::Target(target)) = self.next() else {
                    return Err(ParseError::Syntax);
                };
                lhs = Parsed::bounded(Expr::Convert(Box::new(lhs.expr), target), lhs.depth + 1)?;
            } else if let Some((left, right)) = infix_bp(&p) {
                if left < min_bp {
                    break;
                }
                self.pos += 1;
                if self.peek().is_none() {
                    break;
                }
                let rhs = self.expr(right, nesting + 1)?;
                lhs = lhs.infix(p, rhs)?;
            } else if BP_POSTFIX < min_bp {
                break;
            } else if p == P::LParen {
                let group = self.prefix(nesting + 1)?;
                lhs = lhs.infix(P::Op(BinOp::Mul), group)?;
            } else if self.implicit_addition_ahead() {
                let rhs = self.expr(BP_POSTFIX, nesting + 1)?;
                lhs = lhs.infix(P::Op(BinOp::Add), rhs)?;
            } else if p.starts_operand() {
                self.expr(BP_POSTFIX, nesting + 1)?;
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    /// Whether a parsed unit is followed by a number with a unit.
    fn implicit_addition_ahead(&self) -> bool {
        let after_unit = self
            .pos
            .checked_sub(1)
            .and_then(|i| self.tokens.get(i))
            .is_some_and(|p| matches!(p, P::Unit(_)));
        after_unit
            && matches!(self.peek(), Some(P::Num(..)))
            && matches!(self.peek_at(1), Some(P::Unit(_)))
    }

    /// Parse a value at the cursor and given nesting, if one is present.
    /// Non-unary operators with no left operand are ignored (§2.3 [oracle]).
    /// A parenthesized sequence keeps its first value. A minus sign can precede
    /// a currency prefix (`-$5`), while a currency prefix before minus fails.
    ///
    /// # Errors
    /// Returns a syntax or limit error if the expression cannot be parsed.
    fn prefix(&mut self, nesting: usize) -> Result<Parsed, ParseError> {
        if nesting > MAX_PARSER_NESTING {
            return Err(ParseError::Limit);
        }
        while matches!(self.peek(), Some(P::Op(op)) if !matches!(op, BinOp::Add | BinOp::Sub))
            || matches!(self.peek(), Some(P::Pct(_)))
        {
            self.pos += 1;
        }
        let expr = match self.next().ok_or(ParseError::Syntax)? {
            P::Num(n, fmt) => Expr::Num(n, fmt),
            P::Clock {
                hour,
                minute,
                second,
                padded,
            } => Expr::Clock {
                hour,
                minute,
                second,
                padded,
            },
            P::Var(name) => Expr::Var(name),
            P::Pi => Expr::Pi,
            P::E => Expr::E,
            P::Prev => Expr::Prev,
            P::Sum => Expr::Sum,
            P::Avg => Expr::Avg,
            P::Date(word) => Expr::Date(word),
            P::Now => Expr::Now(None),
            P::Zone(tz) if self.peek() == Some(&P::Now) => {
                self.pos += 1;
                Expr::Now(Some(tz))
            }
            P::Op(BinOp::Sub) => return self.negation(nesting + 1),
            P::Op(BinOp::Add) => return self.expr(BP_UNARY, nesting + 1),
            P::LParen => {
                let inner = self.expr(0, nesting + 1)?;
                while self.peek() == Some(&P::Sep) {
                    self.pos += 1;
                    self.expr(0, nesting + 1)?;
                }
                if self.next().ok_or(ParseError::Syntax)? != P::RParen {
                    return Err(ParseError::Syntax);
                }
                return Ok(inner);
            }
            P::CurrencyPrefix(_) if self.peek() == Some(&P::Op(BinOp::Sub)) => {
                return Err(ParseError::Syntax);
            }
            P::CurrencyPrefix(c) => {
                let inner = self.expr(BP_POSTFIX, nesting + 1)?;
                return Parsed::bounded(Expr::Currency(Box::new(inner.expr), c), inner.depth + 1);
            }
            P::UnitPrefix(u) => {
                let inner = self.expr(BP_POSTFIX, nesting + 1)?;
                return Parsed::bounded(Expr::Unit(Box::new(inner.expr), u), inner.depth + 1);
            }
            P::MonthPrefix(month) => match self.next().ok_or(ParseError::Syntax)? {
                P::Num(n, fmt) => {
                    return Parsed::bounded(Expr::Day(Box::new(Expr::Num(n, fmt)), month), 2);
                }
                _ => return Err(ParseError::Syntax),
            },
            P::Func(f) => return self.call(f, nesting + 1),
            _ => return Err(ParseError::Syntax),
        };
        Ok(Parsed { expr, depth: 1 })
    }

    /// Parse a negated expression after a unary minus at the given nesting.
    /// Consecutive minus signs directly before a number negate once (`--5`
    /// is `-5`), but
    /// `-(-5)` is `5` (§2.3 [oracle]).
    ///
    /// # Errors
    /// Returns a syntax or limit error if the expression cannot be parsed.
    fn negation(&mut self, nesting: usize) -> Result<Parsed, ParseError> {
        let mut extra = 0;
        while self.peek() == Some(&P::Op(BinOp::Sub)) {
            self.pos += 1;
            extra += 1;
        }
        let repetitions = if matches!(self.peek(), Some(P::Num(..))) {
            1
        } else {
            extra + 1
        };
        let mut parsed = self.expr(BP_UNARY, nesting)?;
        for _ in 0..repetitions {
            parsed = Parsed::bounded(Expr::Neg(Box::new(parsed.expr)), parsed.depth + 1)?;
        }
        Ok(parsed)
    }

    /// Parse a call to the given function at the supplied argument nesting.
    /// A minus sign without parentheses fails (`abs -5`). A second `log`
    /// or `root` argument must be in parentheses (§9 [oracle]).
    ///
    /// # Errors
    /// Returns a syntax or limit error if the expression cannot be parsed.
    fn call(&mut self, func: Func, nesting: usize) -> Result<Parsed, ParseError> {
        let two_part = matches!(func, Func::Log | Func::Root);
        let mut args = if self.peek() == Some(&P::LParen) {
            self.pos += 1;
            self.arguments(nesting)?
        } else if self.peek() == Some(&P::Op(BinOp::Sub)) {
            return Err(ParseError::Syntax);
        } else if two_part {
            vec![self.prefix(nesting)?]
        } else {
            vec![self.expr(BP_UNARY, nesting)?]
        };
        if two_part && args.len() == 1 && self.peek() == Some(&P::LParen) {
            self.pos += 1;
            args.extend(self.arguments(nesting)?);
        }
        let depth = args.iter().map(|arg| arg.depth).max().unwrap_or(0) + 1;
        Parsed::bounded(
            Expr::Call(func, args.into_iter().map(|arg| arg.expr).collect()),
            depth,
        )
    }

    /// Parse arguments at the given nesting, up to the required closing `)`.
    ///
    /// # Errors
    /// Returns a syntax or limit error if the expression cannot be parsed.
    fn arguments(&mut self, nesting: usize) -> Result<Vec<Parsed>, ParseError> {
        let mut args = Vec::new();
        if self.peek() == Some(&P::RParen) {
            self.pos += 1;
            return Ok(args);
        }
        loop {
            args.push(self.expr(0, nesting)?);
            match self.next().ok_or(ParseError::Syntax)? {
                P::Sep => continue,
                P::RParen => return Ok(args),
                _ => return Err(ParseError::Syntax),
            }
        }
    }
}

/// Apply the given postfix token to the left expression and return the result.
fn postfix(lhs: Expr, p: P) -> Expr {
    let lhs = Box::new(lhs);
    match p {
        P::Square => Expr::Bin(
            BinOp::Pow,
            lhs,
            Box::new(Expr::Num(Num::int(2), NumFmt::Decimal)),
        ),
        P::Cube => Expr::Bin(
            BinOp::Pow,
            lhs,
            Box::new(Expr::Num(Num::int(3), NumFmt::Decimal)),
        ),
        P::Unit(u) => Expr::Unit(lhs, u),
        P::CurrencySuffix(c) => Expr::Currency(lhs, c),
        P::Scale(n) => Expr::Scale(lhs, n),
        P::Percent => Expr::Percent(lhs),
        P::Meridiem(pm) => Expr::Meridiem(lhs, pm),
        P::Zone(tz) => Expr::InZone(lhs, tz),
        P::MonthSuffix(month) => Expr::Day(lhs, month),
        _ => *lhs,
    }
}
