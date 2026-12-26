//! Turning a table entry's description of "where" into an actual address.
//!
//! Address expressions (numbers are hex, like Cheat Engine):
//! * `0x7FF612340000` or `7FF612340000` – an absolute address
//! * `game.exe+1A2B3C` or `"game.exe"+0x1A2B3C` – an offset inside a loaded module
//! * `[game.exe+10]+20` – square brackets read a pointer at that address
//! * names registered by extensions (`register_symbol`) can be used like modules
//!
//! An entry can instead start from a byte pattern (found once per attach), optionally
//! following an x64 RIP-relative reference. Either way, `offsets` then walk a pointer chain:
//! for each offset, read the pointer at the current address and add the offset.

use crate::pattern::Pattern;
use crate::process::{find_module, read_ptr, MemoryAccess, Module, RegionKind};
use crate::util::parse_hex_i64;
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::HashMap;

/// A number written in hex in table files ("0x18", "-0x8"). Plain TOML integers are read as decimal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct HexNum(pub i64);

impl Serialize for HexNum {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&crate::util::shex(self.0))
    }
}

impl<'de> Deserialize<'de> for HexNum {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = HexNum;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a hex string like \"0x18\" or an integer")
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> std::result::Result<HexNum, E> {
                Ok(HexNum(v))
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<HexNum, E> {
                Ok(HexNum(v as i64))
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<HexNum, E> {
                parse_hex_i64(v)
                    .map(HexNum)
                    .ok_or_else(|| E::custom(format!("\"{v}\" isn't a hex number")))
            }
        }
        d.deserialize_any(V)
    }
}

fn is_zero(v: &HexNum) -> bool {
    v.0 == 0
}

/// Find an address by searching for a byte pattern.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PatternSpec {
    /// e.g. "48 8B 05 ?? ?? ?? ?? 48 85 C0"
    pub bytes: String,
    /// Module to search (recommended). Without it, all program-file memory is searched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    /// For x64 code like `mov rax,[rip+disp32]`: where the 4-byte displacement sits, counted from the match start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rip_disp: Option<i64>,
    /// Where the instruction ends, counted from the match start (default rip_disp + 4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rip_end: Option<i64>,
    /// Added to the result at the end.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub add: HexNum,
}

/// Everything resolution needs about the attached program, refreshed on attach.
#[derive(Default)]
pub struct AddrCtx {
    pub modules: Vec<Module>,
    /// Names registered by extensions, lowercase: the address each name stands for right now.
    /// Change it through [`AddrCtx::set_symbol`] and the functions after it, which keep track of
    /// who gave each name.
    pub symbols: HashMap<String, u64>,
    /// For each name, who gave it and the address they gave, in the order given. The last one is
    /// the one in `symbols`. Owner 0 is nobody: a name given without an owner.
    given: HashMap<String, Vec<(u64, u64)>>,
    pattern_cache: HashMap<String, Option<u64>>,
}

impl AddrCtx {
    pub fn new(proc: &dyn MemoryAccess) -> Self {
        AddrCtx {
            modules: proc.modules(),
            ..Default::default()
        }
    }
    /// Re-read modules and forget pattern search results (after attaching).
    pub fn refresh(&mut self, proc: &dyn MemoryAccess) {
        self.modules = proc.modules();
        self.pattern_cache.clear();
    }
    /// Re-read the module list only (DLLs can load late).
    pub fn refresh_modules(&mut self, proc: &dyn MemoryAccess) {
        let m = proc.modules();
        if !m.is_empty() {
            self.modules = m;
        }
    }
    /// Give a name that belongs to nobody: it stays until every name is cleared.
    pub fn set_symbol(&mut self, name: &str, addr: u64) {
        self.set_symbol_for(0, name, addr);
    }

    /// Give a name on behalf of `owner` (an extension's number), or change where the owner's
    /// name points. The name given last is the one in use. Returns another owner that has given
    /// the same name, if there is one, so that the caller can say so.
    pub fn set_symbol_for(&mut self, owner: u64, name: &str, addr: u64) -> Option<u64> {
        let key = name.to_lowercase();
        let givers = self.given.entry(key.clone()).or_default();
        let other = givers.iter().rev().map(|(o, _)| *o).find(|o| *o != owner);
        givers.retain(|(o, _)| *o != owner);
        givers.push((owner, addr));
        self.symbols.insert(key, addr);
        other
    }

