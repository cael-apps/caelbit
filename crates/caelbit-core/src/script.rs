//! Extensions: Rhai scripts in a sandbox.
//!
//! What a script CAN do: read and write the attached program's memory, look up modules, search for
//! byte patterns, follow pointer chains, register names usable in table addresses, add buttons/
//! toggles/number boxes/labels and lists to pick from to the Extensions panel (in sections with a
//! title, if it likes), bind hotkeys, and log messages.
//! What it CAN'T do: touch files, the network, other programs, or run forever — Rhai has no file or
//! network functions, module imports and `eval` are disabled, and every call is limited to a fixed
//! number of operations and to a few seconds.
//!
//! Lifecycle: the script's top level runs once when the extension is enabled (use it to create
//! controls). Optional functions: `on_attach()`, `on_detach()`, `on_tick()` (every 100 ms while
//! enabled and attached). Functions can keep state in `this` (an object map), e.g. `this.count += 1`.
//! A helper function that uses `this` must be called as a method, `this.helper()`, so it gets `this` too.

use crate::address::{self, AddrCtx};
use crate::hotkey::KeyCombo;
use crate::pattern::Pattern;
use crate::process::{find_module, read_ptr, MemoryAccess, Proc};
use anyhow::{anyhow, Result};
use rhai::{
    Array, Blob, CallFnOptions, Dynamic, Engine, EvalAltResult, FuncArgs, Scope, AST, FLOAT, INT,
};
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const MAX_OPERATIONS: u64 = 2_000_000;

/// Memory is handed out, and can or can't be read, in pieces of this size.
const PAGE: usize = 4096;

type RResult<T> = std::result::Result<T, Box<EvalAltResult>>;

/// How long one call into a script may take when the user asked for it (a button, a list, turning
/// the extension on), and when CaelBit attaches or detaches. The window waits that long at most.
const ACTION_TIME: Duration = Duration::from_secs(10);
/// How long a call may take that CaelBit makes by itself, over and over: `on_tick`, and what a line
/// of text or a picker shows.
const TICK_TIME: Duration = Duration::from_secs(2);

/// How long a call into a script has been going on. The step limit alone doesn't hold a script to
/// any time: looking through all of a game's memory is one step.
struct Clock {
    limit: Duration,
    spent: Duration,
    last: Instant,
}

impl Clock {
    /// The most that counts between two looks at the clock. Looks come every few milliseconds, so
    /// a longer gap is not the script's doing: the PC was asleep, or too busy to run CaelBit. A
    /// script must not be turned off for that.
    const MOST_AT_ONCE: Duration = Duration::from_millis(500);

    fn start(limit: Duration) -> Clock {
        Clock {
            limit,
            spent: Duration::ZERO,
            last: Instant::now(),
        }
    }

    /// Is the time up? Once it is, it stays so until the next call starts a new clock.
    fn over_at(&mut self, now: Instant) -> bool {
        self.spent += now
            .saturating_duration_since(self.last)
            .min(Self::MOST_AT_ONCE);
        self.last = now;
        self.spent > self.limit
    }
}

/// The clock of the call an extension is in, shared with the functions the script calls.
type SharedClock = Arc<Mutex<Clock>>;

fn time_is_up(clock: &SharedClock) -> bool {
    clock.lock().unwrap().over_at(Instant::now())
}

/// What is said when the time was up. (Also how such an error is told from others.)
const TOOK_TOO_LONG: &str = "This took longer than";

fn took_too_long(limit: Duration) -> String {
    format!(
        "{TOOK_TOO_LONG} {} seconds, so it was stopped",
        limit.as_secs_f32()
    )
}

#[derive(Debug, Clone, Serialize)]
pub struct LogLine {
    pub seq: u64,
    pub time_ms: u64,
    pub source: String,
    pub level: String,
    pub text: String,
}

#[derive(Default)]
pub struct Log {
    lines: VecDeque<LogLine>,
    seq: u64,
}

impl Log {
    pub fn push(&mut self, source: &str, level: &str, text: &str) {
        self.seq += 1;
        let time_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        self.lines.push_back(LogLine {
            seq: self.seq,
            time_ms,
            source: source.to_string(),
            level: level.to_string(),
            text: text.to_string(),
        });
        while self.lines.len() > 1000 {
            self.lines.pop_front();
        }
    }
    /// Sequence number of the newest line (0 if none yet).
    pub fn last_seq(&self) -> u64 {
        self.seq
    }
    /// Lines with a sequence number greater than `after`.
    pub fn since(&self, after: u64) -> Vec<LogLine> {
        self.lines
            .iter()
            .filter(|l| l.seq > after)
            .cloned()
            .collect()
    }
}

/// What scripts share with the app.
pub struct HostCtx {
    pub proc: Arc<RwLock<Option<Proc>>>,
    pub addr: Arc<Mutex<AddrCtx>>,
    pub log: Arc<Mutex<Log>>,
}

impl HostCtx {
    pub fn new() -> Arc<HostCtx> {
        Arc::new(HostCtx {
            proc: Arc::new(RwLock::new(None)),
            addr: Arc::new(Mutex::new(AddrCtx::default())),
            log: Arc::new(Mutex::new(Log::default())),
        })
    }
    pub fn log(&self, source: &str, level: &str, text: &str) {
        self.log.lock().unwrap().push(source, level, text);
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Control {
    Button {
        id: usize,
        label: String,
        callback: String,
    },
    Toggle {
        id: usize,
        label: String,
        callback: String,
        on: bool,
    },
    Number {
        id: usize,
        label: String,
        callback: String,
        value: String,
    },
    Label {
        id: usize,
        label: String,
        getter: String,
        text: String,
    },
    /// Not something to click: the title of a section. Every control after it, up to the next
    /// section, is shown in a block of its own under this title.
    Section { id: usize, label: String },
    /// A list to search and choose from. `rows` names the function that gives the rows each time
    /// the list is opened, `callback` the one that is handed the key of the row picked, `getter`
    /// (if the script gave one) the one that says what the picker shows. `text` is what it shows
    /// now; "" means nothing is chosen.
    Picker {
        id: usize,
        label: String,
        rows: String,
        callback: String,
        getter: Option<String>,
        text: String,
    },
}

/// The most rows a picker's list shows. A longer list is cut here.
pub const MAX_PICKER_ROWS: usize = 20_000;

/// What a row of a picker's list has to look like, for the error lines.
const ROW_SHAPE: &str =
    "A row is a text, or [text, key], or [text, key, note], or [text, key, note, second line]; a key is a number or a text, or false for a row that can't be picked.";

/// Every opening of every picker's list gets a number of its own, also across extensions and
/// across an extension being read again, so that a number from an older list never fits a newer one.
static NEXT_LIST: AtomicU64 = AtomicU64::new(1);

/// A picker's list, as the window gets it: what each row shows, and never the keys.
#[derive(Debug, Clone, Serialize)]
pub struct PickerRows {
    /// Which opening of the list this is. It comes back with the choice, so that a choice made in
    /// a list that has been replaced since is not taken for one in the new list.
    pub list: u64,
    /// Each row's text and its note ("" for none), in the script's order.
    pub rows: Vec<(String, String)>,
    /// The positions of the rows that can't be picked: the window greys them out. Left out when
    /// there are none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub off: Vec<usize>,
    /// Each row's second line, shown smaller under its text ("" for none). Left out when no row
    /// has one: the window then shows rows of one line.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<String>,
    /// How many rows the script gave: more than `rows` holds when the list was cut.
    pub total: usize,
}

/// The list a picker was last opened with: what the script gets back for each row. The keys stay
/// here and never go to the window (a key can be a 64-bit number, which the window couldn't hold).
struct KeptList {
    list: u64,
    /// each row's text and key
    rows: Vec<(String, Dynamic)>,
}

/// How a picker is called in an error line.
fn picker_name(label: &str, id: usize) -> String {
    if label.trim().is_empty() {
        format!("list #{id}")
    } else {
        format!("the list for \"{}\"", label.trim())
    }
}

/// What kind of thing a script's value is, in plain words.
fn kind_word(v: &Dynamic) -> &'static str {
    if v.is_string() {
        "a text"
    } else if v.is_int() {
        "a whole number"
    } else if v.is_float() {
        "a decimal number"
    } else if v.is_bool() {
        "true or false"
    } else if v.is_array() {
        "a list"
    } else if v.is_map() {
        "an object map"
    } else if v.is_blob() {
        "a block of bytes"
    } else if v.is_unit() {
        "nothing"
    } else {
        "something that is neither a text nor a list"
    }
}

/// Whether a row has `false` where its key would be: it is shown greyed out and can't be picked.
/// (A key that is missing stays an error, because that is mostly a slip in the script.)
fn no_key(key: &Dynamic) -> bool {
    key.as_bool() == Ok(false)
}

/// One row of a picker's list, as the script gave it: its text, its key (false for a row that
/// can't be picked), its note and its second line. The error is what is wrong with it, to follow
/// "row 3".
fn picker_row(row: Dynamic) -> std::result::Result<(String, Dynamic, String, String), String> {
    if row.is_string() {
        // a row that is only a text is its own key
        let text = row.clone().into_string().unwrap_or_default();
        return Ok((text, row, String::new(), String::new()));
    }
    if !row.is_array() {
        return Err(format!(" is {}", kind_word(&row)));
    }
    let parts = row.into_array().unwrap_or_default();
    if !(2..=4).contains(&parts.len()) {
        return Err(format!(
            " has {} part{}",
            parts.len(),
            if parts.len() == 1 { "" } else { "s" }
        ));
    }
    let mut parts = parts.into_iter();
    let (text, key, note, more) = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
        parts.next(),
        parts.next(),
    );
    if !text.is_string() {
        return Err(format!("'s text is {}", kind_word(&text)));
    }
    if !(key.is_string() || key.is_int() || key.is_float() || no_key(&key)) {
        return Err(format!("'s key is {}", kind_word(&key)));
    }
    let extra = |part: Option<Dynamic>, what: &str| match part {
        None => Ok(String::new()),
        Some(p) if p.is_string() => Ok(p.into_string().unwrap_or_default()),
        Some(p) => Err(format!("'s {what} is {}", kind_word(&p))),
    };
    let note = extra(note, "note")?;
    let more = extra(more, "second line")?;
    Ok((text.into_string().unwrap_or_default(), key, note, more))
}

