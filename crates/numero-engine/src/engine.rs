//! [`Engine`]: settings, rates, locale and extensions, and the entry
//! points that evaluate a document.

use std::fmt;
use std::sync::Arc;

use crate::doc;
use crate::ext::{
    self, ExtFunction, ExtensionError, FunctionSpec, ScriptFunction, ScriptValue, UnitSpec,
};
use crate::num::Num;
use crate::units::{Dim, Factor, UnitTable};
use crate::value::Value;
use crate::vocab::{self, UnitLike, Vocab};
use crate::{Config, EvalContext, LineResult, Rates};

/// The engine: phrase and unit tables, rates, settings and extensions.
/// Cheap to clone; evaluation does not mutate it.
#[derive(Clone)]
pub struct Engine {
    config: Config,
    rates: Rates,
    locale: String,
    vocab: Arc<Vocab>,
    globals: Vec<(String, ScriptValue)>,
    units: Vec<UnitSpec>,
    functions: Vec<ExtFunction>,
}

/// A whole document's results and the bottom-bar total. An error line or
/// an incompatible addition clears the total.
#[derive(Debug, Clone, PartialEq)]
pub struct Evaluation {
    pub lines: Vec<LineResult>,
    pub grand_total: Option<String>,
}

impl fmt::Debug for Engine {
    /// Writes engine settings and registrations to the debug formatter.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Engine")
            .field("config", &self.config)
            .field("rates", &self.rates.per_usd.len())
            .field("locale", &self.locale)
            .field("globals", &self.globals)
            .field("units", &self.units)
            .field("functions", &self.functions)
            .finish()
    }
}

impl Default for Engine {
    /// Returns an English engine with default formatting.
    fn default() -> Self {
        Self::new(Config::default())
    }
}

impl Engine {
    /// Builds an English engine using the supplied configuration.
    pub fn new(config: Config) -> Self {
        Self {
            config,
            rates: Rates::default(),
            locale: "en".into(),
            vocab: vocab::english(),
            globals: Vec::new(),
            units: Vec::new(),
            functions: Vec::new(),
        }
    }

    /// Replaces the formatting and CSS settings with the given configuration.
    pub fn set_config(&mut self, config: Config) {
        self.config = config;
    }

    /// Replaces the exchange rates with the supplied table.
    pub fn set_rates(&mut self, rates: Rates) {
        self.rates = rates;
    }

    /// Accept phrases in `locale` as well as English, and format units the
    /// locale's way. Extension units and functions carry over.
    ///
    /// # Errors
    ///
    /// Returns an error for an unknown locale or an extension unit or function
    /// that cannot be registered in the new vocabulary. The engine is unchanged.
    pub fn set_locale(&mut self, locale: &str) -> Result<(), ExtensionError> {
        let base = vocab::for_locale(locale)
            .ok_or_else(|| ExtensionError::UnknownLocale(locale.into()))?;
        let mut next = Self {
            locale: locale.into(),
            vocab: base,
            units: Vec::new(),
            ..self.clone()
        };
        for unit in &self.units {
            next.add_unit(unit.clone())?;
        }
        for (index, function) in next.functions.iter().enumerate() {
            Arc::make_mut(&mut next.vocab).add_function(
                u16::try_from(index).unwrap_or(u16::MAX),
                &function.id,
                &function.phrases,
                next.config.decimal_separator,
            )?;
        }
        *self = next;
        Ok(())
    }

    /// `numi.setVariable`: a variable every document starts with. A
    /// document can still reassign it.
    pub fn set_global_variable(
        &mut self,
        name: &str,
        value: ScriptValue,
    ) -> Result<(), ExtensionError> {
        let valid_name = name.chars().next().is_some_and(char::is_alphabetic)
            && name.chars().all(|c| c.is_alphanumeric() || c == '_');
        if !valid_name {
            return Err(ExtensionError::Invalid("variable name"));
        }
        ext::to_value(&value, &self.vocab, chrono_tz::UTC)?;
        self.globals.retain(|(existing, _)| existing != name);
        self.globals.push((name.to_string(), value));
        Ok(())
    }

