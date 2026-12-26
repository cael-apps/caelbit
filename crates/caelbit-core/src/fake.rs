//! An in-memory stand-in for a real program, so scanning, pointers, tables and scripts can be
//! tested without attaching to anything.

use crate::process::{MemoryAccess, Module, Region, RegionKind};
use std::sync::RwLock;

struct FakeRegion {
    base: u64,
    data: Vec<u8>,
    writable: bool,
    kind: RegionKind,
}

#[derive(Default)]
struct Inner {
    regions: Vec<FakeRegion>,
    modules: Vec<Module>,
    unreadable: Vec<(u64, u64)>,
    alive: bool,
}

pub struct FakeProcess {
    inner: RwLock<Inner>,
    ptr_size: usize,
    pid: u32,
}

impl Default for FakeProcess {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeProcess {
    pub fn new() -> Self {
        Self::with_pointer_size(8)
    }

    pub fn with_pointer_size(ptr_size: usize) -> Self {
        FakeProcess {
            inner: RwLock::new(Inner {
                alive: true,
                ..Default::default()
            }),
            ptr_size,
            pid: 4242,
        }
    }

    /// Add zero-filled memory. Returns `base`.
    pub fn add_region(&self, base: u64, size: u64, writable: bool, kind: RegionKind) -> u64 {
        let mut g = self.inner.write().unwrap();
        g.regions.push(FakeRegion {
            base,
            data: vec![0; size as usize],
            writable,
            kind,
        });
        g.regions.sort_by_key(|r| r.base);
        base
    }

    /// Register a module and give it a writable image region (its "static" data).
    pub fn add_module(&self, name: &str, base: u64, size: u64) -> u64 {
        self.add_region(base, size, true, RegionKind::Image);
        let mut g = self.inner.write().unwrap();
        g.modules.push(Module {
            name: name.to_string(),
            path: format!("C:\\Games\\{name}"),
            base,
            size,
        });
        g.modules.sort_by_key(|m| m.base);
        base
    }

    pub fn set_unreadable(&self, addr: u64, len: u64) {
        self.inner
            .write()
            .unwrap()
            .unreadable
            .push((addr, addr + len));
    }

    pub fn kill(&self) {
        self.inner.write().unwrap().alive = false;
    }

    pub fn write_bytes(&self, addr: u64, data: &[u8]) {
        assert!(
            self.poke(addr, data),
            "fake write outside memory at {addr:#x}"
        );
    }
    pub fn write_u32(&self, addr: u64, v: u32) {
        self.write_bytes(addr, &v.to_le_bytes())
    }
    pub fn write_u64(&self, addr: u64, v: u64) {
        self.write_bytes(addr, &v.to_le_bytes())
    }
    pub fn write_i64(&self, addr: u64, v: i64) {
        self.write_bytes(addr, &v.to_le_bytes())
    }
    pub fn write_f32(&self, addr: u64, v: f32) {
        self.write_bytes(addr, &v.to_le_bytes())
    }
    pub fn write_ptr(&self, addr: u64, v: u64) {
        if self.ptr_size == 4 {
            self.write_u32(addr, v as u32)
        } else {
            self.write_u64(addr, v)
        }
    }
    pub fn read_u32(&self, addr: u64) -> u32 {
        let mut b = [0u8; 4];
        assert!(self.read(addr, &mut b));
        u32::from_le_bytes(b)
    }
    pub fn read_f32(&self, addr: u64) -> f32 {
        let mut b = [0u8; 4];
        assert!(self.read(addr, &mut b));
        f32::from_le_bytes(b)
    }

    fn poke(&self, addr: u64, data: &[u8]) -> bool {
        let mut g = self.inner.write().unwrap();
        for r in &mut g.regions {
            let end = r.base + r.data.len() as u64;
            if addr >= r.base && addr + data.len() as u64 <= end {
                let o = (addr - r.base) as usize;
                r.data[o..o + data.len()].copy_from_slice(data);
                return true;
            }
        }
        false
    }
}

impl MemoryAccess for FakeProcess {
    fn pid(&self) -> u32 {
        self.pid
    }
    fn pointer_size(&self) -> usize {
        self.ptr_size
    }
    fn read(&self, addr: u64, buf: &mut [u8]) -> bool {
        let g = self.inner.read().unwrap();
        let end = addr.saturating_add(buf.len() as u64);
        if g.unreadable.iter().any(|&(s, e)| addr < e && end > s) {
            return false;
        }
        for r in &g.regions {
            let rend = r.base + r.data.len() as u64;
            if addr >= r.base && end <= rend {
                let o = (addr - r.base) as usize;
                buf.copy_from_slice(&r.data[o..o + buf.len()]);
                return true;
            }
        }
        false
    }
    fn write(&self, addr: u64, data: &[u8]) -> bool {
        {
            let g = self.inner.read().unwrap();
            let end = addr + data.len() as u64;
            let ok = g
                .regions
                .iter()
                .any(|r| r.writable && addr >= r.base && end <= r.base + r.data.len() as u64);
            if !ok {
                return false;
            }
        }
        self.poke(addr, data)
    }
    fn regions(&self) -> Vec<Region> {
        let g = self.inner.read().unwrap();
        g.regions
            .iter()
            .map(|r| Region {
                base: r.base,
                size: r.data.len() as u64,
                readable: true,
                writable: r.writable,
                executable: false,
                kind: r.kind,
            })
            .collect()
    }
    fn modules(&self) -> Vec<Module> {
        self.inner.read().unwrap().modules.clone()
    }
    fn is_alive(&self) -> bool {
        self.inner.read().unwrap().alive
    }
}
