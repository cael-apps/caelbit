//! Value scanning: a first scan over the program's memory, then next scans that narrow the results.
//!
//! Memory is split into blocks of up to 16 MB that are scanned in parallel. Each block keeps its
//! candidates in one of these forms, whichever takes little memory:
//! * `All`  – every position (after an "unknown initial value" scan); previous values on disk
//! * `Bits` – a bitmap of candidate positions; previous values on disk
//! * `Same` – a bitmap of candidate positions that all held the same value (a scan for 0 finds
//!   millions of them)
//! * `List` – explicit offsets plus previous values in memory (when results are sparse)
//!
//! Previous values for `All`/`Bits` live in two temporary snapshot files that are written alternately,
//! so a cancelled next scan leaves the last results untouched, and the results from before the last
//! next scan can be brought back once ("undo scan"). The files are made when the first block needs
//! them.

use crate::pattern::Pattern;
use crate::process::{MemoryAccess, RegionKind};
use crate::util::{pread, pwrite, Progress};
use crate::value::{self, Elem, ValueType};
use crate::with_elem;
use anyhow::{anyhow, bail, Result};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

pub const BLOCK_SIZE: u64 = 16 * 1024 * 1024;
const PAGE: usize = 4096;
/// Blocks with this many results or fewer always switch to an explicit list.
const LIST_THRESHOLD: u64 = 4096;

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanOptions {
    pub value_type: ValueType,
    /// Only look at positions aligned to the value size ("fast scan"). Much faster; almost always right.
    #[serde(default = "yes")]
    pub aligned: bool,
    /// Only scan memory the program can write to (where game values live).
    #[serde(default = "yes")]
    pub writable_only: bool,
    /// Also scan memory-mapped files and shared memory.
    #[serde(default)]
    pub include_mapped: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScanKind {
    Exact { value: String },
    Bigger { value: String },
    Smaller { value: String },
    Between { low: String, high: String },
    Unknown,
    Changed,
    Unchanged,
    Increased,
    Decreased,
    IncreasedBy { value: String },
    DecreasedBy { value: String },
}

impl ScanKind {
    pub fn allowed_first(&self) -> bool {
        matches!(
            self,
            ScanKind::Exact { .. }
                | ScanKind::Bigger { .. }
                | ScanKind::Smaller { .. }
                | ScanKind::Between { .. }
                | ScanKind::Unknown
        )
    }
}

/// The comparison applied to each candidate.
#[derive(Clone, Copy, Debug)]
enum Op<T> {
    Any,
    Eq(T),
    Near(f64, f64),
    Between(T, T),
    BetweenF(f64, f64),
    Gt(T),
    Lt(T),
    Changed,
    Unchanged,
    Inc,
    Dec,
    IncBy(T),
    DecBy(T),
    IncByNear(f64, f64),
    DecByNear(f64, f64),
}

impl<T: Elem> Op<T> {
    #[inline(always)]
    fn test(&self, cur: T, prev: T) -> bool {
        match *self {
            Op::Any => true,
            Op::Eq(v) => cur == v,
            Op::Near(v, tol) => (cur.to_f64() - v).abs() <= tol,
            Op::Between(a, b) => cur >= a && cur <= b,
            Op::BetweenF(a, b) => {
                let c = cur.to_f64();
                c >= a && c <= b
            }
            Op::Gt(v) => cur > v,
            Op::Lt(v) => cur < v,
            Op::Changed => !cur.same_bits(prev),
            Op::Unchanged => cur.same_bits(prev),
            Op::Inc => cur > prev,
            Op::Dec => cur < prev,
            Op::IncBy(d) => cur.diff(prev) == d,
            Op::DecBy(d) => prev.diff(cur) == d,
            Op::IncByNear(d, tol) => ((cur.to_f64() - prev.to_f64()) - d).abs() <= tol,
            Op::DecByNear(d, tol) => ((prev.to_f64() - cur.to_f64()) - d).abs() <= tol,
        }
    }
}

fn elem_of<T: Elem>(vt: ValueType, text: &str) -> Result<T> {
    Ok(T::load(&value::encode(vt, text)?))
}

fn float_of(text: &str) -> Result<f64> {
    value::float_from_text(text)
}

fn build_op<T: Elem>(vt: ValueType, kind: &ScanKind) -> Result<Op<T>> {
    let f = vt.is_float();
    Ok(match kind {
        ScanKind::Unknown => Op::Any,
        ScanKind::Exact { value } if f => Op::Near(float_of(value)?, value::float_tolerance(value)),
        ScanKind::Exact { value } => Op::Eq(elem_of(vt, value)?),
        ScanKind::Bigger { value } => Op::Gt(elem_of(vt, value)?),
        ScanKind::Smaller { value } => Op::Lt(elem_of(vt, value)?),
        ScanKind::Between { low, high } if f => {
            let (a, b) = (float_of(low)?, float_of(high)?);
            Op::BetweenF(a.min(b), a.max(b))
        }
        ScanKind::Between { low, high } => {
            let (a, b): (T, T) = (elem_of(vt, low)?, elem_of(vt, high)?);
            if a <= b {
                Op::Between(a, b)
            } else {
                Op::Between(b, a)
            }
        }
        ScanKind::Changed => Op::Changed,
        ScanKind::Unchanged => Op::Unchanged,
        ScanKind::Increased => Op::Inc,
        ScanKind::Decreased => Op::Dec,
        ScanKind::IncreasedBy { value } if f => {
            Op::IncByNear(float_of(value)?, value::float_tolerance(value))
        }
        ScanKind::DecreasedBy { value } if f => {
            Op::DecByNear(float_of(value)?, value::float_tolerance(value))
        }
        ScanKind::IncreasedBy { value } => Op::IncBy(elem_of(vt, value)?),
        ScanKind::DecreasedBy { value } => Op::DecBy(elem_of(vt, value)?),
    })
}

/// The results in one block. `at` is where the block's bytes are in the snapshot file.
enum BlockState {
    Empty,
    All { at: u64 },
    Bits { bits: Vec<u64>, at: u64 },
    Same { bits: Vec<u64>, val: Vec<u8> },
    List { offs: Vec<u32>, vals: Vec<u8> },
}

/// The two files that hold the blocks' bytes from the last scans. Each is filled from its start,
/// one block after the other as they come, so it is never bigger than what is in it.
#[derive(Default)]
struct Snapshots {
    files: OnceLock<[File; 2]>,
    ends: [AtomicU64; 2],
}

impl Snapshots {
    fn files(&self) -> Result<&[File; 2]> {
        if self.files.get().is_none() {
            // (two threads may both get here: the files of the one that comes second are let go of)
            let _ = self
                .files
                .set([tempfile::tempfile()?, tempfile::tempfile()?]);
        }
        self.files
            .get()
            .ok_or_else(|| anyhow!("missing snapshot file"))
    }

    /// Put a block's bytes into one of the files. Gives where they are.
    fn write(&self, which: usize, bytes: &[u8]) -> Result<u64> {
        let file = &self.files()?[which];
        let at = self.ends[which].fetch_add(bytes.len() as u64, Ordering::Relaxed);
        pwrite(file, bytes, at)?;
        Ok(at)
    }

    fn read(&self, which: usize, buf: &mut [u8], at: u64) -> Result<()> {
        Ok(pread(&self.files()?[which], buf, at)?)
    }

    /// Nothing needs what is in this file any more.
    fn clear(&self, which: usize) -> Result<()> {
        self.ends[which].store(0, Ordering::Relaxed);
        if let Some(files) = self.files.get() {
            files[which].set_len(0)?;
        }
        Ok(())
    }
}

/// The positions in one block that pass a scan, as they are found. They are gathered in a bitmap,
/// which takes the same little memory however many there are.
struct Found<'a> {
    buf: &'a [u8],
    step: usize,
    vsize: usize,
    bits: Vec<u64>,
    count: u64,
    first: usize,
    all_same: bool,
}