    /// `numi.addUnit`: a unit defined as `ratio` of an existing one
    /// (`horse` = 2.4 `m`). Temperatures, CSS units and currencies cannot
    /// be bases.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid or duplicate ID, an invalid ratio
    /// (including overflow when combined with the base ratio), or an unknown
    /// or unsupported base unit. A spelling cannot conflict with another
    /// unit or an extension function.
    pub fn add_unit(&mut self, spec: UnitSpec) -> Result<(), ExtensionError> {
        if spec.id.trim().is_empty() {
            return Err(ExtensionError::Invalid("unit id"));
        }
        if self.vocab.unit_by_id(&spec.id).is_some() || spec.id == ext::DATE_UNIT_ID {
            return Err(ExtensionError::Invalid("duplicate unit id"));
        }
        if !spec.ratio.is_finite() || spec.ratio <= 0.0 {
            return Err(ExtensionError::Invalid("unit ratio"));
        }
        let base = match self.vocab.unit_by_id(&spec.base_unit_id) {
            Some(UnitLike::Unit(unit)) => unit,
            Some(_) => return Err(ExtensionError::UnsupportedBase(spec.base_unit_id.clone())),
            None => return Err(ExtensionError::UnknownUnit(spec.base_unit_id.clone())),
        };
        let dim = self.vocab.dim(base);
        if matches!(self.vocab.unit_def(base).factor, Factor::Pixel | Factor::Em)
            || dim == Dim::Temperature
        {
            return Err(ExtensionError::UnsupportedBase(spec.base_unit_id.clone()));
        }
        let ratio = Num::parse(&spec.ratio.to_string()).unwrap_or(Num::Float(spec.ratio));
        let factor = self.vocab.ratio(base, doc::DEFAULT_ENV).mul(ratio);
        if !factor.is_finite() || factor.is_zero() || factor.is_negative() {
            return Err(ExtensionError::Invalid("unit ratio"));
        }
        let symbol = spec
            .international_symbol
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        Arc::make_mut(&mut self.vocab).add_unit(
            &spec.id,
            &spec.phrases,
            symbol,
            dim,
            factor,
            &spec.format,
        )?;
        self.units.push(spec);
        Ok(())
    }

    /// Registers the supplied script function under its ID and aliases, callable as `id(2; 3)`.
    ///
    /// # Errors
    ///
    /// Returns an error for an empty ID, a conflicting or numeric spelling,
    /// or a full function table.
    pub fn add_function(
        &mut self,
        spec: FunctionSpec,
        function: ScriptFunction,
    ) -> Result<(), ExtensionError> {
        let index = u16::try_from(self.functions.len())
            .map_err(|_| ExtensionError::Invalid("function table size"))?;
        let vocab = Arc::make_mut(&mut self.vocab);
        vocab.add_function(
            index,
            &spec.id,
            &spec.phrases,
            self.config.decimal_separator,
        )?;
        self.functions.push(ExtFunction {
            id: spec.id,
            phrases: spec.phrases,
            run: function,
        });
        Ok(())
    }

    /// Evaluate a whole document against the system clock and local zone.
    /// Returns exactly one result per `\n`-separated line.
    pub fn evaluate(&self, document: &str) -> Vec<LineResult> {
        self.evaluate_with(document, &EvalContext::system())
    }

    /// Evaluate a whole document against an explicit clock and zone.
    pub fn evaluate_with(&self, document: &str, ctx: &EvalContext) -> Vec<LineResult> {
        self.run(document, ctx).lines
    }

    /// Evaluate a document and also compute its grand total.
    pub fn evaluate_document(&self, document: &str, ctx: &EvalContext) -> Evaluation {
        let outcome = self.run(document, ctx);
        let total = outcome.grand_total;
        Evaluation {
            lines: outcome.lines,
            grand_total: total.map(|v| v.display(&self.vocab, &self.config, ctx)),
        }
    }

    /// Evaluates the document with the given clock and zone, returning lines and total.
    fn run(&self, document: &str, ctx: &EvalContext) -> doc::Outcome {
        let globals: Vec<(String, Value)> = self
            .globals
            .iter()
            .filter_map(|(name, value)| {
                Some((
                    name.clone(),
                    ext::to_value(value, &self.vocab, ctx.local_tz).ok()?,
                ))
            })
            .collect();
        let inputs = doc::Inputs {
            config: &self.config,
            rates: &self.rates,
            vocab: &self.vocab,
            ctx,
            globals,
            functions: &self.functions,
        };
        doc::evaluate(document, &inputs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks that a failed locale change preserves the engine and its extensions.
    #[test]
    fn failed_unit_replay_keeps_the_original_engine() {
        let mut engine = Engine::default();
        engine.set_locale("de").expect("German vocabulary");
        engine
            .add_unit(UnitSpec {
                id: "widget".into(),
                base_unit_id: "m".into(),
                ratio: 2.0,
                ..UnitSpec::default()
            })
            .expect("valid unit");
        engine
            .add_function(
                FunctionSpec {
                    id: "double".into(),
                    phrases: String::new(),
                },
                Arc::new(|values| Ok((values[0].number * 2.0).into())),
            )
            .expect("valid function");
        engine.units.push(UnitSpec {
            id: "unavailable".into(),
            base_unit_id: "missing".into(),
            ratio: 1.0,
            ..UnitSpec::default()
        });
        let context = EvalContext::system();
        let document = "2 plus 2\n2 widget in m\ndouble(3)";
        let original = engine.evaluate_document(document, &context);
        assert!(original.lines.iter().all(|line| line.display.is_some()));
        assert_eq!(
            engine.set_locale("ru"),
            Err(ExtensionError::UnknownUnit("missing".into()))
        );
        assert_eq!(engine.locale, "de");
        assert_eq!(engine.units.len(), 2);
        assert_eq!(engine.evaluate_document(document, &context), original);
    }
}
