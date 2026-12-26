//! Value types and conversion between text and raw bytes.

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ValueType {
    U8,
    I8,
    U16,
    I16,
    U32,
    I32,
    U64,
    I64,
    F32,
    F64,
    /// Text (UTF-8 / ASCII)
    String,
    /// Text (UTF-16, "Unicode" in Cheat Engine)
    Utf16,
    /// Raw bytes ("array of bytes")
    Bytes,
}

use ValueType::*;

impl ValueType {
    pub const ALL: [ValueType; 13] = [
        U8, I8, U16, I16, U32, I32, U64, I64, F32, F64, String, Utf16, Bytes,
    ];

    /// Fixed size in bytes; 0 for variable-length types (text, bytes).
    pub fn size(self) -> usize {
        match self {
            U8 | I8 => 1,
            U16 | I16 => 2,
            U32 | I32 | F32 => 4,
            U64 | I64 | F64 => 8,
            String | Utf16 | Bytes => 0,
        }
    }
    pub fn is_numeric(self) -> bool {
        self.size() > 0
    }
    pub fn is_float(self) -> bool {
        matches!(self, F32 | F64)
    }
    pub fn is_signed(self) -> bool {
        matches!(self, I8 | I16 | I32 | I64 | F32 | F64)
    }
    pub fn key(self) -> &'static str {
        match self {
            U8 => "u8",
            I8 => "i8",
            U16 => "u16",
            I16 => "i16",
            U32 => "u32",
            I32 => "i32",
            U64 => "u64",
            I64 => "i64",
            F32 => "f32",
            F64 => "f64",
            String => "string",
            Utf16 => "utf16",
            Bytes => "bytes",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            U8 => "Byte",
            I8 => "Byte (signed)",
            U16 => "2 Bytes",
            I16 => "2 Bytes (signed)",
            U32 => "4 Bytes",
            I32 => "4 Bytes (signed)",
            U64 => "8 Bytes",
            I64 => "8 Bytes (signed)",
            F32 => "Float",
            F64 => "Double",
            String => "Text",
            Utf16 => "Text (UTF-16)",
            Bytes => "Byte array",
        }
    }
    pub fn from_key(k: &str) -> Option<ValueType> {
        Self::ALL
            .iter()
            .copied()
            .find(|t| t.key().eq_ignore_ascii_case(k))
    }
}

/// A typed number the way Rust reads one. Underscores don't count, and the mark in front of the
/// decimals can be a point or a comma. Thousands have no separator: "1,500" is fifteen hundred in
/// some countries and one and a half in others, so it is no number here ([`without_thousands`]).
pub(crate) fn clean(text: &str) -> Option<std::string::String> {
    let t: std::string::String = text.trim().chars().filter(|c| *c != '_').collect();
    // (two marks become two points, which no number has)
    without_thousands(&t).is_none().then(|| t.replace(',', "."))
}

/// The number without its commas, when those stand where they would between thousands, as in
/// "1,234,567.5": one to three digits that don't start with a zero, then groups of three.
pub fn without_thousands(text: &str) -> Option<std::string::String> {
    let t = text.trim();
    let digits = t.strip_prefix(['-', '+']).unwrap_or(t);
    let whole = digits.split(['.', 'e', 'E']).next().unwrap_or_default();
    let (first, rest) = whole.split_once(',')?;
    let all_digits = |g: &str| g.bytes().all(|b| b.is_ascii_digit());
    let grouped = (1..=3).contains(&first.len())
        && all_digits(first)
        && !first.starts_with('0')
        && rest.split(',').all(|g| g.len() == 3 && all_digits(g))
        && !digits[whole.len()..].contains(',');
    grouped.then(|| t.replace(',', ""))
}

/// What is said about a typed text that isn't a number, or not a whole one.
pub(crate) fn not_a_number(text: &str, whole: bool) -> anyhow::Error {
    let t = text.trim();
    if let Some(plain) = without_thousands(t) {
        if !whole && t.matches([',', '.']).count() == 1 {
            let decimal = t.replace(',', ".");
            return anyhow!(
                "\"{t}\" could mean {plain} or {decimal}. Type the one you mean, without a comma."
            );
        }
        return anyhow!("Type \"{t}\" without commas between the thousands: {plain}");
    }
    if whole {
        anyhow!("\"{t}\" isn't a whole number")
    } else if t.contains(',') {
        anyhow!("\"{t}\" isn't a number. It can have one point or comma, in front of the decimals, as in 1.5 or 1,5.")
    } else {
        anyhow!("\"{t}\" isn't a number")
    }
}

