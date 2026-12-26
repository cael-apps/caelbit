//! Work that happens on its own: holding frozen values, running extension ticks, watching hotkeys.

use crate::state::{AppState, Places};
use caelbit_core::hotkey::{EdgeDetector, KeyCombo};
use caelbit_core::process::MemoryAccess;
use caelbit_core::table::{Entry, FreezeCheck, HotkeyAction};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often a full ticker step runs. Frozen values are rewritten at least this often; Settings
/// can make that faster.
pub const TICK: Duration = Duration::from_millis(100);
/// Hotkey polling period.
pub const KEY_POLL: Duration = Duration::from_millis(30);

/// One step of everything (`n` counts the steps): [`look_after`] and [`extensions_once`].
pub fn tick_once(st: &AppState, n: u64) {
    look_after(st, n);
    extensions_once(st, n);
}

/// One step of looking after the program: notice that it closed, and re-write frozen values.
pub fn look_after(st: &AppState, n: u64) {
    let Some(proc) = st.proc() else { return };
    if !proc.is_alive() {
        st.detach(Some("The program closed"));
        return;
    }
    if n.is_multiple_of(30) {
        st.host.addr.lock().unwrap().refresh_modules(proc.as_ref());
    }
    freeze_once(st);
}

/// One step of the extensions: run their `on_tick`s, and now and then refresh what they show.
pub fn extensions_once(st: &AppState, n: u64) {
    let mut exts = st.exts.lock().unwrap();
    // (asked with the extensions held: letting go of a program tells them first, and nothing of
    // theirs runs after that)
    if st.proc().is_none() {
        return;
    }
    for slot in exts.iter_mut() {
        let Some(ext) = slot.ext.as_mut() else {
            continue;
        };
        if let Err(e) = ext.tick() {
            let msg = format!("{e:#}");
            st.host.log(
                &ext.name,
                "error",
                &format!("Turned off after an error in on_tick: {msg}"),
            );
            slot.error = Some(msg);
            slot.ext = None;
            continue;
        }
        if n.is_multiple_of(5) {
            ext.refresh_labels();
        }
    }
}

/// Keep every frozen entry the way its freeze setting says.
pub fn freeze_once(st: &AppState) {
    let Some(proc) = st.proc() else { return };
    let frozen: Vec<(u64, Entry, Vec<u8>)> = {
        let ts = st.table.lock().unwrap();
        ts.rows
            .iter()
            .zip(&ts.table.entries)
            .filter_map(|(r, e)| r.frozen.clone().map(|b| (r.id, e.clone(), b)))
            .collect()
    };
    for (id, e, kept) in frozen {
        let places = st.resolve_places(proc.as_ref(), &e);
        if e.freeze.is_hold() || !e.value_type.is_numeric() {
            // the main place and every linked copy
            let _ = places.write_all(proc.as_ref(), &kept, &e.name);
            continue;
        }
        let Some(now) = keep_one_way(proc.as_ref(), &e, &places, &kept) else {
            continue;
        };
        // the value moved the allowed way: keep the new one from now on, unless the entry was
        // unfrozen or given another value in the meantime
        let mut ts = st.table.lock().unwrap();
        if let Some(i) = ts.index_of(id) {
            if ts.rows[i].frozen.as_deref() == Some(kept.as_slice()) {
                ts.rows[i].frozen = Some(now);
            }
        }
    }
}

/// One step of a one-way freeze. The kept value follows the main place when that moves the
/// allowed way; every place that moved the other way is put back. Places that can't be read are
/// left alone. Returns the new kept value if it changed.
fn keep_one_way(
    proc: &dyn MemoryAccess,
    e: &Entry,
    places: &Places,
    kept: &[u8],
) -> Option<Vec<u8>> {
    let read = |a: u64| {
        let mut b = vec![0u8; kept.len()];
        proc.read(a, &mut b).then_some(b)
    };
    let mut limit = kept.to_vec();
    if let Ok(a) = places.main {
        if let Some(cur) = read(a) {
            match e.freeze.check(e.value_type, kept, &cur) {
                FreezeCheck::Follow => limit = cur,
                FreezeCheck::PutBack => {
                    proc.write(a, kept);
                }
                FreezeCheck::Leave => {}
            }
        }
    }
    for a in places.copies.iter().filter_map(|(_, r)| r.as_ref().ok()) {
        if read(*a)
            .is_some_and(|cur| e.freeze.check(e.value_type, &limit, &cur) == FreezeCheck::PutBack)
        {
            proc.write(*a, &limit);
        }
    }
    (limit != kept).then_some(limit)
}

/// What the ticker has to do at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    /// A full step with this number ([`look_after`], which also rewrites frozen values).
    Tick(u64),
    /// Only rewrite frozen values ([`freeze_once`]).
    Freeze,
    Nothing,
}

