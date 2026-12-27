//! A document, line by line (§5): headers, labels, comments, variables,
//! `prev`, `sum`/`avg` blocks and the grand total.
//!
//! Every line's result (or its absence) feeds the next: `prev` is the line
//! directly above, `sum` folds the consecutive results above it, and the grand
//! total adds every result up (§5 [oracle]). A line whose calculation fails
//! (NaN), or a result the total cannot add,
//! empties the grand total for the rest of the document; a line Numi gives
//! an empty value (`log 100`, `5 m in foo`) resets a running total; blank,
//! comment and unparsable lines leave it alone.
//!
//! Variable names ignore case and may contain spaces (`Total cost = 5`,
//! then `total cost * 2`).

use std::collections::HashMap;

use crate::eval::{Scope, eval, quantity, unit_ref};
use crate::ext::ExtFunction;
use crate::lexer::{NumberStyle, Sym, Tok, Token, lex, normalize_name};
use crate::num::Num;
use crate::parser::{BinOp, Expr, P, ParseError, parse, resolve};
use crate::units::{Dim, EmLength, Factor, UnitEnv, UnitTable};
use crate::value::{Eval, Unit, Value, fail};
use crate::vocab::{Meaning, Vocab};
use crate::{Config, EvalContext, LineKind, LineResult, Rates, Span, TokenClass};

/// CSS defaults before a document sets `ppi` or `em` (§1.5).
pub const DEFAULT_ENV: UnitEnv = UnitEnv {
    ppi: Num::Float(96.0),
    em: EmLength::Pixels(Num::Float(16.0)),
};
/// The molar gas constant, Numi's `r`.
const GAS_CONSTANT: &str = "8.3144598";

pub struct Inputs<'a> {
    pub config: &'a Config,
    pub rates: &'a Rates,
    pub vocab: &'a Vocab,
    pub ctx: &'a EvalContext,
    /// Extension variables, already resolved.
    pub globals: Vec<(String, Value)>,
    pub functions: &'a [ExtFunction],
}

/// Per-line results plus the running grand total.
pub struct Outcome {
    pub lines: Vec<LineResult>,
    pub grand_total: Option<Value>,
}

/// What a line does to the blocks and the grand total.
#[derive(Debug, Clone, Copy)]
enum Effect {
    Value(Value),
    /// No value at all: blank, comment, header, unparsable text.
    Skip,
    /// Numi's empty value: the grand total starts over.
    Reset,
    /// NaN: the grand total stays empty.
    Break,
}

/// The running grand total.
#[derive(Debug, Clone, Copy)]
enum Total {
    Empty,
    Sum(Value),
    /// A line failed or could not be added: Numi's NaN.
    Broken,
}

/// What carries from one line to the next.
#[derive(Debug)]
struct State {
    vars: HashMap<String, Value>,
    /// The keys of `vars`, for the lexer.
    names: Vec<String>,
    block: Vec<Value>,
    block_sum: Option<Eval<Value>>,
    prev: Option<Value>,
    env: UnitEnv,
    grand_total: Total,
}