    /// Take away every name `owner` gave (its extension was turned off, so nothing keeps them
    /// right any more). A name that someone else gave too goes back to theirs.
    pub fn drop_symbols_of(&mut self, owner: u64) {
        if owner == 0 {
            return;
        }
        let symbols = &mut self.symbols;
        self.given.retain(|name, givers| {
            let before = givers.len();
            givers.retain(|(o, _)| *o != owner);
            match givers.last() {
                Some((_, addr)) if givers.len() != before => {
                    symbols.insert(name.clone(), *addr);
                }
                Some(_) => {}
                None => {
                    symbols.remove(name);
                }
            }
            !givers.is_empty()
        });
    }

    /// Forget every name (a program was chosen: addresses in the last one mean nothing here).
    pub fn clear_symbols(&mut self) {
        self.symbols.clear();
        self.given.clear();
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(u64),
    Name(String),
    Plus,
    Minus,
    LBr,
    RBr,
    LPar,
    RPar,
}

/// Only hex digits: an address without "0x" in front.
fn is_hex(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_hexdigit())
}

/// Why a text can't be a name an extension gives (`register_symbol`), or `None` when it can. In
/// an address it has to be told from a number and from the program's own modules.
pub fn name_problem(modules: &[Module], name: &str) -> Option<String> {
    let body = name.strip_prefix("0x").or_else(|| name.strip_prefix("0X"));
    let digits = body.filter(|b| is_hex(b)).unwrap_or(name);
    if name.trim().is_empty() {
        Some("A name for an address can't be empty.".into())
    } else if is_hex(digits) {
        Some(format!("\"{name}\" can't be a name: CaelBit reads it as the address 0x{}. Use a name with a letter from G to Z or an underscore in it.", digits.to_uppercase()))
    } else if find_module(modules, name).is_some() {
        Some(format!("\"{name}\" can't be a name: the program has a module that is called that. Use another name."))
    } else {
        None
    }
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '$' | '@' | '#' | ':' | '!')
}

fn tokenize(expr: &str, modules: &[Module]) -> Result<Vec<Tok>> {
    let s: Vec<char> = expr.chars().collect();
    let lower: Vec<char> = expr.to_lowercase().chars().collect();
    let mut names: Vec<(Vec<char>, &str)> = modules
        .iter()
        .map(|m| (m.name.to_lowercase().chars().collect(), m.name.as_str()))
        .collect();
    names.sort_by_key(|(n, _)| std::cmp::Reverse(n.len()));
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        match c {
            ' ' | '\t' => {
                i += 1;
                continue;
            }
            '+' => out.push(Tok::Plus),
            '-' => out.push(Tok::Minus),
            '[' => out.push(Tok::LBr),
            ']' => out.push(Tok::RBr),
            '(' => out.push(Tok::LPar),
            ')' => out.push(Tok::RPar),
            '"' | '\'' => {
                let end = s[i + 1..]
                    .iter()
                    .position(|&x| x == c)
                    .ok_or_else(|| anyhow!("Missing closing quote in \"{expr}\""))?;
                out.push(Tok::Name(s[i + 1..i + 1 + end].iter().collect()));
                i += end + 2;
                continue;
            }
            _ => {
                // module names first, so "UE4-Win64-Shipping.exe" isn't read as a subtraction
                if let Some((n, real)) = names.iter().find(|(n, _)| {
                    lower.len() >= i + n.len()
                        && lower[i..i + n.len()] == n[..]
                        && s.get(i + n.len()).map(|&x| !is_word(x)).unwrap_or(true)
                }) {
                    out.push(Tok::Name(real.to_string()));
                    i += n.len();
                    continue;
                }
                if !is_word(c) {
                    bail!("Unexpected \"{c}\" in address \"{expr}\"");
                }
                let start = i;
                while i < s.len() && is_word(s[i]) {
                    i += 1;
                }
                let word: String = s[start..i].iter().collect();
                let body = word.strip_prefix("0x").or_else(|| word.strip_prefix("0X"));
                match body {
                    Some(h) if !h.is_empty() && h.chars().all(|c| c.is_ascii_hexdigit()) => {
                        out.push(Tok::Num(u64::from_str_radix(h, 16)?))
                    }
                    _ => out.push(Tok::Name(word)),
                }
                continue;
            }
        }
        i += 1;
    }
    Ok(out)
}

