//! Numbers that a game keeps as a fixed multiple of the one it shows.
//!
//! Crusader Kings III keeps 500 gold as 50000000, which is 100000 times as much. An entry with the
//! multiplier 100000 shows 500 and takes 500, and only the memory holds the large number.
//!
//! Whole numbers are worked out exactly, never by way of a decimal number: an 8-byte number can
//! have more digits than one of those can hold. What is typed is rounded to the nearest number the
//! game can keep, and what is shown is the shortest number that, typed again, gives exactly what
//! is in memory.

use crate::value::{self, Elem, ValueType};
use anyhow::{bail, Result};
use serde::{Deserializer, Serialize, Serializer};

/// The most digits a multiplier can have, in front of the decimals and behind them taken together,
/// and the most decimals. (With these, nothing worked out below can grow too large for an `i128`.)
const MOST_DIGITS: u32 = 15;
/// The most decimals of a typed number that are looked at, and the most digits when some of them
/// are decimals. What comes after them is far too small to change the number in memory.
const MOST_PLACES: i64 = 20;
const MOST_TYPED: usize = 23;

/// How many times larger the number in memory is than the one the game shows: more than 0, and
/// not 1 (that is no multiplier at all). It is kept as it was written, as a whole number and how
/// many of its digits are decimals: 0.01 is 1 with 2 decimals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Multiplier {
    digits: i128,
    places: u32,
}

/// A typed number, exactly as it was typed.
enum Typed {
    Number {
        digits: i128,
        places: u32,
    },
    /// Larger than anything that fits in a game's number (1), or further below zero (-1).
    Huge(i128),
}

/// Reads a typed number by the rules for every number ([`value::float_from_text`]), without
/// turning it into a decimal number that can only hold some of its digits.
fn read(text: &str) -> Result<Typed> {
    if let Some(digits) = value::parse_int_text(text) {
        return Ok(Typed::Number { digits, places: 0 });
    }
    let no_number = || value::not_a_number(text, false);
    let typed = value::clean(text).ok_or_else(no_number)?;
    let (sign, rest) = match typed.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, typed.strip_prefix('+').unwrap_or(&typed)),
    };
    let all_digits = |t: &str| t.bytes().all(|b| b.is_ascii_digit());
    let (number, power) = match rest.split_once(['e', 'E']) {
        None => (rest, 0),
        Some((number, power)) => {
            let body = power.strip_prefix(['+', '-']).unwrap_or(power);
            if body.is_empty() || !all_digits(body) {
                return Err(no_number());
            }
            // (a power too long to read is as good as any other that is far too large)
            let size = body.parse::<i64>().unwrap_or(i64::MAX).min(1_000_000);
            (number, if power.starts_with('-') { -size } else { size })
        }
    };
    let (whole, decimals) = number.split_once('.').unwrap_or((number, ""));
    let typed_digits = format!("{whole}{decimals}");
    if typed_digits.is_empty() || !all_digits(&typed_digits) {
        return Err(no_number());
    }
    let mut digits = typed_digits.trim_start_matches('0');
    let mut places = decimals.len() as i64 - power;
    while digits.ends_with('0')
        || (places > MOST_PLACES && !digits.is_empty())
        || (places > 0 && digits.len() > MOST_TYPED)
    {
        digits = &digits[..digits.len() - 1];
        places -= 1;
    }
    if digits.is_empty() {
        return Ok(Typed::Number {
            digits: 0,
            places: 0,
        });
    }
    let zeros = (-places).max(0) as usize;
    if digits.len() + zeros > 38 {
        return Ok(Typed::Huge(sign));
    }
    Ok(
        match format!("{digits}{}", "0".repeat(zeros)).parse::<i128>() {
            Ok(n) => Typed::Number {
                digits: sign * n,
                places: places.max(0) as u32,
            },
            Err(_) => Typed::Huge(sign),
        },
    )
}

/// `n / d`, rounded to the nearest whole number (a half goes away from zero).
fn divided(n: i128, d: i128) -> i128 {
    let (whole, rest) = (n.abs() / d, n.abs() % d);
    n.signum() * (whole + i128::from(rest >= d - rest))
}

fn power_of_ten(n: u32) -> i128 {
    10i128.pow(n)
}

/// The number in memory, for a decimal type and enough bytes.
fn load_decimal(vt: ValueType, b: &[u8]) -> f64 {
    crate::with_elem!(vt, T => <T as Elem>::load(b).to_f64())
}