/// When the ticker does what. Frozen values are rewritten as often as Settings says; everything
/// else (noticing that the program closed) stays at one full step every [`TICK`].
/// Time that was lost is not made up for.
pub struct Schedule {
    last_tick: Instant,
    last_freeze: Instant,
    n: u64,
}

impl Schedule {
    pub fn new(now: Instant) -> Self {
        Schedule {
            last_tick: now,
            last_freeze: now,
            n: 0,
        }
    }

    /// How long to sleep before something is due.
    pub fn wait(&self, now: Instant, freeze_every: Duration) -> Duration {
        (self.last_tick + TICK)
            .min(self.last_freeze + freeze_every)
            .saturating_duration_since(now)
    }

    /// What is due now.
    pub fn due(&mut self, now: Instant, freeze_every: Duration) -> Due {
        if now.saturating_duration_since(self.last_tick) >= TICK {
            self.n += 1;
            self.last_tick = now;
            self.last_freeze = now;
            Due::Tick(self.n)
        } else if now.saturating_duration_since(self.last_freeze) >= freeze_every {
            self.last_freeze = now;
            Due::Freeze
        } else {
            Due::Nothing
        }
    }
}

/// Runs the extensions forever, one step every [`TICK`].
fn run_extensions(st: Arc<AppState>) {
    let mut n = 0;
    loop {
        let started = Instant::now();
        n += 1;
        extensions_once(&st, n);
        // always a short pause, so the window gets to the extensions between two slow steps
        let pause = TICK.saturating_sub(started.elapsed());
        std::thread::sleep(pause.max(Duration::from_millis(10)));
    }
}

/// Runs [`look_after`] and [`freeze_once`] forever, by the [`Schedule`], and the extensions next
/// to that in a thread of their own: a script that takes its time doesn't hold up the freezing.
pub fn run_ticker(st: Arc<AppState>) {
    let extensions = st.clone();
    std::thread::spawn(move || run_extensions(extensions));
    let mut schedule = Schedule::new(Instant::now());
    loop {
        let every = st.freeze_period();
        // always a short pause, so a slow pass can't keep this thread busy without a break
        std::thread::sleep(
            schedule
                .wait(Instant::now(), every)
                .max(Duration::from_millis(1)),
        );
        match schedule.due(Instant::now(), every) {
            Due::Tick(n) => look_after(&st, n),
            Due::Freeze => freeze_once(&st),
            Due::Nothing => {}
        }
    }
}

enum Target {
    Entry { id: u64, hotkey: usize },
    Ext { index: usize, func: String },
}

/// Watches the keyboard and runs table and extension hotkeys.
#[derive(Default)]
pub struct HotkeyRunner {
    ed: EdgeDetector,
}

impl HotkeyRunner {
    pub fn new() -> Self {
        Self::default()
    }

    /// One polling step. `down(vk)` tells whether a key is held; `caelbit_in_front` disables hotkeys
    /// while CaelBit's own window has focus (so typing in it doesn't trigger anything).
    pub fn poll(&mut self, st: &AppState, down: &dyn Fn(u32) -> bool, caelbit_in_front: bool) {
        let mut combos: Vec<(KeyCombo, Target)> = Vec::new();
        {
            let ts = st.table.lock().unwrap();
            for (row, e) in ts.rows.iter().zip(&ts.table.entries) {
                for (i, hk) in e.hotkeys.iter().enumerate() {
                    if let Ok(c) = KeyCombo::parse(&hk.keys) {
                        combos.push((
                            c,
                            Target::Entry {
                                id: row.id,
                                hotkey: i,
                            },
                        ));
                    }
                }
            }
        }
        {
            let exts = st.exts.lock().unwrap();
            for (index, slot) in exts.iter().enumerate() {
                if let Some(ext) = slot.ext.as_ref() {
                    for (keys, func) in ext.key_bindings() {
                        if let Ok(c) = KeyCombo::parse(&keys) {
                            combos.push((c, Target::Ext { index, func }));
                        }
                    }
                }
            }
        }
        let keys: Vec<KeyCombo> = combos.iter().map(|(c, _)| *c).collect();
        if st.proc().is_none() || caelbit_in_front {
            // a key that is down now doesn't fire when the game comes to the front either
            self.ed.ignore(&keys, down);
            return;
        }
        for pressed in self.ed.poll(&keys, down) {
            for (c, t) in &combos {
                if *c == pressed {
                    run_target(st, t);
                }
            }
        }
    }
}