/// How deep the brackets and signs of an address may be inside each other. Every level takes some
/// of the program's stack, and an address from a table can be anything. Real ones need a few.
const MAX_NESTED: usize = 200;

struct Parser<'a> {
    toks: Vec<Tok>,
    i: usize,
    /// how many brackets and signs the part being read is inside of
    depth: usize,
    proc: &'a dyn MemoryAccess,
    ctx: &'a AddrCtx,
    expr: &'a str,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.i)
    }
    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.i).cloned();
        self.i += 1;
        t
    }
    fn expr(&mut self) -> Result<u64> {
        let mut v = self.term()?;
        loop {
            match self.peek() {
                Some(Tok::Plus) => {
                    self.i += 1;
                    v = v.wrapping_add(self.term()?);
                }
                Some(Tok::Minus) => {
                    self.i += 1;
                    v = v.wrapping_sub(self.term()?);
                }
                _ => return Ok(v),
            }
        }
    }
    fn term(&mut self) -> Result<u64> {
        if self.depth > MAX_NESTED {
            bail!("This address has more than {MAX_NESTED} brackets or signs inside each other");
        }
        self.depth += 1;
        let v = self.term_inside();
        self.depth -= 1;
        v
    }
    fn term_inside(&mut self) -> Result<u64> {
        match self.next() {
            Some(Tok::LBr) => {
                let a = self.expr()?;
                if self.next() != Some(Tok::RBr) {
                    bail!("Missing \"]\" in \"{}\"", self.expr);
                }
                read_ptr(self.proc, a)
                    .ok_or_else(|| anyhow!("Couldn't read the pointer at 0x{a:X}"))
            }
            Some(Tok::LPar) => {
                let v = self.expr()?;
                if self.next() != Some(Tok::RPar) {
                    bail!("Missing \")\" in \"{}\"", self.expr);
                }
                Ok(v)
            }
            Some(Tok::Minus) => Ok(0u64.wrapping_sub(self.term()?)),
            Some(Tok::Plus) => self.term(),
            Some(Tok::Num(n)) => Ok(n),
            Some(Tok::Name(n)) => self.name(&n),
            Some(t) => bail!("Unexpected {t:?} in \"{}\"", self.expr),
            None => bail!("Address \"{}\" ends too early", self.expr),
        }
    }
    fn name(&self, n: &str) -> Result<u64> {
        // What a name an extension gave can't stand in for comes first: an entry at address 10100
        // is at that address, whatever a script calls "10100" (see [`name_problem`]).
        if let Some(m) = find_module(&self.ctx.modules, n) {
            return Ok(m.base);
        }
        if is_hex(n) {
            return Ok(u64::from_str_radix(n, 16)?);
        }
        if let Some(&v) = self.ctx.symbols.get(&n.to_lowercase()) {
            return Ok(v);
        }
        if n.contains('.') {
            bail!("Module \"{n}\" isn't loaded in this program");
        }
        bail!("Unknown name \"{n}\" (not a module, a registered symbol, or a hex number)")
    }
}

/// Write "address + pointer offsets" as one expression: `A` with offsets `[40, 18]` becomes
/// `[[A]+40]+18` (read the pointer at A, add 40, read again, add 18), which [`eval_expr`] understands.
pub fn chain_expr(address: &str, offsets: &[i64]) -> String {
    let mut s = address.trim().to_string();
    for &o in offsets {
        s = if o < 0 {
            format!("[{s}]-{:X}", (o as i128).unsigned_abs())
        } else {
            format!("[{s}]+{o:X}")
        };
    }
    s
}

/// Evaluate an address expression.
pub fn eval_expr(proc: &dyn MemoryAccess, ctx: &AddrCtx, expr: &str) -> Result<u64> {
    let e = expr.trim();
    if e.is_empty() {
        bail!("No address given");
    }
    let toks = tokenize(e, &ctx.modules)?;
    let mut p = Parser {
        toks,
        i: 0,
        depth: 0,
        proc,
        ctx,
        expr: e,
    };
    let v = p.expr()?;
    if p.i < p.toks.len() {
        bail!("Couldn't understand the end of \"{e}\"");
    }
    Ok(v)
}