impl<'a> Found<'a> {
    /// `limit`: the block's own length (`buf` can go on a little after it).
    fn new(buf: &'a [u8], limit: usize, step: usize, vsize: usize) -> Self {
        let positions = limit.div_ceil(step).max(1);
        Found {
            buf,
            step,
            vsize,
            bits: vec![0; positions.div_ceil(64)],
            count: 0,
            first: 0,
            all_same: true,
        }
    }

    #[inline]
    fn value(&self, p: usize) -> &'a [u8] {
        &self.buf[p..p + self.vsize]
    }

    #[inline]
    fn keep(&mut self, p: usize) {
        let i = p / self.step;
        self.bits[i / 64] |= 1 << (i % 64);
        if self.count == 0 {
            self.first = p;
        } else if self.all_same && self.value(p) != self.value(self.first) {
            self.all_same = false;
        }
        self.count += 1;
    }

    /// The block's new state, in the form that takes the least memory. If the values have to go
    /// to a file, it is this one.
    fn into_state(self, snaps: &Snapshots, which: usize) -> Result<(BlockState, u64)> {
        let count = self.count;
        if count == 0 {
            return Ok((BlockState::Empty, 0));
        }
        let list_cost = count * (4 + self.vsize as u64);
        let state = if count <= LIST_THRESHOLD || list_cost <= self.bits.len() as u64 * 8 {
            let mut offs = Vec::with_capacity(count as usize);
            let mut vals = Vec::with_capacity(count as usize * self.vsize);
            for (w, &word) in self.bits.iter().enumerate() {
                let mut x = word;
                while x != 0 {
                    let p = (w * 64 + x.trailing_zeros() as usize) * self.step;
                    offs.push(p as u32);
                    vals.extend_from_slice(self.value(p));
                    x &= x - 1;
                }
            }
            BlockState::List { offs, vals }
        } else if self.all_same {
            BlockState::Same {
                val: self.value(self.first).to_vec(),
                bits: self.bits,
            }
        } else {
            BlockState::Bits {
                at: snaps.write(which, self.buf)?,
                bits: self.bits,
            }
        };
        Ok((state, count))
    }
}

/// The values a block's positions had in the last scan.
enum Before<'a> {
    Each(Vec<u8>),
    Same(&'a [u8]),
}

impl Before<'_> {
    /// The bytes from this position on (at least one value).
    #[inline(always)]
    fn at(&self, p: usize) -> &[u8] {
        match self {
            Before::Each(all) => &all[p..],
            Before::Same(one) => one,
        }
    }
}

struct Block {
    base: u64,
    len: u64,
    /// bytes the block reads past its end, so that a value across the edge of two blocks is found
    /// (by the first of them). None are needed when every value lies at a multiple of its size.
    tail: u64,
    state: BlockState,
    count: u64,
}

/// One result: its address and the value seen by the last scan.
#[derive(Debug, Clone, Serialize)]
pub struct Row {
    pub addr: u64,
    pub prev: Vec<u8>,
}

/// What the results looked like before the last next scan (for "undo scan").
struct UndoState {
    /// per block: its earlier state, or None if the scan didn't touch it
    states: Vec<Option<(BlockState, u64)>>,
    cur: usize,
    count: u64,
    passes: u32,
}

pub struct ScanSession {
    pub opts: ScanOptions,
    /// bytes per value (needle length for text/byte scans)
    vsize: usize,
    step: usize,
    blocks: Vec<Block>,
    snaps: Snapshots,
    /// which of the two snapshot files belongs to the results as they are now
    cur: usize,
    count: u64,
    pub passes: u32,
    needle: Option<Pattern>,
    undo: Option<UndoState>,
}

/// Is this position in the bitmap?
#[inline(always)]
fn is_on(bits: &[u64], i: usize) -> bool {
    bits[i / 64] & (1 << (i % 64)) != 0
}

/// Read `buf.len()` bytes; on failure retry page by page. Returns the readable byte ranges.
pub(crate) fn read_robust(
    proc: &dyn MemoryAccess,
    base: u64,
    buf: &mut [u8],
) -> Vec<(usize, usize)> {
    if proc.read(base, buf) {
        return vec![(0, buf.len())];
    }
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut pos = 0;
    while pos < buf.len() {
        let n = (buf.len() - pos).min(PAGE - ((base as usize + pos) % PAGE));
        if proc.read(base + pos as u64, &mut buf[pos..pos + n]) {
            match out.last_mut() {
                Some(last) if last.1 == pos => last.1 = pos + n,
                _ => out.push((pos, pos + n)),
            }
        } else {
            buf[pos..pos + n].fill(0);
        }
        pos += n;
    }
    out
}

