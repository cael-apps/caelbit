//! Pointer scanner: finds chains like `game.exe+0x5A3F10 -> +0x18 -> +0x40` that lead to an address,
//! so a value can be found again after the game restarts.
//!
//! 1. `build` reads all writable memory and records every value that looks like a pointer
//!    (points into readable memory), as (pointer value, where it's stored), sorted by value.
//! 2. `scan` walks backwards from the target: any stored pointer whose value is at most
//!    `max_offset` below the target gives one step of a chain; where that pointer is stored becomes
//!    the next target. Chains end when the storage address is inside a module ("static").
//! 3. After a restart, `filter_by_address` / `filter_by_value` keep only the chains that still work.

use crate::process::{read_ptr, MemoryAccess, Module, RegionKind};
use crate::scan::read_robust;
use crate::util::Progress;
use anyhow::{bail, Result};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PointerScanOptions {
    /// Longest chain (number of pointer steps), 1-7.
    pub max_depth: usize,
    /// Largest offset added at each step.
    pub max_offset: u64,
    /// Stop after this many chains.
    pub max_results: usize,
    /// Give up after visiting this many candidates (keeps huge scans bounded).
    pub max_visits: u64,
    /// Memory budget for the pointer map, in millions of pointers (16 bytes each).
    pub max_pointers_millions: u64,
    /// Only start chains in these modules (empty = any module).
    pub modules: Vec<String>,
}