impl Multiplier {
    /// The multiplier a text stands for. `None` for a text with nothing in it and for 1: neither
    /// changes a number.
    pub fn from_text(text: &str) -> Result<Option<Multiplier>> {
        if text.trim().is_empty() {
            return Ok(None);
        }
        match read(text)? {
            Typed::Number { digits, places }
                if digits > 0 && digits < power_of_ten(MOST_DIGITS) && places <= MOST_DIGITS =>
            {
                let m = Multiplier { digits, places };
                Ok((digits != 1 || places != 0).then_some(m))
            }
            _ => bail!(
                "The multiplier has to be a number above 0, with at most {MOST_DIGITS} digits."
            ),
        }
    }

    /// The number the game shows -> raw bytes for this type.
    pub fn encode(&self, vt: ValueType, text: &str) -> Result<Vec<u8>> {
        if !vt.is_float() {
            let n = self.whole(vt, text)?;
            return value::encode(vt, &n.to_string());
        }
        let typed = value::float_from_text(text)?;
        let exact = match read(text) {
            Ok(Typed::Number { digits, places }) => digits
                .checked_mul(self.digits)
                .map(|n| format!("{n}e-{}", places + self.places)),
            _ => None,
        };
        let bytes = value::encode(
            vt,
            &exact.unwrap_or_else(|| (typed * self.as_f64()).to_string()),
        )?;
        if typed.is_finite() && !load_decimal(vt, &bytes).is_finite() {
            let what = if typed < 0.0 { "small" } else { "large" };
            bail!("{} is too {what} for this entry.", text.trim());
        }
        Ok(bytes)
    }

    /// The whole number in memory that a typed number stands for. One that is too large to be
    /// worked out comes back as a number that is still far outside every type.
    fn in_memory(&self, typed: &Typed) -> i128 {
        const FAR_OUTSIDE: i128 = i128::MAX / 4;
        match typed {
            Typed::Number { digits, places } => digits
                .checked_mul(self.digits)
                .map_or(digits.signum() * FAR_OUTSIDE, |n| {
                    divided(n, power_of_ten(places + self.places))
                }),
            Typed::Huge(sign) => sign * FAR_OUTSIDE,
        }
    }

    /// What a whole number in memory becomes when `text` is typed.
    fn whole(&self, vt: ValueType, text: &str) -> Result<i128> {
        let (lo, hi) = value::own_range(vt);
        let n = self.in_memory(&read(text)?);
        let (what, end, limit) = match n {
            n if n > hi => ("large", "largest", hi),
            n if n < lo => ("small", "smallest", lo),
            n => return Ok(n),
        };
        bail!(
            "{} is too {what} for this entry. The {end} number it can hold is {}.",
            text.trim(),
            self.shown(limit)
        )
    }

    /// Raw bytes -> the number the game shows.
    pub fn decode(&self, vt: ValueType, b: &[u8]) -> String {
        if b.len() < vt.size() {
            return value::decode(vt, b, false);
        }
        if !vt.is_float() {
            return self.shown(value::load_whole(vt, b));
        }
        // The shortest number that gives these bytes again. (One with 17 digits nearly always
        // does; where the division was a hair off, what it gave is as near as it gets. And
        // infinity stays infinity.)
        let shown = load_decimal(vt, b) / self.as_f64();
        (0..17)
            .map(|digits| format!("{shown:.digits$e}"))
            .find(|text| {
                self.encode(vt, text)
                    .is_ok_and(|again| again == b[..vt.size()])
            })
            .and_then(|text| text.parse::<f64>().ok())
            .unwrap_or(shown)
            .to_string()
    }

    /// The number the game shows for a whole number in memory: the one with the fewest decimals
    /// that gives the same number in memory again.
    fn shown(&self, n: i128) -> String {
        let mut places = 0;
        loop {
            let one = power_of_ten(self.places + places);
            let text = divided(n * one, self.digits);
            if divided(text * self.digits, one) == n {
                let digits = format!("{:0>1$}", text.abs(), places as usize + 1);
                let (whole, decimals) = digits.split_at(digits.len() - places as usize);
                let sign = if text < 0 { "-" } else { "" };
                let point = if places > 0 { "." } else { "" };
                return format!("{sign}{whole}{point}{decimals}");
            }
            places += 1;
        }
    }

    /// What the entry shows after `step` was added to (or taken from) what is in memory.
    pub fn nudged(&self, vt: ValueType, b: &[u8], step: &str, up: bool) -> Result<String> {
        if vt.is_float() {
            let now = value::float_from_text(&self.decode(vt, b))?;
            let step = value::float_from_text(step)?;
            return Ok((if up { now + step } else { now - step }).to_string());
        }
        let typed = read(step)?;
        let by = self.in_memory(&typed);
        if by == 0 && !matches!(typed, Typed::Number { digits: 0, .. }) {
            bail!(
                "The step {} is too small for this entry: it changes by {} at least.",
                step.trim(),
                self.shown(1)
            );
        }
        let now = value::load_whole(vt, b);
        let (lo, hi) = value::own_range(vt);
        let n = if up { now + by } else { now - by };
        Ok(self.shown(n.clamp(lo, hi)))
    }