/// Memory ranges to search for a pattern: the named module's readable regions,
/// or all program-file (image) memory when no module is given.
pub fn pattern_ranges(
    proc: &dyn MemoryAccess,
    modules: &[Module],
    module: Option<&str>,
) -> Result<Vec<(u64, u64)>> {
    let regions = proc.regions();
    let ranges: Vec<(u64, u64)> = match module {
        Some(name) => {
            let m = find_module(modules, name)
                .ok_or_else(|| anyhow!("Module \"{name}\" isn't loaded in this program"))?;
            let (ms, me) = (m.base, m.base + m.size);
            regions
                .iter()
                .filter(|r| r.readable && r.base < me && r.base + r.size > ms)
                .map(|r| (r.base.max(ms), (r.base + r.size).min(me)))
                .collect()
        }
        None => regions
            .iter()
            .filter(|r| r.readable && r.kind == RegionKind::Image)
            .map(|r| (r.base, r.base + r.size))
            .collect(),
    };
    Ok(ranges)
}

pub fn resolve_pattern(
    proc: &dyn MemoryAccess,
    ctx: &mut AddrCtx,
    spec: &PatternSpec,
) -> Result<u64> {
    let key = format!(
        "{}|{}",
        spec.module.as_deref().unwrap_or("").to_lowercase(),
        spec.bytes.trim().to_uppercase()
    );
    let found = match ctx.pattern_cache.get(&key) {
        Some(v) => *v,
        None => {
            let pat = Pattern::parse(&spec.bytes)?;
            let ranges = pattern_ranges(proc, &ctx.modules, spec.module.as_deref())?;
            let hit = crate::pattern::search(proc, &ranges, &pat, 1, &|| false)
                .first()
                .copied();
            ctx.pattern_cache.insert(key, hit);
            hit
        }
    };
    let m = found.ok_or_else(|| anyhow!("Pattern not found: {}", spec.bytes.trim()))?;
    let mut addr = m;
    if let Some(d) = spec.rip_disp {
        let mut b = [0u8; 4];
        if !proc.read(m.wrapping_add(d as u64), &mut b) {
            bail!(
                "Couldn't read the RIP displacement at 0x{:X}",
                m.wrapping_add(d as u64)
            );
        }
        let rel = i32::from_le_bytes(b) as i64;
        let end = spec.rip_end.unwrap_or(d + 4);
        addr = (m as i64).wrapping_add(end).wrapping_add(rel) as u64;
    }
    Ok(addr.wrapping_add(spec.add.0 as u64))
}

/// Follow a pointer chain from `base`: for each offset, read the pointer at the current address and add the offset.
pub fn follow(proc: &dyn MemoryAccess, base: u64, offsets: &[i64]) -> Result<u64> {
    let mut a = base;
    for (i, &o) in offsets.iter().enumerate() {
        let p = read_ptr(proc, a)
            .ok_or_else(|| anyhow!("Couldn't read pointer #{} at 0x{a:X}", i + 1))?;
        a = p.wrapping_add(o as u64);
    }
    Ok(a)
}