/// Aligned positions `p` (relative to block start) with `p + vsize <= end` for every valid range.
fn positions(
    valid: &[(usize, usize)],
    step: usize,
    vsize: usize,
    limit: usize,
) -> impl Iterator<Item = usize> + '_ {
    valid.iter().flat_map(move |&(s, e)| {
        let first = s.div_ceil(step) * step;
        let stop = e.min(limit + vsize - 1);
        (first..)
            .step_by(step)
            .take_while(move |p| p + vsize <= stop && *p < limit)
    })
}

impl ScanSession {
    pub fn count(&self) -> u64 {
        self.count
    }

    pub fn value_size(&self) -> usize {
        self.vsize
    }

    /// Start a new scan.
    pub fn first(
        proc: &dyn MemoryAccess,
        opts: ScanOptions,
        kind: &ScanKind,
        prog: &Progress,
    ) -> Result<ScanSession> {
        if !kind.allowed_first() {
            bail!("That kind of scan compares with a previous scan. For a first scan, use Exact value, Bigger than, Smaller than, Between, or Unknown initial value.");
        }
        let vt = opts.value_type;
        let mut needle = None;
        let vsize = if vt.is_numeric() {
            vt.size()
        } else {
            let ScanKind::Exact { value } = kind else {
                bail!("Text and byte-array scans only support Exact value");
            };
            let p = if vt == ValueType::Bytes {
                Pattern::parse(value)?
            } else {
                let b = value::encode(vt, value)?;
                if b.is_empty() {
                    bail!("Enter some text to search for");
                }
                Pattern::from_exact(b)
            };
            let n = p.len();
            needle = Some(p);
            n
        };
        let step = if vt.is_numeric() && opts.aligned {
            vsize
        } else {
            1
        };

        // pick regions and split them into blocks
        let mut blocks = Vec::new();
        for r in proc.regions() {
            if !r.readable
                || (opts.writable_only && !r.writable)
                || (!opts.include_mapped && r.kind == RegionKind::Mapped)
            {
                continue;
            }
            let end = r.base + r.size;
            let mut b = r.base;
            while b < end {
                let len = (end - b).min(BLOCK_SIZE);
                blocks.push(Block {
                    base: b,
                    len,
                    tail: (end - b - len).min((vsize - step) as u64),
                    state: BlockState::Empty,
                    count: 0,
                });
                b += len;
            }
        }
        if blocks.is_empty() {
            bail!("Found no memory to scan in that program");
        }
        prog.set_total(blocks.iter().map(|b| b.len).sum());
        prog.set_stage("Scanning");

        let mut s = ScanSession {
            opts,
            vsize,
            step,
            blocks: Vec::new(),
            snaps: Snapshots::default(),
            cur: 0,
            count: 0,
            passes: 1,
            needle,
            undo: None,
        };
        let states: Vec<Result<(BlockState, u64)>> = blocks
            .par_iter()
            .map(|b| {
                if prog.cancelled() {
                    return Ok((BlockState::Empty, 0));
                }
                let r = s.first_block(proc, b, kind);
                prog.add(b.len);
                r
            })
            .collect();
        if prog.cancelled() {
            bail!("Scan cancelled");
        }
        for (b, st) in blocks.iter_mut().zip(states) {
            let (state, count) = st?;
            b.state = state;
            b.count = count;
        }
        s.blocks = blocks;
        s.count = s.blocks.iter().map(|b| b.count).sum();
        Ok(s)
    }

    fn first_block(
        &self,
        proc: &dyn MemoryAccess,
        b: &Block,
        kind: &ScanKind,
    ) -> Result<(BlockState, u64)> {
        let mut buf = vec![0u8; (b.len + b.tail) as usize];
        let valid = read_robust(proc, b.base, &mut buf);
        if valid.is_empty() {
            return Ok((BlockState::Empty, 0));
        }
        let limit = b.len as usize;
        let vt = self.opts.value_type;
        if *kind == ScanKind::Unknown && valid == [(0, buf.len())] {
            let count = positions(&valid, self.step, self.vsize, limit).count() as u64;
            let at = self.snaps.write(self.cur, &buf)?;
            return Ok((BlockState::All { at }, count));
        }
        let mut found = Found::new(&buf, limit, self.step, self.vsize);
        if let Some(needle) = &self.needle {
            for &(s, e) in &valid {
                needle.find_each(&buf[s..e], |i| {
                    if s + i < limit {
                        found.keep(s + i);
                    }
                    true
                });
            }
        } else {
            with_elem!(vt, T => {
                let op: Op<T> = build_op::<T>(vt, kind)?;
                let zero = T::load(&[0u8; 8]);
                for p in positions(&valid, self.step, self.vsize, limit) {
                    if op.test(T::load(&buf[p..]), zero) {
                        found.keep(p);
                    }
                }
            });
        }
        found.into_state(&self.snaps, self.cur)
    }