#[derive(Default)]
struct Registry {
    controls: Vec<Control>,
    keys: Vec<(String, String)>,
}

/// The names one extension gave CaelBit (`register_symbol`). They belong to the extension: when
/// this is let go of, because the extension was turned off or couldn't be read to the end, they
/// are taken away again. Nothing keeps them right once the script that found them has stopped.
struct Names {
    host: Arc<HostCtx>,
    /// The extension's number among everything that gives names.
    owner: u64,
}

impl Drop for Names {
    fn drop(&mut self) {
        if let Ok(mut ctx) = self.host.addr.lock() {
            ctx.drop_symbols_of(self.owner);
        }
    }
}

/// Every extension that is read gets a number of its own, for the names it gives.
static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);

pub struct Extension {
    pub name: String,
    pub path: PathBuf,
    /// (declared before the engine, so the names go first when the extension is let go of)
    _names: Names,
    engine: Engine,
    ast: AST,
    scope: Scope<'static>,
    this: Dynamic,
    reg: Arc<Mutex<Registry>>,
    host: Arc<HostCtx>,
    /// for each picker (by control number) the list it was last opened with
    lists: HashMap<usize, KeptList>,
    /// for each picker with a text function that failed: the error the Log was last told
    text_errors: HashMap<usize, String>,
    /// the lines of text and the pickers (by control number) whose function took too long: it is
    /// not called again, or it would hold everything up twice a second
    given_up: HashSet<usize>,
    clock: SharedClock,
    /// [`ACTION_TIME`] and [`TICK_TIME`] (a test makes them shorter)
    action_time: Duration,
    tick_time: Duration,
    pub has_tick: bool,
    has_attach: bool,
    has_detach: bool,
}

/// A script's error in words. Rhai only says "Script terminated" for a call that was stopped.
fn error_text(e: &EvalAltResult, limit: Duration) -> String {
    e.to_string()
        .replace("Script terminated", &took_too_long(limit))
}

fn rerr(msg: impl AsRef<str>) -> Box<EvalAltResult> {
    msg.as_ref().into()
}

fn with_proc<T>(host: &HostCtx, f: impl FnOnce(&dyn MemoryAccess) -> RResult<T>) -> RResult<T> {
    let g = host.proc.read().unwrap();
    match g.as_ref() {
        Some(p) => f(p.as_ref()),
        None => Err(rerr("Not attached to a program")),
    }
}

fn read_n<const N: usize>(host: &HostCtx, addr: INT) -> RResult<[u8; N]> {
    with_proc(host, |p| {
        let mut b = [0u8; N];
        if p.read(addr as u64, &mut b) {
            Ok(b)
        } else {
            Err(rerr(format!(
                "Couldn't read {N} bytes at 0x{:X}",
                addr as u64
            )))
        }
    })
}

fn write_all(host: &HostCtx, addr: INT, data: &[u8]) -> RResult<()> {
    with_proc(host, |p| {
        if p.write(addr as u64, data) {
            Ok(())
        } else {
            Err(rerr(format!(
                "Couldn't write {} bytes at 0x{:X}",
                data.len(),
                addr as u64
            )))
        }
    })
}

