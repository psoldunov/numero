//! The runtime half of [`Vocab`]: Numi-style unit ids, extension units
//! and functions.

use crate::ext::ExtensionError;
use crate::lexer::{starts_number, symbol};
use crate::num::Num;
use crate::units::{Dim, Factor, PREFIXES, Prefixes, UnitDef, UnitRef, UnitTable, unit_index};
use crate::vocab::{Func, Meaning, Vocab, english, is_case_sensitive, split_variants};

impl Vocab {
    /// Numi-style unit id: `m`, `km`, `m2`, `foot3`, `GiB`, `USD`.
    pub fn unit_id(&self, unit: UnitRef) -> String {
        let def = self.unit_def(unit);
        let base = if def.id == "meter" {
            "m".to_string()
        } else {
            def.id.clone()
        };
        let prefixed = match unit.prefix() {
            Some(prefix) => {
                let english = english();
                let symbol = english
                    .prefix_symbols
                    .get(usize::from(unit.prefix.unwrap_or(0)))
                    .cloned()
                    .unwrap_or_default();
                let unit_symbol = english
                    .unit_symbols
                    .get(usize::from(unit.def))
                    .cloned()
                    .unwrap_or_default();
                if symbol.is_empty() {
                    format!("{}{base}", prefix.id)
                } else {
                    format!("{symbol}{unit_symbol}")
                }
            }
            None => base,
        };
        if unit.power > 1 {
            format!("{prefixed}{}", unit.power)
        } else {
            prefixed
        }
    }

    /// The unit or currency behind a Numi-style id (see [`Vocab::unit_id`]).
    pub fn unit_by_id(&self, id: &str) -> Option<UnitLike> {
        if id == "percent" || id == "%" {
            return Some(UnitLike::Percent);
        }
        if let Some(&code) = self.currency_index.get(id) {
            return Some(UnitLike::Currency(code));
        }
        if let Some(unit) = self.unpowered_by_id(id) {
            return Some(UnitLike::Unit(unit));
        }
        let stem = id.strip_suffix(['2', '3'])?;
        let unit = self.unpowered_by_id(stem)?;
        let power = if id.ends_with('2') { 2 } else { 3 };
        self.unit_def(unit)
            .powers
            .then_some(UnitLike::Unit(unit.with_power(power)))
    }

    /// Looks up an exact unit ID, or a built-in prefixed ID, without
    /// interpreting trailing digits as powers.
    fn unpowered_by_id(&self, id: &str) -> Option<UnitRef> {
        let base = if id == "m" { "meter" } else { id };
        unit_index(&self.units, base)
            .map(UnitRef::plain)
            .or_else(|| Self::prefixed_by_id(id))
    }

    /// Resolves an English prefixed ID such as `km` or `kilometer` to its unit.
    fn prefixed_by_id(id: &str) -> Option<UnitRef> {
        let english = english();
        english.units.iter().enumerate().find_map(|(index, def)| {
            let format = &english.unit_symbols[index];
            PREFIXES
                .iter()
                .enumerate()
                .filter(|(_, p)| Self::prefix_allowed(def, p))
                .find_map(|(p, prefix)| {
                    let symbol = &english.prefix_symbols[p];
                    let by_symbol = !symbol.is_empty()
                        && id.strip_prefix(symbol.as_str()) == Some(format.as_str());
                    let by_name = id.strip_prefix(prefix.id) == Some(def.id.as_str());
                    (by_symbol || by_name).then(|| UnitRef {
                        prefix: u8::try_from(p).ok(),
                        ..UnitRef::plain(index)
                    })
                })
        })
    }

    /// Register an extension unit with the given ID, phrases, symbol and display
    /// format. The supplied factor is in the canonical unit of its dimension.
    ///
    /// # Errors
    ///
    /// Returns an error if a spelling already names a unit or extension function.
    pub fn add_unit(
        &mut self,
        id: &str,
        phrases: &str,
        symbol: Option<&str>,
        dim: Dim,
        factor: Num,
        format: &str,
    ) -> Result<(), ExtensionError> {
        let spellings = || split_variants(phrases).chain([id]).chain(symbol);
        for phrase in spellings() {
            let normalized = phrase.split_whitespace().collect::<Vec<_>>().join(" ");
            let sensitive = is_case_sensitive(phrase);
            if self.trie.conflicts(&normalized, sensitive, |meaning| {
                matches!(meaning, Meaning::Func(Func::Custom(_)))
            }) {
                return Err(ExtensionError::Invalid(
                    "unit phrase conflicts with function",
                ));
            }
            if self.trie.conflicts(&normalized, sensitive, |meaning| {
                matches!(meaning, Meaning::Unit(_))
            }) || matches!(self.unit_by_id(&normalized), Some(UnitLike::Unit(_)))
                || self
                    .trie
                    .longest_match(&normalized, 0)
                    .is_some_and(|matched| {
                        matched.end == normalized.len()
                            && matched
                                .meanings
                                .iter()
                                .any(|meaning| matches!(meaning, Meaning::Unit(_)))
                    })
            {
                return Err(ExtensionError::Invalid("unit phrase conflicts with unit"));
            }
        }
        self.units.push(UnitDef {
            id: id.to_string(),
            dim,
            factor: Factor::Ratio(factor),
            offset: Num::ZERO,
            prefixes: Prefixes::None,
            powers: false,
        });
        let format = if format.is_empty() {
            id.to_string()
        } else {
            format.to_string()
        };
        self.unit_symbols
            .push(symbol.map_or_else(|| format.clone(), str::to_string));
        self.unit_formats.push(format);
        let unit = UnitRef::plain(self.units.len() - 1);
        for phrase in spellings() {
            self.insert(phrase, Meaning::Unit(unit));
        }
        Ok(())
    }

    /// Register a function's ID and aliases at its engine-owned index.
    /// The decimal separator identifies otherwise unreachable numeric spellings.
    ///
    /// # Errors
    ///
    /// Returns an error for an empty ID or any spelling that conflicts with
    /// the vocabulary, built-in document variables or numeric literals.
    pub fn add_function(
        &mut self,
        index: u16,
        id: &str,
        phrases: &str,
        decimal_separator: char,
    ) -> Result<(), ExtensionError> {
        if id.trim().is_empty() {
            return Err(ExtensionError::Invalid("function id"));
        }
        let spellings: Vec<_> = [id]
            .into_iter()
            .chain(split_variants(phrases))
            .map(|phrase| phrase.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect();
        for (position, phrase) in spellings.iter().enumerate() {
            if self
                .trie
                .conflicts(phrase, is_case_sensitive(phrase), |_| true)
                || ["ppi", "em", "r"]
                    .iter()
                    .any(|name| phrase.eq_ignore_ascii_case(name))
                || ['.', ',', decimal_separator]
                    .into_iter()
                    .any(|separator| starts_number(phrase, separator))
                || symbol(phrase).is_some_and(|(_, len)| len == phrase.len())
            {
                return Err(ExtensionError::Invalid(if position == 0 {
                    "duplicate function id"
                } else {
                    "duplicate function phrase"
                }));
            }
        }
        for phrase in spellings {
            self.insert(&phrase, Meaning::Func(Func::Custom(index)));
        }
        Ok(())
    }
}

/// What a unit id names.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UnitLike {
    Unit(UnitRef),
    Currency(u16),
    Percent,
}
