//! The Help menu's calculations: a syntax guide and one sample per area,
//! in Numero's own words. Opening one adds it as a new calculation, which
//! the user may edit or delete like any other.

/// A sample calculation the Help menu offers. Its numbers have no fraction,
/// so it reads the same whichever character is the decimal separator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Sample {
    pub name: &'static str,
    pub text: &'static str,
}

/// What Help → Syntax Guide opens.
pub(crate) const SYNTAX_GUIDE: &str = "\
# Numero syntax guide
// Type on the left, read the answer on the right.
// A click on an answer copies it.

## Arithmetic
12 + 30 / 6
(3 + 4) * 2 ^ 3
17 mod 5

## Words work too
4 times 6 plus 2
100 divided by 8

## Units and currencies
3 ft in cm
65 mph in km/h
20 EUR in USD

## Percentages
15% of 80
200 + 10%
30 is what % of 120

## Variables
rate = 42 USD
rate * 8

## Totals
Rent: 1200
Food: 340
sum
// An empty line starts a new block for sum and average.

## Comments and labels
Groceries: 25 + 13 // labels end with a colon
\"quoted text is a comment too\"";

/// The samples, in the order the Help menu lists them.
pub(crate) const SAMPLES: [Sample; 7] = [
    Sample {
        name: "General",
        text: "\
# Weekend plans
Cinema: 2 * $14
Dinner: 63 EUR in USD
Taxi home: 18 + 15%
Bus pass: $25 - 10%
total",
    },
    Sample {
        name: "Conversion",
        text: "\
# Conversions
5 km in miles
180 cm in feet
2 cups in ml
350 °F in °C
2 TB in GB
90 minutes in hours",
    },
    Sample {
        name: "Sum",
        text: "\
# Groceries
Bread: 3
Cheese: 8
Apples: 4
sum

# Hardware store
Paint: 24
Brushes: 9
average",
    },
    Sample {
        name: "Dates",
        text: "\
# Dates and times
today
today + 3 weeks
tomorrow - 2 days
now in Tokyo
time in New York",
    },
    Sample {
        name: "Variables",
        text: "\
# Road trip
distance = 640 km
consumption = 7
fuel price = 2 EUR
litres = distance / 100 * consumption
litres * fuel price",
    },
    Sample {
        name: "Functions",
        text: "\
# Functions
sqrt(144)
round(23 / 3)
abs(-12)
sin(30)
log 10 (1000)
fact(6)",
    },
    Sample {
        name: "CSS",
        text: "\
# Design units
em = 18px
ppi = 132
3 em in px
24 pt in px
1 inch in px
320 px in em",
    },
];

#[cfg(test)]
mod tests {
    use numero_engine::{Config, Engine, LineKind, Rates};

    use super::*;

    /// Returns fixed USD and EUR rates.
    fn rates() -> Rates {
        let per_usd = [("USD", 1.), ("EUR", 0.92)]
            .into_iter()
            .map(|(code, rate)| (code.to_owned(), rate))
            .collect();
        Rates {
            per_usd,
            fetched_at: None,
        }
    }

    /// Evaluates `text` with fixed USD and EUR rates. Returns the index and text
    /// of each line that is an error.
    fn errors(text: &str) -> Vec<(usize, &str)> {
        let mut engine = Engine::new(Config::default());
        engine.set_rates(rates());
        let results = engine.evaluate(text);
        text.lines()
            .zip(results)
            .enumerate()
            .filter(|(_, (_, result))| result.kind == LineKind::Error)
            .map(|(index, (line, _))| (index, line))
            .collect()
    }

    #[test]
    fn every_sample_line_evaluates_without_an_error() {
        for sample in SAMPLES {
            assert_eq!(errors(sample.text), [], "sample {}", sample.name);
        }
        assert_eq!(errors(SYNTAX_GUIDE), []);
    }

    /// Returns what each line of `text` shows with `decimal` as the decimal
    /// separator and `grouping` between thousands, written back with a
    /// decimal point and comma grouping.
    fn shown(text: &str, decimal: char, grouping: char) -> Vec<Option<String>> {
        let mut engine = Engine::new(Config {
            decimal_separator: decimal,
            grouping_separator: Some(grouping),
            ..Config::default()
        });
        engine.set_rates(rates());
        engine
            .evaluate(text)
            .into_iter()
            .map(|result| {
                result
                    .display
                    .map(|display| with_a_point(&display, decimal, grouping))
            })
            .collect()
    }

    /// Returns `shown` with `decimal` between digits written as a point and
    /// `grouping` between digits as a comma.
    fn with_a_point(shown: &str, decimal: char, grouping: char) -> String {
        let chars: Vec<char> = shown.chars().collect();
        let digit = |at: Option<usize>| {
            at.and_then(|at| chars.get(at))
                .is_some_and(char::is_ascii_digit)
        };
        chars
            .iter()
            .enumerate()
            .map(|(at, &c)| match c {
                c if !(digit(at.checked_sub(1)) && digit(Some(at + 1))) => c,
                c if c == decimal => '.',
                c if c == grouping => ',',
                c => c,
            })
            .collect()
    }

    #[test]
    fn the_samples_read_the_same_with_comma_decimals() {
        let texts = SAMPLES
            .iter()
            .filter(|sample| sample.name != "Dates")
            .map(|sample| sample.text)
            .chain([SYNTAX_GUIDE]);
        for text in texts {
            assert_eq!(shown(text, ',', '.'), shown(text, '.', ','), "{text}");
        }
    }

    #[test]
    fn every_sample_starts_with_a_header() {
        for sample in SAMPLES {
            assert!(sample.text.starts_with("# "), "{}", sample.name);
        }
    }
}
