//! A tiny stand-in "game" for CaelBit's integration tests.
//!
//! It keeps a player and stats object on the heap, reachable from a static pointer
//! (`PLAYER -> +0x40 -> stats; stats + 0x18 = gold`), prints where everything is as one JSON
//! line, then takes commands on stdin: `gold N`, `copy N`, `health X`, `get`, `quit`.
//! `gold_copy` starts equal to `gold`, like the extra copies games keep of a value.

use std::io::{BufRead, Write};
use std::ptr::{addr_of, read_volatile, write_volatile};
use std::sync::atomic::{AtomicUsize, Ordering};

#[repr(C)]
struct Stats {
    pad: [u64; 3],
    gold: u32,
    health: f32,
    xp: i64,
    name: [u8; 16],
    gold_copy: u32,
}

#[repr(C)]
struct Player {
    tag: u64,
    pad: [u64; 7],
    stats: *mut Stats,
}

static PLAYER: AtomicUsize = AtomicUsize::new(0);
static MARKER: [u8; 16] = *b"CAELBIT-TESTMARK";

#[cfg(target_os = "linux")]
fn allow_same_user_attach() {
    // Under Linux Yama (kernel.yama.ptrace_scope = 1), sibling processes cannot open
    // /proc/<pid>/mem unless the test target opts in via PR_SET_PTRACER.
    const PR_SET_PTRACER: std::ffi::c_int = 0x5961_6d61;
    const PR_SET_PTRACER_ANY: std::ffi::c_ulong = std::ffi::c_ulong::MAX;
    extern "C" {
        fn prctl(option: std::ffi::c_int, ...) -> std::ffi::c_int;
    }
    unsafe {
        let _ = prctl(PR_SET_PTRACER, PR_SET_PTRACER_ANY, 0usize, 0usize, 0usize);
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    allow_same_user_attach();
    let stats = Box::into_raw(Box::new(Stats {
        pad: [0; 3],
        gold: 734_551,
        health: 100.0,
        xp: 1_000_000_007,
        name: *b"Kliff\0\0\0\0\0\0\0\0\0\0\0",
        gold_copy: 734_551,
    }));
    let player = Box::into_raw(Box::new(Player {
        tag: 0xFEED_FACE,
        pad: [0; 7],
        stats,
    }));
    PLAYER.store(player as usize, Ordering::Release);
    std::hint::black_box(&MARKER);
    let (gold, health, xp, name, gold_copy) = unsafe {
        (
            addr_of!((*stats).gold) as usize,
            addr_of!((*stats).health) as usize,
            addr_of!((*stats).xp) as usize,
            addr_of!((*stats).name) as usize,
            addr_of!((*stats).gold_copy) as usize,
        )
    };
    let static_addr = addr_of!(PLAYER) as usize;
    println!(
        "{{\"pid\":{},\"gold\":{gold},\"gold_copy\":{gold_copy},\"health\":{health},\"xp\":{xp},\"name\":{name},\"static\":{static_addr},\"marker\":{}}}",
        std::process::id(),
        MARKER.as_ptr() as usize
    );
    std::io::stdout().flush().unwrap();
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let mut it = line.split_whitespace();
        let cmd = it.next().unwrap_or("");
        let arg = it.next().unwrap_or("");
        unsafe {
            match cmd {
                "gold" => write_volatile(
                    std::ptr::addr_of_mut!((*stats).gold),
                    arg.parse().unwrap_or(0),
                ),
                "copy" => write_volatile(
                    std::ptr::addr_of_mut!((*stats).gold_copy),
                    arg.parse().unwrap_or(0),
                ),
                "health" => write_volatile(
                    std::ptr::addr_of_mut!((*stats).health),
                    arg.parse().unwrap_or(0.0),
                ),
                "get" => {
                    let g = read_volatile(addr_of!((*stats).gold));
                    let c = read_volatile(addr_of!((*stats).gold_copy));
                    let h = read_volatile(addr_of!((*stats).health));
                    let tag = if PLAYER.load(Ordering::Acquire) == player as usize {
                        read_volatile(addr_of!((*player).tag))
                    } else {
                        0
                    };
                    println!("{{\"gold\":{g},\"gold_copy\":{c},\"health\":{h},\"tag\":{tag}}}");
                }
                "quit" => break,
                _ => {}
            }
        }
        println!("ok");
        std::io::stdout().flush().unwrap();
    }
}
