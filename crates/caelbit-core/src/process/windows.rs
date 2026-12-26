//! Windows backend: OpenProcess / ReadProcessMemory / WriteProcessMemory / VirtualQueryEx / Toolhelp.
//! Nothing here attaches a debugger; memory is read and written from outside the program.

use super::{MemoryAccess, Module, ProcessInfo, Region, RegionKind};
use anyhow::{anyhow, Result};
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::sync::Arc;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, Process32FirstW, Process32NextW,
    MODULEENTRY32W, PROCESSENTRY32W, TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Memory::{VirtualQueryEx, MEMORY_BASIC_INFORMATION};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, IsWow64Process, OpenProcess, PROCESS_QUERY_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE,
};

// Page protection and memory type flags (from winnt.h).
const PAGE_NOACCESS: u32 = 0x01;
const PAGE_READONLY: u32 = 0x02;
const PAGE_READWRITE: u32 = 0x04;
const PAGE_WRITECOPY: u32 = 0x08;
const PAGE_EXECUTE: u32 = 0x10;
const PAGE_EXECUTE_READ: u32 = 0x20;
const PAGE_EXECUTE_READWRITE: u32 = 0x40;
const PAGE_EXECUTE_WRITECOPY: u32 = 0x80;
const PAGE_GUARD: u32 = 0x100;
const MEM_COMMIT: u32 = 0x1000;
const MEM_IMAGE: u32 = 0x100_0000;
const MEM_MAPPED: u32 = 0x4_0000;
const STILL_ACTIVE: u32 = 259;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_BAD_LENGTH: u32 = 24;

fn from_wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

pub fn list_processes() -> Vec<ProcessInfo> {
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return out;
        }
        let mut pe: PROCESSENTRY32W = zeroed();
        pe.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut pe) != 0 {
            loop {
                let pid = pe.th32ProcessID;
                if pid > 4 {
                    out.push(ProcessInfo {
                        pid,
                        name: from_wide(&pe.szExeFile),
                    });
                }
                if Process32NextW(snap, &mut pe) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    out.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.pid.cmp(&b.pid))
    });
    out
}

pub fn open_process(pid: u32) -> Result<Arc<dyn MemoryAccess>> {
    unsafe {
        let rw = PROCESS_VM_READ | PROCESS_VM_WRITE | PROCESS_VM_OPERATION;
        let mut h: HANDLE = OpenProcess(rw | PROCESS_QUERY_INFORMATION, 0, pid);
        if h.is_null() {
            h = OpenProcess(rw | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        }
        if h.is_null() {
            let err = GetLastError();
            return Err(if err == ERROR_ACCESS_DENIED {
                anyhow!("Windows denied access to that program. If it runs as administrator, start CaelBit as administrator too.")
            } else {
                anyhow!("Couldn't open that program (Windows error {err}).")
            });
        }
        let mut wow: i32 = 0;
        IsWow64Process(h, &mut wow);
        let ptr_size = if wow != 0 { 4 } else { 8 };
        let max_addr = if ptr_size == 4 {
            0x1_0000_0000
        } else {
            0x8000_0000_0000
        };
        Ok(Arc::new(WinProcess {
            handle: h as usize,
            pid,
            ptr_size,
            max_addr,
        }))
    }
}

pub struct WinProcess {
    handle: usize,
    pid: u32,
    ptr_size: usize,
    max_addr: u64,
}

impl WinProcess {
    fn h(&self) -> HANDLE {
        self.handle as HANDLE
    }

    fn snapshot_modules(&self) -> Vec<Module> {
        let mut out = Vec::new();
        unsafe {
            let mut snap = INVALID_HANDLE_VALUE;
            for _ in 0..5 {
                snap = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, self.pid);
                if snap != INVALID_HANDLE_VALUE || GetLastError() != ERROR_BAD_LENGTH {
                    break;
                }
            }
            if snap == INVALID_HANDLE_VALUE || snap.is_null() {
                return out;
            }
            let mut me: MODULEENTRY32W = zeroed();
            me.dwSize = size_of::<MODULEENTRY32W>() as u32;
            if Module32FirstW(snap, &mut me) != 0 {
                loop {
                    out.push(Module {
                        name: from_wide(&me.szModule),
                        path: from_wide(&me.szExePath),
                        base: me.modBaseAddr as u64,
                        size: me.modBaseSize as u64,
                    });
                    if Module32NextW(snap, &mut me) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);
        }
        out.sort_by_key(|m| m.base);
        out
    }
}

impl Drop for WinProcess {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.h());
        }
    }
}