fn make_engine(
    name: &str,
    host: Arc<HostCtx>,
    reg: Arc<Mutex<Registry>>,
    owner: u64,
    clock: SharedClock,
) -> Engine {
    let mut e = Engine::new();
    e.set_max_operations(MAX_OPERATIONS)
        .set_max_call_levels(32)
        .set_max_expr_depths(64, 32)
        .set_max_string_size(1 << 20)
        .set_max_array_size(100_000)
        .set_max_map_size(10_000)
        .set_max_modules(0)
        .set_module_resolver(rhai::module_resolvers::DummyModuleResolver::new());
    e.disable_symbol("eval");
    {
        // (this can't be caught by the script, so a script can't go on after its time)
        let c = clock.clone();
        e.on_progress(move |steps| {
            (steps.is_multiple_of(16) && time_is_up(&c)).then_some(Dynamic::UNIT)
        });
    }

    {
        let (h, n) = (host.clone(), name.to_string());
        e.on_print(move |s| h.log(&n, "info", s));
    }
    {
        let (h, n) = (host.clone(), name.to_string());
        e.on_debug(move |s, _src, pos| h.log(&n, "debug", &format!("{s} ({pos})")));
    }
    {
        let (h, n) = (host.clone(), name.to_string());
        e.register_fn("log", move |s: &str| h.log(&n, "info", s));
    }
    {
        let (h, n) = (host.clone(), name.to_string());
        e.register_fn("warn", move |s: &str| h.log(&n, "warn", s));
    }

    // --- reading ---
    macro_rules! reg_read {
        ($fname:literal, $t:ty, $n:literal) => {{
            let h = host.clone();
            e.register_fn($fname, move |addr: INT| -> RResult<INT> {
                Ok(<$t>::from_le_bytes(read_n::<$n>(&h, addr)?) as INT)
            });
        }};
    }
    reg_read!("read_u8", u8, 1);
    reg_read!("read_i8", i8, 1);
    reg_read!("read_u16", u16, 2);
    reg_read!("read_i16", i16, 2);
    reg_read!("read_u32", u32, 4);
    reg_read!("read_i32", i32, 4);
    reg_read!("read_u64", u64, 8);
    reg_read!("read_i64", i64, 8);
    {
        let h = host.clone();
        e.register_fn("read_f32", move |addr: INT| -> RResult<FLOAT> {
            Ok(f32::from_le_bytes(read_n::<4>(&h, addr)?) as FLOAT)
        });
    }
    {
        let h = host.clone();
        e.register_fn("read_f64", move |addr: INT| -> RResult<FLOAT> {
            Ok(f64::from_le_bytes(read_n::<8>(&h, addr)?))
        });
    }
    {
        let h = host.clone();
        e.register_fn("read_ptr", move |addr: INT| -> RResult<INT> {
            with_proc(&h, |p| {
                read_ptr(p, addr as u64)
                    .map(|v| v as INT)
                    .ok_or_else(|| rerr(format!("Couldn't read a pointer at 0x{:X}", addr as u64)))
            })
        });
    }
    {
        let h = host.clone();
        e.register_fn("read_bytes", move |addr: INT, len: INT| -> RResult<Blob> {
            if !(0..=1 << 20).contains(&len) {
                return Err(rerr("read_bytes length must be between 0 and 1048576"));
            }
            with_proc(&h, |p| {
                let mut b = vec![0u8; len as usize];
                if p.read(addr as u64, &mut b) {
                    Ok(b)
                } else {
                    Err(rerr(format!(
                        "Couldn't read {len} bytes at 0x{:X}",
                        addr as u64
                    )))
                }
            })
        });
    }
    {
        let h = host.clone();
        e.register_fn(
            "read_string",
            move |addr: INT, max: INT| -> RResult<String> {
                let max = max.clamp(1, 4096) as usize;
                with_proc(&h, |p| {
                    let mut b = vec![0u8; max];
                    // Up to the first zero, page by page: whether memory can be read is the same
                    // for a whole page, so a text right before memory that can't be is still got.
                    let mut got = 0;
                    while got < max {
                        let at = (addr as u64).wrapping_add(got as u64);
                        let n = (max - got).min(PAGE - (at % PAGE as u64) as usize);
                        if !p.read(at, &mut b[got..got + n]) {
                            break;
                        }
                        got += n;
                        if b[got - n..got].contains(&0) {
                            break;
                        }
                    }
                    let end = b[..got].iter().position(|&c| c == 0).unwrap_or(got);
                    Ok(String::from_utf8_lossy(&b[..end]).into_owned())
                })
            },
        );
    }

    // --- writing ---
    macro_rules! reg_write {
        ($fname:literal, $t:ty) => {{
            let h = host.clone();
            e.register_fn($fname, move |addr: INT, v: INT| -> RResult<()> {
                write_all(&h, addr, &(v as $t).to_le_bytes())
            });
        }};
    }
    reg_write!("write_u8", u8);
    reg_write!("write_i8", i8);
    reg_write!("write_u16", u16);
    reg_write!("write_i16", i16);
    reg_write!("write_u32", u32);
    reg_write!("write_i32", i32);
    reg_write!("write_u64", u64);
    reg_write!("write_i64", i64);
    {
        let h = host.clone();
        e.register_fn("write_f32", move |addr: INT, v: FLOAT| -> RResult<()> {
            write_all(&h, addr, &(v as f32).to_le_bytes())
        });
        let h = host.clone();
        e.register_fn("write_f32", move |addr: INT, v: INT| -> RResult<()> {
            write_all(&h, addr, &(v as f32).to_le_bytes())
        });
        let h = host.clone();
        e.register_fn("write_f64", move |addr: INT, v: FLOAT| -> RResult<()> {
            write_all(&h, addr, &v.to_le_bytes())
        });
        let h = host.clone();
        e.register_fn("write_f64", move |addr: INT, v: INT| -> RResult<()> {
            write_all(&h, addr, &(v as f64).to_le_bytes())
        });
        let h = host.clone();
        e.register_fn("write_bytes", move |addr: INT, b: Blob| -> RResult<()> {
            write_all(&h, addr, &b)
        });
        let h = host.clone();
        e.register_fn("write_string", move |addr: INT, s: &str| -> RResult<()> {
            write_all(&h, addr, s.as_bytes())
        });
    }

    // --- addresses ---
    {
        let h = host.clone();
        e.register_fn("is_attached", move || h.proc.read().unwrap().is_some());
        let h = host.clone();
        e.register_fn("pointer_size", move || -> RResult<INT> {
            with_proc(&h, |p| Ok(p.pointer_size() as INT))
        });
        let h = host.clone();
        e.register_fn("module_base", move |name: &str| -> RResult<INT> {
            let ctx = h.addr.lock().unwrap();
            find_module(&ctx.modules, name)
                .map(|m| m.base as INT)
                .ok_or_else(|| rerr(format!("Module \"{name}\" isn't loaded")))
        });
        let h = host.clone();
        e.register_fn("module_size", move |name: &str| -> RResult<INT> {
            let ctx = h.addr.lock().unwrap();
            find_module(&ctx.modules, name)
                .map(|m| m.size as INT)
                .ok_or_else(|| rerr(format!("Module \"{name}\" isn't loaded")))
        });
        let h = host.clone();
        e.register_fn("resolve", move |expr: &str| -> RResult<INT> {
            with_proc(&h, |p| {
                let ctx = h.addr.lock().unwrap();
                address::eval_expr(p, &ctx, expr)
                    .map(|v| v as INT)
                    .map_err(|e| rerr(e.to_string()))
            })
        });
        let h = host.clone();
        e.register_fn("follow", move |base: INT, offsets: Array| -> RResult<INT> {
            let offs: Vec<i64> = offsets
                .iter()
                .map(|d| {
                    d.as_int()
                        .map_err(|_| rerr("follow() offsets must be whole numbers"))
                })
                .collect::<RResult<_>>()?;
            with_proc(&h, |p| {
                address::follow(p, base as u64, &offs)
                    .map(|v| v as INT)
                    .map_err(|e| rerr(e.to_string()))
            })
        });
        let h = host.clone();
        e.register_fn(
            "rip_target",
            move |addr: INT, disp: INT, end: INT| -> RResult<INT> {
                let b = read_n::<4>(&h, addr + disp)?;
                Ok(addr + end + i32::from_le_bytes(b) as INT)
            },
        );
        let (h, c) = (host.clone(), clock.clone());
        e.register_fn(
            "find_pattern",
            move |module: &str, pattern: &str| -> RResult<INT> {
                let pat = Pattern::parse(pattern).map_err(|e| rerr(e.to_string()))?;
                with_proc(&h, |p| {
                    let mods = h.addr.lock().unwrap().modules.clone();
                    let m = if module.is_empty() {
                        None
                    } else {
                        Some(module)
                    };
                    let ranges =
                        address::pattern_ranges(p, &mods, m).map_err(|e| rerr(e.to_string()))?;
                    let found = crate::pattern::search(p, &ranges, &pat, 1, &|| time_is_up(&c));
                    if found.is_empty() && time_is_up(&c) {
                        // ("not found" would be wrong: it wasn't looked for everywhere)
                        return Err(rerr(took_too_long(c.lock().unwrap().limit)));
                    }
                    Ok(found.first().map(|&a| a as INT).unwrap_or(0))
                })
            },
        );
        let (h, c) = (host.clone(), clock.clone());
        e.register_fn(
            "find_pattern_all",
            move |module: &str, pattern: &str| -> RResult<Array> {
                let pat = Pattern::parse(pattern).map_err(|e| rerr(e.to_string()))?;
                with_proc(&h, |p| {
                    let mods = h.addr.lock().unwrap().modules.clone();
                    let m = if module.is_empty() {
                        None
                    } else {
                        Some(module)
                    };
                    let ranges =
                        address::pattern_ranges(p, &mods, m).map_err(|e| rerr(e.to_string()))?;
                    let found =
                        crate::pattern::search(p, &ranges, &pat, 10_000, &|| time_is_up(&c));
                    if time_is_up(&c) {
                        return Err(rerr(took_too_long(c.lock().unwrap().limit)));
                    }
                    Ok(found.into_iter().map(|a| Dynamic::from(a as INT)).collect())
                })
            },
        );
        let (h, n) = (host.clone(), name.to_string());
        // the names this extension was already told about, so the Log hears of each once
        let told: Mutex<std::collections::HashSet<String>> = Mutex::new(Default::default());
        e.register_fn("register_symbol", move |symbol: &str, addr: INT| -> RResult<()> {
            let other = {
                let mut ctx = h.addr.lock().unwrap();
                if let Some(problem) = address::name_problem(&ctx.modules, symbol) {
                    return Err(rerr(problem));
                }
                ctx.set_symbol_for(owner, symbol, addr as u64)
            };
            // (owner 0 is a name that no extension gave)
            if other.is_some_and(|o| o != 0) && told.lock().unwrap().insert(symbol.to_lowercase()) {
                h.log(&n, "warn", &format!("Another extension that is on gives CaelBit the name \"{symbol}\" too. The one given last is the one in use, so the two can take turns. Give each name in one extension only."));
            }
            Ok(())
        });
        e.register_fn("hex", |v: INT| format!("0x{:X}", v as u64));
    }

    // --- controls ---
    {
        let r = reg.clone();
        e.register_fn("ui_button", move |label: &str, callback: &str| {
            let mut g = r.lock().unwrap();
            let id = g.controls.len();
            g.controls.push(Control::Button {
                id,
                label: label.into(),
                callback: callback.into(),
            });
        });
        let r = reg.clone();
        e.register_fn("ui_toggle", move |label: &str, callback: &str| {
            let mut g = r.lock().unwrap();
            let id = g.controls.len();
            g.controls.push(Control::Toggle {
                id,
                label: label.into(),
                callback: callback.into(),
                on: false,
            });
        });
        let r = reg.clone();
        e.register_fn("ui_number", move |label: &str, callback: &str| {
            let mut g = r.lock().unwrap();
            let id = g.controls.len();
            g.controls.push(Control::Number {
                id,
                label: label.into(),
                callback: callback.into(),
                value: String::new(),
            });
        });
        let r = reg.clone();
        e.register_fn("ui_label", move |label: &str, getter: &str| {
            let mut g = r.lock().unwrap();
            let id = g.controls.len();
            g.controls.push(Control::Label {
                id,
                label: label.into(),
                getter: getter.into(),
                text: String::new(),
            });
        });
        let r = reg.clone();
        e.register_fn("ui_section", move |title: &str| {
            let mut g = r.lock().unwrap();
            let id = g.controls.len();
            g.controls.push(Control::Section {
                id,
                label: title.trim().into(),
            });
        });
        let r = reg.clone();
        e.register_fn(
            "ui_picker",
            move |label: &str, rows: &str, callback: &str| {
                let mut g = r.lock().unwrap();
                let id = g.controls.len();
                g.controls.push(Control::Picker {
                    id,
                    label: label.into(),
                    rows: rows.into(),
                    callback: callback.into(),
                    getter: None,
                    text: String::new(),
                });
            },
        );
        let r = reg.clone();
        e.register_fn(
            "ui_picker",
            move |label: &str, rows: &str, callback: &str, getter: &str| {
                let mut g = r.lock().unwrap();
                let id = g.controls.len();
                g.controls.push(Control::Picker {
                    id,
                    label: label.into(),
                    rows: rows.into(),
                    callback: callback.into(),
                    getter: Some(getter.into()),
                    text: String::new(),
                });
            },
        );
        let r = reg.clone();
        e.register_fn(
            "bind_key",
            move |keys: &str, callback: &str| -> RResult<()> {
                let combo = KeyCombo::parse(keys).map_err(|e| rerr(e.to_string()))?;
                r.lock()
                    .unwrap()
                    .keys
                    .push((combo.to_string(), callback.into()));
                Ok(())
            },
        );
    }
    e
}

impl Extension {
    /// Compile a script and run its top level.
    pub fn from_source(
        name: &str,
        path: PathBuf,
        source: &str,
        host: Arc<HostCtx>,
    ) -> Result<Extension> {
        let reg = Arc::new(Mutex::new(Registry::default()));
        // (made before the script runs: if reading it fails halfway, the names it gave go at once)
        let names = Names {
            host: host.clone(),
            owner: NEXT_OWNER.fetch_add(1, Ordering::Relaxed),
        };
        let clock = Arc::new(Mutex::new(Clock::start(ACTION_TIME)));
        let engine = make_engine(name, host.clone(), reg.clone(), names.owner, clock.clone());
        let ast = engine.compile(source).map_err(|e| anyhow!("{name}: {e}"))?;
        let mut scope = Scope::new();
        *clock.lock().unwrap() = Clock::start(ACTION_TIME);
        engine
            .run_ast_with_scope(&mut scope, &ast)
            .map_err(|e| anyhow!("{name}: {}", error_text(&e, ACTION_TIME)))?;
        let has = |n: &str| ast.iter_functions().any(|f| f.name == n);
        let (has_tick, has_attach, has_detach) =
            (has("on_tick"), has("on_attach"), has("on_detach"));
        Ok(Extension {
            name: name.to_string(),
            path,
            _names: names,
            engine,
            ast,
            scope,
            this: Dynamic::from_map(rhai::Map::new()),
            reg,
            host,
            lists: HashMap::new(),
            text_errors: HashMap::new(),
            given_up: HashSet::new(),
            clock,
            action_time: ACTION_TIME,
            tick_time: TICK_TIME,
            has_tick,
            has_attach,
            has_detach,
        })
    }