    /// Narrow the current results.
    pub fn next(
        &mut self,
        proc: &dyn MemoryAccess,
        kind: &ScanKind,
        prog: &Progress,
    ) -> Result<()> {
        if *kind == ScanKind::Unknown {
            bail!("Unknown initial value only works as a first scan");
        }
        let vt = self.opts.value_type;
        if !vt.is_numeric()
            && !matches!(
                kind,
                ScanKind::Exact { .. } | ScanKind::Changed | ScanKind::Unchanged
            )
        {
            bail!("Text and byte-array scans support Exact value, Changed and Unchanged");
        }
        let new_needle = match (kind, vt.is_numeric()) {
            (ScanKind::Exact { value }, false) => {
                let p = if vt == ValueType::Bytes {
                    Pattern::parse(value)?
                } else {
                    Pattern::from_exact(value::encode(vt, value)?)
                };
                if p.len() != self.vsize {
                    bail!(
                        "The new value must be the same length as the first one ({} bytes)",
                        self.vsize
                    );
                }
                Some(p)
            }
            _ => None,
        };
        if vt.is_numeric() {
            // a number that can't be read is said before anything is given up
            with_elem!(vt, T => { build_op::<T>(vt, kind)?; });
        }
        let other = 1 - self.cur;
        // From here on this scan writes over the file that may hold the values from two scans back.
        // If it is cancelled or fails, going back there would bring wrong values.
        let in_the_file = |s: &Option<(BlockState, u64)>| {
            matches!(
                s,
                Some((BlockState::All { .. } | BlockState::Bits { .. }, _))
            )
        };
        if self
            .undo
            .as_ref()
            .is_some_and(|u| u.states.iter().any(in_the_file))
        {
            self.undo = None;
        }
        self.snaps.clear(other)?;
        prog.set_total(
            self.blocks
                .iter()
                .filter(|b| b.count > 0)
                .map(|b| b.len)
                .sum(),
        );
        prog.set_stage("Scanning");
        let results: Vec<Result<(BlockState, u64)>> = self
            .blocks
            .par_iter()
            .map(|b| {
                if b.count == 0 || prog.cancelled() {
                    return Ok((BlockState::Empty, 0));
                }
                let r = self.next_block(proc, b, kind, new_needle.as_ref(), other);
                prog.add(b.len);
                r
            })
            .collect();
        if prog.cancelled() {
            bail!("Scan cancelled");
        }
        let mut states = Vec::with_capacity(results.len());
        for r in results {
            states.push(r?);
        }
        // keep the earlier results so this scan can be undone (their snapshot file isn't touched until
        // the scan after this one, which gives this up before it starts)
        let mut undo = UndoState {
            states: Vec::with_capacity(self.blocks.len()),
            cur: self.cur,
            count: self.count,
            passes: self.passes,
        };
        for (b, (state, count)) in self.blocks.iter_mut().zip(states) {
            if b.count == 0 {
                undo.states.push(None);
                continue;
            }
            let old = std::mem::replace(&mut b.state, state);
            undo.states.push(Some((old, b.count)));
            b.count = count;
        }
        self.undo = Some(undo);
        self.cur = other;
        self.count = self.blocks.iter().map(|b| b.count).sum();
        self.passes += 1;
        Ok(())
    }

    /// Whether the last next scan can be undone.
    pub fn can_undo(&self) -> bool {
        self.undo.is_some()
    }

    /// Bring back the results from before the last next scan. Only one step can be undone.
    pub fn undo(&mut self) -> Result<()> {
        let u = self
            .undo
            .take()
            .ok_or_else(|| anyhow!("There's no scan to undo"))?;
        for (b, saved) in self.blocks.iter_mut().zip(u.states) {
            if let Some((state, count)) = saved {
                b.state = state;
                b.count = count;
            }
        }
        self.cur = u.cur;
        self.count = u.count;
        self.passes = u.passes;
        Ok(())
    }

    fn next_block(
        &self,
        proc: &dyn MemoryAccess,
        b: &Block,
        kind: &ScanKind,
        needle: Option<&Pattern>,
        other: usize,
    ) -> Result<(BlockState, u64)> {
        let vs = self.vsize;
        let vt = self.opts.value_type;
        match &b.state {
            BlockState::Empty => Ok((BlockState::Empty, 0)),
            BlockState::List { offs, vals } => {
                // current values for each listed offset
                let mut cur = vec![0u8; offs.len() * vs];
                let mut ok = vec![true; offs.len()];
                if offs.len() >= 512 {
                    let mut buf = vec![0u8; (b.len + b.tail) as usize];
                    let valid = read_robust(proc, b.base, &mut buf);
                    for (i, &o) in offs.iter().enumerate() {
                        let o = o as usize;
                        let inside = valid.iter().any(|&(s, e)| o >= s && o + vs <= e);
                        if inside {
                            cur[i * vs..(i + 1) * vs].copy_from_slice(&buf[o..o + vs]);
                        } else {
                            ok[i] = false;
                        }
                    }
                } else {
                    for (i, &o) in offs.iter().enumerate() {
                        ok[i] = proc.read(b.base + o as u64, &mut cur[i * vs..(i + 1) * vs]);
                    }
                }
                let mut noffs = Vec::new();
                let mut nvals = Vec::new();
                let keep = |i: usize| -> bool {
                    let c = &cur[i * vs..(i + 1) * vs];
                    let p = &vals[i * vs..(i + 1) * vs];
                    if !vt.is_numeric() {
                        return match kind {
                            ScanKind::Exact { .. } => {
                                needle.map(|n| n.matches_at(c, 0)).unwrap_or(false)
                            }
                            ScanKind::Changed => c != p,
                            ScanKind::Unchanged => c == p,
                            _ => false,
                        };
                    }
                    true
                };
                if vt.is_numeric() {
                    with_elem!(vt, T => {
                        let op: Op<T> = build_op::<T>(vt, kind)?;
                        for (i, &o) in offs.iter().enumerate() {
                            if !ok[i] { continue; }
                            let c = T::load(&cur[i * vs..]);
                            let p = T::load(&vals[i * vs..]);
                            if op.test(c, p) {
                                noffs.push(o);
                                nvals.extend_from_slice(&cur[i * vs..(i + 1) * vs]);
                            }
                        }
                    });
                } else {
                    for (i, &o) in offs.iter().enumerate() {
                        if ok[i] && keep(i) {
                            noffs.push(o);
                            nvals.extend_from_slice(&cur[i * vs..(i + 1) * vs]);
                        }
                    }
                }
                let n = noffs.len() as u64;
                Ok((
                    BlockState::List {
                        offs: noffs,
                        vals: nvals,
                    },
                    n,
                ))
            }
            BlockState::All { .. } | BlockState::Bits { .. } | BlockState::Same { .. } => {
                let mut buf = vec![0u8; (b.len + b.tail) as usize];
                let valid = read_robust(proc, b.base, &mut buf);
                let from_file = |at: u64| -> Result<Before> {
                    let mut all = vec![0u8; buf.len()];
                    self.snaps.read(self.cur, &mut all, at)?;
                    Ok(Before::Each(all))
                };
                let (bits, before) = match &b.state {
                    BlockState::Bits { bits, at } => (Some(bits), from_file(*at)?),
                    BlockState::Same { bits, val } => (Some(bits), Before::Same(val)),
                    BlockState::All { at } => (None, from_file(*at)?),
                    BlockState::Empty | BlockState::List { .. } => unreachable!(),
                };
                let limit = b.len as usize;
                let mut found = Found::new(&buf, limit, self.step, vs);
                let candidates = positions(&valid, self.step, vs, limit)
                    .filter(|p| bits.is_none_or(|bits| is_on(bits, p / self.step)));
                if vt.is_numeric() {
                    with_elem!(vt, T => {
                        let op: Op<T> = build_op::<T>(vt, kind)?;
                        for p in candidates {
                            if op.test(T::load(&buf[p..]), T::load(before.at(p))) {
                                found.keep(p);
                            }
                        }
                    });
                } else {
                    for p in candidates {
                        let same = buf[p..p + vs] == before.at(p)[..vs];
                        if match kind {
                            ScanKind::Exact { .. } => needle.is_some_and(|n| n.matches_at(&buf, p)),
                            ScanKind::Changed => !same,
                            ScanKind::Unchanged => same,
                            _ => false,
                        } {
                            found.keep(p);
                        }
                    }
                }
                found.into_state(&self.snaps, other)
            }
        }
    }