/// Whole numbers: decimal by default, "0x" for hex, optional leading minus.
pub fn parse_int_text(text: &str) -> Option<i128> {
    let t = clean(text)?;
    let (neg, body) = match t.strip_prefix('-') {
        Some(r) => (true, r.to_string()),
        None => (false, t.strip_prefix('+').unwrap_or(&t).to_string()),
    };
    if body.is_empty() {
        return None;
    }
    let v = if let Some(h) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        i128::from_str_radix(h, 16).ok()?
    } else {
        body.parse::<i128>().ok()?
    };
    Some(if neg { -v } else { v })
}

pub fn parse_float_text(text: &str) -> Option<f64> {
    let v: f64 = clean(text)?.parse().ok()?;
    (!v.is_nan()).then_some(v)
}

/// The number a typed text stands for, or an error that says what is wrong with it.
pub fn float_from_text(text: &str) -> Result<f64> {
    parse_float_text(text).ok_or_else(|| not_a_number(text, false))
}

/// Accepted range for a whole-number type: anything from the signed minimum to the unsigned
/// maximum of that width (so -1 is fine for an unsigned 4-byte value, as in Cheat Engine).
pub fn int_range(vt: ValueType) -> (i128, i128) {
    match vt.size() {
        1 => (i8::MIN as i128, u8::MAX as i128),
        2 => (i16::MIN as i128, u16::MAX as i128),
        4 => (i32::MIN as i128, u32::MAX as i128),
        _ => (i64::MIN as i128, u64::MAX as i128),
    }
}

/// The numbers a whole-number type can hold, from its own smallest to its own largest.
pub fn own_range(vt: ValueType) -> (i128, i128) {
    match int_range(vt) {
        (lo, hi) if vt.is_signed() => (lo, hi / 2),
        (_, hi) => (0, hi),
    }
}

/// The number in memory, for a whole-number type and enough bytes.
pub(crate) fn load_whole(vt: ValueType, b: &[u8]) -> i128 {
    crate::with_elem!(vt, T => <T as Elem>::load(b) as i128)
}

/// Rounding tolerance for decimal input, like Cheat Engine's "rounded" float scans:
/// "100" matches 99.5..100.5, "12.5" matches 12.45..12.55.
pub fn float_tolerance(text: &str) -> f64 {
    // (a text that isn't a number never gets here: reading the number itself has failed by then)
    let t = clean(text).unwrap_or_default();
    if t.contains(['e', 'E']) {
        return 0.0;
    }
    match t.find('.') {
        Some(i) => {
            let d = t[i + 1..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .count() as i32;
            0.5 * 10f64.powi(-d)
        }
        None => 0.5,
    }
}

/// The byte that two hex digits stand for. It looks at the text's bytes, so any text is fine to
/// give: a character that isn't a hex digit, or a digit by itself, is no byte.
pub fn hex_pair(pair: &[u8]) -> Option<u8> {
    let digit = |b: u8| (b as char).to_digit(16);
    match pair {
        [a, b] => Some((digit(*a)? * 16 + digit(*b)?) as u8),
        _ => None,
    }
}

/// Parse a byte list like "48 8B 05" or "488B05" (no wildcards).
pub fn parse_hex_bytes(text: &str) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for tok in text.split_whitespace() {
        let tok = tok.trim_start_matches("0x");
        for pair in tok.as_bytes().chunks(2) {
            out.push(hex_pair(pair).ok_or_else(|| anyhow!("\"{tok}\" isn't a list of hex bytes"))?);
        }
    }
    if out.is_empty() {
        bail!("Enter at least one byte, like \"48 8B 05\"");
    }
    Ok(out)
}