/// Evaluate a document using the given settings and runtime inputs, returning line results and the grand total.
pub fn evaluate(document: &str, inputs: &Inputs<'_>) -> Outcome {
    let default_ppi = setting(inputs.config.ppi);
    let mut vars: HashMap<String, Value> = HashMap::new();
    vars.insert("r".into(), Value::plain(Num::exact(GAS_CONSTANT)));
    vars.extend(
        inputs
            .globals
            .iter()
            .map(|(name, value)| (normalize_name(name), *value)),
    );
    let ppi = vars
        .get("ppi")
        .and_then(|value| validated_ppi(*value).ok())
        .unwrap_or(default_ppi);
    vars.insert("ppi".into(), Value::plain(ppi));
    let mut env = UnitEnv {
        ppi,
        em: EmLength::Pixels(setting(inputs.config.em_px)),
    };
    if let Some(em) = vars
        .remove("em")
        .and_then(|value| em_length(value, env, inputs.vocab))
    {
        env.em = em;
    }
    let names = vars.keys().cloned().collect();
    let mut state = State {
        vars,
        names,
        block: Vec::new(),
        block_sum: None,
        prev: None,
        env,
        grand_total: Total::Empty,
    };
    let lines = document
        .split('\n')
        .enumerate()
        .map(|(index, original)| {
            let line = if index == 0 {
                original.strip_prefix('\u{feff}').unwrap_or(original)
            } else {
                original
            };
            let offset = original.len() - line.len();
            let env_before_line = state.env;
            let (mut result, effect) =
                evaluate_line(line.strip_suffix('\r').unwrap_or(line), inputs, &mut state);
            result.spans = result
                .spans
                .into_iter()
                .map(|span| Span {
                    range: span.range.start + offset..span.range.end + offset,
                    ..span
                })
                .collect();
            state.prev = None;
            if !matches!(effect, Effect::Value(_)) {
                state.block.clear();
                state.block_sum = None;
            }
            match effect {
                Effect::Value(value) => {
                    if state.env != env_before_line {
                        rebuild_block_sum(&mut state, inputs);
                    }
                    state.block_sum = Some(add_to_block_sum(
                        state.block_sum,
                        value,
                        &scope(inputs, &state),
                    ));
                    state.block.push(value);
                    add_to_total(&mut state, value, inputs);
                    state.prev = Some(value);
                }
                Effect::Skip => {}
                Effect::Reset if !matches!(state.grand_total, Total::Broken) => {
                    state.grand_total = Total::Empty;
                }
                Effect::Reset => {}
                Effect::Break => state.grand_total = Total::Broken,
            }
            result
        })
        .collect();
    Outcome {
        lines,
        grand_total: match state.grand_total {
            Total::Sum(value) => Some(value),
            Total::Empty | Total::Broken => None,
        },
    }
}

/// Convert a configured floating-point setting to the closest available decimal representation.
fn setting(value: f64) -> Num {
    Num::parse(&value.to_string()).unwrap_or(Num::Float(value))
}

/// Borrow runtime inputs and document state to construct the evaluation scope for this line.
fn scope<'a>(inputs: &'a Inputs<'_>, state: &'a State) -> Scope<'a> {
    Scope {
        rates: inputs.rates,
        vocab: inputs.vocab,
        ctx: inputs.ctx,
        vars: &state.vars,
        prev: state.prev.as_ref(),
        block_sum: state.block_sum,
        block_count: state.block.len(),
        env: state.env,
        functions: inputs.functions,
    }
}

/// Fold a value into the block sum using the scope's conversions.
///
/// # Errors
///
/// Returns a previous or new addition error for an incompatible block.
fn add_to_block_sum(sum: Option<Eval<Value>>, value: Value, scope: &Scope<'_>) -> Eval<Value> {
    match sum {
        Some(sum) => crate::eval::binary(BinOp::Add, sum?, value, scope),
        None => Ok(value),
    }
}

/// Recompute the document's block sum with the current CSS settings
/// and runtime inputs, preserving the original order of addition.
fn rebuild_block_sum(state: &mut State, inputs: &Inputs<'_>) {
    let scope = scope(inputs, state);
    state.block_sum = state
        .block
        .iter()
        .try_fold(None, |sum: Option<Value>, &value| {
            add_to_block_sum(sum.map(Ok), value, &scope).map(Some)
        })
        .transpose();
}

/// Add this line's value to the document grand total under the current inputs.
/// An incompatible result breaks the grand total (§5 [oracle]).
fn add_to_total(state: &mut State, value: Value, inputs: &Inputs<'_>) {
    state.grand_total = match state.grand_total {
        Total::Empty => Total::Sum(value),
        Total::Sum(total) => crate::eval::binary(BinOp::Add, total, value, &scope(inputs, state))
            .map_or(Total::Broken, Total::Sum),
        Total::Broken => Total::Broken,
    };
}

/// Return a line without a value together with its kind, highlights, and document effect.
fn result(kind: LineKind, spans: Vec<Span>, effect: Effect) -> (LineResult, Effect) {
    (
        LineResult {
            kind,
            display: None,
            spans,
        },
        effect,
    )
}

