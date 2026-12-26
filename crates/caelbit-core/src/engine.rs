//! Recognising the game engine a program is built with, and the first step of reading a Unity
//! game's own names for its values.
//!
//! Many games are built with the Unity engine and run their game code on Mono, a runtime that
//! keeps every class and field name in memory while the game runs. CaelBit only reads: nothing is
//! placed inside the game.

use crate::process::{read_ptr, read_vec, MemoryAccess, Module};

/// A game engine CaelBit recognises.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Engine {
    /// Unity, running the game's code on Mono. `runtime` is the Mono program file's name.
    UnityMono { runtime: String },
    /// Unity, with the game's code turned into machine code ahead of time (IL2CPP).
    UnityIl2cpp,
    /// Unity, but neither of the two was seen (the game may still be starting).
    Unity,
}

impl Engine {
    /// Words for the window and the Log.
    pub fn label(&self) -> &'static str {
        match self {
            Engine::UnityMono { .. } => "Unity (Mono)",
            Engine::UnityIl2cpp => "Unity (IL2CPP)",
            Engine::Unity => "Unity",
        }
    }
}

/// The names Unity has given its Mono program file over the years.
const MONO_FILES: [&str; 3] = ["mono-2.0-bdwgc.dll", "mono-2.0-sgen.dll", "mono.dll"];

/// Which engine the program is built with, going by the program files it has loaded.
pub fn detect(modules: &[Module]) -> Option<Engine> {
    let find = |name: &str| modules.iter().find(|m| m.name.eq_ignore_ascii_case(name));
    if let Some(mono) = MONO_FILES.iter().find_map(|f| find(f)) {
        return Some(Engine::UnityMono {
            runtime: mono.name.clone(),
        });
    }
    if find("GameAssembly.dll").is_some() {
        return Some(Engine::UnityIl2cpp);
    }
    find("UnityPlayer.dll").map(|_| Engine::Unity)
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The most names an export table may list before CaelBit stops believing it.
const MAX_EXPORTS: u32 = 200_000;

/// Where a function that a loaded program file offers by name ("exports") sits in memory.
/// `base` is where the file starts. `None` if the file has no such function, passes it on to
/// another file, or doesn't look like a Windows program file.
pub fn export_address(proc: &dyn MemoryAccess, base: u64, name: &str) -> Option<u64> {
    let head = read_vec(proc, base, 0x40)?;
    if head.get(..2)? != b"MZ" {
        return None;
    }
    let pe = base + u32_at(&head, 0x3C)? as u64;
    let nt = read_vec(proc, pe, 24 + 240)?;
    if nt.get(..4)? != b"PE\0\0" {
        return None;
    }
    // the list of tables starts at a different place in 64-bit and 32-bit files
    let dirs = 24
        + match u16_at(&nt, 24)? {
            0x20B => 112,
            0x10B => 96,
            _ => return None,
        };
    let (table, table_len) = (u32_at(&nt, dirs)? as u64, u32_at(&nt, dirs + 4)? as u64);
    if table == 0 {
        return None;
    }
    let dir = read_vec(proc, base + table, 40)?;
    let (functions, names) = (u32_at(&dir, 20)?, u32_at(&dir, 24)?);
    if names > MAX_EXPORTS || functions > MAX_EXPORTS {
        return None;
    }
    let function_rvas = read_vec(
        proc,
        base + u32_at(&dir, 28)? as u64,
        functions as usize * 4,
    )?;
    let name_rvas = read_vec(proc, base + u32_at(&dir, 32)? as u64, names as usize * 4)?;
    let ordinals = read_vec(proc, base + u32_at(&dir, 36)? as u64, names as usize * 2)?;
    // the name, and the zero byte that ends it
    let mut want = name.as_bytes().to_vec();
    want.push(0);
    let mut have = vec![0u8; want.len()];
    for i in 0..names as usize {
        if !proc.read(base + u32_at(&name_rvas, i * 4)? as u64, &mut have) || have != want {
            continue;
        }
        let rva = u32_at(&function_rvas, u16_at(&ordinals, i * 2)? as usize * 4)? as u64;
        // an "address" inside the table itself is the name of another file's function
        let passed_on = rva >= table && rva < table + table_len;
        return (rva != 0 && !passed_on).then_some(base + rva);
    }
    None
}

/// Where Mono keeps the pointer to its root "domain" (the object everything else hangs from:
/// the loaded code files, and through them every class and field), and what it holds right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonoRoot {
    /// The address of the pointer. It is a fixed distance from the start of the Mono file.
    pub kept_at: u64,
    /// The pointer itself; `None` while Mono hasn't been started by the game.
    pub domain: Option<u64>,
}

