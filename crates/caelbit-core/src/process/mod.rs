//! Access to another program's memory.

use serde::Serialize;
use std::sync::Arc;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use self::linux::{list_processes, open_process};
#[cfg(windows)]
pub use self::windows::{list_processes, open_process};

#[derive(Debug, Clone, Serialize)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RegionKind {
    /// Part of a loaded program file (.exe/.dll) – where "static" addresses live.
    Image,
    /// A mapped file or shared memory.
    Mapped,
    /// Ordinary allocated memory (heap, stacks).
    Private,
}

#[derive(Debug, Clone, Serialize)]
pub struct Region {
    pub base: u64,
    pub size: u64,
    pub readable: bool,
    pub writable: bool,
    pub executable: bool,
    pub kind: RegionKind,
}

#[derive(Debug, Clone, Serialize)]
pub struct Module {
    pub name: String,
    pub path: String,
    pub base: u64,
    pub size: u64,
}

impl Module {
    pub fn contains(&self, addr: u64) -> bool {
        addr >= self.base && addr < self.base.saturating_add(self.size)
    }
}

/// Read/write access to one attached program.
pub trait MemoryAccess: Send + Sync {
    fn pid(&self) -> u32;
    /// 8 for 64-bit programs, 4 for 32-bit ones.
    fn pointer_size(&self) -> usize;
    /// Read exactly `buf.len()` bytes. Returns false if any of it couldn't be read.
    fn read(&self, addr: u64, buf: &mut [u8]) -> bool;
    /// Write all of `data`. Returns false if it couldn't be written.
    fn write(&self, addr: u64, data: &[u8]) -> bool;
    /// Committed memory regions, sorted by address.
    fn regions(&self) -> Vec<Region>;
    /// Loaded program files (.exe, .dll), sorted by address.
    fn modules(&self) -> Vec<Module>;
    fn is_alive(&self) -> bool;
}

pub type Proc = Arc<dyn MemoryAccess>;

/// Read a pointer-sized value (4 or 8 bytes depending on the program).
pub fn read_ptr(p: &dyn MemoryAccess, addr: u64) -> Option<u64> {
    if p.pointer_size() == 4 {
        let mut b = [0u8; 4];
        p.read(addr, &mut b).then(|| u32::from_le_bytes(b) as u64)
    } else {
        let mut b = [0u8; 8];
        p.read(addr, &mut b).then(|| u64::from_le_bytes(b))
    }
}

pub fn read_vec(p: &dyn MemoryAccess, addr: u64, len: usize) -> Option<Vec<u8>> {
    let mut v = vec![0u8; len];
    p.read(addr, &mut v).then_some(v)
}

/// Case-insensitive module lookup by file name ("game.exe").
pub fn find_module<'a>(mods: &'a [Module], name: &str) -> Option<&'a Module> {
    let n = name.trim().trim_matches('"');
    mods.iter().find(|m| m.name.eq_ignore_ascii_case(n))
}

/// The module that contains `addr`, if any.
pub fn module_at(mods: &[Module], addr: u64) -> Option<&Module> {
    mods.iter().find(|m| m.contains(addr))
}

/// "game.exe+0x1234" when the address is inside a module, otherwise "0x7FF61234".
pub fn describe_address(mods: &[Module], addr: u64) -> String {
    match module_at(mods, addr) {
        Some(m) => format!("{}+0x{:X}", m.name, addr - m.base),
        None => format!("0x{:X}", addr),
    }
}