/// Text typed by the user -> raw bytes for this type.
pub fn encode(vt: ValueType, text: &str) -> Result<Vec<u8>> {
    match vt {
        U8 | I8 | U16 | I16 | U32 | I32 | U64 | I64 => {
            let v = parse_int_text(text).ok_or_else(|| not_a_number(text, true))?;
            let (lo, hi) = int_range(vt);
            if v < lo || v > hi {
                bail!("{} is out of range for {}", text.trim(), vt.label());
            }
            Ok((v as u128).to_le_bytes()[..vt.size()].to_vec())
        }
        F32 => Ok((float_from_text(text)? as f32).to_le_bytes().to_vec()),
        F64 => Ok(float_from_text(text)?.to_le_bytes().to_vec()),
        String => Ok(text.as_bytes().to_vec()),
        Utf16 => Ok(text.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()),
        Bytes => parse_hex_bytes(text),
    }
}

/// Raw bytes -> display text.
pub fn decode(vt: ValueType, b: &[u8], hex: bool) -> std::string::String {
    if vt.is_numeric() && b.len() < vt.size() {
        return "??".into();
    }
    macro_rules! int {
        ($t:ty, $u:ty) => {{
            let v = <$t>::from_le_bytes(b[..std::mem::size_of::<$t>()].try_into().unwrap());
            if hex {
                format!("{:X}", v as $u)
            } else {
                v.to_string()
            }
        }};
    }
    match vt {
        U8 => int!(u8, u8),
        I8 => int!(i8, u8),
        U16 => int!(u16, u16),
        I16 => int!(i16, u16),
        U32 => int!(u32, u32),
        I32 => int!(i32, u32),
        U64 => int!(u64, u64),
        I64 => int!(i64, u64),
        F32 => {
            let v = f32::from_le_bytes(b[..4].try_into().unwrap());
            if hex {
                format!("{:08X}", v.to_bits())
            } else {
                fmt_float(v as f64, true)
            }
        }
        F64 => {
            let v = f64::from_le_bytes(b[..8].try_into().unwrap());
            if hex {
                format!("{:016X}", v.to_bits())
            } else {
                fmt_float(v, false)
            }
        }
        String => {
            let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
            std::string::String::from_utf8_lossy(&b[..end]).into_owned()
        }
        Utf16 => {
            let units: Vec<u16> = b
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .take_while(|&u| u != 0)
                .collect();
            std::string::String::from_utf16_lossy(&units)
        }
        Bytes => b
            .iter()
            .map(|x| format!("{:02X}", x))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// Which of two stored numbers is the larger. `None` for text and bytes (neither is "higher"),
/// when there are too few bytes, and for decimal numbers that aren't numbers (NaN).
pub fn compare(vt: ValueType, a: &[u8], b: &[u8]) -> Option<std::cmp::Ordering> {
    if !vt.is_numeric() || a.len() < vt.size() || b.len() < vt.size() {
        return None;
    }
    crate::with_elem!(vt, T => <T as Elem>::load(a).partial_cmp(&<T as Elem>::load(b)))
}

fn fmt_float(v: f64, single: bool) -> std::string::String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if single {
        format!("{}", v as f32)
    } else {
        format!("{}", v)
    }
}

/// A fixed-size number type that scans can work with directly.
pub trait Elem: Copy + PartialEq + PartialOrd + Send + Sync + 'static {
    const SIZE: usize;
    fn load(b: &[u8]) -> Self;
    fn to_f64(self) -> f64;
    fn same_bits(self, other: Self) -> bool;
    /// cur - prev (wrapping for whole numbers)
    fn diff(self, prev: Self) -> Self;
}

macro_rules! int_elem {
    ($($t:ty),*) => {$(
        impl Elem for $t {
            const SIZE: usize = std::mem::size_of::<$t>();
            #[inline(always)]
            fn load(b: &[u8]) -> Self { <$t>::from_le_bytes(b[..Self::SIZE].try_into().unwrap()) }
            #[inline(always)]
            fn to_f64(self) -> f64 { self as f64 }
            #[inline(always)]
            fn same_bits(self, o: Self) -> bool { self == o }
            #[inline(always)]
            fn diff(self, p: Self) -> Self { self.wrapping_sub(p) }
        }
    )*};
}
int_elem!(u8, i8, u16, i16, u32, i32, u64, i64);

