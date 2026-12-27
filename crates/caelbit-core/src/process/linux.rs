//! Linux backend, used to test the core here (reads /proc/<pid>/maps and /proc/<pid>/mem).

use super::{MemoryAccess, Module, ProcessInfo, Region, RegionKind};
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::unix::fs::FileExt;
use std::sync::Arc;

pub fn list_processes() -> Vec<ProcessInfo> {
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir("/proc") {
        for e in rd.flatten() {
            if let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() {
                if let Ok(name) = fs::read_to_string(format!("/proc/{pid}/comm")) {
                    out.push(ProcessInfo {
                        pid,
                        name: name.trim().to_string(),
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name).then(a.pid.cmp(&b.pid)));
    out
}

pub fn open_process(pid: u32) -> Result<Arc<dyn MemoryAccess>> {
    let mem = File::options()
        .read(true)
        .write(true)
        .open(format!("/proc/{pid}/mem"))
        .with_context(|| format!("couldn't open /proc/{pid}/mem"))?;
    Ok(Arc::new(LinuxProcess { pid, mem }))
}

pub struct LinuxProcess {
    pid: u32,
    mem: File,
}

struct MapLine {
    start: u64,
    end: u64,
    perms: String,
    path: String,
}

fn parse_maps(text: &str) -> Vec<MapLine> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let (Some(range), Some(perms)) = (it.next(), it.next()) else {
            continue;
        };
        let _offset = it.next();
        let _dev = it.next();
        let _inode = it.next();
        let path = it.collect::<Vec<_>>().join(" ");
        let Some((a, b)) = range.split_once('-') else {
            continue;
        };
        let (Ok(start), Ok(end)) = (u64::from_str_radix(a, 16), u64::from_str_radix(b, 16)) else {
            continue;
        };
        if start > i64::MAX as u64
            || end <= start
            || path.starts_with("[vvar")
            || path == "[vsyscall]"
        {
            continue;
        }
        out.push(MapLine {
            start,
            end,
            perms: perms.to_string(),
            path,
        });
    }
    out
}

impl LinuxProcess {
    fn maps(&self) -> Vec<MapLine> {
        let text = fs::read_to_string(format!("/proc/{}/maps", self.pid)).unwrap_or_default();
        parse_maps(&text)
    }
}

impl MemoryAccess for LinuxProcess {
    fn pid(&self) -> u32 {
        self.pid
    }
    fn pointer_size(&self) -> usize {
        8
    }
    fn read(&self, addr: u64, buf: &mut [u8]) -> bool {
        if buf.is_empty() {
            return true;
        }
        self.mem.read_exact_at(buf, addr).is_ok()
    }
    fn write(&self, addr: u64, data: &[u8]) -> bool {
        if data.is_empty() {
            return true;
        }
        self.mem.write_all_at(data, addr).is_ok()
    }
    fn regions(&self) -> Vec<Region> {
        self.maps()
            .into_iter()
            .map(|m| {
                let b = m.perms.as_bytes();
                Region {
                    base: m.start,
                    size: m.end - m.start,
                    readable: b.first() == Some(&b'r'),
                    writable: b.get(1) == Some(&b'w'),
                    executable: b.get(2) == Some(&b'x'),
                    kind: if m.path.starts_with('/') {
                        RegionKind::Image
                    } else {
                        RegionKind::Private
                    },
                }
            })
            .collect()
    }
    fn modules(&self) -> Vec<Module> {
        let mut by_path: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        for m in self.maps() {
            if m.path.starts_with('/') {
                let e = by_path.entry(m.path.clone()).or_insert((m.start, m.end));
                e.0 = e.0.min(m.start);
                e.1 = e.1.max(m.end);
            }
        }
        let mut out: Vec<Module> = by_path
            .into_iter()
            .map(|(path, (s, e))| Module {
                name: path.rsplit('/').next().unwrap_or(&path).to_string(),
                path,
                base: s,
                size: e - s,
            })
            .collect();
        out.sort_by_key(|m| m.base);
        out
    }
    fn is_alive(&self) -> bool {
        match fs::read_to_string(format!("/proc/{}/stat", self.pid)) {
            Ok(s) => s
                .rsplit(')')
                .next()
                .map(|r| !r.trim_start().starts_with('Z'))
                .unwrap_or(false),
            Err(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_maps_keeps_aarch64_userspace_and_skips_kernel_or_invalid() {
        let sample = "\
aaaab1230000-aaaab1240000 r-xp 00000000 08:01 123 /tmp/testtarget
ffffa0000000-ffffa0010000 rw-p 00000000 00:00 0 [stack]
ffffb0000000-ffffb0004000 r--p 00000000 00:00 0 [vvar]
ffffffffff600000-ffffffffff601000 --xp 00000000 00:00 0 [vsyscall]
555500001000-555500001000 rw-p 00000000 00:00 0 /tmp/empty
555500002000-555500001000 rw-p 00000000 00:00 0 /tmp/inverted
badline
";
        let maps = parse_maps(sample);
        assert_eq!(maps.len(), 2);
        assert_eq!(maps[0].start, 0xaaaa_b123_0000);
        assert_eq!(maps[0].path, "/tmp/testtarget");
        assert_eq!(maps[1].start, 0xffff_a000_0000);
        assert_eq!(maps[1].path, "[stack]");
    }
}