/// Evaluate the line using the inputs and document state, applying any
/// assignment and returning the line result and its document effect.
/// A bare `prev` with nothing above leaves the grand total alone (§5 [oracle]).
/// An out-of-range literal alone among free text is a note.
fn evaluate_line(line: &str, inputs: &Inputs<'_>, state: &mut State) -> (LineResult, Effect) {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return result(LineKind::Empty, Vec::new(), Effect::Skip);
    }
    let lead = line.len() - line.trim_start().len();
    if trimmed.starts_with('#') {
        let span = Span {
            range: lead..line.trim_end().len(),
            class: TokenClass::Header,
        };
        return result(LineKind::Header, vec![span], Effect::Skip);
    }
    let mut spans = Vec::new();
    let style = NumberStyle {
        decimal: inputs.config.decimal_separator,
        grouping: inputs.config.grouping_separator,
    };
    let mut tokens = lex(line, 0, inputs.vocab, style, &state.names);
    if let Some(end) = label_end(line, &tokens) {
        spans.push(Span {
            range: lead..end,
            class: TokenClass::Label,
        });
        tokens = lex(line, end, inputs.vocab, style, &state.names);
    }
    let assignment = split_assignment(line, &tokens);
    let body = &tokens[assignment.as_ref().map_or(0, |a| a.operator + 1)..];
    let (resolved, classes) = resolve(body);
    if let Some(a) = &assignment {
        let name_span = tokens[0].span.start..tokens[a.operator - 1].span.end;
        spans.push(Span {
            range: name_span,
            class: TokenClass::Variable,
        });
        spans.push(Span {
            range: tokens[a.operator].span.clone(),
            class: TokenClass::Operator,
        });
    }
    spans.extend(body.iter().zip(classes).map(|(t, class)| Span {
        range: t.span.clone(),
        class,
    }));
    if resolved.is_empty() {
        return result(LineKind::Comment, spans, Effect::Skip);
    }
    let resets = resolved
        .iter()
        .any(|p| matches!(p, P::Fail { resets: true }));
    if body
        .iter()
        .any(|token| matches!(token.tok, Tok::InvalidNumber))
    {
        if assignment.is_none()
            && resolved.len() == 1
            && body.iter().any(|token| matches!(token.tok, Tok::Ident))
            && !body.windows(2).any(|pair| {
                matches!(
                    (&pair[0].tok, &pair[1].tok),
                    (Tok::InvalidNumber, Tok::Phrase(meanings))
                        | (Tok::Phrase(meanings), Tok::InvalidNumber)
                        if meanings.iter().any(|m| matches!(m, Meaning::Currency(_) | Meaning::Unit(_)))
                )
            })
        {
            return result(LineKind::Comment, spans, Effect::Skip);
        }
        return result(LineKind::Error, spans, Effect::Break);
    }
    let expr = match parse(resolved) {
        Ok(expr) => expr,
        Err(ParseError::Limit) => return result(LineKind::Error, spans, Effect::Break),
        Err(ParseError::Syntax) => {
            let effect = if resets { Effect::Reset } else { Effect::Skip };
            return result(LineKind::Comment, spans, effect);
        }
    };
    let outcome = eval(&expr, &scope(inputs, state)).and_then(|value| {
        if let Some(name) = assignment.and_then(|a| a.name) {
            assign(state, name, value, inputs.vocab)?;
        }
        Ok(value)
    });
    match outcome {
        Ok(value) => {
            let line_result = LineResult {
                kind: LineKind::Value,
                display: Some(value.display(inputs.vocab, inputs.config, inputs.ctx)),
                spans,
            };
            (line_result, Effect::Value(value))
        }
        Err(_) if expr == Expr::Prev && state.prev.is_none() => {
            result(LineKind::Comment, spans, Effect::Skip)
        }
        Err(e) if e.empty => result(LineKind::Error, spans, Effect::Reset),
        Err(_) => result(LineKind::Error, spans, Effect::Break),
    }
}