    pub fn load(path: &Path, host: Arc<HostCtx>) -> Result<Extension> {
        let src = std::fs::read_to_string(path)
            .map_err(|e| anyhow!("Couldn't read {}: {e}", path.display()))?;
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "extension".into());
        Self::from_source(&name, path.to_path_buf(), &src, host)
    }

    /// Call one of the script's functions, for at most this long. The error is the script's own
    /// message, with a hint where one helps.
    fn call_raw(
        &mut self,
        limit: Duration,
        func: &str,
        args: impl FuncArgs,
    ) -> std::result::Result<Dynamic, String> {
        *self.clock.lock().unwrap() = Clock::start(limit);
        let opts = CallFnOptions::new()
            .eval_ast(false)
            .rewind_scope(true)
            .bind_this_ptr(&mut self.this);
        self.engine.call_fn_with_options::<Dynamic>(opts, &mut self.scope, &self.ast, func, args).map_err(|e| {
            let msg = error_text(&e, limit);
            if msg.contains("'this' not bound") {
                // the most common Rhai surprise: `this` only reaches functions called as methods
                format!("{msg}\nHint: a function that uses `this` must be called as `this.name()`, not `name()`.")
            } else {
                msg
            }
        })
    }

    /// Call a function because the user did something.
    fn call(&mut self, func: &str, args: impl FuncArgs) -> Result<Dynamic> {
        self.call_raw(self.action_time, func, args)
            .map_err(|msg| anyhow!("{}: {msg}", self.name))
    }

    /// Call the function that says what a line of text or a picker shows. One that takes too long
    /// is not called again: the error says so.
    fn call_text(&mut self, id: usize, func: &str) -> std::result::Result<Dynamic, String> {
        self.call_raw(self.tick_time, func, ()).map_err(|msg| {
            if !msg.contains(TOOK_TOO_LONG) {
                return msg;
            }
            self.given_up.insert(id);
            format!("{msg}\nIt isn't asked again until the extension is reloaded.")
        })
    }

    pub fn controls(&self) -> Vec<Control> {
        self.reg.lock().unwrap().controls.clone()
    }

    pub fn key_bindings(&self) -> Vec<(String, String)> {
        self.reg.lock().unwrap().keys.clone()
    }

    /// A control was used. `value`: "true"/"false" for toggles, the typed text for number boxes.
    /// (A picker is used through [`Self::picker_rows`] and [`Self::picker_pick`].)
    pub fn invoke(&mut self, id: usize, value: Option<String>) -> Result<()> {
        let c = self
            .reg
            .lock()
            .unwrap()
            .controls
            .get(id)
            .cloned()
            .ok_or_else(|| anyhow!("No control #{id}"))?;
        let done = self.use_control(c, id, value);
        // what was done may have changed what a picker should show
        self.refresh_pickers();
        done
    }

    fn use_control(&mut self, c: Control, id: usize, value: Option<String>) -> Result<()> {
        match c {
            Control::Button { callback, .. } => {
                let _ = self.call(&callback, ())?;
            }
            Control::Toggle { callback, on, .. } => {
                let new = value.map(|v| v == "true").unwrap_or(!on);
                let _ = self.call(&callback, (new,))?;
                if let Some(Control::Toggle { on, .. }) =
                    self.reg.lock().unwrap().controls.get_mut(id)
                {
                    *on = new;
                }
            }
            Control::Number { callback, .. } => {
                let v = value.unwrap_or_default();
                let _ = self.call(&callback, (v.clone(),))?;
                if let Some(Control::Number { value, .. }) =
                    self.reg.lock().unwrap().controls.get_mut(id)
                {
                    *value = v;
                }
            }
            Control::Label { .. } | Control::Section { .. } | Control::Picker { .. } => {}
        }
        Ok(())
    }

    /// The picker with this control number: how to call it in an error line, and its functions
    /// (the rows, the choice, and what it shows).
    fn picker(&self, id: usize) -> Result<(String, String, String, Option<String>)> {
        match self.reg.lock().unwrap().controls.get(id) {
            Some(Control::Picker {
                label,
                rows,
                callback,
                getter,
                ..
            }) => Ok((
                picker_name(label, id),
                rows.clone(),
                callback.clone(),
                getter.clone(),
            )),
            _ => Err(anyhow!(
                "{}: Control #{id} isn't a list to pick from",
                self.name
            )),
        }
    }

    /// A picker's list is being opened: ask the script for the rows. Called every time, so the
    /// list is always current. The keys are kept here for [`Self::picker_pick`]; a list longer
    /// than [`MAX_PICKER_ROWS`] is cut there, and `total` says how long it was.
    pub fn picker_rows(&mut self, id: usize) -> Result<PickerRows> {
        let (name, rows_fn, _, _) = self.picker(id)?;
        let ext = self.name.clone();
        let fail = |why: String| anyhow!("{ext}: Couldn't open {name}: {why}");
        let got = self.call_raw(self.action_time, &rows_fn, ()).map_err(|msg| {
            if msg.contains("too large") {
                // Rhai's own limit, which has nothing to say about pickers
                fail(format!("{msg}\nHint: a script can hold at most 100,000 items in one list, and a row counts as one item plus one for each of its parts. All the texts in a list together can have about a million letters. A picker shows at most {MAX_PICKER_ROWS} rows."))
            } else {
                fail(msg)
            }
        })?;
        if !got.is_array() {
            return Err(fail(format!(
                "the function \"{rows_fn}\" gave {}, not a list of rows. {ROW_SHAPE}",
                kind_word(&got)
            )));
        }
        let all = got.into_array().unwrap_or_default();
        let total = all.len();
        let mut rows = Vec::with_capacity(total.min(MAX_PICKER_ROWS));
        let mut kept = Vec::with_capacity(total.min(MAX_PICKER_ROWS));
        let mut off = Vec::new();
        let mut lines = Vec::with_capacity(total.min(MAX_PICKER_ROWS));
        for (i, row) in all.into_iter().take(MAX_PICKER_ROWS).enumerate() {
            let (text, key, note, more) =
                picker_row(row).map_err(|why| fail(format!("row {}{why}. {ROW_SHAPE}", i + 1)))?;
            if no_key(&key) {
                off.push(i);
            }
            kept.push((text.clone(), key));
            rows.push((text, note));
            lines.push(more);
        }
        if lines.iter().all(String::is_empty) {
            lines.clear();
        }
        if total > MAX_PICKER_ROWS {
            // (only a line in the Log, which shows the extension's name beside it)
            self.host.log(&ext, "error", &format!("Only the first {MAX_PICKER_ROWS} rows of {name} are shown. The script gave {total}, and a list shows {MAX_PICKER_ROWS} at most, so the rest can't be picked."));
        }
        let list = NEXT_LIST.fetch_add(1, Ordering::Relaxed);
        self.lists.insert(id, KeptList { list, rows: kept });
        Ok(PickerRows {
            list,
            rows,
            off,
            more: lines,
            total,
        })
    }

    /// A row of a picker's list was picked: hand the script the key that row had when the list
    /// was opened. `list` is the number that came with the rows and `row` the row's position in
    /// them. If the list has been opened again since, or the position isn't in it, nothing is
    /// picked and the error says so. One list takes one choice.
    pub fn picker_pick(&mut self, id: usize, list: u64, row: usize) -> Result<()> {
        let (name, _, callback, getter) = self.picker(id)?;
        let (n, off) = match self.lists.get(&id) {
            Some(kept) if kept.list == list => (
                kept.rows.len(),
                kept.rows.get(row).filter(|(_, key)| no_key(key)),
            ),
            _ => return Err(anyhow!("{}: Nothing was picked from {name}: it was opened again in the meantime (or the extension was read again), so this choice doesn't count. Open the list and choose again.", self.name)),
        };
        if row >= n {
            return Err(anyhow!(
                "{}: Nothing was picked from {name}: there is no row {} in it (it has {n} row{}).",
                self.name,
                row + 1,
                if n == 1 { "" } else { "s" }
            ));
        }
        if let Some((text, _)) = off {
            // (the window doesn't offer it; the list stays good for another choice)
            return Err(anyhow!(
                "{}: Nothing was picked from {name}: \"{text}\" can't be picked.",
                self.name
            ));
        }
        let Some((text, key)) = self
            .lists
            .remove(&id)
            .and_then(|kept| kept.rows.into_iter().nth(row))
        else {
            return Err(anyhow!("{}: Nothing was picked from {name}", self.name));
        };
        let done = self.call(&callback, (key,)).map(|_| ());
        if done.is_ok() && getter.is_none() {
            // no function says what to show: show the row that was picked
            if let Some(Control::Picker { text: shown, .. }) =
                self.reg.lock().unwrap().controls.get_mut(id)
            {
                *shown = text;
            }
        }
        // this picker's own text function, and any other picker the choice changed
        self.refresh_pickers();
        done
    }

    /// Ask every picker that has a text function what it shows now. A function that fails shows
    /// nothing as chosen and puts one line in the Log, not one for every time it is asked.
    pub fn refresh_pickers(&mut self) {
        let getters: Vec<(usize, String, String)> = self
            .reg
            .lock()
            .unwrap()
            .controls
            .iter()
            .filter_map(|c| match c {
                Control::Picker {
                    id,
                    label,
                    getter: Some(g),
                    ..
                } => Some((*id, g.clone(), picker_name(label, *id))),
                _ => None,
            })
            .collect();
        for (id, g, name) in getters {
            if self.given_up.contains(&id) {
                continue;
            }
            let text = match self.call_text(id, &g) {
                Ok(v) => {
                    self.text_errors.remove(&id);
                    v.to_string()
                }
                Err(msg) => {
                    if self.text_errors.get(&id) != Some(&msg) {
                        self.host.log(
                            &self.name,
                            "error",
                            &format!("Couldn't ask what {name} shows: {msg}"),
                        );
                        self.text_errors.insert(id, msg);
                    }
                    String::new()
                }
            };
            if let Some(Control::Picker { text: t, .. }) =
                self.reg.lock().unwrap().controls.get_mut(id)
            {
                *t = text;
            }
        }
    }

    /// Call a function bound to a hotkey.
    pub fn call_bound(&mut self, func: &str) -> Result<()> {
        self.call(func, ()).map(|_| ())
    }

    /// Refresh label texts by calling their getter functions, and what the pickers show by
    /// calling their text functions.
    pub fn refresh_labels(&mut self) {
        self.refresh_label_texts();
        self.refresh_pickers();
    }

    fn refresh_label_texts(&mut self) {
        let getters: Vec<(usize, String)> = self
            .reg
            .lock()
            .unwrap()
            .controls
            .iter()
            .filter_map(|c| match c {
                Control::Label { id, getter, .. } => Some((*id, getter.clone())),
                _ => None,
            })
            .collect();
        for (id, g) in getters {
            if self.given_up.contains(&id) {
                continue;
            }
            let text = match self.call_text(id, &g) {
                Ok(v) => v.to_string(),
                Err(msg) => {
                    if self.given_up.contains(&id) {
                        self.host.log(&self.name, "error", &msg);
                    }
                    format!("error: {}: {msg}", self.name)
                }
            };
            if let Some(Control::Label { text: t, .. }) =
                self.reg.lock().unwrap().controls.get_mut(id)
            {
                *t = text;
            }
        }
    }

    pub fn tick(&mut self) -> Result<()> {
        if self.has_tick {
            let _ = self
                .call_raw(self.tick_time, "on_tick", ())
                .map_err(|msg| anyhow!("{}: {msg}", self.name))?;
        }
        Ok(())
    }

    pub fn attached(&mut self) -> Result<()> {
        if self.has_attach {
            let _ = self.call("on_attach", ())?;
        }
        Ok(())
    }

    pub fn detached(&mut self) -> Result<()> {
        if self.has_detach {
            let _ = self.call("on_detach", ())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeProcess;
    use crate::process::{Module, Region, RegionKind};

    fn host_with_fake() -> (Arc<HostCtx>, Arc<FakeProcess>) {
        let fp = Arc::new(FakeProcess::new());
        fp.add_module("game.exe", 0x140000000, 0x10000);
        fp.add_region(0x20000000, 0x10000, true, RegionKind::Private);
        fp.write_ptr(0x140002000, 0x20000100);
        fp.write_u32(0x20000118, 500);
        let host = HostCtx::new();
        let p: Proc = fp.clone();
        *host.proc.write().unwrap() = Some(p);
        *host.addr.lock().unwrap() = AddrCtx::new(fp.as_ref());
        (host, fp)
    }

    #[test]
    fn hint_when_this_is_missing() {
        let (host, _fp) = host_with_fake();
        let src = r#"
            ui_button("Go", "start");
            fn helper() { this.n = 1; }
            fn start() { helper(); }
        "#;
        let mut ext =
            Extension::from_source("hint", PathBuf::from("hint.rhai"), src, host).unwrap();
        let err = ext.invoke(0, None).unwrap_err().to_string();
        assert!(err.contains("this.name()"), "{err}");
    }

    #[test]
    fn reads_writes_controls_and_state() {
        let (host, fp) = host_with_fake();
        let src = r#"
            ui_button("Give 1000 gold", "give");
            ui_toggle("Lock gold", "lock");
            ui_label("Gold", "show");
            bind_key("Ctrl+F5", "give");
            fn gold_addr() { follow(module_base("game.exe") + 0x2000, [0x18]) }
            fn give() { let a = gold_addr(); write_u32(a, read_u32(a) + 1000); log(`gold is now ${read_u32(a)}`); }
            fn lock(on) { this.locked = on; }
            fn show() { read_u32(gold_addr()) }
            fn on_tick() { if this.locked == true { write_u32(gold_addr(), 77); } this.ticks = (this.ticks ?? 0) + 1; }
        "#;
        let mut ext =
            Extension::from_source("demo", PathBuf::from("demo.rhai"), src, host.clone()).unwrap();
        assert_eq!(ext.controls().len(), 3);
        assert_eq!(
            ext.key_bindings(),
            vec![("Ctrl+F5".to_string(), "give".to_string())]
        );
        ext.invoke(0, None).unwrap();
        assert_eq!(fp.read_u32(0x20000118), 1500);
        ext.refresh_labels();
        match &ext.controls()[2] {
            Control::Label { text, .. } => assert_eq!(text, "1500"),
            other => panic!("{other:?}"),
        }
        ext.invoke(1, Some("true".into())).unwrap();
        ext.tick().unwrap();
        assert_eq!(fp.read_u32(0x20000118), 77);
        ext.call_bound("give").unwrap();
        assert_eq!(fp.read_u32(0x20000118), 1077);
        let log = host.log.lock().unwrap().since(0);
        assert!(log.iter().any(|l| l.text.contains("gold is now 1500")));
    }

    #[test]
    fn a_section_holds_the_controls_added_after_it() {
        let (host, fp) = host_with_fake();
        let src = r#"
            ui_label("Gold", "show");
            ui_section("Party");
            ui_button("Heal the party", "heal");
            ui_toggle("Party can't lose health", "lock");
            ui_section("  Items ");
            ui_number("Show items whose name has", "find");
            fn show() { read_u32(0x20000118) }
            fn heal() { write_u32(0x20000118, 900); }
            fn lock(on) { }
            fn find(text) { }
        "#;
        let mut ext =
            Extension::from_source("sections", PathBuf::from("sections.rhai"), src, host).unwrap();
        // the controls come in the order the script added them, each section where it starts
        let listed: Vec<String> = ext
            .controls()
            .iter()
            .map(|c| match c {
                Control::Section { id, label } => format!("{id} section {label}"),
                Control::Button { id, label, .. } => format!("{id} button {label}"),
                Control::Toggle { id, label, .. } => format!("{id} toggle {label}"),
                Control::Number { id, label, .. } => format!("{id} number {label}"),
                Control::Label { id, label, .. } => format!("{id} label {label}"),
                Control::Picker { id, label, .. } => format!("{id} picker {label}"),
            })
            .collect();
        assert_eq!(
            listed,
            [
                "0 label Gold",
                "1 section Party",
                "2 button Heal the party",
                "3 toggle Party can't lose health",
                "4 section Items",
                "5 number Show items whose name has"
            ]
        );
        // a section is only a title: using it does nothing, and the controls after it work as ever
        ext.invoke(1, None).unwrap();
        assert_eq!(fp.read_u32(0x20000118), 500);
        ext.invoke(2, None).unwrap();
        assert_eq!(fp.read_u32(0x20000118), 900);
        ext.invoke(3, Some("true".into())).unwrap();
        assert!(matches!(
            &ext.controls()[3],
            Control::Toggle { on: true, .. }
        ));
        ext.refresh_labels();
        assert!(matches!(&ext.controls()[0], Control::Label { text, .. } if text == "900"));
        // what the window is sent for a section
        assert_eq!(
            serde_json::to_value(&ext.controls()[1]).unwrap(),
            serde_json::json!({ "kind": "section", "id": 1, "label": "Party" })
        );
    }

    #[test]
    fn a_script_without_sections_has_none() {
        let (host, _fp) = host_with_fake();
        let ext = Extension::from_source(
            "plain",
            PathBuf::from("plain.rhai"),
            "ui_button(\"Start\", \"start\"); fn start() { }",
            host,
        )
        .unwrap();
        assert!(ext
            .controls()
            .iter()
            .all(|c| !matches!(c, Control::Section { .. })));
        assert_eq!(ext.controls().len(), 1);
    }

    // ---- pickers

    fn read_u64(fp: &FakeProcess, addr: u64) -> u64 {
        let mut b = [0u8; 8];
        assert!(fp.read(addr, &mut b));
        u64::from_le_bytes(b)
    }

    fn logged(host: &HostCtx, level: &str, part: &str) -> usize {
        host.log
            .lock()
            .unwrap()
            .since(0)
            .iter()
            .filter(|l| l.level == level && l.text.contains(part))
            .count()
    }

    fn picker_text(ext: &Extension, id: usize) -> String {
        match &ext.controls()[id] {
            Control::Picker { text, .. } => text.clone(),
            other => panic!("{other:?}"),
        }
    }

    /// An address-like number that a JavaScript number can't hold: above 2^53, and odd.
    const BIG_KEY: u64 = 0x7FF6_1234_5678_9ABD;

    #[test]
    fn a_picker_shows_its_rows_and_hands_back_the_key_of_the_one_picked() {
        let (host, fp) = host_with_fake();
        let src = r#"
            ui_section("Replace an item");
            ui_picker("Replace", "yours", "chose");
            ui_button("Start", "start");
            // a row is a text, or [text, key], or [text, key, note]
            fn yours() { ["Rope", ["Potion of Healing", 0x7FF6123456789ABD, "potion"], ["Scroll of Bless", "scroll-bless"]] }
            fn chose(key) {
                if type_of(key) == "i64" { write_u64(0x20000200, key); } else { log(`chose ${key}`); }
            }
            fn start() { }
        "#;
        let mut ext =
            Extension::from_source("items", PathBuf::from("items.rhai"), src, host.clone())
                .unwrap();
        // a picker takes a control number like every other control, in the section it was added to
        assert!(matches!(&ext.controls()[0], Control::Section { id: 0, .. }));
        assert!(matches!(&ext.controls()[2], Control::Button { id: 2, .. }));
        // what the window is sent for it: nothing is chosen yet
        assert_eq!(
            serde_json::to_value(&ext.controls()[1]).unwrap(),
            serde_json::json!({ "kind": "picker", "id": 1, "label": "Replace", "rows": "yours", "callback": "chose", "getter": null, "text": "" })
        );

        // opening the list: the texts and the notes, and never the keys
        let shown = ext.picker_rows(1).unwrap();
        assert_eq!(
            shown.rows,
            [
                ("Rope".to_string(), String::new()),
                ("Potion of Healing".to_string(), "potion".to_string()),
                ("Scroll of Bless".to_string(), String::new())
            ]
        );
        assert_eq!(shown.total, 3);
        let json = serde_json::to_value(&shown).unwrap();
        assert_eq!(
            json["rows"],
            serde_json::json!([
                ["Rope", ""],
                ["Potion of Healing", "potion"],
                ["Scroll of Bless", ""]
            ])
        );
        assert!(
            !json.to_string().contains("9ABD") && !json.to_string().contains(&BIG_KEY.to_string()),
            "{json}"
        );

        // picking the second row hands the script its key, whole
        ext.picker_pick(1, shown.list, 1).unwrap();
        assert_eq!(read_u64(&fp, 0x20000200), BIG_KEY);
        // with three arguments the button shows the text of the row picked last
        assert_eq!(picker_text(&ext, 1), "Potion of Healing");

        // a key can be a text
        let shown = ext.picker_rows(1).unwrap();
        ext.picker_pick(1, shown.list, 2).unwrap();
        assert_eq!(logged(&host, "info", "chose scroll-bless"), 1);
        assert_eq!(picker_text(&ext, 1), "Scroll of Bless");
        // a row that is only a text is its own key
        let shown = ext.picker_rows(1).unwrap();
        ext.picker_pick(1, shown.list, 0).unwrap();
        assert_eq!(logged(&host, "info", "chose Rope"), 1);
        assert_eq!(picker_text(&ext, 1), "Rope");

        // using a picker the way a button is used does nothing, and the button after it still works
        ext.invoke(1, None).unwrap();
        ext.invoke(2, None).unwrap();
        assert_eq!(picker_text(&ext, 1), "Rope");
        // only a picker has a list
        assert!(ext
            .picker_rows(2)
            .unwrap_err()
            .to_string()
            .contains("isn't a list to pick from"));
        assert!(ext
            .picker_rows(99)
            .unwrap_err()
            .to_string()
            .contains("isn't a list to pick from"));
        assert!(ext.picker_pick(2, 1, 0).is_err());
    }

    #[test]
    fn a_row_with_false_for_its_key_is_shown_and_cant_be_picked() {
        let (host, _fp) = host_with_fake();
        let src = r#"
            ui_picker("Item to get", "rows", "chose");
            fn rows() { [["Sword", 64], ["Golden Sword", false, "too heavy"], ["Helmet", false], "Rope"] }
            fn chose(key) { log(`chose ${key}`); }
        "#;
        let mut ext =
            Extension::from_source("greyed", PathBuf::from("greyed.rhai"), src, host.clone())
                .unwrap();

        // the window gets every row, and which of them are greyed out
        let shown = ext.picker_rows(0).unwrap();
        assert_eq!(shown.rows.len(), 4);
        assert_eq!(
            shown.rows[1],
            ("Golden Sword".to_string(), "too heavy".to_string())
        );
        assert_eq!(
            serde_json::to_value(&shown).unwrap()["off"],
            serde_json::json!([1, 2])
        );

        // picking one anyway picks nothing, and says which row it was
        let err = ext.picker_pick(0, shown.list, 1).unwrap_err().to_string();
        assert!(
            err.contains("Nothing was picked") && err.contains("\"Golden Sword\" can't be picked"),
            "{err}"
        );
        assert_eq!(logged(&host, "info", "chose"), 0);
        assert_eq!(picker_text(&ext, 0), "");

        // and the list still takes a choice
        ext.picker_pick(0, shown.list, 0).unwrap();
        assert_eq!(logged(&host, "info", "chose 64"), 1);
        assert_eq!(picker_text(&ext, 0), "Sword");
    }

    #[test]
    fn a_row_can_have_a_second_line() {
        let (host, _fp) = host_with_fake();
        let src = r#"
            ui_picker("Item to get", "rows", "chose");
            ui_picker("Plain", "plain", "chose");
            fn rows() { [
                ["Sword", 64, "weapon", "+2 attack, -1 speed"],
                ["Shield", false, "too heavy", "+3 defence"],
                ["Rope", 7, "", "20 metres"],
                ["Torch", 8, "tool"],
                "Stone",
            ] }
            fn plain() { [["Sword", 64, "weapon"], "Stone"] }
            fn chose(key) { log(`chose ${key}`); }
        "#;
        let mut ext =
            Extension::from_source("lines", PathBuf::from("lines.rhai"), src, host.clone())
                .unwrap();
        let shown = ext.picker_rows(0).unwrap();
        let json = serde_json::to_value(&shown).unwrap();
        // what a row was before stays as it was, and the second lines come next to the rows
        assert_eq!(json["rows"][0], serde_json::json!(["Sword", "weapon"]));
        assert_eq!(
            json["more"],
            serde_json::json!(["+2 attack, -1 speed", "+3 defence", "20 metres", "", ""])
        );
        assert_eq!(json["off"], serde_json::json!([1]));
        ext.picker_pick(0, shown.list, 0).unwrap();
        assert_eq!(logged(&host, "info", "chose 64"), 1);
        assert_eq!(picker_text(&ext, 0), "Sword");
        // a list in which no row has one doesn't mention them
        let plain = serde_json::to_value(ext.picker_rows(1).unwrap()).unwrap();
        assert!(plain.get("more").is_none(), "{plain}");
    }

    #[test]
    fn a_pickers_rows_are_asked_for_every_time_its_list_is_opened() {
        let (host, _fp) = host_with_fake();
        let src = r#"
            ui_picker("Pick", "rows", "chose");
            fn rows() { this.n = (this.n ?? 0) + 1; let out = []; for i in 0..this.n { out.push(`row ${i + 1} of ${this.n}`); } out }
            fn chose(key) { log(`chose ${key}`); }
        "#;
        let mut ext =
            Extension::from_source("fresh", PathBuf::from("fresh.rhai"), src, host).unwrap();
        let first = ext.picker_rows(0).unwrap();
        let second = ext.picker_rows(0).unwrap();
        assert_eq!(first.rows, [("row 1 of 1".to_string(), String::new())]);
        assert_eq!(second.rows.len(), 2);
        assert_eq!(second.rows[1].0, "row 2 of 2");
        assert_ne!(
            first.list, second.list,
            "every opening has a number of its own"
        );
    }

    #[test]
    fn a_choice_from_a_list_that_is_no_longer_the_one_shown_is_not_taken() {
        let (host, _fp) = host_with_fake();
        let src = r#"
            ui_picker("Item to get", "rows", "chose");
            ui_picker("Other", "rows", "chose");
            fn rows() { ["a", "b", "c"] }
            fn chose(key) { log(`chose ${key}`); }
        "#;
        let mut ext =
            Extension::from_source("stale", PathBuf::from("stale.rhai"), src, host.clone())
                .unwrap();
        let chosen = || logged(&host, "info", "chose");

        // the list was opened again in between: the older list's choice doesn't count
        let old = ext.picker_rows(0).unwrap();
        let new = ext.picker_rows(0).unwrap();
        let err = ext.picker_pick(0, old.list, 1).unwrap_err().to_string();
        assert!(
            err.contains("Item to get") && err.contains("opened again"),
            "{err}"
        );
        assert_eq!(chosen(), 0, "nothing was picked");
        assert_eq!(picker_text(&ext, 0), "");
        // ...and that didn't spoil the list that is shown
        ext.picker_pick(0, new.list, 1).unwrap();
        assert_eq!(logged(&host, "info", "chose b"), 1);
        // one list, one choice
        let err = ext.picker_pick(0, new.list, 2).unwrap_err().to_string();
        assert!(err.contains("opened again"), "{err}");
        assert_eq!(chosen(), 1);

        // a list number that belongs to another picker's list
        let a = ext.picker_rows(0).unwrap();
        let b = ext.picker_rows(1).unwrap();
        assert!(ext.picker_pick(1, a.list, 0).is_err());
        assert_eq!(chosen(), 1);

        // a position that isn't in the list
        let err = ext.picker_pick(1, b.list, 3).unwrap_err().to_string();
        assert!(
            err.contains("Other") && err.contains("no row 4") && err.contains("3 rows"),
            "{err}"
        );
        assert_eq!(chosen(), 1);
        // (the list is still the one shown: a position that is in it works)
        ext.picker_pick(1, b.list, 2).unwrap();
        assert_eq!(logged(&host, "info", "chose c"), 1);

        // never opened at all
        let mut never =
            Extension::from_source("never", PathBuf::from("never.rhai"), src, host.clone())
                .unwrap();
        assert!(never.picker_pick(0, a.list, 0).is_err());
        assert_eq!(chosen(), 2);
    }

    #[test]
    fn rows_of_the_wrong_shape_are_an_error_that_names_the_picker() {
        let (host, _fp) = host_with_fake();
        // (what the rows function returns, what the error has to say)
        let cases = [
            ("42", "gave a whole number"),
            ("\"Rope\"", "gave a text"),
            ("[\"Rope\", 7]", "row 2 is a whole number"),
            ("[\"Rope\", [\"Sword\"]]", "row 2 has 1 part"),
            ("[[\"Sword\", 1], [5, 1]]", "row 2's text is a whole number"),
            ("[[\"Sword\", [1, 2]]]", "row 1's key is a list"),
            ("[[\"Sword\", true]]", "row 1's key is true or false"),
            ("[[\"Sword\", ()]]", "row 1's key is nothing"),
            ("[[\"Sword\", 1, 2.5]]", "row 1's note is a decimal number"),
            (
                "[[\"Sword\", 1, \"weapon\", 5]]",
                "row 1's second line is a whole number",
            ),
            (
                "[[\"Sword\", 1, \"weapon\", \"+2\", \"+3\"]]",
                "row 1 has 5 parts",
            ),
            ("[#{ text: \"Sword\" }]", "row 1 is an object map"),
        ];
        for (rows, wanted) in cases {
            let src = format!("ui_picker(\"Item to get\", \"rows\", \"chose\");\nfn rows() {{ {rows} }}\nfn chose(key) {{ }}");
            let mut ext =
                Extension::from_source("shape", PathBuf::from("shape.rhai"), &src, host.clone())
                    .unwrap();
            let err = ext.picker_rows(0).unwrap_err().to_string();
            assert!(err.contains("\"Item to get\""), "{rows}: {err}");
            assert!(err.contains(wanted), "{rows}: {err}");
            // the error says what a row has to look like
            assert!(
                err.contains("[text, key, note]") && err.contains("[text, key, note, second line]"),
                "{rows}: {err}"
            );
        }
        // a decimal number is a number: it can be a key
        let src = "ui_picker(\"Speed\", \"rows\", \"chose\");\nfn rows() { [[\"Half\", 0.5]] }\nfn chose(key) { log(`chose ${key}`); }";
        let mut ext =
            Extension::from_source("shape", PathBuf::from("shape.rhai"), src, host.clone())
                .unwrap();
        let shown = ext.picker_rows(0).unwrap();
        ext.picker_pick(0, shown.list, 0).unwrap();
        assert_eq!(logged(&host, "info", "chose 0.5"), 1);
        // a picker without a label is named by its number
        let src = "ui_button(\"Start\", \"start\");\nui_picker(\"\", \"rows\", \"chose\");\nfn rows() { 1 }\nfn chose(key) { }\nfn start() { }";
        let mut ext =
            Extension::from_source("shape", PathBuf::from("shape.rhai"), src, host).unwrap();
        let err = ext.picker_rows(1).unwrap_err().to_string();
        assert!(err.contains("list #1"), "{err}");
    }

    #[test]
    fn a_very_long_list_is_cut_at_the_most_rows_a_picker_shows() {
        let (host, _fp) = host_with_fake();
        let src = r#"
            ui_picker("Item to get", "rows", "chose");
            // (map makes the rows in one go. Adding 20,000 rows one at a time with push takes
            // seconds, because the script engine measures the whole list after every push.)
            fn rows() { let out = []; out.pad(20001, 0); out.map(|v, i| [`Item ${i}`, i]) }
            fn chose(key) { log(`chose ${key}`); }
        "#;
        let mut ext =
            Extension::from_source("long", PathBuf::from("long.rhai"), src, host.clone()).unwrap();
        let shown = ext.picker_rows(0).unwrap();
        assert_eq!(MAX_PICKER_ROWS, 20_000);
        assert_eq!(shown.rows.len(), 20_000);
        assert_eq!(
            shown.total, 20_001,
            "how many the script gave, so that it can be said"
        );
        assert_eq!(shown.rows[19_999].0, "Item 19999");
        // the Log says so, in one line that names the picker
        assert_eq!(logged(&host, "error", "Only the first 20000 rows of the list for \"Item to get\" are shown. The script gave 20001"), 1);
        // the last row shown can be picked; the one that was cut can't
        assert!(ext.picker_pick(0, shown.list, 20_000).is_err());
        ext.picker_pick(0, shown.list, 19_999).unwrap();
        assert_eq!(logged(&host, "info", "chose 19999"), 1);
    }

    #[test]
    fn a_list_bigger_than_a_script_may_hold_says_what_the_limit_is() {
        let (host, _fp) = host_with_fake();
        // 30,000 rows of three parts are 120,000 items; a script may hold 100,000 in one list
        let src = r#"
            ui_picker("Item to get", "rows", "chose");
            fn rows() { let out = []; out.pad(30000, 0); out.map(|v, i| [`Item ${i}`, i, "potion"]) }
            fn chose(key) { }
        "#;
        let mut ext =
            Extension::from_source("huge", PathBuf::from("huge.rhai"), src, host).unwrap();
        let err = ext.picker_rows(0).unwrap_err().to_string();
        assert!(err.contains("too large"), "{err}");
        assert!(
            err.contains("\"Item to get\"") && err.contains("100,000 items"),
            "{err}"
        );
    }

    #[test]
    fn with_a_text_function_the_script_says_what_the_picker_shows() {
        let (host, fp) = host_with_fake();
        let src = r#"
            ui_picker("Replace", "rows", "chose", "shown");
            ui_button("Rename", "rename");
            ui_picker("with", "rows", "chose_other");
            ui_label("Gold", "gold");
            fn rows() { [["Rope", 1], ["Sword", 2]] }
            fn chose(key) { this.have = key; }
            fn chose_other(key) { this.name = "Dagger"; }
            fn rename() { this.name = "Lance"; }
            fn gold() { read_u32(0x20000118) }
            fn shown() {
                if (this.have ?? 0) == 0 { return ""; }
                if this.have == 2 { return this.name ?? "Sword"; }
                "Rope"
            }
        "#;
        let mut ext =
            Extension::from_source("text", PathBuf::from("text.rhai"), src, host.clone()).unwrap();
        ext.refresh_pickers();
        assert_eq!(picker_text(&ext, 0), "", "\"\" means nothing is chosen");
        // after a pick the script is asked at once: the row's own text is not what is shown
        let shown = ext.picker_rows(0).unwrap();
        ext.picker_pick(0, shown.list, 1).unwrap();
        assert_eq!(picker_text(&ext, 0), "Sword");
        // something else happened (a button of the script was pressed): the picker follows at once
        ext.invoke(1, None).unwrap();
        assert_eq!(picker_text(&ext, 0), "Lance");
        // ...and so it does after a pick in another picker
        let shown = ext.picker_rows(2).unwrap();
        ext.picker_pick(2, shown.list, 0).unwrap();
        assert_eq!(picker_text(&ext, 0), "Dagger");
        assert_eq!(
            picker_text(&ext, 2),
            "Rope",
            "the picker without a text function shows the row picked"
        );
        // it is read as often as a ui_label is
        fp.write_u32(0x20000118, 123);
        ext.reg.lock().unwrap().controls.iter_mut().for_each(|c| {
            if let Control::Picker { text, .. } = c {
                text.clear();
            }
        });
        ext.refresh_labels();
        assert!(matches!(&ext.controls()[3], Control::Label { text, .. } if text == "123"));
        assert_eq!(picker_text(&ext, 0), "Dagger");
        assert_eq!(
            picker_text(&ext, 2),
            "",
            "nothing asks a picker without a text function"
        );
        // what the window is sent
        assert_eq!(
            serde_json::to_value(&ext.controls()[0]).unwrap()["getter"],
            "shown"
        );
        assert_eq!(
            serde_json::to_value(&ext.controls()[0]).unwrap()["text"],
            "Dagger"
        );
    }

    #[test]
    fn errors_in_a_pickers_functions_are_reported_and_leave_it_usable() {
        let (host, _fp) = host_with_fake();
        let src = r#"
            ui_picker("Replace", "rows", "chose", "shown");
            fn rows() { if this.bad_rows == true { throw "the game is loading"; } [["Rope", 1], ["Sword", 2], ["Break the rows", 3], ["Break the text", 4]] }
            fn chose(key) {
                if key == 2 { throw "can't hold a sword"; }
                if key == 3 { this.bad_rows = true; }
                if key == 4 { this.bad_text = true; }
                this.have = key;
            }
            fn shown() { if this.bad_text == true { throw "no name yet"; } if (this.have ?? 0) == 1 { "Rope" } else { "" } }
        "#;
        let mut ext =
            Extension::from_source("errs", PathBuf::from("errs.rhai"), src, host.clone()).unwrap();
        let pick = |ext: &mut Extension, row: usize| {
            let shown = ext.picker_rows(0).unwrap();
            ext.picker_pick(0, shown.list, row)
        };
        pick(&mut ext, 0).unwrap();
        assert_eq!(picker_text(&ext, 0), "Rope");

        // the function that takes the choice fails: the error comes back, and what is shown stays
        let err = pick(&mut ext, 1).unwrap_err().to_string();
        assert!(
            err.contains("errs") && err.contains("can't hold a sword"),
            "{err}"
        );
        assert_eq!(picker_text(&ext, 0), "Rope");

        // the text function fails: one line in the Log, however often it is asked, and nothing is shown as chosen
        pick(&mut ext, 3).unwrap();
        assert_eq!(picker_text(&ext, 0), "");
        ext.refresh_labels();
        ext.refresh_pickers();
        assert_eq!(logged(&host, "error", "no name yet"), 1);
        assert_eq!(
            logged(&host, "error", "\"Replace\""),
            1,
            "the line names the picker"
        );

        // the rows function fails: the error comes back, and names the picker
        pick(&mut ext, 2).unwrap();
        let err = ext.picker_rows(0).unwrap_err().to_string();
        assert!(
            err.contains("errs")
                && err.contains("the game is loading")
                && err.contains("\"Replace\""),
            "{err}"
        );

        // a function that isn't in the script
        let src = "ui_picker(\"Replace\", \"nowhere\", \"nobody\");\nui_picker(\"with\", \"rows\", \"nobody\");\nfn rows() { [\"a\"] }";
        let mut ext =
            Extension::from_source("missing", PathBuf::from("missing.rhai"), src, host).unwrap();
        assert!(ext
            .picker_rows(0)
            .unwrap_err()
            .to_string()
            .contains("nowhere"));
        let shown = ext.picker_rows(1).unwrap();
        assert!(ext
            .picker_pick(1, shown.list, 0)
            .unwrap_err()
            .to_string()
            .contains("nobody"));
        assert_eq!(picker_text(&ext, 1), "");
    }

    // ---- the names an extension gives CaelBit

    #[test]
    fn an_extensions_names_go_when_it_is_turned_off() {
        let (host, fp) = host_with_fake();
        let finder = r#"
            fn on_attach() { register_symbol("PlayerPtr", 0x20000100); }
        "#;
        let user = r#"
            fn gold() { read_u32(resolve("PlayerPtr+18")) }
            fn check() { log(`gold is ${gold()}`); }
        "#;
        let mut a =
            Extension::from_source("finder", PathBuf::from("finder.rhai"), finder, host.clone())
                .unwrap();
        let mut b =
            Extension::from_source("user", PathBuf::from("user.rhai"), user, host.clone()).unwrap();
        // before the first has found anything, the second can say what it is missing
        let err = b.call_bound("check").unwrap_err().to_string();
        assert!(err.contains("Unknown name \"PlayerPtr\""), "{err}");
        a.attached().unwrap();
        b.call_bound("check").unwrap();
        assert_eq!(logged(&host, "info", "gold is 500"), 1);
        assert_eq!(
            address::eval_expr(fp.as_ref(), &host.addr.lock().unwrap(), "PlayerPtr").unwrap(),
            0x20000100
        );

        // the first is turned off (that is: let go of): its name goes with it
        drop(a);
        let err = address::eval_expr(fp.as_ref(), &host.addr.lock().unwrap(), "PlayerPtr")
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("Unknown name"),
            "a table entry that starts from the name has no address: {err}"
        );
        let err = b.call_bound("check").unwrap_err().to_string();
        assert!(err.contains("Unknown name \"PlayerPtr\""), "{err}");
        // turned on again, it gives the name again
        let mut a =
            Extension::from_source("finder", PathBuf::from("finder.rhai"), finder, host.clone())
                .unwrap();
        a.attached().unwrap();
        b.call_bound("check").unwrap();
        assert_eq!(logged(&host, "info", "gold is 500"), 2);
    }

    #[test]
    fn a_script_that_fails_while_it_is_read_leaves_no_names_behind() {
        let (host, fp) = host_with_fake();
        let src = "register_symbol(\"Early\", 0x20000100);\nthrow \"no good\";";
        assert!(
            Extension::from_source("bad", PathBuf::from("bad.rhai"), src, host.clone()).is_err()
        );
        assert!(address::eval_expr(fp.as_ref(), &host.addr.lock().unwrap(), "Early").is_err());
        assert!(host.addr.lock().unwrap().symbols.is_empty());
    }

    #[test]
    fn two_extensions_giving_the_same_name_is_said_once() {
        let (host, fp) = host_with_fake();
        let src =
            |addr: &str| format!("fn on_tick() {{ register_symbol(\"PlayerPtr\", {addr}); }}");
        let mut a = Extension::from_source(
            "first",
            PathBuf::from("first.rhai"),
            &src("0x20000100"),
            host.clone(),
        )
        .unwrap();
        let mut b = Extension::from_source(
            "second",
            PathBuf::from("second.rhai"),
            &src("0x20000200"),
            host.clone(),
        )
        .unwrap();
        let now = |host: &HostCtx| {
            address::eval_expr(fp.as_ref(), &host.addr.lock().unwrap(), "PlayerPtr").unwrap()
        };
        a.tick().unwrap();
        assert_eq!(
            logged(&host, "warn", "PlayerPtr"),
            0,
            "one giver is nothing to warn about"
        );
        b.tick().unwrap();
        assert_eq!(now(&host), 0x20000200, "the one given last is in use");
        // every tick gives the name again: the Log is told once by each, not ten times a second
        for _ in 0..5 {
            a.tick().unwrap();
            b.tick().unwrap();
        }
        let lines: Vec<LogLine> = host
            .log
            .lock()
            .unwrap()
            .since(0)
            .into_iter()
            .filter(|l| l.level == "warn" && l.text.contains("\"PlayerPtr\""))
            .collect();
        let sources: Vec<&str> = lines.iter().map(|l| l.source.as_str()).collect();
        assert_eq!(sources, ["second", "first"], "{lines:?}");
        assert!(
            lines[0].text.contains("Another extension") && lines[0].text.contains("given last"),
            "{}",
            lines[0].text
        );
        // the second goes: the first one's is in use again
        drop(b);
        assert_eq!(now(&host), 0x20000100);
    }

    #[test]
    fn short_text_at_the_end_of_a_memory_area_is_read() {
        let (host, fp) = host_with_fake();
        let end = 0x2001_0000u64; // of the memory `host_with_fake` adds
        fp.write_bytes(end - 6, b"Hello\0");
        fp.write_bytes(end - 300, b"across two pieces");
        let src = r#"
            ui_button("Read", "read");
            fn read() {
                log("<" + read_string(0x2000FFFA, 64) + ">");
                log("<" + read_string(0x2000FFFA, 3) + ">");
                log("<" + read_string(0x2000FED4, 4096) + ">");
                log("<" + read_string(0x20010000, 64) + ">");
            }
        "#;
        let mut ext =
            Extension::from_source("text", PathBuf::from("text.rhai"), src, host.clone()).unwrap();
        ext.invoke(0, None).unwrap();
        for text in ["<Hello>", "<Hel>", "<across two pieces>", "<>"] {
            assert_eq!(logged(&host, "info", text), 1, "{text}");
        }
        // text that goes on to the very end of the memory, with no zero after it
        fp.write_bytes(end - 6, b"Hello!");
        ext.invoke(0, None).unwrap();
        assert_eq!(logged(&host, "info", "<Hello!>"), 1);
    }

    #[test]
    fn a_name_that_reads_as_an_address_is_refused() {
        let (host, _fp) = host_with_fake();
        for name in ["10100", "Face", "0x10", "", "  ", "game.exe", "GAME.EXE"] {
            let src = format!("register_symbol(\"{name}\", 0x20000100);");
            let path = PathBuf::from("names.rhai");
            let said = Extension::from_source("names", path, &src, host.clone())
                .err()
                .unwrap_or_else(|| panic!("\"{name}\" was taken"))
                .to_string();
            assert!(said.contains("name"), "{said}");
            assert!(name.trim().is_empty() || said.contains(name), "{said}");
        }
        assert!(host.addr.lock().unwrap().symbols.is_empty());
        // a script can catch it, and names that can't be mistaken are fine
        let src = "try { register_symbol(\"10100\", 1); } catch(e) { log(\"no: \" + e); }\nregister_symbol(\"Facet\", 2);\nregister_symbol(\"Char1\", 3);";
        let path = PathBuf::from("names.rhai");
        let _ext = Extension::from_source("names", path, src, host.clone()).unwrap();
        assert_eq!(logged(&host, "info", "no: "), 1);
        assert_eq!(host.addr.lock().unwrap().symbols.len(), 2);
    }

    /// A program whose memory takes its time: every read lasts this long.
    struct Slow(Arc<FakeProcess>, Duration);
    impl MemoryAccess for Slow {
        fn pid(&self) -> u32 {
            self.0.pid()
        }
        fn pointer_size(&self) -> usize {
            self.0.pointer_size()
        }
        fn read(&self, addr: u64, buf: &mut [u8]) -> bool {
            std::thread::sleep(self.1);
            self.0.read(addr, buf)
        }
        fn write(&self, addr: u64, data: &[u8]) -> bool {
            self.0.write(addr, data)
        }
        fn regions(&self) -> Vec<Region> {
            self.0.regions()
        }
        fn modules(&self) -> Vec<Module> {
            self.0.modules()
        }
        fn is_alive(&self) -> bool {
            self.0.is_alive()
        }
    }

    /// An extension in a slow program: a read takes 20 ms, and the program file is 400 MB big, so
    /// looking through it takes a hundred reads.
    fn in_a_slow_program(src: &str) -> (Arc<HostCtx>, Extension) {
        let (host, fp) = host_with_fake();
        fp.add_module("big.dll", 0x2_0000_0000, 400 << 20);
        *host.addr.lock().unwrap() = AddrCtx::new(fp.as_ref());
        *host.proc.write().unwrap() = Some(Arc::new(Slow(fp, Duration::from_millis(20))));
        let path = PathBuf::from("slow.rhai");
        let ext = Extension::from_source("slow", path, src, host.clone()).unwrap();
        (host, ext)
    }

    #[test]
    fn a_call_that_takes_too_long_is_stopped() {
        for body in [
            // many searches, one search that takes long by itself, many reads
            "for i in 0..1000 { find_pattern(\"game.exe\", \"01 02 03\"); }",
            "find_pattern(\"big.dll\", \"01 02 03\");",
            "find_pattern_all(\"\", \"01 02 03\");",
            "for i in 0..1000 { read_u8(0x20000000); }",
            // and a script can't go on by catching the error
            "for i in 0..1000 { try { find_pattern(\"big.dll\", \"01 02 03\"); } catch { } }",
        ] {
            let src = format!("ui_button(\"Start\", \"start\");\nfn start() {{ {body} }}");
            let (_host, mut ext) = in_a_slow_program(&src);
            ext.action_time = Duration::from_millis(300);
            let started = Instant::now();
            let said = ext.invoke(0, None).unwrap_err().to_string();
            let took = started.elapsed();
            assert!(took < Duration::from_millis(1800), "{body}: {took:?}");
            assert!(said.contains("took longer than"), "{body}: {said}");
            assert!(!said.contains("terminated"), "{body}: {said}");
        }
    }

    #[test]
    fn what_runs_by_itself_has_less_time() {
        let src = "fn on_tick() { for i in 0..1000 { read_u8(0x20000000); } }";
        let (_host, mut ext) = in_a_slow_program(src);
        assert!(ext.tick_time < ext.action_time);
        ext.tick_time = Duration::from_millis(200);
        let started = Instant::now();
        let said = ext.tick().unwrap_err().to_string();
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(said.contains("took longer than"), "{said}");
    }

    #[test]
    fn a_line_of_text_that_takes_too_long_is_not_asked_for_again() {
        let src = r#"
            ui_label("Gold", "gold");
            ui_label("Wood", "wood");
            ui_picker("Item", "rows", "chose", "shown");
            fn gold() { for i in 0..1000 { read_u8(0x20000000); } }
            fn wood() { this.n = (this.n ?? 0) + 1; `asked ${this.n}` }
            fn rows() { [] }
            fn chose(key) { }
            fn shown() { for i in 0..1000 { read_u8(0x20000000); } }
        "#;
        let (host, mut ext) = in_a_slow_program(src);
        ext.tick_time = Duration::from_millis(200);
        ext.refresh_labels();
        let started = Instant::now();
        for _ in 0..5 {
            ext.refresh_labels();
        }
        assert!(started.elapsed() < Duration::from_millis(500));
        let text = |id: usize| match &ext.controls()[id] {
            Control::Label { text, .. } => text.clone(),
            _ => panic!("not a label"),
        };
        assert!(text(0).contains("took longer than"), "{}", text(0));
        assert_eq!(text(1), "asked 6", "the other one goes on");
        assert_eq!(logged(&host, "error", "took longer than"), 2);
    }

    #[test]
    fn time_the_pc_was_asleep_does_not_count() {
        let mut clock = Clock::start(Duration::from_secs(2));
        let from = clock.last;
        assert!(!clock.over_at(from + Duration::from_millis(100)));
        // an hour passes between two looks: the script didn't use it
        assert!(!clock.over_at(from + Duration::from_secs(3600)));
        assert!(!clock.over_at(from + Duration::from_secs(3601)));
        // looks that follow each other do count
        let from = from + Duration::from_secs(3601);
        let over = (1..=40).find(|i| clock.over_at(from + Duration::from_millis(i * 100)));
        assert!(over.is_some_and(|i| i <= 15), "{over:?}");
        // and once the time is up it stays up
        assert!(clock.over_at(from + Duration::from_secs(9)));
    }

    #[test]
    fn sandbox_limits() {
        let (host, _fp) = host_with_fake();
        // runaway loop is stopped
        let mut ext = Extension::from_source(
            "loop",
            PathBuf::new(),
            "fn spin() { loop { } }",
            host.clone(),
        )
        .unwrap();
        let err = ext.call_bound("spin").unwrap_err().to_string();
        assert!(err.to_lowercase().contains("too many operations"), "{err}");
        // no module imports
        assert!(Extension::from_source(
            "imp",
            PathBuf::new(),
            "import \"os\" as os;",
            host.clone()
        )
        .is_err());
        // no eval
        assert!(
            Extension::from_source("ev", PathBuf::new(), "eval(\"1+1\")", host.clone()).is_err()
        );
        // reading unmapped memory is an error, not a crash
        let mut ext2 = Extension::from_source(
            "bad",
            PathBuf::new(),
            "fn r() { read_u32(0x10) }",
            host.clone(),
        )
        .unwrap();
        assert!(ext2.call_bound("r").is_err());
        // not attached
        *host.proc.write().unwrap() = None;
        let mut ext3 = Extension::from_source(
            "na",
            PathBuf::new(),
            "fn r() { read_u32(0x20000000) }",
            host,
        )
        .unwrap();
        assert!(ext3
            .call_bound("r")
            .unwrap_err()
            .to_string()
            .contains("Not attached"));
    }
}
