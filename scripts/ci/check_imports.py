"""Checks that a Windows program only needs files that come with Windows, and that the helper is small.

    python3 -I scripts/ci/check_imports.py caelbit.exe caelbit-claude.exe

A program built with the GNU toolchain can end up needing extra DLLs (libgcc, libstdc++,
winpthread) that would have to be shipped next to it. The release zip ships none, except
WebView2Loader.dll next to CaelBit.exe. This fails the build if either program asks for anything
that isn't on the list below, so a new dependency can't slip into a release unnoticed.

It also fails the build if caelbit-claude.exe, the small helper that Claude starts, is larger than
it has any reason to be. The helper only passes messages on. In 0.14.0 it had grown to 5.3 MB,
because it carried all of CaelBit's own code, and the release zip holds it twice.
"""
import fnmatch, os, subprocess, sys

# Files that are part of Windows 10 and 11.
SYSTEM = {
    "kernel32.dll", "ntdll.dll", "user32.dll", "gdi32.dll", "advapi32.dll", "shell32.dll",
    "ole32.dll", "oleaut32.dll", "comctl32.dll", "comdlg32.dll", "shlwapi.dll", "dwmapi.dll",
    "imm32.dll", "msvcrt.dll", "ws2_32.dll", "bcrypt.dll", "bcryptprimitives.dll", "combase.dll",
    "version.dll", "userenv.dll", "uxtheme.dll", "psapi.dll", "winmm.dll", "crypt32.dll",
    "secur32.dll", "propsys.dll", "winhttp.dll",
}
SYSTEM_PATTERNS = ["api-ms-win-*.dll"]
# Shipped in the zip, next to the program that needs it.
SHIPPED = {"caelbit.exe": {"webview2loader.dll"}}
# The most a program may weigh, in bytes, where there is a limit.
MOST = {"caelbit-claude.exe": 2_000_000}


def imports_of(objdump_text):
    """The DLL names in the output of `objdump -p`, lower case, sorted, each once."""
    return sorted({line.split("DLL Name:")[1].strip().lower() for line in objdump_text.splitlines() if "DLL Name:" in line})


def shipped_with(program):
    return SHIPPED.get(os.path.basename(program).lower(), set())


def not_allowed(program, needs):
    """The files in `needs` that are neither part of Windows nor shipped next to `program`."""
    ok = SYSTEM | shipped_with(program)
    return [d for d in sorted({n.lower() for n in needs}) if d not in ok and not any(fnmatch.fnmatch(d, p) for p in SYSTEM_PATTERNS)]


def too_large(program, size):
    """What to say when `program` is larger than it may be, or None."""
    name = os.path.basename(program).lower()
    most = MOST.get(name)
    if most is None or size <= most:
        return None
    return f"{name}: is {size / 1e6:.1f} MB and may be at most {most / 1e6:.1f} MB. Something it doesn't need is built into it: see RUNS in crates/caelbit-mcp/src/tools.rs"


def main(paths):
    failed = False
    for path in paths:
        out = subprocess.run(["x86_64-w64-mingw32-objdump", "-p", path], capture_output=True, text=True, check=True).stdout
        needs = imports_of(out)
        name = os.path.basename(path)
        if not needs:
            print(f"{name}: couldn't read which files it needs")
            failed = True
            continue
        bad = not_allowed(path, needs)
        if bad:
            print(f"{name}: needs files that are neither part of Windows nor in the zip: {', '.join(bad)}")
            failed = True
        else:
            extra = ", ".join(sorted(shipped_with(path) & set(needs)))
            print(f"{name}: needs {len(needs)} files, all part of Windows" + (f", plus {extra} from the zip" if extra else ""))
        heavy = too_large(path, os.path.getsize(path))
        if heavy:
            print(heavy)
            failed = True
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
