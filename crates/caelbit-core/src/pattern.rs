//! Byte patterns with wildcards, e.g. "48 8B 05 ?? ?? ?? ??".

use crate::process::MemoryAccess;
use crate::value::hex_pair;
use anyhow::{anyhow, bail, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern {
    pub bytes: Vec<u8>,
    /// true = this byte must match; false = wildcard
    pub mask: Vec<bool>,
}

impl Pattern {
    /// Accepts "48 8B 05 ?? ??", "48 8b 05 ? ?", or "488B05????".
    pub fn parse(text: &str) -> Result<Pattern> {
        let mut bytes = Vec::new();
        let mut mask = Vec::new();
        for tok in text.split_whitespace() {
            let tok = tok.trim_start_matches("0x");
            if tok == "?" || tok == "??" || tok == "**" {
                bytes.push(0);
                mask.push(false);
                continue;
            }
            for pair in tok.as_bytes().chunks(2) {
                if pair == b"??" {
                    bytes.push(0);
                    mask.push(false);
                } else {
                    let b = hex_pair(pair)
                        .ok_or_else(|| anyhow!("\"{tok}\" isn't a valid pattern byte. Use two hex digits per byte and ?? for wildcards."))?;
                    bytes.push(b);
                    mask.push(true);
                }
            }
        }
        if bytes.is_empty() {
            bail!("The pattern is empty");
        }
        if !mask.iter().any(|&m| m) {
            bail!("The pattern needs at least one fixed byte");
        }
        Ok(Pattern { bytes, mask })
    }

    pub fn from_exact(bytes: Vec<u8>) -> Pattern {
        let mask = vec![true; bytes.len()];
        Pattern { bytes, mask }
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    #[inline]
    pub fn matches_at(&self, hay: &[u8], pos: usize) -> bool {
        if pos + self.bytes.len() > hay.len() {
            return false;
        }
        let w = &hay[pos..pos + self.bytes.len()];
        self.bytes
            .iter()
            .zip(&self.mask)
            .zip(w)
            .all(|((b, m), h)| !*m || b == h)
    }

    /// The first `limit` match start positions in `hay`, in order.
    pub fn find_all(&self, hay: &[u8], limit: usize) -> Vec<usize> {
        let mut out = Vec::new();
        self.find_each(hay, |start| {
            out.push(start);
            out.len() < limit
        });
        out
    }

    /// Go through the match start positions in `hay`, in order, for as long as `go_on` says so.
    pub fn find_each(&self, hay: &[u8], mut go_on: impl FnMut(usize) -> bool) {
        let anchor = self.mask.iter().position(|&m| m).unwrap();
        let ab = self.bytes[anchor];
        let n = self.bytes.len();
        if hay.len() < n {
            return;
        }
        let mut from = anchor;
        while from < hay.len() {
            let Some(i) = memchr::memchr(ab, &hay[from..]) else {
                break;
            };
            let hit = from + i;
            let start = hit - anchor;
            if start + n > hay.len() {
                break;
            }
            if self.matches_at(hay, start) && !go_on(start) {
                break;
            }
            from = hit + 1;
        }
    }
}

/// Search memory ranges for a pattern. Returns absolute addresses, in order. `stop` is asked
/// before every piece of memory, a few MB each: when it says so, the search ends with what it has.
pub fn search(
    proc: &dyn MemoryAccess,
    ranges: &[(u64, u64)],
    pat: &Pattern,
    limit: usize,
    stop: &dyn Fn() -> bool,
) -> Vec<u64> {
    const CHUNK: u64 = 4 * 1024 * 1024;
    let mut out = Vec::new();
    let overlap = pat.len() as u64 - 1;
    for &(start, end) in ranges {
        let mut pos = start;
        while pos < end {
            if stop() {
                return out;
            }
            let len = (end - pos).min(CHUNK + overlap);
            let mut buf = vec![0u8; len as usize];
            if proc.read(pos, &mut buf) {
                for i in pat.find_all(&buf, limit - out.len()) {
                    // matches that start in the overlap belong to the next chunk
                    if (i as u64) < CHUNK || pos + len >= end {
                        let a = pos + i as u64;
                        if out.last() != Some(&a) {
                            out.push(a);
                        }
                    }
                    if out.len() >= limit {
                        return out;
                    }
                }
            } else {
                // fall back to page-sized reads so one bad page doesn't hide the rest
                let mut p = pos;
                let stop = pos + len.min(CHUNK);
                while p < stop {
                    let n = (stop - p).min(4096 + overlap);
                    let mut b = vec![0u8; n as usize];
                    if proc.read(p, &mut b) {
                        for i in pat.find_all(&b, limit - out.len()) {
                            if (i as u64) < 4096 {
                                out.push(p + i as u64);
                            }
                            if out.len() >= limit {
                                return out;
                            }
                        }
                    }
                    p += 4096;
                }
            }
            pos += CHUNK;
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_and_find() {
        let p = Pattern::parse("48 8B 05 ?? ?? 0?").err();
        assert!(p.is_some(), "half wildcards are rejected");
        let p = Pattern::parse("48 8b ?? 05").unwrap();
        assert_eq!(p.bytes, vec![0x48, 0x8B, 0, 0x05]);
        assert_eq!(p.mask, vec![true, true, false, true]);
        let hay = [0u8, 0x48, 0x8B, 0x99, 0x05, 0x48, 0x8B, 0x00, 0x05];
        assert_eq!(p.find_all(&hay, 10), vec![1, 5]);
        let p2 = Pattern::parse("??8B").unwrap();
        assert_eq!(p2.find_all(&hay, 10), vec![1, 5]);
        assert!(Pattern::parse("?? ??").is_err());
    }

    #[test]
    fn characters_that_are_no_hex_digits_are_an_error() {
        for odd in [
            "a€",
            "8–",
            "48 €a",
            "é",
            "+5",
            "48 ?€??",
            "0x€€",
            "48 8",
            "488",
            "48 ???",
        ] {
            let said = Pattern::parse(odd).unwrap_err().to_string();
            assert!(said.contains("valid pattern byte"), "{odd}: {said}");
        }
        assert_eq!(Pattern::parse("0x48 8b??").unwrap().bytes, [0x48, 0x8B, 0]);
    }
}