    /// Up to `max` results starting at result number `start`.
    pub fn rows(&self, start: u64, max: usize) -> Vec<Row> {
        let mut out = Vec::new();
        let mut skip = start;
        for b in &self.blocks {
            if out.len() >= max {
                break;
            }
            if skip >= b.count {
                skip -= b.count;
                continue;
            }
            match &b.state {
                BlockState::Empty => {}
                BlockState::List { offs, vals } => {
                    for (i, &o) in offs.iter().enumerate().skip(skip as usize) {
                        if out.len() >= max {
                            break;
                        }
                        out.push(Row {
                            addr: b.base + o as u64,
                            prev: vals[i * self.vsize..(i + 1) * self.vsize].to_vec(),
                        });
                    }
                }
                BlockState::All { .. } | BlockState::Bits { .. } | BlockState::Same { .. } => {
                    let npos = (b.len as usize).div_ceil(self.step);
                    let mut seen = 0u64;
                    for i in 0..npos {
                        if out.len() >= max {
                            break;
                        }
                        let p = i * self.step;
                        if p + self.vsize > (b.len + b.tail) as usize {
                            break;
                        }
                        let on = match &b.state {
                            BlockState::Bits { bits, .. } | BlockState::Same { bits, .. } => {
                                is_on(bits, i)
                            }
                            _ => true,
                        };
                        if !on {
                            continue;
                        }
                        if seen < skip {
                            seen += 1;
                            continue;
                        }
                        let mut prev = vec![0u8; self.vsize];
                        match &b.state {
                            BlockState::All { at } | BlockState::Bits { at, .. } => {
                                let _ = self.snaps.read(self.cur, &mut prev, at + p as u64);
                            }
                            BlockState::Same { val, .. } => prev.copy_from_slice(val),
                            BlockState::Empty | BlockState::List { .. } => {}
                        }
                        out.push(Row {
                            addr: b.base + p as u64,
                            prev,
                        });
                    }
                }
            }
            skip = 0;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeProcess;

    fn opts(vt: ValueType) -> ScanOptions {
        ScanOptions {
            value_type: vt,
            aligned: true,
            writable_only: true,
            include_mapped: false,
        }
    }

    /// How much memory the results take.
    fn kept(s: &ScanSession) -> usize {
        let of = |state: &BlockState| match state {
            BlockState::Empty | BlockState::All { .. } => 0,
            BlockState::Bits { bits, .. } => bits.len() * 8,
            BlockState::Same { bits, val } => bits.len() * 8 + val.len(),
            BlockState::List { offs, vals } => offs.len() * 4 + vals.len(),
        };
        let undo = s.undo.iter().flat_map(|u| &u.states).flatten();
        s.blocks.iter().map(|b| of(&b.state)).sum::<usize>()
            + undo.map(|(state, _)| of(state)).sum::<usize>()
    }

    fn exact(value: &str) -> ScanKind {
        ScanKind::Exact {
            value: value.into(),
        }
    }

    /// One area of memory, all zeros.
    fn zeros(size: u64) -> FakeProcess {
        let fp = FakeProcess::new();
        fp.add_region(HEAP, size, true, RegionKind::Private);
        fp
    }
    const HEAP: u64 = 0x1000_0000;
    const MB: u64 = 1024 * 1024;

    #[test]
    fn a_number_that_is_everywhere_takes_little_memory() {
        // every kind of value, and every first scan that a zero passes
        for (vt, kind) in [
            (ValueType::U32, exact("0")),
            (ValueType::U64, exact("0")),
            (ValueType::F32, exact("0")),
            (
                ValueType::I32,
                ScanKind::Smaller {
                    value: "100".into(),
                },
            ),
            (ValueType::Bytes, exact("00 00 00 00")),
            (ValueType::Bytes, exact("00 ?? 00 ??")),
        ] {
            let fp = zeros(20 * MB);
            // not all the same number, so the earlier values have to be kept somewhere
            for i in 0..1000 {
                fp.write_u32(HEAP + i * 4096, 1);
            }
            let prog = Progress::default();
            let mut s = ScanSession::first(&fp, opts(vt), &kind, &prog).unwrap();
            assert!(s.count() > 2_000_000, "{vt:?}: {}", s.count());
            let most = 20 * MB as usize / 3;
            assert!(kept(&s) < most, "{vt:?} {kind:?}: {}", kept(&s));
            // the next scan, and what undoing it needs, don't take much either
            s.next(&fp, &ScanKind::Unchanged, &prog).unwrap();
            assert!(kept(&s) < most, "{vt:?} {kind:?}, next: {}", kept(&s));
        }
    }

    #[test]
    fn what_is_kept_on_disk_is_only_what_is_needed() {
        let on_disk = |s: &ScanSession| {
            let len = |f: &File| f.metadata().unwrap().len();
            s.snaps.files.get().map(|f| [len(&f[0]), len(&f[1])])
        };
        let fp = zeros(20 * MB);
        let (u32s, prog) = (opts(ValueType::U32), Progress::default());
        // places that all hold the same number need no file: the number is kept once
        let mut s = ScanSession::first(&fp, u32s.clone(), &exact("0"), &prog).unwrap();
        s.next(&fp, &exact("0"), &prog).unwrap();
        assert_eq!(on_disk(&s), None);
        // different numbers do, and the file that held those from two scans back is emptied
        for i in 0..5 * MB {
            fp.write_u32(HEAP + i * 4, i as u32);
        }
        let mut s = ScanSession::first(&fp, u32s, &ScanKind::Unknown, &prog).unwrap();
        assert_eq!(on_disk(&s), Some([20 * MB, 0]));
        s.next(&fp, &ScanKind::Unchanged, &prog).unwrap();
        assert_eq!(on_disk(&s), Some([20 * MB; 2]));
        s.next(&fp, &exact("5"), &prog).unwrap();
        assert_eq!(on_disk(&s), Some([0, 20 * MB]));
    }

    #[test]
    fn results_that_are_everywhere_are_right() {
        let fp = zeros(20 * MB);
        for i in 0..1000u64 {
            fp.write_u32(HEAP + i * 4096, (i % 50) as u32);
        }
        let (there, prog) = (HEAP + 17 * MB, Progress::default());
        let all = (20 * MB / 4) as usize;
        for kind in [exact("0"), ScanKind::Smaller { value: "40".into() }] {
            fp.write_u32(there, 0);
            let mut s = ScanSession::first(&fp, opts(ValueType::I32), &kind, &prog).unwrap();
            let out = (0..1000)
                .filter(|i| match &kind {
                    ScanKind::Exact { .. } => i % 50 != 0,
                    _ => i % 50 >= 40,
                })
                .count();
            assert_eq!(s.count(), (all - out) as u64, "{kind:?}");
            // each row has its place and the value that was there
            let rows = s.rows(0, 3);
            assert_eq!(rows[0].addr, HEAP);
            assert_eq!(rows[1].addr, HEAP + 4);
            assert_eq!(rows[0].prev, [0, 0, 0, 0]);
            let last = s.rows(s.count() - 1, 5);
            assert_eq!(last.len(), 1);
            assert_eq!(last[0].addr, HEAP + 20 * MB - 4);
            if let ScanKind::Smaller { .. } = kind {
                let one = s.rows(0, 2000).into_iter().find(|r| r.addr == HEAP + 4096);
                assert_eq!(one.unwrap().prev, [1, 0, 0, 0]);
            }
            // only what changed is left, with the value it had before
            let before = s.count();
            fp.write_u32(there, 7);
            s.next(&fp, &ScanKind::Increased, &prog).unwrap();
            assert_eq!(s.count(), 1, "{kind:?}");
            assert_eq!(s.rows(0, 5)[0].addr, there);
            assert_eq!(s.rows(0, 5)[0].prev, [7, 0, 0, 0]);
            // and back again
            s.undo().unwrap();
            assert_eq!(s.count(), before);
            s.next(&fp, &exact("7"), &prog).unwrap();
            let found: Vec<u64> = s.rows(0, 100).iter().map(|r| r.addr).collect();
            assert!(found.contains(&there), "{kind:?} {found:X?}");
        }
    }

    #[test]
    fn bytes_that_are_everywhere_are_right() {
        let fp = zeros(17 * MB);
        let (a, prog) = (HEAP + 5 * MB, Progress::default());
        fp.write_bytes(a, &[0, 9, 0, 8]);
        // (one that lies across the edge of two blocks, and one at the very end)
        let edge = HEAP + BLOCK_SIZE - 2;
        let end = HEAP + 17 * MB - 4;
        for text in ["00 00 00 00", "00 ?? 00 ??"] {
            let mut s =
                ScanSession::first(&fp, opts(ValueType::Bytes), &exact(text), &prog).unwrap();
            let all = 17 * MB - 3;
            // what the four bytes at `a` keep from matching
            let missing = if text.contains('?') { 3 } else { 6 };
            assert_eq!(s.count(), all - missing, "{text}");
            let at = |s: &ScanSession, i| s.rows(i, 1)[0].addr;
            assert_eq!(at(&s, s.count() - 1), end);
            fp.write_bytes(edge, &[0, 1, 0, 1]);
            fp.write_bytes(end, &[0, 2, 0, 2]);
            s.next(&fp, &ScanKind::Changed, &prog).unwrap();
            let found: Vec<u64> = s.rows(0, 100).iter().map(|r| r.addr).collect();
            assert!(found.contains(&edge) && found.contains(&end), "{found:X?}");
            assert!(!found.contains(&a), "{found:X?}");
            s.undo().unwrap();
            assert_eq!(s.count(), all - missing);
            s.next(&fp, &exact("00 01 00 01"), &prog).unwrap();
            assert_eq!(s.count(), 1, "{text}");
            assert_eq!(at(&s, 0), edge);
            assert_eq!(s.rows(0, 1)[0].prev, [0, 1, 0, 1]);
            fp.write_bytes(edge, &[0; 4]);
            fp.write_bytes(end, &[0; 4]);
        }
    }

    #[test]
    fn a_value_across_the_edge_of_two_blocks_is_found() {
        let anywhere = ScanOptions {
            aligned: false,
            ..opts(ValueType::U32)
        };
        let prog = Progress::default();
        for back in 1..4 {
            let fp = zeros(BLOCK_SIZE + MB);
            let there = HEAP + BLOCK_SIZE - back;
            let last = HEAP + BLOCK_SIZE + MB - 4;
            fp.write_u32(there, 0x0D0C_0B0A);
            fp.write_u32(last, 0x0D0C_0B0A);
            let number = exact("0x0D0C0B0A");
            let mut s = ScanSession::first(&fp, anywhere.clone(), &number, &prog).unwrap();
            let found = |s: &ScanSession| s.rows(0, 9).iter().map(|r| r.addr).collect::<Vec<_>>();
            assert_eq!(found(&s), [there, last]);
            s.next(&fp, &number, &prog).unwrap();
            assert_eq!(found(&s), [there, last]);

            // the same from an unknown starting value
            let mut s =
                ScanSession::first(&fp, anywhere.clone(), &ScanKind::Unknown, &prog).unwrap();
            assert_eq!(s.count(), BLOCK_SIZE + MB - 3, "every place, each once");
            assert_eq!(s.rows(s.count() - 1, 2).len(), 1);
            assert_eq!(s.rows(s.count() - 1, 2)[0].addr, last);
            s.next(&fp, &ScanKind::Unchanged, &prog).unwrap();
            assert_eq!(s.count(), BLOCK_SIZE + MB - 3);
            s.next(&fp, &number, &prog).unwrap();
            assert_eq!(found(&s), [there, last]);
            assert_eq!(s.rows(0, 1)[0].prev, [0x0A, 0x0B, 0x0C, 0x0D]);
        }
    }

    #[test]
    fn a_cancelled_scan_costs_the_undo_only_where_its_values_are_gone() {
        // few results: the values are in memory, so undo still works after a cancelled scan
        let fp = zeros(MB);
        fp.write_u32(HEAP + 64, 5);
        let (prog, stopped) = (Progress::default(), Progress::default());
        stopped.request_cancel();
        let mut s = ScanSession::first(&fp, opts(ValueType::U32), &exact("5"), &prog).unwrap();
        s.next(&fp, &ScanKind::Unchanged, &prog).unwrap();
        assert!(s.next(&fp, &ScanKind::Changed, &stopped).is_err());
        assert!(s.can_undo());
        s.undo().unwrap();
        assert_eq!(s.rows(0, 5)[0].prev, [5, 0, 0, 0]);
        // results everywhere with different values: those are in a file that is written over
        for i in 0..200 {
            fp.write_u32(HEAP + i * 4096, 1);
        }
        let small = ScanKind::Smaller { value: "3".into() };
        let mut s = ScanSession::first(&fp, opts(ValueType::U32), &small, &prog).unwrap();
        s.next(&fp, &ScanKind::Unchanged, &prog).unwrap();
        assert!(s.can_undo());
        assert!(s.next(&fp, &ScanKind::Changed, &stopped).is_err());
        assert!(!s.can_undo());
    }

    #[test]
    fn undo_next_scan() {
        let fp = FakeProcess::new();
        fp.add_region(0x10000, 0x20000, true, RegionKind::Private);
        for i in 0..50u64 {
            fp.write_u32(0x10000 + i * 64, 777);
        }
        let prog = Progress::default();
        let mut s = ScanSession::first(
            &fp,
            opts(ValueType::U32),
            &ScanKind::Exact {
                value: "777".into(),
            },
            &prog,
        )
        .unwrap();
        assert_eq!(s.count(), 50);
        assert!(!s.can_undo());
        fp.write_u32(0x10000, 778);
        s.next(
            &fp,
            &ScanKind::Exact {
                value: "778".into(),
            },
            &prog,
        )
        .unwrap();
        assert_eq!((s.count(), s.passes), (1, 2));
        s.undo().unwrap();
        assert_eq!((s.count(), s.passes), (50, 1));
        assert!(s.undo().is_err(), "only one step");
        // results work as before the undone scan
        s.next(&fp, &ScanKind::Unchanged, &prog).unwrap();
        assert_eq!(s.count(), 49);

        // the same with an unknown first scan (results kept on disk)
        let mut s =
            ScanSession::first(&fp, opts(ValueType::U32), &ScanKind::Unknown, &prog).unwrap();
        let all = s.count();
        fp.write_u32(0x10040, 1000);
        s.next(&fp, &ScanKind::Increased, &prog).unwrap();
        assert_eq!(s.count(), 1);
        fp.write_u32(0x10040, 2000);
        s.next(&fp, &ScanKind::Unchanged, &prog).unwrap();
        assert_eq!(s.count(), 0);
        s.undo().unwrap();
        assert_eq!(s.count(), 1);
        assert_eq!(s.rows(0, 10)[0].addr, 0x10040);
        assert!(all > 1000);
    }

    /// Memory whose scan is cancelled by the first read of it: that piece is still finished.
    struct CancelOnRead<'a>(&'a FakeProcess, &'a Progress);
    impl MemoryAccess for CancelOnRead<'_> {
        fn pid(&self) -> u32 {
            self.0.pid()
        }
        fn pointer_size(&self) -> usize {
            self.0.pointer_size()
        }
        fn read(&self, addr: u64, buf: &mut [u8]) -> bool {
            self.1.request_cancel();
            self.0.read(addr, buf)
        }
        fn write(&self, addr: u64, data: &[u8]) -> bool {
            self.0.write(addr, data)
        }
        fn regions(&self) -> Vec<crate::process::Region> {
            self.0.regions()
        }
        fn modules(&self) -> Vec<crate::process::Module> {
            self.0.modules()
        }
        fn is_alive(&self) -> bool {
            true
        }
    }

    #[test]
    fn a_cancelled_scan_never_leaves_an_undo_with_wrong_values() {
        let fp = FakeProcess::new();
        fp.add_region(0x10000, 0x20000, true, RegionKind::Private);
        fp.write_u32(0x10100, 100);
        let prog = Progress::default();
        let mut s =
            ScanSession::first(&fp, opts(ValueType::U32), &ScanKind::Unknown, &prog).unwrap();
        s.next(&fp, &ScanKind::Unchanged, &prog).unwrap();
        let found = s.count();
        assert!(s.can_undo());

        fp.write_u32(0x10100, 50);
        let stop = Progress::default();
        let r = s.next(&CancelOnRead(&fp, &stop), &ScanKind::Unchanged, &stop);
        assert!(r.is_err(), "cancelled");
        // the file with the values from two scans back has been written over
        assert!(!s.can_undo());
        assert!(s.undo().is_err());
        // the results themselves are as they were, with the values of the last finished scan
        assert_eq!((s.count(), s.passes), (found, 2));
        s.next(&fp, &ScanKind::Decreased, &prog).unwrap();
        assert_eq!(s.count(), 1);
        assert_eq!(s.rows(0, 10)[0].addr, 0x10100);
    }

    #[test]
    fn a_cancelled_scan_keeps_the_undo_when_nothing_was_written_over() {
        // (few results are kept in memory, not in the files)
        let fp = FakeProcess::new();
        fp.add_region(0x10000, 0x20000, true, RegionKind::Private);
        fp.write_u32(0x10100, 777);
        fp.write_u32(0x10200, 777);
        let prog = Progress::default();
        let exact = ScanKind::Exact {
            value: "777".into(),
        };
        let mut s = ScanSession::first(&fp, opts(ValueType::U32), &exact, &prog).unwrap();
        fp.write_u32(0x10200, 5);
        s.next(&fp, &exact, &prog).unwrap();
        let stop = Progress::default();
        assert!(s.next(&CancelOnRead(&fp, &stop), &exact, &stop).is_err());
        s.undo().unwrap();
        assert_eq!(s.count(), 2);
    }

    #[test]
    fn a_number_that_cannot_be_read_costs_nothing() {
        let fp = FakeProcess::new();
        fp.add_region(0x10000, 0x20000, true, RegionKind::Private);
        let prog = Progress::default();
        let mut s =
            ScanSession::first(&fp, opts(ValueType::U32), &ScanKind::Unknown, &prog).unwrap();
        s.next(&fp, &ScanKind::Unchanged, &prog).unwrap();
        let typo = ScanKind::Exact { value: "1o".into() };
        assert!(s.next(&fp, &typo, &prog).is_err());
        assert!(s.can_undo(), "nothing was scanned, so nothing is lost");
    }

    #[test]
    fn exact_then_narrow() {
        let fp = FakeProcess::new();
        let heap = fp.add_region(0x10000, 0x40000, true, crate::process::RegionKind::Private);
        // many 100s, one of which we track
        for i in 0..50u64 {
            fp.write_u32(heap + i * 0x100, 100);
        }
        let target = heap + 0x1230;
        fp.write_u32(target, 100);
        let p = Progress::new();
        let mut s = ScanSession::first(
            &fp,
            opts(ValueType::U32),
            &ScanKind::Exact {
                value: "100".into(),
            },
            &p,
        )
        .unwrap();
        assert_eq!(s.count(), 51);
        fp.write_u32(target, 95);
        s.next(&fp, &ScanKind::Decreased, &p).unwrap();
        assert_eq!(s.count(), 1);
        assert_eq!(s.rows(0, 10)[0].addr, target);
        fp.write_u32(target, 105);
        s.next(&fp, &ScanKind::IncreasedBy { value: "10".into() }, &p)
            .unwrap();
        assert_eq!(s.count(), 1);
    }

    #[test]
    fn unknown_then_changed() {
        let fp = FakeProcess::new();
        let heap = fp.add_region(
            0x100000,
            0x200000,
            true,
            crate::process::RegionKind::Private,
        );
        let target = heap + 0x8888;
        fp.write_f32(target, 50.0);
        let p = Progress::new();
        let mut s = ScanSession::first(&fp, opts(ValueType::F32), &ScanKind::Unknown, &p).unwrap();
        assert_eq!(s.count(), 0x200000 / 4);
        fp.write_f32(target, 40.0);
        s.next(&fp, &ScanKind::Decreased, &p).unwrap();
        assert_eq!(s.count(), 1);
        assert_eq!(s.rows(0, 5)[0].addr, target);
        s.next(&fp, &ScanKind::Unchanged, &p).unwrap();
        assert_eq!(s.count(), 1);
        fp.write_f32(target, 40.2);
        s.next(
            &fp,
            &ScanKind::Exact {
                value: "40.2".into(),
            },
            &p,
        )
        .unwrap();
        assert_eq!(s.count(), 1);
    }

    #[test]
    fn unknown_unchanged_stays_bitmap_then_lists() {
        let fp = FakeProcess::new();
        let heap = fp.add_region(
            0x100000,
            0x100000,
            true,
            crate::process::RegionKind::Private,
        );
        let p = Progress::new();
        let mut s = ScanSession::first(&fp, opts(ValueType::U32), &ScanKind::Unknown, &p).unwrap();
        // change every 4th value
        for i in (0..0x100000u64).step_by(16) {
            fp.write_u32(heap + i, 7);
        }
        s.next(&fp, &ScanKind::Unchanged, &p).unwrap();
        assert_eq!(s.count(), 0x100000 / 4 - 0x100000 / 16);
        s.next(&fp, &ScanKind::Unchanged, &p).unwrap();
        assert_eq!(s.count(), 0x100000 / 4 - 0x100000 / 16);
        fp.write_u32(heap + 4, 9);
        s.next(&fp, &ScanKind::Changed, &p).unwrap();
        assert_eq!(s.count(), 1);
        assert_eq!(s.rows(0, 2)[0].addr, heap + 4);
    }

    #[test]
    fn text_and_bytes() {
        let fp = FakeProcess::new();
        let heap = fp.add_region(0x200000, 0x10000, true, crate::process::RegionKind::Private);
        fp.write_bytes(heap + 0x101, b"Kliff Macduff");
        let p = Progress::new();
        let s = ScanSession::first(
            &fp,
            opts(ValueType::String),
            &ScanKind::Exact {
                value: "Kliff".into(),
            },
            &p,
        )
        .unwrap();
        assert_eq!(s.count(), 1);
        assert_eq!(s.rows(0, 1)[0].addr, heap + 0x101);
        let mut s2 = ScanSession::first(
            &fp,
            opts(ValueType::Bytes),
            &ScanKind::Exact {
                value: "4B 6C ?? 66".into(),
            },
            &p,
        )
        .unwrap();
        assert_eq!(s2.count(), 1);
        fp.write_bytes(heap + 0x103, b"X");
        s2.next(&fp, &ScanKind::Changed, &p).unwrap();
        assert_eq!(s2.count(), 1);
    }

    #[test]
    fn unreadable_page_is_skipped() {
        let fp = FakeProcess::new();
        let heap = fp.add_region(0x300000, 0x20000, true, crate::process::RegionKind::Private);
        fp.write_u32(heap + 0x10, 4242);
        fp.write_u32(heap + 0x5010, 4242);
        fp.set_unreadable(heap + 0x5000, 0x1000);
        let p = Progress::new();
        let s = ScanSession::first(
            &fp,
            opts(ValueType::U32),
            &ScanKind::Exact {
                value: "4242".into(),
            },
            &p,
        )
        .unwrap();
        assert_eq!(s.count(), 1);
    }
}