impl Default for PointerScanOptions {
    fn default() -> Self {
        PointerScanOptions {
            max_depth: 4,
            max_offset: 0x1000,
            max_results: 20_000,
            max_visits: 30_000_000,
            max_pointers_millions: 150,
            modules: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PointerPath {
    pub module: String,
    pub base_offset: u64,
    /// Offsets in the order they are applied, starting at the module address.
    pub offsets: Vec<i64>,
}

impl PointerPath {
    pub fn address_expr(&self) -> String {
        format!("{}+0x{:X}", self.module, self.base_offset)
    }
}

pub struct PointerMap {
    /// (pointer value, address where it is stored), sorted by value
    pairs: Vec<(u64, u64)>,
    modules: Vec<Module>,
    /// sorted module ranges for static checks: (start, end, module index)
    statics: Vec<(u64, u64, usize)>,
}

impl PointerMap {
    pub fn len(&self) -> usize {
        self.pairs.len()
    }
    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }
    fn static_of(&self, addr: u64) -> Option<(usize, u64)> {
        let i = self.statics.partition_point(|&(s, _, _)| s <= addr);
        if i == 0 {
            return None;
        }
        let (s, e, m) = self.statics[i - 1];
        (addr < e).then_some((m, s))
    }
}

/// Read writable memory and collect pointer-like values.
pub fn build(
    proc: &dyn MemoryAccess,
    opts: &PointerScanOptions,
    prog: &Progress,
) -> Result<PointerMap> {
    let psize = proc.pointer_size();
    let regions = proc.regions();
    let modules = proc.modules();
    // valid pointer targets: any readable memory, merged into sorted ranges
    let mut valid: Vec<(u64, u64)> = regions
        .iter()
        .filter(|r| r.readable)
        .map(|r| (r.base, r.base + r.size))
        .collect();
    valid.sort_unstable();
    let mut merged: Vec<(u64, u64)> = Vec::new();
    for (s, e) in valid {
        match merged.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => merged.push((s, e)),
        }
    }
    let (lo, hi) = match (merged.first(), merged.last()) {
        (Some(a), Some(b)) => (a.0, b.1),
        _ => bail!("No readable memory"),
    };
    let sources: Vec<(u64, u64)> = regions
        .iter()
        .filter(|r| r.readable && r.writable && r.kind != RegionKind::Mapped)
        .flat_map(|r| {
            let mut v = Vec::new();
            let mut b = r.base;
            let end = r.base + r.size;
            while b < end {
                let n = (end - b).min(8 * 1024 * 1024);
                v.push((b, n));
                b += n;
            }
            v
        })
        .collect();
    prog.set_total(sources.iter().map(|s| s.1).sum());
    prog.set_stage("Reading memory for pointers");
    let budget = opts.max_pointers_millions.max(1) * 1_000_000;
    let found = std::sync::atomic::AtomicU64::new(0);
    let parts: Vec<Vec<(u64, u64)>> = sources
        .par_iter()
        .map(|&(base, len)| {
            let mut out = Vec::new();
            if prog.cancelled() || found.load(std::sync::atomic::Ordering::Relaxed) > budget {
                return out;
            }
            let mut buf = vec![0u8; len as usize];
            // (a page that can't be read is passed over by itself, not with everything around it)
            for (from, to) in read_robust(proc, base, &mut buf) {
                let mut i = from.next_multiple_of(psize);
                while i + psize <= to {
                    let v = if psize == 8 {
                        u64::from_le_bytes(buf[i..i + 8].try_into().unwrap())
                    } else {
                        u32::from_le_bytes(buf[i..i + 4].try_into().unwrap()) as u64
                    };
                    if v >= lo && v < hi && v % 4 == 0 {
                        let k = merged.partition_point(|&(s, _)| s <= v);
                        if k > 0 && v < merged[k - 1].1 {
                            out.push((v, base + i as u64));
                        }
                    }
                    i += psize;
                }
            }
            found.fetch_add(out.len() as u64, std::sync::atomic::Ordering::Relaxed);
            prog.add(len);
            out
        })
        .collect();
    if prog.cancelled() {
        bail!("Pointer scan cancelled");
    }
    let total: u64 = parts.iter().map(|p| p.len() as u64).sum();
    if total > budget {
        bail!(
            "This program has more than {} million pointers, which is over the memory budget. Raise the budget in the pointer scan options if you have RAM to spare (each million uses about 16 MB).",
            opts.max_pointers_millions
        );
    }
    prog.set_stage("Sorting pointers");
    let mut pairs: Vec<(u64, u64)> = Vec::with_capacity(total as usize);
    for p in parts {
        pairs.extend(p);
    }
    pairs.par_sort_unstable();
    let wanted: Vec<String> = opts.modules.iter().map(|m| m.to_lowercase()).collect();
    let mut statics: Vec<(u64, u64, usize)> = modules
        .iter()
        .enumerate()
        .filter(|(_, m)| wanted.is_empty() || wanted.contains(&m.name.to_lowercase()))
        .map(|(i, m)| (m.base, m.base + m.size, i))
        .collect();
    statics.sort_unstable();
    Ok(PointerMap {
        pairs,
        modules,
        statics,
    })
}

/// Find chains that end at `target`.
pub fn scan(
    map: &PointerMap,
    target: u64,
    opts: &PointerScanOptions,
    prog: &Progress,
) -> Vec<PointerPath> {
    prog.set_stage("Searching for pointer chains");
    prog.set_total(opts.max_results as u64);
    let mut out = Vec::new();
    let mut visits = 0u64;
    let mut suffix = Vec::new();
    let mut path = vec![target];
    dfs(
        map,
        target,
        0,
        &mut suffix,
        &mut path,
        &mut out,
        opts,
        &mut visits,
        prog,
    );
    out.sort_by(|a, b| {
        a.offsets.len().cmp(&b.offsets.len()).then_with(|| {
            let sa: i64 = a.offsets.iter().map(|o| o.abs()).sum();
            let sb: i64 = b.offsets.iter().map(|o| o.abs()).sum();
            sa.cmp(&sb)
        })
    });
    out
}

#[allow(clippy::too_many_arguments)]
fn dfs(
    map: &PointerMap,
    target: u64,
    depth: usize,
    suffix: &mut Vec<i64>,
    path: &mut Vec<u64>,
    out: &mut Vec<PointerPath>,
    opts: &PointerScanOptions,
    visits: &mut u64,
    prog: &Progress,
) {
    let lo = target.saturating_sub(opts.max_offset);
    let start = map.pairs.partition_point(|&(v, _)| v < lo);
    let end = map.pairs.partition_point(|&(v, _)| v <= target);
    // nearest pointers (smallest offsets) first
    for &(v, loc) in map.pairs[start..end].iter().rev() {
        if out.len() >= opts.max_results || *visits >= opts.max_visits || prog.cancelled() {
            return;
        }
        *visits += 1;
        if path.contains(&loc) {
            continue;
        }
        suffix.push((target - v) as i64);
        if let Some((mi, mbase)) = map.static_of(loc) {
            out.push(PointerPath {
                module: map.modules[mi].name.clone(),
                base_offset: loc - mbase,
                offsets: suffix.iter().rev().copied().collect(),
            });
            prog.add(1);
        } else if depth + 1 < opts.max_depth {
            path.push(loc);
            dfs(map, loc, depth + 1, suffix, path, out, opts, visits, prog);
            path.pop();
        }
        suffix.pop();
    }
}

/// Where a chain leads right now, if it can be followed.
pub fn resolve_path(proc: &dyn MemoryAccess, modules: &[Module], p: &PointerPath) -> Option<u64> {
    let m = crate::process::find_module(modules, &p.module)?;
    let mut a = m.base + p.base_offset;
    for &o in &p.offsets {
        a = read_ptr(proc, a)?.wrapping_add(o as u64);
    }
    Some(a)
}

/// Keep chains that currently lead to `addr`.
pub fn filter_by_address(
    proc: &dyn MemoryAccess,
    paths: &[PointerPath],
    addr: u64,
) -> Vec<PointerPath> {
    let modules = proc.modules();
    paths
        .par_iter()
        .filter(|p| resolve_path(proc, &modules, p) == Some(addr))
        .cloned()
        .collect()
}

/// Keep chains whose value currently equals `bytes` (e.g. after the game restarted and you know the value).
pub fn filter_by_value(
    proc: &dyn MemoryAccess,
    paths: &[PointerPath],
    bytes: &[u8],
) -> Vec<PointerPath> {
    let modules = proc.modules();
    paths
        .par_iter()
        .filter(|p| {
            let Some(a) = resolve_path(proc, &modules, p) else {
                return false;
            };
            let mut b = vec![0u8; bytes.len()];
            proc.read(a, &mut b) && b == bytes
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeProcess;
    use crate::process::RegionKind;

    /// game.exe+0x2000 -> player (heap) ; player+0x40 -> stats (heap) ; stats+0x18 = gold
    fn world(heap: u64) -> (FakeProcess, u64) {
        let fp = FakeProcess::new();
        fp.add_module("game.exe", 0x140000000, 0x10000);
        fp.add_region(heap, 0x100000, true, RegionKind::Private);
        let player = heap + 0x5000;
        let stats = heap + 0x9300;
        fp.write_ptr(0x140002000, player);
        fp.write_ptr(player + 0x40, stats);
        fp.write_u32(stats + 0x18, 12345);
        // noise: unrelated pointers into the heap
        for i in 0..200u64 {
            fp.write_ptr(heap + 0x20000 + i * 8, heap + 0x30000 + i * 0x10);
        }
        (fp, stats + 0x18)
    }

    #[test]
    fn finds_chain_and_survives_restart() {
        let (fp, gold) = world(0x20000000);
        let opts = PointerScanOptions {
            max_depth: 3,
            max_offset: 0x100,
            ..Default::default()
        };
        let prog = Progress::new();
        let map = build(&fp, &opts, &prog).unwrap();
        let paths = scan(&map, gold, &opts, &prog);
        let want = PointerPath {
            module: "game.exe".into(),
            base_offset: 0x2000,
            offsets: vec![0x40, 0x18],
        };
        assert!(paths.contains(&want), "{paths:?}");
        // "restart": same layout, different heap address
        let (fp2, gold2) = world(0x35000000);
        let kept = filter_by_address(&fp2, &paths, gold2);
        assert!(kept.contains(&want));
        let kept2 = filter_by_value(&fp2, &paths, &12345u32.to_le_bytes());
        assert!(kept2.contains(&want));
        assert_eq!(resolve_path(&fp2, &fp2.modules(), &want), Some(gold2));
    }

    #[test]
    fn a_spot_that_cannot_be_read_hides_only_itself() {
        let heap = 0x20000000;
        let (fp, gold) = world(heap);
        // one page in the same stretch of memory as the chain
        fp.set_unreadable(heap + 0x80000, 0x1000);
        let opts = PointerScanOptions {
            max_depth: 3,
            max_offset: 0x100,
            ..Default::default()
        };
        let prog = Progress::new();
        let map = build(&fp, &opts, &prog).unwrap();
        let paths = scan(&map, gold, &opts, &prog);
        assert!(
            paths.iter().any(|p| p.offsets == [0x40, 0x18]),
            "{} pointers, {paths:?}",
            map.len()
        );
    }

    #[test]
    fn respects_limits() {
        let (fp, gold) = world(0x20000000);
        let prog = Progress::new();
        let shallow = PointerScanOptions {
            max_depth: 1,
            max_offset: 0x100,
            ..Default::default()
        };
        let map = build(&fp, &shallow, &prog).unwrap();
        assert!(scan(&map, gold, &shallow, &prog).is_empty());
        let small_off = PointerScanOptions {
            max_depth: 3,
            max_offset: 0x10,
            ..Default::default()
        };
        assert!(scan(&map, gold, &small_off, &prog).is_empty());
    }
}