    fn as_f64(&self) -> f64 {
        self.digits as f64 / power_of_ten(self.places) as f64
    }
}

impl std::fmt::Display for Multiplier {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}", self.as_f64())
    }
}

impl Serialize for Multiplier {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        match i64::try_from(self.digits) {
            Ok(n) if self.places == 0 => s.serialize_i64(n),
            _ => s.serialize_f64(self.as_f64()),
        }
    }
}

/// Reads an entry's multiplier: a number, or the text of one.
pub fn de_multiplier<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Multiplier>, D::Error> {
    struct Reader;
    impl<'de> serde::de::Visitor<'de> for Reader {
        type Value = Option<Multiplier>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a multiplier, which has to be a number above 0")
        }
        fn visit_str<E: serde::de::Error>(
            self,
            text: &str,
        ) -> std::result::Result<Option<Multiplier>, E> {
            Multiplier::from_text(text).map_err(E::custom)
        }
        fn visit_i64<E: serde::de::Error>(
            self,
            n: i64,
        ) -> std::result::Result<Option<Multiplier>, E> {
            self.visit_str(&n.to_string())
        }
        fn visit_u64<E: serde::de::Error>(
            self,
            n: u64,
        ) -> std::result::Result<Option<Multiplier>, E> {
            self.visit_str(&n.to_string())
        }
        fn visit_f64<E: serde::de::Error>(
            self,
            n: f64,
        ) -> std::result::Result<Option<Multiplier>, E> {
            self.visit_str(&n.to_string())
        }
        // (the window sends null for an entry without one)
        fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Option<Multiplier>, E> {
            Ok(None)
        }
    }
    d.deserialize_any(Reader)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::ValueType::{F32, F64, I16, I32, I64, I8, U16, U32, U64, U8};

    fn times(text: &str) -> Multiplier {
        Multiplier::from_text(text).unwrap().unwrap()
    }
    /// What a typed number puts in memory, as the number that is there.
    fn kept(m: &str, vt: ValueType, text: &str) -> String {
        value::decode(vt, &times(m).encode(vt, text).unwrap(), false)
    }
    /// What is shown for a number in memory.
    fn shown(m: &str, vt: ValueType, in_memory: &str) -> String {
        times(m).decode(vt, &value::encode(vt, in_memory).unwrap())
    }
    fn refused(m: &str, vt: ValueType, text: &str) -> String {
        times(m).encode(vt, text).unwrap_err().to_string()
    }

    #[test]
    fn the_games_number_goes_in_and_comes_out() {
        assert_eq!(kept("100000", I64, "500"), "50000000");
        assert_eq!(shown("100000", I64, "50000000"), "500");
        assert_eq!(kept("10", I32, "500"), "5000");
        assert_eq!(shown("10", I32, "5000"), "500");
        assert_eq!(kept("200", I64, "10000"), "2000000");
        assert_eq!(kept("100000000", I64, "5"), "500000000");
        assert_eq!(kept("100000", I64, "-3"), "-300000");
        assert_eq!(shown("100000", I64, "-300000"), "-3");
        assert_eq!(kept("10", U16, "0"), "0");
        assert_eq!(shown("10", U16, "0"), "0");
    }

    #[test]
    fn decimals_work_for_a_whole_number_in_memory() {
        assert_eq!(kept("100000", I64, "12.5"), "1250000");
        assert_eq!(kept("100000", I64, "12,5"), "1250000");
        assert_eq!(kept("100000", I64, " .5 "), "50000");
        assert_eq!(kept("100000", I64, "-0.00001"), "-1");
        assert_eq!(kept("100000", I64, "1_000.25"), "100025000");
        assert_eq!(kept("100000", I64, "1.5e3"), "150000000");
        assert_eq!(kept("100000", I64, "+2"), "200000");
        // (a hex number is another way to write the game's number)
        assert_eq!(kept("100000", I64, "0x10"), "1600000");
        assert_eq!(shown("100000", I64, "1250000"), "12.5");
        assert_eq!(shown("100000", I64, "-1"), "-0.00001");
        assert_eq!(shown("100000", I64, "100025000"), "1000.25");
    }

    #[test]
    fn every_decimal_that_counts_is_shown_and_no_more() {
        assert_eq!(shown("100000", I64, "51273941"), "512.73941");
        assert_eq!(shown("10", I32, "5003"), "500.3");
        // 0.1 of 32768 isn't a whole number: the nearest one is kept, and shown as what was typed
        assert_eq!(kept("32768", I64, "0.1"), "3277");
        assert_eq!(shown("32768", I64, "3277"), "0.1");
        assert_eq!(shown("32768", I64, "327680001"), "10000.00003");
    }

    #[test]
    fn what_is_typed_is_rounded_to_the_nearest_number_the_game_can_keep() {
        assert_eq!(kept("10", I32, "500.24"), "5002");
        assert_eq!(kept("10", I32, "500.25"), "5003");
        assert_eq!(kept("10", I32, "-500.25"), "-5003");
        assert_eq!(kept("10", I32, "0.04"), "0");
        let long = format!("0.{}", "3".repeat(60));
        assert_eq!(kept("100000", I64, &long), "33333");
        // a long number with many decimals still fits where it fits
        assert_eq!(
            kept("1.5", U64, "1234567890123456789.12345678901234567890"),
            "1851851835185185184"
        );
    }

    #[test]
    fn what_is_shown_typed_again_gives_the_same_number_in_memory() {
        for m in [
            "10",
            "200",
            "32768",
            "100000",
            "100000000",
            "1000",
            "2.5",
            "0.5",
            "7",
            "0.03",
            // (the largest, the smallest, and the one with the most digits to work with)
            "999999999999999",
            "0.000000000000001",
            "1.00000000000001",
            "9.99999999999999",
        ] {
            let m = times(m);
            for vt in [I8, U8, I16, U16, I32, U32, I64, U64] {
                // the ends of the type, and numbers spread over its whole range
                let (lo, hi) = if vt.is_signed() {
                    let hi = value::int_range(vt).1 / 2;
                    (-hi - 1, hi)
                } else {
                    (0, value::int_range(vt).1)
                };
                let spread = (0..200).map(|i| lo + (hi - lo) / 199 * i);
                for n in spread.chain([lo, lo + 1, hi - 1, hi, 0, 1, 2, 3]) {
                    let b = value::encode(vt, &n.to_string()).unwrap();
                    let text = m.decode(vt, &b);
                    assert_eq!(m.encode(vt, &text).unwrap(), b, "{m} {vt:?} {n} {text}");
                }
            }
        }
    }

    #[test]
    fn a_number_that_does_not_fit_is_refused_with_the_one_that_does() {
        // (without its own limit, a 4-byte number with a sign would go on into the negative ones)
        assert_eq!(
            refused("10", I32, "300000000"),
            "300000000 is too large for this entry. The largest number it can hold is 214748364.7."
        );
        assert_eq!(kept("10", I32, "214748364.7"), "2147483647");
        assert_eq!(
            refused("10", U8, "-1"),
            "-1 is too small for this entry. The smallest number it can hold is 0."
        );
        assert_eq!(
            refused("10", I32, "-300000000"),
            "-300000000 is too small for this entry. The smallest number it can hold is -214748364.8."
        );
        for huge in ["1e30", "1e300", "1e999999999999", &"9".repeat(80)] {
            assert!(refused("100000", I64, huge).contains("too large"), "{huge}");
        }
        assert!(refused("100000", I64, &format!("-{}", "9".repeat(80))).contains("too small"));
        let thirty = "9".repeat(30);
        assert!(refused("999999999999999", I64, &thirty).contains("too large"));
        assert_eq!(kept("100000", I64, "0.1e-99999999999999999999"), "0");
        assert_eq!(kept("100000", I64, "1e-300"), "0");
        assert_eq!(kept("100000", I64, "0e300"), "0");
    }

    #[test]
    fn a_text_that_is_no_number_is_refused_as_everywhere() {
        assert_eq!(
            refused("100000", I64, "1,500"),
            "\"1,500\" could mean 1500 or 1.500. Type the one you mean, without a comma."
        );
        for text in [
            "", " ", "abc", "1.2.3", "-", ".", "1e", "1e+", "e5", "inf", "nan", "5 0", "١",
        ] {
            assert!(
                refused("100000", I64, text).contains("isn't a number"),
                "{text:?}"
            );
        }
    }

    #[test]
    fn a_multiplier_below_one_suits_a_number_kept_as_a_part_of_one() {
        assert_eq!(kept("0.01", F32, "50"), "0.5");
        assert_eq!(shown("0.01", F32, "0.5"), "50");
        assert_eq!(shown("0.01", F32, "0.57"), "57");
        assert_eq!(shown("0.01", F64, "0.57"), "57");
        assert_eq!(kept("0.01", F64, "57"), "0.57");
        assert_eq!(kept("0.001", I32, "5000"), "5");
        assert_eq!(shown("0.001", I32, "5"), "5000");
    }

    #[test]
    fn decimal_numbers_in_memory() {
        assert_eq!(kept("100", F32, "12,5"), "1250");
        assert_eq!(shown("100", F32, "1250"), "12.5");
        assert_eq!(shown("3", F64, "1"), "0.3333333333333333");
        assert_eq!(kept("100", F64, "1e300"), format!("{}", 1e302));
        assert_eq!(shown("100", F32, "inf"), "inf");
        assert_eq!(kept("100", F32, "inf"), "inf");
        assert_eq!(times("100").decode(F32, &f32::NAN.to_le_bytes()), "NaN");
        assert!(refused("100", F32, "abc").contains("isn't a number"));
        assert_eq!(shown("100", F32, "123456.79"), "1234.5679");
        assert_eq!(kept("100", F32, "3.4e36"), format!("{}", 3.4e38f32));
        assert_eq!(
            refused("100", F32, "1e37"),
            "1e37 is too large for this entry."
        );
        assert_eq!(
            refused("100", F64, "-1e307"),
            "-1e307 is too small for this entry."
        );
        // (and typed again they give the same bytes)
        for v in [0.1f32, 1.0 / 3.0, 123456.79, 1e-20, 3.4e38, -7.25] {
            let b = v.to_le_bytes();
            let m = times("0.01");
            assert_eq!(m.encode(F32, &m.decode(F32, &b)).unwrap(), b, "{v}");
        }
    }

    #[test]
    fn too_few_bytes_are_shown_as_unreadable() {
        assert_eq!(times("10").decode(I32, &[1, 2]), "??");
        assert_eq!(times("10").decode(F64, &[]), "??");
    }

    #[test]
    fn a_step_is_the_games_number_too() {
        let m = times("100000");
        let b = value::encode(I64, "51273941").unwrap();
        assert_eq!(m.nudged(I64, &b, "100", true).unwrap(), "612.73941");
        assert_eq!(m.nudged(I64, &b, "0,5", false).unwrap(), "512.23941");
        assert_eq!(m.nudged(I64, &b, "0", true).unwrap(), "512.73941");
        // it stops at the end of the type, like a step without a multiplier
        let ten = times("10");
        let b = value::encode(I32, "2147483000").unwrap();
        assert_eq!(ten.nudged(I32, &b, "1000", true).unwrap(), "214748364.7");
        assert_eq!(ten.nudged(U8, &[5], "1", false).unwrap(), "0");
        assert_eq!(ten.nudged(I32, &b, "1e200", true).unwrap(), "214748364.7");
        assert_eq!(ten.nudged(I32, &b, "1e200", false).unwrap(), "-214748364.8");
        // a step the game has no number for would do nothing, without a word
        assert_eq!(
            ten.nudged(I32, &b, "0.01", true).unwrap_err().to_string(),
            "The step 0.01 is too small for this entry: it changes by 0.1 at least."
        );
        assert!(ten.nudged(I32, &b, "x", true).is_err());
        let half = value::encode(F32, "0.5").unwrap();
        assert_eq!(times("0.01").nudged(F32, &half, "10", true).unwrap(), "60");
        assert!(times("0.01").nudged(F32, &half, "x", true).is_err());
    }

    #[test]
    fn what_can_be_a_multiplier() {
        assert_eq!(times("100000").to_string(), "100000");
        assert_eq!(times(" 0,010 ").to_string(), "0.01");
        assert_eq!(times("2.50"), times("2.5"));
        assert_eq!(times("1e5"), times("100000"));
        for none in ["", "  ", "1", "1.0"] {
            assert_eq!(Multiplier::from_text(none).unwrap(), None, "{none:?}");
        }
        let above = "The multiplier has to be a number above 0, with at most 15 digits.";
        for wrong in [
            "0",
            "-5",
            "-0.5",
            "0.0",
            "1e15",
            "1234567890.123456",
            "1e-16",
            "1e300",
        ] {
            let e = Multiplier::from_text(wrong).unwrap_err().to_string();
            assert_eq!(e, above, "{wrong}");
        }
        assert!(Multiplier::from_text("999999999999999").unwrap().is_some());
        assert!(Multiplier::from_text("0.000000000000001")
            .unwrap()
            .is_some());
        for wrong in ["abc", "inf", "nan", "1,000"] {
            assert!(Multiplier::from_text(wrong).is_err(), "{wrong}");
        }
    }
}