/// Return the position after the last label colon using the line's tokens
/// to exclude valid clocks, quoted text and trailing comments (§2.1).
fn label_end(line: &str, tokens: &[Token]) -> Option<usize> {
    let mut ignored = tokens
        .iter()
        .filter_map(|token| match &token.tok {
            Tok::Time(_) | Tok::Comment => Some(token.span.clone()),
            Tok::Phrase(meanings) if meanings.contains(&Meaning::GmtOffset) => {
                let start = token.span.start;
                let end = start + line[token.span.clone()].trim_end_matches(':').len();
                Some(start..end)
            }
            _ => None,
        })
        .peekable();
    let mut colon = None;
    for (index, _) in line.match_indices(':') {
        while ignored.peek().is_some_and(|span| span.end <= index) {
            ignored.next();
        }
        if !ignored.peek().is_some_and(|span| span.contains(&index)) {
            colon = Some(index);
        }
    }
    let colon = colon?;
    line[..colon]
        .chars()
        .any(char::is_alphanumeric)
        .then_some(colon + 1)
}

/// `name = …`: where the assignment operator is, and the variable name
/// if it is one Numi stores (letters, digits, `_` and spaces, with at least
/// one letter or `_`). The line shows the right-hand side either way:
/// `5 = 3` shows 3 (§5 [oracle]).
struct Assignment {
    operator: usize,
    name: Option<String>,
}

/// Find the assignment operator among the line tokens and return its
/// index and normalized variable name, when the name is valid.
fn split_assignment(line: &str, tokens: &[Token]) -> Option<Assignment> {
    let operator = tokens.iter().position(|t| match &t.tok {
        Tok::Sym(Sym::Assign) => true,
        Tok::Phrase(meanings) => meanings.contains(&Meaning::Assign),
        _ => false,
    })?;
    if operator == 0 || operator + 1 >= tokens.len() {
        return None;
    }
    let text = &line[tokens[0].span.start..tokens[operator - 1].span.end];
    let valid = text
        .chars()
        .all(|c| c.is_alphanumeric() || c == '_' || c.is_whitespace())
        && text.chars().any(|c| c.is_alphabetic() || c == '_');
    Some(Assignment {
        operator,
        name: valid.then(|| normalize_name(text)),
    })
}

/// Assign a named value to the document state using its vocabulary.
/// `em` updates the CSS length without shadowing the unit. An invalid
/// `ppi` returns an error and preserves the previous setting.
///
/// # Errors
///
/// Returns an error when `ppi` is assigned a non-positive, non-finite,
/// or unit-bearing value.
fn assign(state: &mut State, name: String, value: Value, vocab: &Vocab) -> Eval<()> {
    match name.as_str() {
        "em" => {
            if let Some(em) = em_length(value, state.env, vocab) {
                state.env.em = em;
            }
        }
        "ppi" => {
            state.env.ppi = validated_ppi(value)?;
            store(state, name, value);
        }
        _ => store(state, name, value),
    }
    Ok(())
}

/// Return the numeric PPI for a positive finite unitless value.
///
/// # Errors
/// Returns a line error for any other value.
fn validated_ppi(value: Value) -> Eval<Num> {
    let q = quantity(value)?;
    if q.unit != Unit::None || q.n.is_negative() || q.n.is_zero() || !q.n.is_finite() {
        return fail();
    }
    Ok(q.n)
}

/// Store the named value and add a new name to the document's lexer lookup list.
fn store(state: &mut State, name: String, value: Value) {
    if !state.vars.contains_key(&name) {
        state.names.push(name.clone());
    }
    state.vars.insert(name, value);
}

/// Interpret a CSS size using the document's settings and vocabulary.
/// Bare numbers and pixels track PPI. Physical lengths convert to metres,
/// and a size expressed in em scales the previous size in its own basis.
fn em_length(value: Value, env: UnitEnv, vocab: &Vocab) -> Option<EmLength> {
    let q = quantity(value).ok()?;
    match q.unit {
        Unit::None => Some(EmLength::Pixels(q.n)),
        Unit::Phys(u) if vocab.dim(u) == Dim::Length => match vocab.unit_def(u).factor {
            Factor::Pixel => Some(EmLength::Pixels(q.n)),
            Factor::Em => Some(env.em.scale(q.n)),
            Factor::Ratio(_) => vocab
                .convert(q.n, u, unit_ref(vocab, "meter")?, env)
                .map(EmLength::Metres),
        },
        _ => None,
    }
}