fn run_target(st: &AppState, t: &Target) {
    match t {
        Target::Entry { id, hotkey } => {
            let found =
                {
                    let ts = st.table.lock().unwrap();
                    ts.index_of(*id).and_then(|i| {
                        ts.table.entries[i].hotkeys.get(*hotkey).cloned().map(|hk| {
                            (hk, ts.table.entries[i].clone(), ts.rows[i].frozen.is_some())
                        })
                    })
                };
            let Some((hk, entry, frozen)) = found else {
                return;
            };
            let step = hk
                .value
                .clone()
                .or_else(|| entry.step.clone())
                .unwrap_or_else(|| "1".into());
            let r = match hk.action {
                HotkeyAction::ToggleFreeze => st.set_freeze(*id, !frozen),
                HotkeyAction::Freeze => st.set_freeze(*id, true),
                HotkeyAction::Unfreeze => st.set_freeze(*id, false),
                HotkeyAction::Set => st.set_value(*id, hk.value.as_deref().unwrap_or("0")),
                HotkeyAction::Increase => st.nudge(*id, &step, true),
                HotkeyAction::Decrease => st.nudge(*id, &step, false),
            };
            match r {
                Ok(()) => st.log(
                    "info",
                    &format!(
                        "Hotkey {}: {} \"{}\"",
                        hk.keys,
                        action_text(hk.action),
                        entry.name
                    ),
                ),
                Err(e) => st.log(
                    "warn",
                    &format!("Hotkey {} for \"{}\": {e}", hk.keys, entry.name),
                ),
            }
        }
        Target::Ext { index, func } => {
            let mut exts = st.exts.lock().unwrap();
            if let Some(ext) = exts.get_mut(*index).and_then(|s| s.ext.as_mut()) {
                if let Err(e) = ext.call_bound(func) {
                    st.host.log(&ext.name, "error", &format!("{e:#}"));
                }
            }
        }
    }
}

fn action_text(a: HotkeyAction) -> &'static str {
    match a {
        HotkeyAction::ToggleFreeze => "freeze on/off for",
        HotkeyAction::Freeze => "froze",
        HotkeyAction::Unfreeze => "unfroze",
        HotkeyAction::Set => "set",
        HotkeyAction::Increase => "increased",
        HotkeyAction::Decrease => "decreased",
    }
}

/// Runs the hotkey watcher forever, using the real keyboard.
pub fn run_hotkeys(st: Arc<AppState>) {
    let mut runner = HotkeyRunner::new();
    loop {
        std::thread::sleep(KEY_POLL);
        runner.poll(
            &st,
            &caelbit_core::hotkey::key_down,
            caelbit_core::hotkey::own_window_focused(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Run the schedule for one pretend second, waking exactly when it asks to.
    /// Returns the tick numbers and how many times frozen values were rewritten.
    fn one_second(s: &mut Schedule, start: Instant, every: Duration) -> (Vec<u64>, usize) {
        let (mut ticks, mut freezes) = (Vec::new(), 0);
        let mut now = start;
        loop {
            now += s.wait(now, every);
            if now > start + ms(1000) {
                return (ticks, freezes);
            }
            match s.due(now, every) {
                Due::Tick(n) => {
                    ticks.push(n);
                    freezes += 1; // a tick rewrites frozen values too
                }
                Due::Freeze => freezes += 1,
                Due::Nothing => panic!("woke up with nothing to do"),
            }
        }
    }

    #[test]
    fn at_the_normal_speed_every_step_is_a_full_tick() {
        let t0 = Instant::now();
        let mut s = Schedule::new(t0);
        assert_eq!(one_second(&mut s, t0, ms(100)), ((1..=10).collect(), 10));
    }

    #[test]
    fn at_the_fastest_speed_frozen_values_are_rewritten_100_times_a_second() {
        let t0 = Instant::now();
        let mut s = Schedule::new(t0);
        // the rest of the work (extensions, noticing the game closing) stays at 10 times a second
        assert_eq!(one_second(&mut s, t0, ms(10)), ((1..=10).collect(), 100));
    }

    #[test]
    fn a_change_of_speed_applies_from_the_next_step() {
        let t0 = Instant::now();
        let mut s = Schedule::new(t0);
        assert_eq!(s.wait(t0, ms(100)), ms(100));
        assert_eq!(s.wait(t0, ms(20)), ms(20));
        assert_eq!(s.due(t0 + ms(20), ms(20)), Due::Freeze);
        assert_eq!(s.due(t0 + ms(30), ms(20)), Due::Nothing, "too early");
        assert_eq!(s.wait(t0 + ms(30), ms(20)), ms(10));
        assert_eq!(s.wait(t0 + ms(30), ms(50)), ms(40));
    }

    #[test]
    fn a_late_step_is_not_made_up_for() {
        let t0 = Instant::now();
        let mut s = Schedule::new(t0);
        // the PC was busy for half a second: one tick, then back to the normal rhythm
        assert_eq!(s.due(t0 + ms(550), ms(10)), Due::Tick(1));
        assert_eq!(s.due(t0 + ms(551), ms(10)), Due::Nothing);
        assert_eq!(s.wait(t0 + ms(551), ms(10)), ms(9));
        assert_eq!(s.due(t0 + ms(560), ms(10)), Due::Freeze);
        assert_eq!(s.wait(t0 + ms(900), ms(10)), ms(0), "overdue: don't wait");
    }
}