impl MemoryAccess for WinProcess {
    fn pid(&self) -> u32 {
        self.pid
    }

    fn pointer_size(&self) -> usize {
        self.ptr_size
    }

    fn read(&self, addr: u64, buf: &mut [u8]) -> bool {
        if buf.is_empty() {
            return true;
        }
        let mut n: usize = 0;
        let ok = unsafe {
            ReadProcessMemory(
                self.h(),
                addr as *const c_void,
                buf.as_mut_ptr() as *mut c_void,
                buf.len(),
                &mut n,
            )
        };
        ok != 0 && n == buf.len()
    }

    fn write(&self, addr: u64, data: &[u8]) -> bool {
        if data.is_empty() {
            return true;
        }
        let mut n: usize = 0;
        let ok = unsafe {
            WriteProcessMemory(
                self.h(),
                addr as *const c_void,
                data.as_ptr() as *const c_void,
                data.len(),
                &mut n,
            )
        };
        ok != 0 && n == data.len()
    }

    fn regions(&self) -> Vec<Region> {
        let mut out = Vec::new();
        let mut addr: u64 = 0;
        unsafe {
            loop {
                let mut mbi: MEMORY_BASIC_INFORMATION = zeroed();
                let r = VirtualQueryEx(
                    self.h(),
                    addr as *const c_void,
                    &mut mbi,
                    size_of::<MEMORY_BASIC_INFORMATION>(),
                );
                if r == 0 {
                    break;
                }
                let base = mbi.BaseAddress as u64;
                let size = mbi.RegionSize as u64;
                if mbi.State as u32 == MEM_COMMIT {
                    let prot = mbi.Protect as u32;
                    let p = prot & 0xFF;
                    let guarded = prot & PAGE_GUARD != 0 || p == PAGE_NOACCESS || p == 0;
                    let readable = !guarded
                        && matches!(
                            p,
                            PAGE_READONLY
                                | PAGE_READWRITE
                                | PAGE_WRITECOPY
                                | PAGE_EXECUTE_READ
                                | PAGE_EXECUTE_READWRITE
                                | PAGE_EXECUTE_WRITECOPY
                        );
                    let writable = !guarded
                        && matches!(
                            p,
                            PAGE_READWRITE
                                | PAGE_WRITECOPY
                                | PAGE_EXECUTE_READWRITE
                                | PAGE_EXECUTE_WRITECOPY
                        );
                    let executable = matches!(
                        p,
                        PAGE_EXECUTE
                            | PAGE_EXECUTE_READ
                            | PAGE_EXECUTE_READWRITE
                            | PAGE_EXECUTE_WRITECOPY
                    );
                    let t = mbi.Type as u32;
                    let kind = if t == MEM_IMAGE {
                        RegionKind::Image
                    } else if t == MEM_MAPPED {
                        RegionKind::Mapped
                    } else {
                        RegionKind::Private
                    };
                    out.push(Region {
                        base,
                        size,
                        readable,
                        writable,
                        executable,
                        kind,
                    });
                }
                let next = base.saturating_add(size);
                if next <= addr || next >= self.max_addr {
                    break;
                }
                addr = next;
            }
        }
        out
    }

    fn modules(&self) -> Vec<Module> {
        self.snapshot_modules()
    }

    fn is_alive(&self) -> bool {
        let mut code: u32 = 0;
        unsafe { GetExitCodeProcess(self.h(), &mut code) != 0 && code == STILL_ACTIVE }
    }
}