impl Elem for f32 {
    const SIZE: usize = 4;
    #[inline(always)]
    fn load(b: &[u8]) -> Self {
        f32::from_le_bytes(b[..4].try_into().unwrap())
    }
    #[inline(always)]
    fn to_f64(self) -> f64 {
        self as f64
    }
    #[inline(always)]
    fn same_bits(self, o: Self) -> bool {
        self.to_bits() == o.to_bits()
    }
    #[inline(always)]
    fn diff(self, p: Self) -> Self {
        self - p
    }
}

impl Elem for f64 {
    const SIZE: usize = 8;
    #[inline(always)]
    fn load(b: &[u8]) -> Self {
        f64::from_le_bytes(b[..8].try_into().unwrap())
    }
    #[inline(always)]
    fn to_f64(self) -> f64 {
        self
    }
    #[inline(always)]
    fn same_bits(self, o: Self) -> bool {
        self.to_bits() == o.to_bits()
    }
    #[inline(always)]
    fn diff(self, p: Self) -> Self {
        self - p
    }
}

/// Run `$body` with `$T` bound to the Rust type for a numeric [`ValueType`].
#[macro_export]
macro_rules! with_elem {
    ($vt:expr, $T:ident => $body:expr) => {
        match $vt {
            $crate::value::ValueType::U8 => {
                type $T = u8;
                $body
            }
            $crate::value::ValueType::I8 => {
                type $T = i8;
                $body
            }
            $crate::value::ValueType::U16 => {
                type $T = u16;
                $body
            }
            $crate::value::ValueType::I16 => {
                type $T = i16;
                $body
            }
            $crate::value::ValueType::U32 => {
                type $T = u32;
                $body
            }
            $crate::value::ValueType::I32 => {
                type $T = i32;
                $body
            }
            $crate::value::ValueType::U64 => {
                type $T = u64;
                $body
            }
            $crate::value::ValueType::I64 => {
                type $T = i64;
                $body
            }
            $crate::value::ValueType::F32 => {
                type $T = f32;
                $body
            }
            $crate::value::ValueType::F64 => {
                type $T = f64;
                $body
            }
            _ => unreachable!("with_elem on a non-numeric type"),
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_take_hex_digits_only() {
        for odd in ["a€", "8–", "48 €a", "é", "+5", "-1", "8", "48 8", "488"] {
            let said = encode(Bytes, odd).unwrap_err().to_string();
            assert!(said.contains("hex bytes"), "{odd}: {said}");
        }
        assert_eq!(encode(Bytes, "0x48 8b05").unwrap(), [0x48, 0x8B, 5]);
    }

    #[test]
    fn ints() {
        assert_eq!(encode(U32, "100").unwrap(), vec![100, 0, 0, 0]);
        assert_eq!(encode(U32, "-1").unwrap(), vec![255, 255, 255, 255]);
        assert_eq!(encode(I16, "0x7FFF").unwrap(), vec![0xFF, 0x7F]);
        assert!(encode(U8, "1000").is_err());
        assert_eq!(encode(U64, "1_000").unwrap()[..2], [0xE8, 0x03]);
        assert!(encode(U8, "256").is_err());
        assert!(encode(U8, "abc").is_err());
        assert_eq!(decode(I32, &[255, 255, 255, 255], false), "-1");
        assert_eq!(decode(U32, &[255, 255, 255, 255], false), "4294967295");
        assert_eq!(decode(U32, &[255, 0, 0, 0], true), "FF");
    }

    #[test]
    fn a_decimal_number_can_have_a_point_or_a_comma() {
        for (text, number) in [
            ("1.5", 1.5),
            ("1,5", 1.5),
            ("-0,25", -0.25),
            ("+1,50", 1.5),
            (",5", 0.5),
            ("1,5e3", 1500.0),
            // three digits after the comma, but no thousands: those don't start with a zero, and
            // have at most three digits in front
            ("0,125", 0.125),
            ("1500,250", 1500.25),
            ("1.500", 1.5),
            ("1_000,5", 1000.5),
        ] {
            assert_eq!(parse_float_text(text), Some(number), "{text}");
            assert_eq!(parse_int_text(text), None, "{text}");
        }
        assert_eq!(parse_int_text("1_000"), Some(1000));
        assert!((float_tolerance("12,50") - 0.005).abs() < 1e-12);
        assert_eq!(decode(F32, &encode(F32, "12,5").unwrap(), false), "12.5");
    }

    #[test]
    fn thousands_have_no_separator() {
        for odd in [
            "1,500",
            "-1,500",
            "12,345,678",
            "1,234.5",
            "1.234,5",
            "1,500e1",
            "1.5.0",
            "1,5,0",
            "1,,5",
            "0x1,5",
            "0x1,500",
            ",",
            "-,",
        ] {
            assert_eq!(parse_int_text(odd), None, "{odd}");
            assert_eq!(parse_float_text(odd), None, "{odd}");
        }
    }

    #[test]
    fn a_number_with_an_unclear_comma_is_explained() {
        let said = |vt, text: &str| encode(vt, text).unwrap_err().to_string();
        // 1,500 is fifteen hundred to some and one and a half to others: CaelBit doesn't guess
        let unclear =
            r#""1,500" could mean 1500 or 1.500. Type the one you mean, without a comma."#;
        assert_eq!(said(F32, "1,500"), unclear);
        assert_eq!(said(F64, " 1,500 "), unclear);
        // where there is only one way to read it, it is the one that is suggested
        for (vt, text, plain) in [
            (I32, "1,500", "1500"),
            (I64, "-12,345,678", "-12345678"),
            (F32, "12,345,678", "12345678"),
            (F64, "1,234.5", "1234.5"),
        ] {
            let want = format!("Type \"{text}\" without commas between the thousands: {plain}");
            assert_eq!(said(vt, text), want);
        }
        assert_eq!(
            said(F32, "1.234,5"),
            r#""1.234,5" isn't a number. It can have one point or comma, in front of the decimals, as in 1.5 or 1,5."#
        );
        assert_eq!(said(I32, "1,5"), r#""1,5" isn't a whole number"#);
        assert_eq!(said(F32, "abc"), r#""abc" isn't a number"#);
    }

    #[test]
    fn floats_and_text() {
        assert_eq!(decode(F32, &encode(F32, "12.5").unwrap(), false), "12.5");
        assert_eq!(decode(F64, &encode(F64, "-0.25").unwrap(), false), "-0.25");
        assert_eq!(float_tolerance("100"), 0.5);
        assert!((float_tolerance("12.50") - 0.005).abs() < 1e-12);
        assert_eq!(decode(String, b"Kliff\0junk", false), "Kliff");
        assert_eq!(decode(Utf16, &encode(Utf16, "Hi").unwrap(), false), "Hi");
        assert_eq!(encode(Bytes, "48 8b05").unwrap(), vec![0x48, 0x8B, 0x05]);
        assert_eq!(decode(Bytes, &[0x48, 0x8B], false), "48 8B");
    }

    #[test]
    fn compares_numbers_as_numbers() {
        use std::cmp::Ordering::{Equal, Greater, Less};
        let c =
            |vt, a: &str, b: &str| compare(vt, &encode(vt, a).unwrap(), &encode(vt, b).unwrap());
        assert_eq!(c(U32, "256", "255"), Some(Greater), "not byte by byte");
        assert_eq!(c(I32, "-1", "1"), Some(Less));
        assert_eq!(
            c(U32, "-1", "1"),
            Some(Greater),
            "an unsigned -1 is the largest value"
        );
        assert_eq!(c(I64, "-5", "-5"), Some(Equal));
        assert_eq!(c(U8, "200", "100"), Some(Greater));
        assert_eq!(c(I8, "-56", "100"), Some(Less));
        assert_eq!(c(F32, "-0.5", "0.25"), Some(Less));
        assert_eq!(c(F64, "100.5", "100.25"), Some(Greater));
        assert_eq!(
            compare(F32, &f32::NAN.to_le_bytes(), &encode(F32, "1").unwrap()),
            None,
            "not a number"
        );
        assert_eq!(
            compare(String, b"b", b"a"),
            None,
            "text is neither higher nor lower"
        );
        assert_eq!(compare(U32, &[1, 0], &[1, 0, 0, 0]), None, "too few bytes");
    }
}