/// Resolve a location: pattern or address expression, then the pointer chain.
pub fn resolve(
    proc: &dyn MemoryAccess,
    ctx: &mut AddrCtx,
    address: Option<&str>,
    pattern: Option<&PatternSpec>,
    offsets: &[i64],
) -> Result<u64> {
    let base = match (pattern, address) {
        (Some(p), _) => resolve_pattern(proc, ctx, p)?,
        (None, Some(a)) if !a.trim().is_empty() => eval_expr(proc, ctx, a)?,
        _ => bail!("This entry has no address"),
    };
    follow(proc, base, offsets)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeProcess;
    use crate::process::RegionKind;

    fn setup() -> (FakeProcess, AddrCtx) {
        let fp = FakeProcess::new();
        fp.add_module("Game-Win64-Shipping.exe", 0x140000000, 0x10000);
        fp.add_region(0x20000000, 0x10000, true, RegionKind::Private);
        // static pointer at module+0x100 -> heap object at 0x20000400; object+0x18 -> second object
        fp.write_ptr(0x140000100, 0x20000400);
        fp.write_ptr(0x20000418, 0x20000800);
        fp.write_u32(0x20000830, 777);
        let ctx = AddrCtx::new(&fp);
        (fp, ctx)
    }

    #[test]
    fn a_name_never_stands_in_for_an_address_or_a_module() {
        let (fp, mut ctx) = setup();
        for name in ["10100", "FACE", "0x20000830", "Game-Win64-Shipping.exe"] {
            ctx.set_symbol(name, 0x999);
        }
        for (expr, addr) in [
            ("10100", 0x10100),
            ("face", 0xFACE),
            ("0x20000830", 0x2000_0830),
            ("Game-Win64-Shipping.exe+100", 0x1_4000_0100),
            ("\"10100\"+8", 0x10108),
        ] {
            assert_eq!(eval_expr(&fp, &ctx, expr).unwrap(), addr, "{expr}");
        }
        ctx.set_symbol("Facet", 0x999);
        assert_eq!(eval_expr(&fp, &ctx, "facet+1").unwrap(), 0x99A);
    }

    #[test]
    fn nesting_has_a_limit() {
        let (fp, ctx) = setup();
        let nested = |open: &str, close: &str, n: usize| {
            format!("{}20000400{}", open.repeat(n), close.repeat(n))
        };
        for (open, close) in [("(", ")"), ("-", ""), ("+", ""), ("(-", ")"), ("1+(", ")")] {
            assert!(
                eval_expr(&fp, &ctx, &nested(open, close, 90)).is_ok(),
                "{open}"
            );
            for n in [1_000, 100_000] {
                let said = eval_expr(&fp, &ctx, &nested(open, close, n))
                    .unwrap_err()
                    .to_string();
                assert!(said.contains("inside each other"), "{open}: {said}");
            }
        }
        // what is written side by side isn't nested
        let long = "(1)+".repeat(5_000) + "(1)";
        assert_eq!(eval_expr(&fp, &ctx, &long).unwrap(), 5_001);
    }

    #[test]
    fn chain_expressions() {
        assert_eq!(chain_expr("game.exe+10", &[]), "game.exe+10");
        assert_eq!(
            chain_expr("game.exe+10", &[0x40, 0x18]),
            "[[game.exe+10]+40]+18"
        );
        assert_eq!(chain_expr(" 1F00 ", &[-8]), "[1F00]-8");
    }

    #[test]
    fn expressions() {
        let (fp, mut ctx) = setup();
        assert_eq!(eval_expr(&fp, &ctx, "0x10").unwrap(), 0x10);
        assert_eq!(eval_expr(&fp, &ctx, "1A").unwrap(), 0x1A);
        assert_eq!(
            eval_expr(&fp, &ctx, "Game-Win64-Shipping.exe+100").unwrap(),
            0x140000100
        );
        assert_eq!(
            eval_expr(&fp, &ctx, "\"game-win64-shipping.exe\"+0x100").unwrap(),
            0x140000100
        );
        assert_eq!(
            eval_expr(&fp, &ctx, "[Game-Win64-Shipping.exe+100]+18").unwrap(),
            0x20000418
        );
        assert_eq!(
            eval_expr(&fp, &ctx, "[[Game-Win64-Shipping.exe+100]+18]+30").unwrap(),
            0x20000830
        );
        assert_eq!(
            eval_expr(&fp, &ctx, "Game-Win64-Shipping.exe+200-0x100").unwrap(),
            0x140000100
        );
        assert!(eval_expr(&fp, &ctx, "other.dll+5").is_err());
        assert!(eval_expr(&fp, &ctx, "pPlayer+10").is_err());
        ctx.set_symbol("pPlayer", 0x20000400);
        assert_eq!(eval_expr(&fp, &ctx, "pPlayer+10").unwrap(), 0x20000410);
        assert_eq!(
            resolve(
                &fp,
                &mut ctx,
                Some("Game-Win64-Shipping.exe+100"),
                None,
                &[0x18, 0x30]
            )
            .unwrap(),
            0x20000830
        );
    }

    #[test]
    fn names_belong_to_whoever_gave_them() {
        let (fp, mut ctx) = setup();
        // two extensions (1 and 2) each give a name, and something that is no extension gives one
        assert_eq!(ctx.set_symbol_for(1, "PlayerPtr", 0x20000400), None);
        assert_eq!(ctx.set_symbol_for(2, "MapPtr", 0x20000800), None);
        ctx.set_symbol("Fixed", 0x30);
        assert_eq!(eval_expr(&fp, &ctx, "PlayerPtr+10").unwrap(), 0x20000410);
        // giving a name again changes where it points, and is no second giver
        assert_eq!(ctx.set_symbol_for(1, "playerptr", 0x20000500), None);
        assert_eq!(eval_expr(&fp, &ctx, "PlayerPtr").unwrap(), 0x20000500);

        // extension 1 is turned off: its name goes, the others stay
        ctx.drop_symbols_of(1);
        let err = eval_expr(&fp, &ctx, "PlayerPtr+10")
            .unwrap_err()
            .to_string();
        assert!(err.contains("Unknown name \"PlayerPtr\""), "{err}");
        assert_eq!(eval_expr(&fp, &ctx, "MapPtr").unwrap(), 0x20000800);
        assert_eq!(eval_expr(&fp, &ctx, "Fixed").unwrap(), 0x30);
        assert!(!ctx.symbols.contains_key("playerptr") && ctx.symbols.contains_key("mapptr"));

        // the same name from two: the one given last is in use, and the answer says who had it
        assert_eq!(ctx.set_symbol_for(1, "MapPtr", 0x111), Some(2));
        assert_eq!(eval_expr(&fp, &ctx, "MapPtr").unwrap(), 0x111);
        assert_eq!(ctx.set_symbol_for(2, "MapPtr", 0x222), Some(1));
        assert_eq!(eval_expr(&fp, &ctx, "MapPtr").unwrap(), 0x222);
        assert_eq!(ctx.set_symbol_for(1, "MapPtr", 0x333), Some(2));
        // the one whose name is in use goes: the other's counts again
        ctx.drop_symbols_of(1);
        assert_eq!(eval_expr(&fp, &ctx, "MapPtr").unwrap(), 0x222);
        ctx.drop_symbols_of(2);
        assert!(eval_expr(&fp, &ctx, "MapPtr").is_err());
        // a name nobody owns stays, whoever goes, until every name is cleared
        ctx.drop_symbols_of(0);
        assert_eq!(eval_expr(&fp, &ctx, "Fixed").unwrap(), 0x30);
        ctx.set_symbol_for(3, "Other", 0x40);
        ctx.clear_symbols();
        assert!(ctx.symbols.is_empty());
        assert!(eval_expr(&fp, &ctx, "Fixed").is_err() && eval_expr(&fp, &ctx, "Other").is_err());
        // ...and clearing left nothing behind that could come back
        ctx.drop_symbols_of(3);
        assert!(ctx.symbols.is_empty());
    }

    #[test]
    fn patterns_and_rip() {
        let (fp, mut ctx) = setup();
        // code at module+0x500: 48 8B 05 <rel32> ; target = next_ip + rel = module+0x507 + rel
        let code = 0x140000500u64;
        let target = 0x140000100u64;
        let rel = (target as i64 - (code as i64 + 7)) as i32;
        let mut bytes = vec![0x48, 0x8B, 0x05];
        bytes.extend_from_slice(&rel.to_le_bytes());
        bytes.extend_from_slice(&[0x48, 0x85, 0xC0]);
        fp.write_bytes(code, &bytes);
        let spec = PatternSpec {
            bytes: "48 8B 05 ?? ?? ?? ?? 48 85 C0".into(),
            module: Some("Game-Win64-Shipping.exe".into()),
            rip_disp: Some(3),
            rip_end: Some(7),
            add: HexNum(0),
        };
        assert_eq!(resolve_pattern(&fp, &mut ctx, &spec).unwrap(), target);
        assert_eq!(
            resolve(&fp, &mut ctx, None, Some(&spec), &[0x18, 0x30]).unwrap(),
            0x20000830
        );
        let plain = PatternSpec {
            rip_disp: None,
            rip_end: None,
            add: HexNum(-0x500),
            ..spec.clone()
        };
        assert_eq!(resolve_pattern(&fp, &mut ctx, &plain).unwrap(), 0x140000000);
    }

    #[test]
    fn hexnum_serde() {
        #[derive(Serialize, Deserialize)]
        struct T {
            o: Vec<HexNum>,
        }
        let t: T = toml::from_str("o = [\"0x18\", \"-8\", 16, \"FF\"]").unwrap();
        assert_eq!(
            t.o,
            vec![HexNum(0x18), HexNum(-8), HexNum(16), HexNum(0xFF)]
        );
        assert_eq!(
            toml::to_string(&t).unwrap().trim(),
            "o = [\"0x18\", \"-0x8\", \"0x10\", \"0xFF\"]"
        );
    }
}