/// Find Mono's root domain in a 64-bit game. Mono offers a function, `mono_get_root_domain`,
/// that does nothing but read one pointer; this reads which pointer from the function's code.
pub fn mono_root_domain(proc: &dyn MemoryAccess, mono: &Module) -> Option<MonoRoot> {
    let function = export_address(proc, mono.base, "mono_get_root_domain")?;
    let code = read_vec(proc, function, 8)?;
    // "mov rax, [rip + distance]" then "ret"
    if code[..3] != [0x48, 0x8B, 0x05] || code[7] != 0xC3 {
        return None;
    }
    let distance = i32::from_le_bytes(code[3..7].try_into().ok()?) as i64;
    let kept_at = (function + 7).wrapping_add_signed(distance);
    let domain = read_ptr(proc, kept_at).filter(|p| *p != 0);
    Some(MonoRoot { kept_at, domain })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeProcess;

    fn modules(names: &[&str]) -> Vec<Module> {
        names
            .iter()
            .enumerate()
            .map(|(i, n)| Module {
                name: n.to_string(),
                path: format!("C:\\Games\\{n}"),
                base: 0x1000_0000 * (i as u64 + 1),
                size: 0x1000,
            })
            .collect()
    }

    #[test]
    fn recognises_the_engine_from_the_loaded_program_files() {
        let unity_mono = detect(&modules(&[
            "Wrath.exe",
            "ntdll.dll",
            "UnityPlayer.dll",
            "mono-2.0-bdwgc.dll",
        ]));
        assert_eq!(
            unity_mono,
            Some(Engine::UnityMono {
                runtime: "mono-2.0-bdwgc.dll".into()
            })
        );
        assert_eq!(unity_mono.unwrap().label(), "Unity (Mono)");
        // file names on Windows don't care about upper and lower case
        assert_eq!(
            detect(&modules(&[
                "game.exe",
                "UNITYPLAYER.DLL",
                "Mono-2.0-BDWGC.dll"
            ])),
            Some(Engine::UnityMono {
                runtime: "Mono-2.0-BDWGC.dll".into()
            })
        );
        // older Unity games keep the player inside the .exe and call the runtime mono.dll
        assert_eq!(
            detect(&modules(&["Old.exe", "mono.dll"])),
            Some(Engine::UnityMono {
                runtime: "mono.dll".into()
            })
        );
        let il2cpp = detect(&modules(&[
            "Game.exe",
            "UnityPlayer.dll",
            "GameAssembly.dll",
        ]));
        assert_eq!(il2cpp, Some(Engine::UnityIl2cpp));
        assert_eq!(il2cpp.unwrap().label(), "Unity (IL2CPP)");
        assert_eq!(
            detect(&modules(&["Game.exe", "UnityPlayer.dll"])),
            Some(Engine::Unity)
        );
        assert_eq!(
            detect(&modules(&[
                "CrimsonDesert.exe",
                "ntdll.dll",
                "kernel32.dll"
            ])),
            None
        );
        assert_eq!(detect(&[]), None);
    }

    const BASE: u64 = 0x7FFA_0000_0000;

    /// A program file as it sits in memory, with an export table: three named functions whose
    /// table of names is in a different order from the table of addresses, as in real files.
    fn image(p: &FakeProcess, pe32_plus: bool) {
        p.add_module("mono-2.0-bdwgc.dll", BASE, 0x60_0000);
        let w = |at: u64, bytes: &[u8]| assert!(p.write(BASE + at, bytes));
        let w32 = |at: u64, v: u32| w(at, &v.to_le_bytes());
        w(0, b"MZ");
        w32(0x3C, 0x100); // where the "PE" header starts
        w(0x100, b"PE\0\0");
        let opt = 0x100 + 24;
        w(
            opt,
            &(if pe32_plus { 0x20Bu16 } else { 0x10Bu16 }).to_le_bytes(),
        );
        let dirs = opt + if pe32_plus { 112 } else { 96 };
        w32(dirs, 0x2000); // export table: where
        w32(dirs + 4, 0x400); // and how long
        let exp = 0x2000;
        w32(exp + 20, 4); // functions
        w32(exp + 24, 4); // names
        w32(exp + 28, 0x2100); // addresses of functions
        w32(exp + 32, 0x2140); // addresses of names
        w32(exp + 36, 0x2180); // which function each name belongs to
        for (i, rva) in [
            0x2CB70u32, 0x2300, /* inside the table: passed on to another file */
            0x2CF60, 0x2CED0,
        ]
        .iter()
        .enumerate()
        {
            w32(0x2100 + 4 * i as u64, *rva);
        }
        // names are kept in alphabetical order
        for (i, (name, func)) in [
            ("mono_domain_get", 0u16),
            ("mono_get_corlib", 3),
            ("mono_get_root_domain", 2),
            ("mono_passed_on", 1),
        ]
        .iter()
        .enumerate()
        {
            let at = 0x2200 + 0x20 * i as u64;
            w(at, name.as_bytes());
            w32(0x2140 + 4 * i as u64, at as u32);
            w(0x2180 + 2 * i as u64, &func.to_le_bytes());
        }
    }

    #[test]
    fn finds_a_named_function_in_a_loaded_program_file() {
        for pe32_plus in [true, false] {
            let p = FakeProcess::new();
            image(&p, pe32_plus);
            assert_eq!(
                export_address(&p, BASE, "mono_get_root_domain"),
                Some(BASE + 0x2CF60)
            );
            assert_eq!(
                export_address(&p, BASE, "mono_domain_get"),
                Some(BASE + 0x2CB70)
            );
            assert_eq!(
                export_address(&p, BASE, "mono_get_corlib"),
                Some(BASE + 0x2CED0)
            );
            assert_eq!(
                export_address(&p, BASE, "mono_get"),
                None,
                "the whole name has to match"
            );
            assert_eq!(export_address(&p, BASE, "mono_get_root_domain_x"), None);
            assert_eq!(
                export_address(&p, BASE, "mono_passed_on"),
                None,
                "that one lives in another file"
            );
        }
    }

    /// Checks the same two steps against a real Unity game's Mono file, when one is at hand:
    ///   CAELBIT_REAL_MONO=<path to mono-2.0-bdwgc.dll> cargo test -p caelbit-core real_mono -- --ignored --nocapture
    /// The file is only read, and laid out the way Windows would load it.
    #[test]
    #[ignore = "needs a real game's Mono file; see the comment"]
    fn real_mono_file() {
        let path = std::env::var("CAELBIT_REAL_MONO")
            .expect("set CAELBIT_REAL_MONO to the path of mono-2.0-bdwgc.dll");
        let file = std::fs::read(&path).unwrap();
        let pe = u32_at(&file, 0x3C).unwrap() as usize;
        let sections = u16_at(&file, pe + 6).unwrap() as usize;
        let first_section = pe + 24 + u16_at(&file, pe + 20).unwrap() as usize;
        let size = u32_at(&file, pe + 24 + 56).unwrap() as u64; // the file's size once loaded
        let p = FakeProcess::new();
        p.add_module("mono-2.0-bdwgc.dll", BASE, size);
        assert!(p.write(BASE, &file[..first_section + sections * 40]));
        for s in 0..sections {
            let at = first_section + s * 40;
            let (loaded_at, len, in_file) = (
                u32_at(&file, at + 12).unwrap() as u64,
                u32_at(&file, at + 16).unwrap() as usize,
                u32_at(&file, at + 20).unwrap() as usize,
            );
            assert!(p.write(BASE + loaded_at, &file[in_file..in_file + len]));
        }
        let function = export_address(&p, BASE, "mono_get_root_domain")
            .expect("the file offers mono_get_root_domain");
        let module = Module {
            name: "mono-2.0-bdwgc.dll".into(),
            path,
            base: BASE,
            size,
        };
        let root = mono_root_domain(&p, &module).expect("the function reads one pointer");
        println!("mono_get_root_domain is at file start + 0x{:X}; the root pointer is kept at file start + 0x{:X}", function - BASE, root.kept_at - BASE);
        assert!(root.kept_at > BASE && root.kept_at < BASE + size);
    }

    #[test]
    fn a_file_without_a_usable_export_table_gives_nothing() {
        let p = FakeProcess::new();
        p.add_module("plain.dll", BASE, 0x1_0000);
        assert_eq!(
            export_address(&p, BASE, "anything"),
            None,
            "not a program file at all"
        );
        assert_eq!(
            export_address(&p, 0x1234, "anything"),
            None,
            "nothing can be read there"
        );
        // a table that claims an absurd number of names is not walked
        let q = FakeProcess::new();
        image(&q, true);
        assert!(q.write(BASE + 0x2000 + 24, &u32::MAX.to_le_bytes()));
        assert_eq!(export_address(&q, BASE, "mono_get_root_domain"), None);
    }

    #[test]
    fn finds_where_mono_keeps_its_root() {
        let p = FakeProcess::new();
        image(&p, true);
        // exactly the bytes of mono_get_root_domain in Unity 2020.3.48's mono-2.0-bdwgc.dll:
        // "mov rax, [rip+0x470DB1]; ret", which reads the pointer kept at file start + 0x49DD18
        assert!(p.write(
            BASE + 0x2CF60,
            &[0x48, 0x8B, 0x05, 0xB1, 0x0D, 0x47, 0x00, 0xC3]
        ));
        let module = Module {
            name: "mono-2.0-bdwgc.dll".into(),
            path: String::new(),
            base: BASE,
            size: 0x60_0000,
        };
        assert_eq!(
            mono_root_domain(&p, &module),
            Some(MonoRoot {
                kept_at: BASE + 0x49DD18,
                domain: None
            }),
            "the game hasn't started Mono yet"
        );
        assert!(p.write(BASE + 0x49DD18, &0x0000_01F2_A3B4_C5D0u64.to_le_bytes()));
        assert_eq!(
            mono_root_domain(&p, &module),
            Some(MonoRoot {
                kept_at: BASE + 0x49DD18,
                domain: Some(0x1F2_A3B4_C5D0)
            })
        );
        // a function that doesn't have that shape isn't guessed at
        assert!(p.write(
            BASE + 0x2CF60,
            &[0xE9, 0x7B, 0x6C, 0xFF, 0xFF, 0xCC, 0xCC, 0xCC]
        ));
        assert_eq!(mono_root_domain(&p, &module), None);
    }
}
